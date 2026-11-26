//! Integration tests for resolving filesystem targets.

use std::fs;

use libruskel::{CrateRequest, Result, Ruskel};
use tempfile::tempdir;

#[cfg(test)]
mod tests {
    use super::*;

    /// Write a fixture package with `files` below its root, then render `item`
    /// through the path of `target_file`.
    fn render_file_target(files: &[(&str, &str)], target_file: &str, item: &str) -> Result<String> {
        let temp_dir = tempdir()?;
        fs::create_dir_all(temp_dir.path().join("src"))?;
        fs::write(
            temp_dir.path().join("Cargo.toml"),
            "[package]\nname = \"file-target-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )?;
        for (path, source) in files {
            fs::write(temp_dir.path().join(path), source)?;
        }

        let target = format!("{}::{item}", temp_dir.path().join(target_file).display());
        Ruskel::new()
            .with_cache_dir(Some(temp_dir.path().join("ruskel-cache")))
            .with_silent(true)
            .render(&target, &CrateRequest::default())
    }

    #[test]
    fn test_render_specific_struct() -> Result<()> {
        let output = render_file_target(
            &[
                ("src/lib.rs", "pub mod foo;"),
                ("src/foo.rs", "pub struct DummyStruct;"),
            ],
            "src/foo.rs",
            "DummyStruct",
        )?;
        assert!(output.contains("pub struct DummyStruct;"));
        Ok(())
    }

    #[test]
    fn test_render_library_crate_root_file() -> Result<()> {
        let output = render_file_target(
            &[("src/lib.rs", "pub struct LibraryRoot;\n")],
            "src/lib.rs",
            "LibraryRoot",
        )?;
        assert!(output.contains("pub struct LibraryRoot;"));
        Ok(())
    }

    #[test]
    fn test_render_binary_crate_root_file() -> Result<()> {
        let output = render_file_target(
            &[("src/main.rs", "pub struct BinaryRoot;\nfn main() {}\n")],
            "src/main.rs",
            "BinaryRoot",
        )?;
        assert!(output.contains("pub struct BinaryRoot;"));
        Ok(())
    }
}
