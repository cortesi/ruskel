//! Configured size budget of one cache root.
//!
//! The budget is stored in the cache root, not in the environment, so that
//! every process that shares the root evicts against the same limit.

use std::{fs, io::ErrorKind, num::NonZeroU64};

use super::{
    layout::{self, CacheLayout},
    report::CacheIssue,
};
use crate::error::{Result, RuskelError};

/// Default recognized usage above which maintenance evicts workspace entries.
pub(super) const DEFAULT_LIMIT_BYTES: u64 = 20_000_000_000;

/// Eviction thresholds for one maintenance pass or status report.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct CacheBudget {
    /// Recognized usage above which maintenance evicts workspace entries.
    pub(super) limit_bytes: u64,
    /// Recognized usage at which eviction stops.
    pub(super) target_bytes: u64,
}

impl Default for CacheBudget {
    fn default() -> Self {
        Self::from_limit(DEFAULT_LIMIT_BYTES)
    }
}

impl CacheBudget {
    /// Derive the eviction target as three quarters of the limit.
    pub(super) fn from_limit(limit_bytes: u64) -> Self {
        Self {
            limit_bytes,
            target_bytes: limit_bytes / 4 * 3,
        }
    }

    /// Read the configured budget of a cache root.
    ///
    /// A missing value selects the default. An unreadable or invalid value also
    /// selects the default and returns an issue, so that a bad setting never
    /// fails a build.
    pub(super) fn read(layout: &CacheLayout) -> (Self, Option<CacheIssue>) {
        let path = layout.limit_path();
        match read_limit(layout) {
            Ok(Some(limit)) => (Self::from_limit(limit.get()), None),
            Ok(None) => (Self::default(), None),
            Err(error) => (
                Self::default(),
                Some(CacheIssue::new(
                    path,
                    format!("{error}; maintenance uses the default size limit"),
                )),
            ),
        }
    }
}

/// Read the stored size limit, if one exists.
fn read_limit(layout: &CacheLayout) -> Result<Option<NonZeroU64>> {
    let path = layout.limit_path();
    let Some(encoded) = layout::read_optional_metadata(&path)? else {
        return Ok(None);
    };
    str::from_utf8(&encoded)
        .ok()
        .and_then(|value| value.trim().parse::<NonZeroU64>().ok())
        .map(Some)
        .ok_or_else(|| RuskelError::CacheLayout {
            path,
            message: "cache size limit is not a positive whole number of bytes".to_string(),
        })
}

/// Store a size limit in the cache root, or remove it to restore the default.
pub(super) fn write_limit(layout: &CacheLayout, limit: Option<NonZeroU64>) -> Result<()> {
    let path = layout.limit_path();
    match limit {
        Some(limit) => layout::write_atomic_metadata(
            &path,
            format!("{limit}\n").as_bytes(),
            "write cache size limit",
        ),
        None => match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(source) => Err(RuskelError::CacheIo {
                action: "remove cache size limit",
                path,
                source,
            }),
        },
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn default_budget_keeps_the_original_thresholds() {
        assert_eq!(
            CacheBudget::default(),
            CacheBudget {
                limit_bytes: 20_000_000_000,
                target_bytes: 15_000_000_000,
            }
        );
        assert_eq!(
            CacheBudget::from_limit(60_000_000_000).target_bytes,
            45_000_000_000
        );
        assert_eq!(CacheBudget::from_limit(u64::MAX).limit_bytes, u64::MAX);
        assert_eq!(CacheBudget::from_limit(1).target_bytes, 0);
    }

    #[test]
    fn stored_limit_round_trips_and_resets() -> Result<()> {
        let temp = tempdir()?;
        let layout = CacheLayout::initialize(temp.path().join("cache"))?;
        assert_eq!(CacheBudget::read(&layout), (CacheBudget::default(), None));

        let limit = NonZeroU64::new(60_000_000_000).expect("nonzero limit");
        write_limit(&layout, Some(limit))?;
        assert_eq!(fs::read_to_string(layout.limit_path())?, "60000000000\n");
        assert_eq!(
            CacheBudget::read(&layout),
            (CacheBudget::from_limit(60_000_000_000), None)
        );

        write_limit(&layout, None)?;
        assert!(!layout.limit_path().exists());
        assert_eq!(CacheBudget::read(&layout), (CacheBudget::default(), None));
        write_limit(&layout, None)?;
        Ok(())
    }

    #[test]
    fn invalid_stored_limit_selects_default_and_reports_issue() -> Result<()> {
        let temp = tempdir()?;
        let layout = CacheLayout::initialize(temp.path().join("cache"))?;
        for content in ["", "0\n", "-5\n", "60GB\n", "18446744073709551616\n"] {
            fs::write(layout.limit_path(), content)?;
            let (budget, issue) = CacheBudget::read(&layout);
            assert_eq!(budget, CacheBudget::default(), "content {content:?}");
            let issue = issue.expect("invalid limit issue");
            assert_eq!(issue.path(), layout.limit_path());
            assert!(issue.message().contains("not a positive whole number"));
            assert!(issue.message().contains("default size limit"));
        }

        fs::remove_file(layout.limit_path())?;
        fs::create_dir(layout.limit_path())?;
        let (budget, issue) = CacheBudget::read(&layout);
        assert_eq!(budget, CacheBudget::default());
        assert!(
            issue
                .expect("directory limit issue")
                .message()
                .contains("regular file")
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_limit_is_not_followed() -> Result<()> {
        use std::os::unix::fs::symlink;

        let temp = tempdir()?;
        let layout = CacheLayout::initialize(temp.path().join("cache"))?;
        let outside = temp.path().join("outside");
        fs::write(&outside, "1\n")?;
        symlink(&outside, layout.limit_path())?;

        let (budget, issue) = CacheBudget::read(&layout);
        assert_eq!(budget, CacheBudget::default());
        assert!(issue.is_some());

        let limit = NonZeroU64::new(5).expect("nonzero limit");
        write_limit(&layout, Some(limit))?;
        assert_eq!(fs::read_to_string(&outside)?, "1\n");
        assert_eq!(CacheBudget::read(&layout).0, CacheBudget::from_limit(5));
        Ok(())
    }
}
