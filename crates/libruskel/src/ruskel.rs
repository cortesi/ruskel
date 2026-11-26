use std::{num::NonZeroU64, path::PathBuf};

use rustdoc_types::Crate;

use super::{
    cache::{CacheHandle, CacheStatus, CleanReport},
    error::*,
    frontmatter::{FrontmatterBinaryTarget, FrontmatterConfig, FrontmatterHit, FrontmatterSearch},
    render::*,
    rustdoc_build::{self, BinaryTarget, CrateRead, CrateReadOptions},
    search::{ListItem, SearchIndex, SearchItemKind, SearchOptions, SearchResponse},
    selection::build_render_selection,
    snapshot::{ApiSnapshot, SnapshotRequest, capture},
    target_resolution::{ResolvedTarget, resolve_target},
};

/// Ruskel generates a skeletonized version of a Rust crate in a single page.
/// It produces syntactically valid Rust code with all implementations omitted.
///
/// The tool performs a 'cargo fetch' to ensure all referenced code is available
/// locally, then uses 'cargo doc' with the nightly toolchain to generate JSON
/// output. This JSON is parsed and used to render the skeletonized code. Users
/// must have the nightly Rust toolchain installed and available.
#[derive(Debug, Clone)]
pub struct Ruskel {
    /// In offline mode Ruskel will not attempt to fetch dependencies from the
    /// network.
    offline: bool,

    /// Whether to render auto-implemented traits.
    auto_impls: bool,

    /// Whether to suppress output during processing.
    silent: bool,

    /// Whether to emit frontmatter comments with rendered output.
    frontmatter: bool,

    /// Optional binary target override for bin-only crates or bin rendering.
    bin_target: Option<String>,

    /// Lazy handle for the dedicated rustdoc build cache.
    cache: CacheHandle,
}

/// Cargo feature and visibility options for one crate inspection request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CrateRequest {
    /// Build without the crate's default features.
    pub no_default_features: bool,
    /// Build with every optional feature.
    pub all_features: bool,
    /// Explicit features to enable.
    pub features: Vec<String>,
    /// Include private and crate-private items.
    pub private_items: bool,
}

/// Drop `use` matches when more specific items are present.
fn prune_redundant_use_items(results: &mut Vec<ListItem>) {
    let has_non_use = results
        .iter()
        .any(|item| !matches!(item.kind, SearchItemKind::Use | SearchItemKind::Crate));

    if has_non_use {
        results.retain(|item| item.kind != SearchItemKind::Use);
    }
}

/// Crate data loaded for a resolved target together with render metadata.
struct LoadedTarget {
    /// Resolved package location and intra-crate filter path.
    resolved_target: ResolvedTarget,
    /// Parsed rustdoc JSON for the selected target.
    crate_data: Crate,
    /// Binary target metadata for bin rendering and frontmatter output.
    bin_target: Option<BinaryTarget>,
    /// Effective private-item visibility after accounting for bin-only targets.
    render_private_items: bool,
}

/// Visibility policy used while generating rustdoc JSON and rendering output.
#[derive(Debug, Clone, Copy)]
struct VisibilityPolicy {
    /// Whether rustdoc JSON should include private items.
    document_private_items: bool,
    /// Whether rendered output should include private items.
    render_private_items: bool,
}

impl VisibilityPolicy {
    /// Use the same privacy level for both rustdoc generation and rendering.
    fn mirrored(include_private: bool) -> Self {
        Self {
            document_private_items: include_private,
            render_private_items: include_private,
        }
    }

    /// Render public output from a rustdoc document that still contains private
    /// items for filtering.
    fn render_public() -> Self {
        Self {
            document_private_items: true,
            render_private_items: false,
        }
    }

    /// Compute the effective render visibility after accounting for bin-only
    /// targets.
    fn effective_render_private(self, bin_target: Option<&BinaryTarget>) -> bool {
        self.render_private_items || bin_target.is_some_and(|target| target.is_bin_only)
    }
}

impl Default for Ruskel {
    fn default() -> Self {
        Self::new()
    }
}

