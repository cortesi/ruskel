use std::{io::stdout, result::Result as StdResult};

use libruskel::{CrateRequest, Ruskel, SearchDomain, SearchOptions};
use serde::{Deserialize, Serialize};
use tmcp::{Result, Server, ServerCtx, mcp_server, schema::CallToolResult};
use tokio::signal::ctrl_c;
use tracing::error;
use tracing_subscriber::filter::LevelFilter;

/// Message returned when a search field is present but contains only
/// whitespace.
const EMPTY_SEARCH_MESSAGE: &str = "Search query is empty; nothing to do.";

/// Default request values applied by the MCP server when a tool call omits
/// them.
#[derive(Debug, Clone, Copy)]
pub struct RuskelServerDefaults {
    /// Whether omitted requests should include private items.
    pub private: bool,
    /// Whether omitted requests should include frontmatter comments.
    pub frontmatter: bool,
}

impl Default for RuskelServerDefaults {
    fn default() -> Self {
        Self {
            private: false,
            frontmatter: true,
        }
    }
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
/// Parameters accepted by the ruskel MCP tool.
pub struct RuskelSkeletonTool {
    /// Target to skeletonize: crate, module, path, or crate@version.
    pub target: String,

    /// Include private items. Defaults to the server's configured setting when
    /// omitted.
    #[serde(default)]
    pub private: Option<bool>,

    /// Restrict output to matches for this query. Omit or pass null for full
    /// rendering; an empty or whitespace-only value returns the empty-search
    /// message without resolving the target.
    #[serde(default)]
    pub search: Option<String>,

    /// Select a binary target when rendering a package. Binary-only packages
    /// include private items automatically; pass `private=true` for private
    /// items in a mixed library and binary package.
    #[serde(default)]
    pub bin: Option<String>,

    /// Limit search to specific domains (name, doc, signature, path). Defaults
    /// to name, doc, signature.
    #[serde(default)]
    pub search_spec: Option<Vec<String>>,

    /// Include comment frontmatter. Defaults to the server's configured setting
    /// when omitted.
    #[serde(default)]
    pub frontmatter: Option<bool>,

    /// Require case-sensitive matches.
    #[serde(default)]
    pub search_case_sensitive: bool,

    /// Only render direct matches, not expanded containers.
    #[serde(default)]
    pub direct_match_only: bool,

    /// Disable the crate's default Cargo features.
    #[serde(default)]
    pub no_default_features: bool,

    /// Enable every optional Cargo feature.
    #[serde(default)]
    pub all_features: bool,

    /// Explicit Cargo features to enable. These are still forwarded when
    /// `all_features=true`.
    #[serde(default)]
    pub features: Vec<String>,
}

/// Fully resolved MCP tool parameters after applying server defaults.
#[derive(Debug, Clone)]
struct ResolvedRuskelSkeletonTool {
    /// Target to skeletonize.
    target: String,
    /// Whether private items should be included.
    private: bool,
    /// Optional query used for search mode.
    search: Option<String>,
    /// Optional binary target override.
    bin: Option<String>,
    /// Optional list of search domains.
    search_spec: Option<Vec<String>>,
    /// Whether rendered output should include frontmatter comments.
    frontmatter: bool,
    /// Whether search matching should be case sensitive.
    search_case_sensitive: bool,
    /// Whether search results should avoid expanding matched containers.
    direct_match_only: bool,
    /// Whether Cargo default features should be disabled.
    no_default_features: bool,
    /// Whether all Cargo features should be enabled.
    all_features: bool,
    /// Explicit Cargo feature list.
    features: Vec<String>,
}

impl RuskelSkeletonTool {
    /// Resolve optional request fields against the server defaults.
    fn resolve(self, defaults: RuskelServerDefaults) -> ResolvedRuskelSkeletonTool {
        ResolvedRuskelSkeletonTool {
            target: self.target,
            private: self.private.unwrap_or(defaults.private),
            search: self.search,
            bin: self.bin,
            search_spec: self.search_spec,
            frontmatter: self.frontmatter.unwrap_or(defaults.frontmatter),
            search_case_sensitive: self.search_case_sensitive,
            direct_match_only: self.direct_match_only,
            no_default_features: self.no_default_features,
            all_features: self.all_features,
            features: self.features,
        }
    }
}

impl ResolvedRuskelSkeletonTool {
    /// Build the crate request shared by render and search modes.
    fn crate_request(&self) -> CrateRequest {
        CrateRequest {
            no_default_features: self.no_default_features,
            all_features: self.all_features,
            features: self.features.clone(),
            private_items: self.private,
        }
    }
}

#[derive(Clone)]
/// MCP server implementation that forwards requests to an underlying `Ruskel`
/// instance.
pub struct RuskelServer {
    /// Code skeleton renderer shared across tool invocations.
    ruskel: Ruskel,
    /// Default request values applied when tool calls omit optional flags.
    defaults: RuskelServerDefaults,
}

#[mcp_server]
impl RuskelServer {
    /// Create a new server wrapper around the provided `Ruskel` renderer.
    pub fn new(ruskel: Ruskel) -> Self {
        Self::with_defaults(ruskel, RuskelServerDefaults::default())
    }

