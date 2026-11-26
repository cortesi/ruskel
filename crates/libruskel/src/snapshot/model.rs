use std::{path::PathBuf, process::Command};

use crate::{
    error::{Result, RuskelError},
    toolchain::{host_target, normalize_dated_nightly, remove_loader_paths, toolchain_binary},
};

/// Rolling nightly channel used when a snapshot has no explicit toolchain.
const DEFAULT_TOOLCHAIN: &str = "nightly";

/// Cargo feature policy shared by every crate in one snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotFeatures {
    /// Whether Cargo enables default features.
    default_features: bool,
    /// Whether Cargo enables all features.
    all_features: bool,
    /// Sorted selected feature names.
    features: Vec<String>,
}

impl SnapshotFeatures {
    /// Validate and canonicalize one snapshot feature policy.
    pub fn new(
        default_features: bool,
        all_features: bool,
        mut features: Vec<String>,
    ) -> Result<Self> {
        if all_features && (!default_features || !features.is_empty()) {
            return Err(RuskelError::SnapshotProfile(
                "all features cannot be combined with disabled default features or selected features"
                    .to_string(),
            ));
        }
        if features.iter().any(|feature| {
            feature.is_empty()
                || feature.split_once('/').is_some_and(|(package, local)| {
                    package.is_empty() || local.is_empty() || local.contains('/')
                })
        }) {
            return Err(RuskelError::SnapshotProfile(
                "feature selectors must be FEATURE or PACKAGE/FEATURE".to_string(),
            ));
        }
        features.sort();
        features.dedup();
        Ok(Self {
            // The check above already rejects all features without defaults.
            default_features,
            all_features,
            features,
        })
    }

    /// Return whether Cargo enables each package's default features.
    pub fn default_features(&self) -> bool {
        self.default_features
    }

    /// Return whether Cargo enables every feature.
    pub fn all_features(&self) -> bool {
        self.all_features
    }

    /// Return the sorted selected feature list.
    pub fn features(&self) -> &[String] {
        &self.features
    }
}

impl Default for SnapshotFeatures {
    fn default() -> Self {
        Self {
            default_features: true,
            all_features: false,
            features: Vec::new(),
        }
    }
}

/// Optional capture profile overrides.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnapshotProfileOptions {
    /// Explicit nightly toolchain override.
    toolchain: Option<String>,
    /// Explicit target override.
    target: Option<String>,
    /// Explicit shared feature policy override.
    features: Option<SnapshotFeatures>,
}

impl SnapshotProfileOptions {
    /// Create options with no explicit overrides.
    pub fn new() -> Self {
        Self::default()
    }

    /// Select a nightly toolchain.
    pub fn with_toolchain(mut self, toolchain: impl Into<String>) -> Self {
        self.toolchain = Some(toolchain.into());
        self
    }

    /// Select one Cargo target triple.
    pub fn with_target(mut self, target: impl Into<String>) -> Self {
        self.target = Some(target.into());
        self
    }

    /// Select the shared Cargo feature policy.
    pub fn with_features(mut self, features: SnapshotFeatures) -> Self {
        self.features = Some(features);
        self
    }

    /// Return the explicit toolchain override.
    pub fn toolchain(&self) -> Option<&str> {
        self.toolchain.as_deref()
    }

    /// Return the explicit target override.
    pub fn target(&self) -> Option<&str> {
        self.target.as_deref()
    }

    /// Return the explicit feature-policy override.
    pub fn features(&self) -> Option<&SnapshotFeatures> {
        self.features.as_ref()
    }
}

/// Fully resolved capture profile for one invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotProfile {
    /// Nightly toolchain.
    toolchain: String,
    /// Cargo target triple.
    target: String,
    /// Shared Cargo feature policy.
    features: SnapshotFeatures,
}

impl SnapshotProfile {
    /// Validate a complete profile against the local Rust installation.
    pub fn new(
        toolchain: impl Into<String>,
        target: impl Into<String>,
        features: SnapshotFeatures,
    ) -> Result<Self> {
        let profile = Self {
            toolchain: toolchain.into(),
            target: target.into(),
            features,
        };
        profile.validate()?;
        Ok(profile)
    }

    /// Resolve explicit overrides and invocation defaults as one profile.
    pub fn resolve(options: SnapshotProfileOptions) -> Result<Self> {
        let values = resolve_profile_values(options, host_target)?;
        Self::new(values.0, values.1, values.2)
    }

