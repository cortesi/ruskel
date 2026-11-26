use std::fmt::Write;

use crate::search::SearchDomain;

/// Configuration describing optional frontmatter comments rendered ahead of
/// skeleton output.
#[derive(Debug, Clone, Default)]
pub struct FrontmatterConfig {
    /// Whether the frontmatter should be rendered.
    enabled: bool,
    /// Original target specification requested by the user.
    target: Option<String>,
    /// Optional metadata for search-driven renders.
    search: Option<FrontmatterSearch>,
    /// Canonical module path selected during target resolution.
    filter: Option<String>,
    /// Optional binary target information for the rendered output.
    binary_target: Option<FrontmatterBinaryTarget>,
}

impl FrontmatterConfig {
    /// Create a configuration with frontmatter enabled for the provided target
    /// specification.
    pub fn for_target(target: impl Into<String>) -> Self {
        Self {
            enabled: true,
            target: Some(target.into()),
            search: None,
            filter: None,
            binary_target: None,
        }
    }

    /// Disable frontmatter rendering entirely.
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            ..Self::default()
        }
    }

    /// Attach the resolved filter path used for rendering.
    pub fn with_filter(mut self, filter: Option<String>) -> Self {
        self.filter = filter;
        self
    }

    /// Attach binary target metadata to the frontmatter.
    pub fn with_binary_target(mut self, binary_target: FrontmatterBinaryTarget) -> Self {
        self.binary_target = Some(binary_target);
        self
    }

    /// Attach search metadata summarising the invocation.
    pub fn with_search(mut self, search: FrontmatterSearch) -> Self {
        self.search = Some(search);
        self
    }

    /// Render the configured frontmatter when enabled, returning the formatted
    /// comment block.
    pub fn render(
        &self,
        include_private: bool,
        render_auto_impls: bool,
        render_blanket_impls: bool,
    ) -> Option<String> {
        if !self.enabled {
            return None;
        }

        let mut output = String::new();
        output.push_str(
            "// Ruskel skeleton - syntactically valid Rust with implementation omitted.\n",
        );
        let mut notes = Vec::new();
        if let Some(binary_target) = &self.binary_target {
            if binary_target.is_bin_only {
                notes.push("binary crate".to_string());
            }
            notes.push(format!("rendering bin target \"{}\"", binary_target.name));
        }
        if include_private {
            notes.push("showing private API".to_string());
        }
        if !notes.is_empty() {
            writeln!(output, "// Note: {}.", notes.join("; ")).expect("write frontmatter note");
        }

        let mut settings = Vec::new();
        if let Some(target) = &self.target {
            settings.push(format!("target={target}"));
        }

        if let Some(filter) = &self.filter
            && !filter.is_empty()
        {
            settings.push(format!("path={filter}"));
        }

        let visibility = if include_private { "private" } else { "public" };
        settings.push(format!("visibility={visibility}"));
        settings.push(format!("auto_impls={render_auto_impls}"));
        settings.push(format!("blanket_impls={render_blanket_impls}"));

        writeln!(output, "// settings: {}", settings.join(", "))
            .expect("write frontmatter settings");

        if let Some(search) = &self.search {
            output.push('\n');
            write_search_section(&mut output, search);
        }
        output.push('\n');

        Some(output)
    }
}

/// Binary target metadata for frontmatter rendering.
#[derive(Debug, Clone)]
pub struct FrontmatterBinaryTarget {
    /// Name of the binary target being rendered.
    name: String,
    /// Whether the package is a binary-only crate.
    is_bin_only: bool,
}

impl FrontmatterBinaryTarget {
    /// Build a binary target descriptor for frontmatter output.
    pub fn new(name: impl Into<String>, is_bin_only: bool) -> Self {
        Self {
            name: name.into(),
            is_bin_only,
        }
    }
}

/// Summary of a search invocation attached to the frontmatter.
#[derive(Debug, Clone)]
pub struct FrontmatterSearch {
    /// Query string executed against the index.
    query: String,
    /// Domains evaluated during matching.
    domains: SearchDomain,
    /// Whether matching respected case sensitivity.
    case_sensitive: bool,
    /// Whether matched containers were expanded to include their children.
    expand_containers: bool,
    /// Matched items included in the rendered skeleton.
    hits: Vec<FrontmatterHit>,
}