    /// Create a new server wrapper with explicit request defaults.
    pub fn with_defaults(ruskel: Ruskel, defaults: RuskelServerDefaults) -> Self {
        Self { ruskel, defaults }
    }

    #[tool]
    /// **ruskel** returns a Rust API skeleton with implementation stripped.
    /// Useful for looking up signatures, derives, APIs, and doc-comments.
    ///
    /// # When a model should call this tool
    /// 1. It needs to look up a function/trait/struct signature.
    /// 2. It wants an overview of a public or private API.
    /// 3. The user asks for examples or docs from a crate.
    ///
    /// # Target syntax examples
    /// - `mycrate::Struct` →  struct in current crate
    /// - `mycrate::Struct::method` →  method on struct in current crate
    /// - `std::vec::Vec` →  Vec from std lib
    /// - `serde` →  latest serde on crates.io
    /// - `serde@1.0.160` →  specific published version
    /// - `serde::de::Deserialize` →  narrow to one module/type
    /// - `/path/to/crate` or `/path/to/crate::submod` →  local workspace paths
    ///
    /// # Output format
    /// Valid Rust code with implementation omitted.
    ///
    /// # Tips for LLMs
    /// - Request deep module paths (e.g. `tokio::sync::mpsc`) to reduce output
    ///   size.
    /// - Pass `all_features=true` or `features=[…]` when a symbol is behind a
    ///   feature gate.
    /// - Pass `private=true` for private items in local codebases. **Caution:**
    ///   Avoid using `private=true` on entire crates since output can be
    ///   extremely large. Prefer targeting specific modules or items.
    /// - Pass `search="pattern"` to restrict output to matched items.
    /// - Pass `direct_match_only=true` to show only exact matches.
    /// - Pass `frontmatter=false` to omit the leading comment block.
    async fn ruskel(&self, _ctx: &ServerCtx, params: RuskelSkeletonTool) -> Result<CallToolResult> {
        let params = params.resolve(self.defaults);
        let search_domains = match resolve_search_domains(params.search_spec.as_deref()) {
            Ok(domains) => domains,
            Err(error) => {
                return Ok(CallToolResult::new()
                    .with_text_content(error)
                    .with_is_error(true));
            }
        };

        let search = params.search.as_deref().map(str::trim);
        if search == Some("") {
            return Ok(CallToolResult::new().with_text_content(EMPTY_SEARCH_MESSAGE));
        }

        let ruskel = self
            .ruskel
            .clone()
            .with_frontmatter(params.frontmatter)
            .with_bin_target(params.bin.clone());

        if let Some(query) = search {
            return Ok(self.run_search_mode(&ruskel, &params, query, search_domains));
        }

        Ok(self.run_render_mode(&ruskel, &params))
    }

    /// Build the MCP response for search invocations, including match
    /// summaries.
    fn run_search_mode(
        &self,
        ruskel: &Ruskel,
        params: &ResolvedRuskelSkeletonTool,
        query: &str,
        domains: SearchDomain,
    ) -> CallToolResult {
        let options = SearchOptions::configured(
            query,
            domains,
            params.search_case_sensitive,
            !params.direct_match_only,
        );

        match ruskel.search(&params.target, &params.crate_request(), &options) {
            Ok(response) => {
                if response.results.is_empty() {
                    return CallToolResult::new()
                        .with_text_content(format!("No matches found for \"{}\".", query));
                }

                let mut summary = String::new();
                summary.push_str(&format!(
                    "Found {} matches for \"{}\":\n",
                    response.results.len(),
                    query
                ));
                for result in &response.results {
                    let labels = result.matched.labels();
                    if labels.is_empty() {
                        summary.push_str(&format!(" - {}\n", result.path_string));
                    } else {
                        summary.push_str(&format!(
                            " - {} [{}]\n",
                            result.path_string,
                            labels.join(", ")
                        ));
                    }
                }
                summary.push('\n');
                summary.push_str(&response.rendered);

                CallToolResult::new().with_text_content(summary)
            }
            Err(e) => {
                error!("Failed to generate search results: {}", e);
                CallToolResult::new()
                    .with_text_content(format!(
                        "Failed to search '{}' with query '{}': {}",
                        params.target, query, e
                    ))
                    .with_is_error(true)
            }
        }
    }