impl Ruskel {
    /// Creates a new Ruskel instance with default configuration.
    ///
    /// # Target Format
    ///
    /// A target specification is an entrypoint, followed by an optional path,
    /// with components separated by '::'.
    ///
    ///   entrypoint::path
    ///
    /// An entrypoint can be:
    ///
    /// - A path to a Rust file
    /// - A directory containing a Cargo.toml file
    /// - A module name
    /// - A package name. In this case the name can also include a version
    ///   number, separated by an '@' symbol.
    ///
    /// Ruskel selects workspace members before direct dependencies. It matches
    /// a direct dependency by its `Cargo.toml` key. If neither exists, it
    /// resolves the name through the configured Cargo registry. The path
    /// after the first `::` stays inside the selected entrypoint.
    ///
    /// # Examples of valid targets:
    ///
    /// - src/lib.rs
    /// - my_module
    /// - serde
    /// - rustdoc-types
    /// - serde::Deserialize
    /// - serde@1.0
    /// - rustdoc-types::Crate
    /// - rustdoc_types::Crate
    pub fn new() -> Self {
        Self {
            offline: false,
            auto_impls: false,
            silent: false,
            frontmatter: true,
            bin_target: None,
            cache: CacheHandle::new(None),
        }
    }

    /// Enables or disables offline mode, which prevents Ruskel from fetching
    /// dependencies from the network.
    pub fn with_offline(mut self, offline: bool) -> Self {
        self.offline = offline;
        self
    }

    /// Enables or disables rendering of auto-implemented traits.
    pub fn with_auto_impls(mut self, auto_impls: bool) -> Self {
        self.auto_impls = auto_impls;
        self
    }

    /// Enables or disables silent mode, which suppresses output during
    /// processing.
    pub fn with_silent(mut self, silent: bool) -> Self {
        self.silent = silent;
        self
    }

    /// Enables or disables frontmatter emission on rendered output.
    pub fn with_frontmatter(mut self, frontmatter: bool) -> Self {
        self.frontmatter = frontmatter;
        self
    }

    /// Overrides the binary target used when rendering a crate.
    pub fn with_bin_target(mut self, bin_target: Option<String>) -> Self {
        self.bin_target = bin_target;
        self
    }

    /// Override the dedicated cache root.
    ///
    /// Pass `None` to restore `RUSKEL_CACHE_DIR` and platform cache resolution.
    pub fn with_cache_dir(mut self, dir: Option<PathBuf>) -> Self {
        self.cache = CacheHandle::new(dir);
        self
    }

    /// Return a read-only snapshot of the dedicated cache.
    pub fn cache_status(&self) -> Result<CacheStatus> {
        self.cache.owner()?.status()
    }

    /// Store the size limit of the dedicated cache, or restore the default.
    ///
    /// The limit is stored in the cache root, so every process that shares the
    /// root applies it from its next maintenance pass. Maintenance evicts old
    /// workspace entries when recognized usage exceeds the limit, until usage
    /// is at three quarters of the limit. Pass `None` to restore the default of
    /// 20 GB. Return the limit that now applies, in bytes.
    pub fn set_cache_limit(&self, limit: Option<NonZeroU64>) -> Result<u64> {
        self.cache.owner()?.set_limit(limit)
    }

    /// Remove cache-owned build data when no request is active.
    pub fn clean_cache(&self) -> Result<CleanReport> {
        self.cache.owner()?.clean()
    }

    /// Capture canonical public APIs for local Cargo inputs entirely in memory.
    ///
    /// Snapshot capture uses this instance's cache, offline, and silent
    /// settings. Interactive rendering options do not affect the artifact.
    ///
    /// Cargo resolves features once for each workspace, so a package's
    /// snapshot shows the features that the workspace build enables for it.
    /// Other inspection methods use the features of the selected package.
    pub fn capture_snapshot(&self, request: &SnapshotRequest) -> Result<ApiSnapshot> {
        capture(request, self.offline, self.silent, &self.cache)
    }

    /// Returns the parsed representation of the crate's API.
    ///
    /// # Arguments
    /// * `target` - The target specification (see new() documentation for
    ///   format)
    /// * `request` - Cargo feature and visibility options
    pub fn inspect(&self, target: &str, request: &CrateRequest) -> Result<Crate> {
        Ok(self
            .load_target(
                target,
                request,
                VisibilityPolicy::mirrored(request.private_items),
            )?
            .crate_data)
    }