    /// Build a profile without consulting an installed toolchain.
    #[cfg(test)]
    pub(crate) fn fixture() -> Self {
        Self {
            toolchain: "nightly-2099-01-01".to_string(),
            target: "fixture-target".to_string(),
            features: SnapshotFeatures::default(),
        }
    }

    /// Return the selected nightly toolchain.
    pub fn toolchain(&self) -> &str {
        &self.toolchain
    }

    /// Return the selected Cargo target triple.
    pub fn target(&self) -> &str {
        &self.target
    }

    /// Return the shared Cargo feature policy.
    pub fn features(&self) -> &SnapshotFeatures {
        &self.features
    }

    /// Replace caller selectors with their package-qualified canonical form.
    pub(crate) fn with_features(&self, features: SnapshotFeatures) -> Self {
        Self {
            features,
            ..self.clone()
        }
    }

    /// Validate all selected profile values after resolution is complete.
    fn validate(&self) -> Result<()> {
        if !is_snapshot_toolchain(&self.toolchain) {
            return Err(RuskelError::SnapshotProfile(format!(
                "toolchain '{}' must be nightly or nightly-YYYY-MM-DD",
                self.toolchain
            )));
        }
        if self.target.trim().is_empty() {
            return Err(RuskelError::SnapshotProfile(
                "target triple cannot be empty".to_string(),
            ));
        }
        toolchain_binary(&self.toolchain, "rustfmt")
            .map_err(|error| RuskelError::SnapshotProfile(format!("{}", error)))?;
        ensure_target_installed(&self.toolchain, &self.target)?;
        Ok(())
    }
}

/// Profile fields selected before local installation validation.
type ProfileValues = (String, String, SnapshotFeatures);

/// Select all explicit and environment-derived profile values.
fn resolve_profile_values<H>(
    options: SnapshotProfileOptions,
    compiler_host: H,
) -> Result<ProfileValues>
where
    H: FnOnce(&str) -> Result<String>,
{
    let toolchain = options
        .toolchain
        .unwrap_or_else(|| DEFAULT_TOOLCHAIN.to_string());
    let target = match options.target {
        Some(target) => target,
        None => compiler_host(&toolchain)?,
    };
    let features = options.features.unwrap_or_default();
    Ok((toolchain, target, features))
}

/// Accept the rolling nightly channel and canonical dated nightly names.
fn is_snapshot_toolchain(toolchain: &str) -> bool {
    toolchain == DEFAULT_TOOLCHAIN
        || normalize_dated_nightly(toolchain).as_deref() == Some(toolchain)
}

/// Require the selected target in the selected rustup toolchain.
fn ensure_target_installed(toolchain: &str, target: &str) -> Result<()> {
    let mut command = Command::new("rustup");
    remove_loader_paths(&mut command);
    let output = command
        .args(["target", "list", "--installed", "--toolchain", toolchain])
        .output()
        .map_err(|error| {
            RuskelError::SnapshotProfile(format!(
                "failed to inspect targets for toolchain '{toolchain}': {error}"
            ))
        })?;
    if !output.status.success() {
        return Err(RuskelError::SnapshotProfile(format!(
            "toolchain '{toolchain}' is not available. Run: rustup toolchain install {toolchain}"
        )));
    }
    let installed = String::from_utf8_lossy(&output.stdout);
    if !installed.lines().any(|line| line.trim() == target) {
        return Err(RuskelError::SnapshotProfile(format!(
            "target '{target}' is not installed for toolchain '{toolchain}'. Run: rustup target add --toolchain {toolchain} {target}"
        )));
    }
    Ok(())
}

/// Inputs and resolved profile for one in-memory capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotRequest {
    /// Caller-provided local input paths.
    inputs: Vec<PathBuf>,
    /// Complete capture profile.
    profile: SnapshotProfile,
}

impl SnapshotRequest {
    /// Create a request for one or more local Cargo manifests or directories.
    pub fn new(inputs: Vec<PathBuf>, profile: SnapshotProfile) -> Result<Self> {
        if inputs.is_empty() {
            return Err(RuskelError::SnapshotDiscovery {
                input: PathBuf::new(),
                message: "at least one input is required".to_string(),
            });
        }
        Ok(Self { inputs, profile })
    }

    /// Return the input paths in caller order.
    pub fn inputs(&self) -> &[PathBuf] {
        &self.inputs
    }