impl FrontmatterSearch {
    /// Build a search summary for frontmatter output.
    pub fn new(
        query: impl Into<String>,
        domains: SearchDomain,
        case_sensitive: bool,
        expand_containers: bool,
        hits: Vec<FrontmatterHit>,
    ) -> Self {
        Self {
            query: query.into(),
            domains,
            case_sensitive,
            expand_containers,
            hits,
        }
    }
}

/// Individual search hit included in the frontmatter summary.
#[derive(Debug, Clone)]
pub struct FrontmatterHit {
    /// Canonical path representing the matched item.
    path: String,
    /// Domains that contributed to the match.
    domains: SearchDomain,
}

impl FrontmatterHit {
    /// Build a frontmatter search hit summary.
    pub fn new(path: impl Into<String>, domains: SearchDomain) -> Self {
        Self {
            path: path.into(),
            domains,
        }
    }
}

/// Render the search metadata section into the frontmatter buffer.
fn write_search_section(buffer: &mut String, search: &FrontmatterSearch) {
    let mut details = vec![format!("case_sensitive={}", search.case_sensitive)];
    let domains = search.domains.labels();
    if !domains.is_empty() {
        details.push(format!("domains={}", domains.join(", ")));
    }
    details.push(format!("expand_containers={}", search.expand_containers));
    writeln!(
        buffer,
        "// search: query=\"{}\"; {}",
        search.query,
        details.join("; ")
    )
    .expect("write frontmatter search");

    if search.hits.is_empty() {
        return;
    }

    writeln!(buffer, "// hits ({}):", search.hits.len()).expect("write frontmatter hit count");
    for hit in &search.hits {
        let labels = hit.domains.labels();
        if labels.is_empty() {
            writeln!(buffer, "//   - {}", hit.path).expect("write frontmatter hit path");
        } else {
            writeln!(buffer, "//   - {} [{}]", hit.path, labels.join(", "))
                .expect("write frontmatter hit labels");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FrontmatterBinaryTarget, FrontmatterConfig};

    #[test]
    fn frontmatter_note_combines_binary_and_private_details() {
        let cases = [
            (
                Some(true),
                true,
                Some("binary crate; rendering bin target \"b\"; showing private API"),
            ),
            (
                Some(true),
                false,
                Some("binary crate; rendering bin target \"b\""),
            ),
            (
                Some(false),
                true,
                Some("rendering bin target \"b\"; showing private API"),
            ),
            (Some(false), false, Some("rendering bin target \"b\"")),
            (None, true, Some("showing private API")),
            (None, false, None),
        ];
        for (bin_only, include_private, expected) in cases {
            let mut frontmatter = FrontmatterConfig::for_target("t");
            if let Some(is_bin_only) = bin_only {
                frontmatter =
                    frontmatter.with_binary_target(FrontmatterBinaryTarget::new("b", is_bin_only));
            }
            let rendered = frontmatter
                .render(include_private, false, false)
                .expect("frontmatter output");
            let note = rendered
                .lines()
                .find_map(|line| line.strip_prefix("// Note: "));
            assert_eq!(
                note,
                expected.map(|note| format!("{note}.")).as_deref(),
                "bin_only={bin_only:?} include_private={include_private}"
            );
        }
    }

    #[test]
    fn frontmatter_inserts_binary_admonition_after_header() {
        let frontmatter = FrontmatterConfig::for_target("bincrate")
            .with_binary_target(FrontmatterBinaryTarget::new("bincrate", true));
        let rendered = frontmatter
            .render(true, false, false)
            .expect("frontmatter output");
        let mut lines = rendered.lines();

        assert_eq!(
            lines.next().unwrap(),
            "// Ruskel skeleton - syntactically valid Rust with implementation omitted."
        );
        assert_eq!(
            lines.next().unwrap(),
            "// Note: binary crate; rendering bin target \"bincrate\"; showing private API."
        );
    }

    #[test]
    fn frontmatter_inserts_private_note_when_enabled() {
        let frontmatter = FrontmatterConfig::for_target("libcrate");
        let rendered = frontmatter
            .render(true, false, false)
            .expect("frontmatter output");
        let mut lines = rendered.lines();

        assert_eq!(
            lines.next().unwrap(),
            "// Ruskel skeleton - syntactically valid Rust with implementation omitted."
        );
        assert_eq!(lines.next().unwrap(), "// Note: showing private API.");
    }
}