    /// Execute a search against the crate and return the matched items along
    /// with a rendered skeleton.
    ///
    /// The search respects the same target resolution logic as
    /// [`Self::render`], but only the matched items and their ancestors are
    /// emitted in the final skeleton.
    pub fn search(
        &self,
        target: &str,
        request: &CrateRequest,
        options: &SearchOptions,
    ) -> Result<SearchResponse> {
        let loaded = self.load_target(
            target,
            request,
            VisibilityPolicy::mirrored(request.private_items),
        )?;
        let index = SearchIndex::build(&loaded.crate_data, loaded.render_private_items);
        let results = index.search(options);

        if results.is_empty() {
            return Ok(SearchResponse {
                results,
                rendered: String::new(),
            });
        }

        let selection = build_render_selection(&index, &results, options.expand_containers);
        let mut renderer = self.base_renderer(&loaded).with_selection(selection);
        if self.frontmatter {
            let hits = results
                .iter()
                .map(|result| FrontmatterHit::new(result.path_string.clone(), result.matched))
                .collect();
            let search_meta = FrontmatterSearch::new(
                options.query.clone(),
                options.domains,
                options.case_sensitive,
                options.expand_containers,
                hits,
            );
            renderer = self.attach_frontmatter(renderer, &loaded, target, Some(search_meta));
        }
        let rendered = renderer.render(&loaded.crate_data)?;

        Ok(SearchResponse { results, rendered })
    }

    /// Produce a lightweight listing of crate items, optionally filtered by a
    /// search query.
    pub fn list(
        &self,
        target: &str,
        request: &CrateRequest,
        search: Option<&SearchOptions>,
    ) -> Result<Vec<ListItem>> {
        let loaded = self.load_target(
            target,
            request,
            VisibilityPolicy::mirrored(request.private_items),
        )?;
        let index = SearchIndex::build(&loaded.crate_data, loaded.render_private_items);

        let mut results: Vec<ListItem> = if let Some(options) = search {
            index
                .search(options)
                .into_iter()
                .map(|result| ListItem {
                    kind: result.kind,
                    path: result.path_string,
                })
                .collect()
        } else {
            index
                .entries()
                .iter()
                .cloned()
                .map(|entry| ListItem {
                    kind: entry.kind,
                    path: entry.path_string,
                })
                .collect()
        };

        prune_redundant_use_items(&mut results);

        Ok(results)
    }

    /// Render the crate target into a Rust skeleton without filtering.
    pub fn render(&self, target: &str, request: &CrateRequest) -> Result<String> {
        let loaded = self.load_target(
            target,
            request,
            if request.private_items {
                VisibilityPolicy::mirrored(true)
            } else {
                VisibilityPolicy::render_public()
            },
        )?;
        let mut renderer = self.base_renderer(&loaded);
        if self.frontmatter {
            renderer = self.attach_frontmatter(renderer, &loaded, target, None);
        }

        let rendered = renderer.render(&loaded.crate_data)?;

        Ok(rendered)
    }

    /// Returns a pretty-printed version of the crate's JSON representation.
    ///
    /// # Arguments
    /// * `target` - The target specification (see new() documentation for
    ///   format)
    /// * `request` - Cargo feature and visibility options
    pub fn raw_json(&self, target: &str, request: &CrateRequest) -> Result<String> {
        Ok(serde_json::to_string_pretty(
            &self.inspect(target, request)?,
        )?)
    }

    /// Load crate data and normalize the privacy policy derived from the
    /// selected target.
    fn load_target(
        &self,
        target: &str,
        request: &CrateRequest,
        visibility: VisibilityPolicy,
    ) -> Result<LoadedTarget> {
        let resolved_target = resolve_target(target, self.offline)?;
        let read_options = self.crate_read_options(request, visibility);
        let CrateRead {
            crate_data,
            bin_target,
        } = rustdoc_build::build(&resolved_target, &read_options)?;
        let render_private_items = visibility.effective_render_private(bin_target.as_ref());

        Ok(LoadedTarget {
            resolved_target,
            crate_data,
            bin_target,
            render_private_items,
        })
    }

