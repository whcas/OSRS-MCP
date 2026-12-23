//! The operations behind `osrs-mcp gaps`: list reports for triage and dismiss
//! the ones that have been dealt with.
//!
//! These are the local way to read what clients reported. Neither creates the
//! file: it is made when a client first records a report, so a missing file is
//! reported as such. Nothing here contacts a site or files an issue. Errors are
//! fixed text and carry no report.

use std::io;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use thiserror::Error;

use super::report::GapReport;
use super::store::{GapId, GapStore, GapStoreError, Recorded, StoredGap};

/// The environment variable that names the report file when `--reports` is not
/// given and that tells the MCP server where to keep reports. There is no
/// default location.
pub const GAP_REPORTS_ENV: &str = "OSRS_MCP_GAP_REPORTS";

/// Why a gaps command failed.
#[derive(Debug, Error)]
pub enum GapCommandError {
    /// The report file does not exist: nothing has been reported yet.
    #[error("the gap report file does not exist; a client creates it when it first reports a gap")]
    FileMissing,
    /// The file failed or holds something invalid.
    #[error(transparent)]
    Store(#[from] GapStoreError),
}

/// Shows the reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListRequest {
    /// The report file.
    pub reports: PathBuf,
    /// Whether dismissed reports follow the open ones.
    pub include_dismissed: bool,
}

/// Dismisses reports that have been dealt with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DismissRequest {
    /// The report file.
    pub reports: PathBuf,
    /// The reports to dismiss.
    pub ids: Vec<GapId>,
}

/// Counts a report toward the file, creating and initialising the file if it
/// is new.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportRequest {
    /// The report file.
    pub reports: PathBuf,
    /// What was reported.
    pub report: GapReport,
    /// When it was reported; the caller's clock, so tests need none.
    pub at: Timestamp,
}

/// Records a report, or counts it again if the gap was already reported.
///
/// # Errors
///
/// Fails if the file cannot be opened or written, was written by a newer
/// version, or already holds the most open reports a file may. Nothing is
/// recorded in that case.
pub fn report(request: &ReportRequest) -> Result<Recorded, GapCommandError> {
    GapStore::open(&request.reports)?
        .record(&request.report, request.at)
        .map_err(Into::into)
}

/// The reports for triage, most reported first.
///
/// # Errors
///
/// Fails if the file does not exist or cannot be read.
pub fn list(request: &ListRequest) -> Result<Vec<StoredGap>, GapCommandError> {
    existing(&request.reports)?
        .list(request.include_dismissed)
        .map_err(Into::into)
}

/// Dismisses the reports, all or none.
///
/// # Errors
///
/// Fails if the file does not exist, an id is unknown or the file cannot be
/// written. Nothing is changed in that case.
pub fn dismiss(request: &DismissRequest) -> Result<(), GapCommandError> {
    // Dismissing writes, but only to a file that is already a gap store:
    // `GapStore::open` would create or initialise one, so a path that names
    // some other database would be modified before the id was even checked.
    require_file(&request.reports)?;
    GapStore::open_existing_for_update(&request.reports)?
        .dismiss(&request.ids)
        .map_err(Into::into)
}

fn existing(path: &Path) -> Result<GapStore, GapCommandError> {
    require_file(path)?;
    GapStore::open_existing(path).map_err(Into::into)
}

fn require_file(path: &Path) -> Result<(), GapCommandError> {
    // Any other failure is left for the store to report with its own fixed text.
    match std::fs::metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(GapCommandError::FileMissing),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use jiff::Timestamp;
    use tempfile::TempDir;

    use super::*;
    use crate::gaps::{GapReport, GapStatus, MissingCapability};

    fn report(needed: &str) -> GapReport {
        GapReport::MissingCapability(MissingCapability::new("task", [], needed).unwrap())
    }

    fn seeded() -> (TempDir, PathBuf, Vec<GapId>) {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("gaps.sqlite");
        let mut store = GapStore::open(&path).unwrap();
        let now = Timestamp::from_second(1).unwrap();
        let ids = ["first", "second"]
            .map(|needed| store.record(&report(needed), now).unwrap().id)
            .to_vec();
        (directory, path, ids)
    }

    #[test]
    fn reporting_creates_the_file_and_a_repeat_counts_again() {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("gaps.sqlite");
        let request = ReportRequest {
            reports: path.clone(),
            report: report("needed"),
            at: Timestamp::from_second(5).unwrap(),
        };
        let first = super::report(&request).unwrap();
        let second = super::report(&request).unwrap();
        assert_eq!((first.is_new, first.count.get()), (true, 1));
        assert_eq!((second.is_new, second.count.get()), (false, 2));
        let listed = list(&ListRequest {
            reports: path,
            include_dismissed: false,
        })
        .unwrap();
        assert_eq!(listed.len(), 1);
    }

    #[test]
    fn listing_a_missing_file_says_so_and_creates_nothing() {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("absent.sqlite");
        let request = ListRequest {
            reports: path.clone(),
            include_dismissed: true,
        };
        assert!(matches!(list(&request), Err(GapCommandError::FileMissing)));
        assert!(!path.exists());
    }

    #[test]
    fn dismissing_in_a_missing_file_says_so_and_creates_nothing() {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("absent.sqlite");
        let request = DismissRequest {
            reports: path.clone(),
            ids: vec![GapId::new(NonZeroU64::MIN)],
        };
        assert!(matches!(
            dismiss(&request),
            Err(GapCommandError::FileMissing)
        ));
        assert!(!path.exists());
    }

    #[test]
    fn dismissed_reports_leave_the_default_listing_and_return_with_all() {
        let (_directory, path, ids) = seeded();
        dismiss(&DismissRequest {
            reports: path.clone(),
            ids: vec![ids[0]],
        })
        .unwrap();

        let open = list(&ListRequest {
            reports: path.clone(),
            include_dismissed: false,
        })
        .unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].id, ids[1]);

        let all = list(&ListRequest {
            reports: path,
            include_dismissed: true,
        })
        .unwrap();
        assert_eq!(all.len(), 2);
        assert!(all.iter().any(|gap| gap.status == GapStatus::Dismissed));
    }

    #[test]
    fn dismissing_in_a_database_that_is_not_a_gap_store_refuses_and_leaves_it_alone() {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("other.sqlite");
        rusqlite::Connection::open(&path).unwrap();
        let before = std::fs::read(&path).unwrap();
        let result = dismiss(&DismissRequest {
            reports: path.clone(),
            ids: vec![GapId::new(NonZeroU64::MIN)],
        });
        assert!(matches!(
            result,
            Err(GapCommandError::Store(GapStoreError::NotCurrentSchema {
                found: 0,
                ..
            }))
        ));
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn an_unknown_id_dismisses_nothing() {
        let (_directory, path, ids) = seeded();
        let unknown = GapId::new(NonZeroU64::new(ids[1].get() + 50).unwrap());
        let result = dismiss(&DismissRequest {
            reports: path.clone(),
            ids: vec![ids[0], unknown],
        });
        assert!(matches!(
            result,
            Err(GapCommandError::Store(GapStoreError::NotFound(_)))
        ));
        let open = list(&ListRequest {
            reports: path,
            include_dismissed: false,
        })
        .unwrap();
        assert_eq!(open.len(), 2);
    }
}