    /// Return the resolved capture profile.
    pub fn profile(&self) -> &SnapshotProfile {
        &self.profile
    }
}

/// One canonical generated crate file held in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrateSnapshot {
    /// Cargo package name.
    pub(crate) package: String,
    /// Normalized Rust crate name.
    pub(crate) crate_name: String,
    /// Relative generated filename.
    pub(crate) filename: String,
    /// Complete canonical crate source.
    pub(crate) contents: String,
    /// First sentence of the crate documentation.
    pub(crate) summary: String,
    /// Number of unique rendered declarations.
    pub(crate) items: usize,
    /// Dependency packages named by displayed public paths.
    pub(crate) exposes: Vec<String>,
    /// Publicly used local items without a public path.
    pub(crate) unnameable: Vec<String>,
}

impl CrateSnapshot {
    /// Return the Cargo package name.
    pub fn package(&self) -> &str {
        &self.package
    }

    /// Return the Rust library crate name.
    pub fn crate_name(&self) -> &str {
        &self.crate_name
    }

    /// Return the generated filename relative to the snapshot root.
    pub fn filename(&self) -> &str {
        &self.filename
    }

    /// Return the complete generated Rust source.
    pub fn contents(&self) -> &str {
        &self.contents
    }

    /// Return the first sentence of the crate documentation.
    pub fn summary(&self) -> &str {
        &self.summary
    }

    /// Return the number of unique rendered declarations.
    pub fn items(&self) -> usize {
        self.items
    }

    /// Return dependency packages named by displayed public paths.
    pub fn exposes(&self) -> &[String] {
        &self.exposes
    }

    /// Return publicly used local items without a public path.
    pub fn unnameable(&self) -> &[String] {
        &self.unnameable
    }
}

/// Complete ordered snapshot captured without destination I/O.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiSnapshot {
    /// Canonical profile used by every crate.
    pub(crate) profile: SnapshotProfile,
    /// Canonically ordered generated crates.
    pub(crate) crates: Vec<CrateSnapshot>,
    /// Canonically ordered binary-only package names.
    pub(crate) skipped_packages: Vec<String>,
    /// Complete generated workspace index.
    pub(crate) index: String,
}

impl ApiSnapshot {
    /// Return the canonical profile used for this capture.
    pub fn profile(&self) -> &SnapshotProfile {
        &self.profile
    }

    /// Return generated crate files in canonical package order.
    pub fn crates(&self) -> &[CrateSnapshot] {
        &self.crates
    }

    /// Return binary-only package names in canonical order.
    pub fn skipped_packages(&self) -> &[String] {
        &self.skipped_packages
    }

    /// Return the complete generated workspace index.
    pub fn index(&self) -> &str {
        &self.index
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feature_forms_are_canonical() -> Result<()> {
        assert_eq!(SnapshotFeatures::default().features(), &[] as &[String]);
        let selected =
            SnapshotFeatures::new(false, false, vec!["z".into(), "a".into(), "a".into()])?;
        assert_eq!(selected.features(), &["a", "z"]);
        assert!(!selected.default_features());
        let all = SnapshotFeatures::new(true, true, Vec::new())?;
        assert!(all.default_features());
        assert!(all.all_features());
        assert!(SnapshotFeatures::new(false, true, Vec::new()).is_err());
        assert!(SnapshotFeatures::new(true, true, vec!["one".into()]).is_err());
        Ok(())
    }

    #[test]
    fn first_capture_uses_the_rolling_nightly() -> Result<()> {
        let values = resolve_profile_values(SnapshotProfileOptions::new(), |toolchain| {
            assert_eq!(toolchain, "nightly");
            Ok("aarch64-apple-darwin".to_string())
        })?;
        assert_eq!(values.0, "nightly");
        assert_eq!(values.1, "aarch64-apple-darwin");
        Ok(())
    }

    #[test]
    fn explicit_profile_does_not_inspect_the_default_toolchain() -> Result<()> {
        let values = resolve_profile_values(
            SnapshotProfileOptions::new()
                .with_toolchain("nightly-2026-07-01")
                .with_target("aarch64-apple-darwin"),
            |_| Err(RuskelError::SnapshotProfile("host queried".into())),
        )?;
        assert_eq!(values.0, "nightly-2026-07-01");
        assert_eq!(values.1, "aarch64-apple-darwin");
        Ok(())
    }
}