    /// Combine request-scoped and process-scoped settings for one rustdoc
    /// build.
    fn crate_read_options(
        &self,
        request: &CrateRequest,
        visibility: VisibilityPolicy,
    ) -> CrateReadOptions {
        CrateReadOptions {
            no_default_features: request.no_default_features,
            all_features: request.all_features,
            features: request.features.clone(),
            private_items: visibility.document_private_items,
            hidden_items: false,
            silent: self.silent,
            offline: self.offline,
            bin_override: self.bin_target.clone(),
            toolchain: "nightly".to_string(),
            target: None,
            locked: false,
            workspace_feature_unification: false,
            cache: self.cache.clone(),
        }
    }

    /// Create the renderer preconfigured with target filtering and visibility
    /// policy.
    fn base_renderer(&self, loaded: &LoadedTarget) -> Renderer {
        Renderer::default()
            .with_filter(&loaded.resolved_target.filter)
            .with_auto_impls(self.auto_impls)
            .with_private_items(loaded.render_private_items)
    }

    /// Attach frontmatter metadata to a renderer when enabled.
    fn attach_frontmatter(
        &self,
        renderer: Renderer,
        loaded: &LoadedTarget,
        target: &str,
        search: Option<FrontmatterSearch>,
    ) -> Renderer {
        let filter = (!loaded.resolved_target.filter.is_empty())
            .then(|| loaded.resolved_target.filter.clone());
        let mut frontmatter = FrontmatterConfig::for_target(target.to_string()).with_filter(filter);
        if let Some(search) = search {
            frontmatter = frontmatter.with_search(search);
        }
        if let Some(bin_target) = &loaded.bin_target {
            frontmatter = frontmatter.with_binary_target(FrontmatterBinaryTarget::new(
                bin_target.name.clone(),
                bin_target.is_bin_only,
            ));
        }
        renderer.with_frontmatter(frontmatter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list_item(kind: SearchItemKind, path: &str) -> ListItem {
        ListItem {
            kind,
            path: path.to_string(),
        }
    }

    #[test]
    fn keeps_use_entries_when_they_are_the_only_members() {
        let mut items = vec![
            list_item(SearchItemKind::Crate, "only_use"),
            list_item(SearchItemKind::Use, "only_use::Serialize"),
        ];

        prune_redundant_use_items(&mut items);

        assert_eq!(
            items,
            vec![
                list_item(SearchItemKind::Crate, "only_use"),
                list_item(SearchItemKind::Use, "only_use::Serialize"),
            ]
        );
    }

    #[test]
    fn removes_use_entries_when_other_items_are_present() {
        let mut items = vec![
            list_item(SearchItemKind::Crate, "widget"),
            list_item(SearchItemKind::Use, "widget::prelude"),
            list_item(SearchItemKind::Function, "widget::draw"),
        ];

        prune_redundant_use_items(&mut items);

        assert_eq!(
            items,
            vec![
                list_item(SearchItemKind::Crate, "widget"),
                list_item(SearchItemKind::Function, "widget::draw"),
            ]
        );
    }

    #[test]
    fn preserves_use_entries_when_no_crate_item_is_present() {
        let mut items = vec![list_item(SearchItemKind::Use, "widget::prelude")];

        prune_redundant_use_items(&mut items);

        assert_eq!(
            items,
            vec![list_item(SearchItemKind::Use, "widget::prelude")]
        );
    }

    #[test]
    fn crate_request_preserves_each_cargo_feature_mode() {
        let ruskel = Ruskel::new();
        let cases = [
            CrateRequest::default(),
            CrateRequest {
                no_default_features: true,
                ..CrateRequest::default()
            },
            CrateRequest {
                all_features: true,
                ..CrateRequest::default()
            },
            CrateRequest {
                features: vec![String::from("derive"), String::from("std")],
                ..CrateRequest::default()
            },
            CrateRequest {
                no_default_features: true,
                all_features: true,
                features: vec![String::from("derive")],
                private_items: true,
            },
        ];

        for request in cases {
            let options = ruskel
                .crate_read_options(&request, VisibilityPolicy::mirrored(request.private_items));

            assert_eq!(options.no_default_features, request.no_default_features);
            assert_eq!(options.all_features, request.all_features);
            assert_eq!(options.features, request.features);
            assert_eq!(options.private_items, request.private_items);
        }
    }

    #[test]
    fn render_rejects_invalid_package_name_before_build() {
        let error = Ruskel::new()
            .render("crate\n[workspace]", &CrateRequest::default())
            .expect_err("invalid package name should fail");

        assert!(matches!(error, RuskelError::InvalidTarget(_)));
    }
}
