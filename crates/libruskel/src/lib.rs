//! Ruskel generates skeletonized versions of Rust crates.
//!
//! It produces a single-page, syntactically valid Rust code representation of a
//! crate, with all implementations omitted. This provides a clear overview of
//! the crate's structure and public API.
//!
//! Ruskel works by first fetching all dependencies, then using the nightly Rust
//! toolchain to generate JSON documentation data. This data is then parsed and
//! rendered into the skeletonized format. The skeletonized code is then
//! formatted with rustfmt, and optionally has syntax highlighting applied.
//!
//!
//! You must have the nightly Rust toolchain installed to use (but not to
//! install) Ruskel.
//!
//! Canonical workspace snapshots are captured separately through
//! [`Ruskel::capture_snapshot`]. Capture returns an in-memory [`ApiSnapshot`]
//! and never writes a destination directory.

mod cargo_env;

mod cache;
/// Utilities for normalising rustdoc structures before rendering.
mod crateutils;
/// Error types exposed by the libruskel crate.
mod error;
/// Frontmatter formatting and configuration helpers.
mod frontmatter;
pub mod highlight;
mod keywords;
/// Rendering logic that turns rustdoc data into skeleton code.
mod render;
/// Public API surface for driving the renderer.
mod ruskel;
/// Rustdoc execution, caching, retry, and diagnostic handling.
mod rustdoc_build;
mod search;
mod selection;
mod signature;
mod snapshot;
/// Standard-library rustdoc loading and re-export mapping.
mod stdlib;
/// Generated standard-library module mapping.
mod stdlib_mapping;
mod target;
/// Filesystem, registry, and standard-library target resolution.
mod target_resolution;
pub mod toolchain;

pub use ruskel::{CrateRequest, Ruskel};

pub use crate::{
    cache::{CacheIssue, CacheStatus, CleanReport, ToolchainCacheStatus, WorkspaceCacheStatus},
    error::{Result, RuskelError},
    frontmatter::{FrontmatterBinaryTarget, FrontmatterConfig, FrontmatterHit, FrontmatterSearch},
    render::Renderer,
    search::{
        ListItem, SearchDomain, SearchItemKind, SearchOptions, SearchPathSegment, SearchResponse,
        SearchResult,
    },
    snapshot::{
        ApiSnapshot, CrateSnapshot, SnapshotChange, SnapshotChangeKind, SnapshotFeatures,
        SnapshotMode, SnapshotProfile, SnapshotProfileOptions, SnapshotReport, SnapshotRequest,
        SnapshotStore,
    },
};
