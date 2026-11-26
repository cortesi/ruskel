//! CLI integration tests for ruskel's top-level flag validation.

use std::{
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use assert_cmd::Command;
use predicates::str::contains;
use tempfile::tempdir;

#[cfg(test)]
mod tests {
    use super::{Command, Path, SystemTime, UNIX_EPOCH, contains, fs, tempdir};

    const MCP_FLAGS_ERROR: &str = "--mcp can only be used with --cache-dir, --auto-impls, --private, --no-frontmatter, --offline, --verbose, --addr, and --log";

    #[test]
    fn mcp_rejects_search_query_flags() {
        let mut command = Command::cargo_bin("ruskel").expect("binary should build");
        command.args(["--mcp", "--search", "widget"]);

        command.assert().failure().stderr(contains(MCP_FLAGS_ERROR));
    }

    #[test]
    fn mcp_rejects_search_domain_overrides() {
        let mut command = Command::cargo_bin("ruskel").expect("binary should build");
        command.args(["--mcp", "--search-spec", "path"]);

        command.assert().failure().stderr(contains(MCP_FLAGS_ERROR));
    }

    #[test]
    fn cache_commands_conflict_with_targets_mcp_and_each_other() {
        for arguments in [
            vec!["--cache-status", "--clean-cache"],
            vec!["--cache-status", "--mcp"],
            vec!["--clean-cache", "./"],
        ] {
            let mut command = Command::cargo_bin("ruskel").expect("binary should build");
            command.args(arguments);
            command
                .assert()
                .failure()
                .stderr(contains("cannot be used with"));
        }
    }

    /// Build a command for one explicit cache root, with no tools on `PATH`.
    fn cache_command(root: &Path, arguments: &[&str]) -> Command {
        let mut command = Command::cargo_bin("ruskel").expect("binary should build");
        command
            .args(arguments)
            .arg("--cache-dir")
            .arg(root)
            .env("PATH", "");
        command
    }

    #[test]
    fn cache_status_uses_explicit_root_before_environment_without_nightly() {
        let temp = tempdir().expect("temporary directory");
        let environment_root = temp.path().join("environment");
        let explicit_root = temp.path().join("explicit");
        let mut command = cache_command(&explicit_root, &["--cache-status"]);
        command.env("RUSKEL_CACHE_DIR", &environment_root);

        let assertion = command.assert().success();
        let canonical = fs::canonicalize(explicit_root).expect("canonical explicit cache root");
        assertion
            .stdout(contains(format!("Cache root: {}", canonical.display())))
            .stdout(contains("Recognized usage: 0 B"));
        assert!(!environment_root.exists());
    }

    #[test]
    fn cache_status_uses_environment_root_without_nightly() {
        let temp = tempdir().expect("temporary directory");
        let environment_root = temp.path().join("environment");
        let mut command = Command::cargo_bin("ruskel").expect("binary should build");
        command
            .arg("--cache-status")
            .env("RUSKEL_CACHE_DIR", &environment_root)
            .env("PATH", "");

        let assertion = command.assert().success();
        let canonical = fs::canonicalize(environment_root).expect("canonical environment root");
        assertion.stdout(contains(format!("Cache root: {}", canonical.display())));
    }

    #[test]
    fn cache_status_formats_sizes_and_last_use_as_relative_age() {
        let temp = tempdir().expect("temporary directory");
        let root = temp.path().join("cache");
        cache_command(&root, &["--cache-status"]).assert().success();

        let toolchain = root.join("build").join("a".repeat(64));
        let workspace = toolchain.join("b".repeat(64));
        fs::create_dir_all(&workspace).expect("cache fixture directory");
        let last_use = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("current Unix time")
            .as_secs()
            - 42 * 60;
        fs::write(toolchain.join("ruskel.last-use"), format!("{last_use}\n"))
            .expect("toolchain last-use timestamp");
        fs::write(workspace.join("ruskel.last-use"), format!("{last_use}\n"))
            .expect("workspace last-use timestamp");
        fs::write(workspace.join("artifact"), vec![0_u8; 1_572_864])
            .expect("cache fixture artifact");

        cache_command(&root, &["--cache-status"])
            .assert()
            .success()
            .stdout(contains("Recognized usage: 1.5 MiB"))
            .stdout(contains("size=1.5 MiB last_use=42 minutes ago"));
    }

    #[test]
    fn set_cache_limit_is_stored_in_the_cache_root_and_reported() {
        let temp = tempdir().expect("temporary directory");
        let root = temp.path().join("cache");
        cache_command(&root, &["--set-cache-limit", "60GB"])
            .assert()
            .success()
            .stdout(contains("Size limit: 60.0 GB (60000000000 bytes)"));
        assert_eq!(
            fs::read_to_string(root.join("size-limit")).expect("stored limit"),
            "60000000000\n"
        );

        // Another process with the same root, and no flag, applies the limit.
        let mut status = Command::cargo_bin("ruskel").expect("binary should build");
        status
            .arg("--cache-status")
            .env("RUSKEL_CACHE_DIR", &root)
            .env("PATH", "")
            .assert()
            .success()
            .stdout(contains("Size limit: 60.0 GB (60000000000 bytes)"));

        cache_command(&root, &["--set-cache-limit", "default"])
            .assert()
            .success()
            .stdout(contains("Size limit: 20.0 GB (20000000000 bytes)"));
        assert!(!root.join("size-limit").exists());

        fs::write(root.join("size-limit"), "lots\n").expect("invalid limit");
        cache_command(&root, &["--cache-status"])
            .assert()
            .success()
            .stdout(contains("Size limit: 20.0 GB (20000000000 bytes)"))
            .stdout(contains("Skipped: 1"))
            .stdout(contains("maintenance uses the default size limit"));

        cache_command(&root, &["--set-cache-limit", "0"])
            .assert()
            .failure()
            .stderr(contains("larger than zero"));
    }

    #[test]
    fn clean_cache_prints_report_and_removes_owned_data_without_nightly() {
        let temp = tempdir().expect("temporary directory");
        let root = temp.path().join("cache");
        cache_command(&root, &["--cache-status"]).assert().success();
        let entry = root.join("build").join("a".repeat(64)).join("b".repeat(64));
        fs::create_dir_all(&entry).expect("cache fixture directory");
        fs::write(entry.join("artifact"), b"data").expect("cache fixture artifact");

        cache_command(&root, &["--clean-cache"])
            .assert()
            .success()
            .stdout(contains("Clean result: complete"))
            .stdout(contains("Removed entries: 1"));
        assert!(
            root.join("build")
                .read_dir()
                .expect("build directory")
                .next()
                .is_none()
        );
    }

    #[cfg(unix)]
    #[test]
    fn clean_cache_returns_failure_for_partial_removal() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempdir().expect("temporary directory");
        let root = temp.path().join("cache");
        cache_command(&root, &["--cache-status"]).assert().success();
        let workspace = root.join("build").join("c".repeat(64)).join("d".repeat(64));
        fs::create_dir_all(&workspace).expect("cache fixture directory");
        fs::write(workspace.join("artifact"), b"data").expect("cache fixture artifact");
        fs::set_permissions(&workspace, fs::Permissions::from_mode(0o500))
            .expect("protect cache fixture");

        cache_command(&root, &["--clean-cache"])
            .assert()
            .failure()
            .stdout(contains("Clean result: partial"))
            .stdout(contains("Failures: 1"));

        for trash in root.join("trash").read_dir().expect("trash directory") {
            let protected = trash.expect("trash entry").path().join("d".repeat(64));
            if protected.exists() {
                fs::set_permissions(protected, fs::Permissions::from_mode(0o700))
                    .expect("restore fixture permissions");
            }
        }
    }
}