    /// Build the MCP response for render-only requests.
    fn run_render_mode(
        &self,
        ruskel: &Ruskel,
        params: &ResolvedRuskelSkeletonTool,
    ) -> CallToolResult {
        match ruskel.render(&params.target, &params.crate_request()) {
            Ok(output) => CallToolResult::new().with_text_content(output),
            Err(e) => {
                error!("Failed to generate skeleton: {}", e);
                CallToolResult::new()
                    .with_text_content(format!(
                        "Failed to generate skeleton for '{}': {}",
                        params.target, e
                    ))
                    .with_is_error(true)
            }
        }
    }
}

/// Resolve search domains from optional MCP parameters, rejecting invalid
/// tokens.
///
/// An omitted or empty list selects no domain, so the search uses its default
/// domains.
fn resolve_search_domains(search_spec: Option<&[String]>) -> StdResult<SearchDomain, String> {
    search_spec
        .unwrap_or_default()
        .iter()
        .map(|token| SearchDomain::parse(token))
        .collect()
}

/// Serve the ruskel MCP API over TCP or stdio depending on configuration.
///
/// When `addr` is provided a TCP listener is started; otherwise the server
/// exposes stdio pipes suitable for process integration.
pub async fn run_mcp_server(
    ruskel: Ruskel,
    addr: Option<String>,
    log_level: Option<LevelFilter>,
    defaults: RuskelServerDefaults,
) -> Result<()> {
    // Initialize tracing for TCP mode only
    if addr.is_some() {
        let level = log_level.unwrap_or(LevelFilter::INFO);
        let filter = format!("ruskel_mcp={level},tmcp={level}");

        tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::new(filter))
            .with_writer(stdout)
            .without_time()
            .init();
    }

    let server = Server::new(move || RuskelServer::with_defaults(ruskel.clone(), defaults));

    match addr {
        Some(addr) => {
            tracing::info!("Starting MCP server on {}", addr);
            let handle = server.serve_tcp(addr).await?;
            ctrl_c().await?;
            handle.stop().await
        }
        None => server.serve_stdio().await,
    }
}

#[cfg(test)]
mod tests {
    use libruskel::{CrateRequest, SearchDomain, SearchOptions};

    use super::{RuskelServerDefaults, RuskelSkeletonTool, resolve_search_domains};

    #[test]
    fn omitted_search_domains_use_the_search_defaults() {
        for spec in [None, Some(&[][..])] {
            let domains = resolve_search_domains(spec).expect("no tokens");
            let options = SearchOptions::configured("query", domains, false, true);
            assert_eq!(options.domains, SearchDomain::default());
        }
    }

    #[test]
    fn resolve_search_domains_unions_tokens() {
        let tokens = [String::from("path"), String::from("names")];
        assert_eq!(
            resolve_search_domains(Some(&tokens)).expect("valid tokens"),
            SearchDomain::PATHS | SearchDomain::NAMES
        );
    }

    #[test]
    fn resolve_search_domains_rejects_invalid_tokens() {
        let error = resolve_search_domains(Some(&[String::from("bogus")]))
            .expect_err("invalid token should fail");

        assert_eq!(
            error,
            "invalid search domain 'bogus'. Expected one of: name, doc, path, signature."
        );
    }

    #[test]
    fn request_resolution_applies_server_defaults() {
        let resolved = RuskelSkeletonTool {
            target: String::from("std::option::Option"),
            private: None,
            search: None,
            bin: None,
            search_spec: None,
            frontmatter: None,
            search_case_sensitive: false,
            direct_match_only: false,
            no_default_features: false,
            all_features: false,
            features: Vec::new(),
        }
        .resolve(RuskelServerDefaults {
            private: true,
            frontmatter: false,
        });

        assert!(resolved.private);
        assert!(!resolved.frontmatter);
    }

    #[test]
    fn crate_request_collects_resolved_feature_and_visibility_fields() {
        let resolved = RuskelSkeletonTool {
            target: String::from("std::option::Option"),
            private: Some(true),
            search: None,
            bin: None,
            search_spec: None,
            frontmatter: None,
            search_case_sensitive: false,
            direct_match_only: false,
            no_default_features: true,
            all_features: true,
            features: vec![String::from("derive"), String::from("std")],
        }
        .resolve(RuskelServerDefaults::default());

        assert_eq!(
            resolved.crate_request(),
            CrateRequest {
                no_default_features: true,
                all_features: true,
                features: vec![String::from("derive"), String::from("std")],
                private_items: true,
            }
        );
    }
}
