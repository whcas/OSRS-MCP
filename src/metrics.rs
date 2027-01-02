//! Local tool usage history in a dedicated SQLite database.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use thiserror::Error;

/// Maximum rolling window in 24-hour days. Writes prune older calls.
pub const RETENTION_DAYS: u32 = 90;
const DAY_MS: i64 = 86_400_000;
const APPLICATION_ID: i64 = 0x4F53_4D54; // OSMT
const SCHEMA_VERSION: i64 = 1;

/// Shared by the CLI and server. Never fall back to the working directory.
#[must_use]
pub fn default_path() -> Option<PathBuf> {
    std::env::home_dir()
        .filter(|home| home.is_absolute())
        .map(|home| home.join(".osrs-mcp/metrics.sqlite3"))
}

/// How dispatch completed, independent of whether the task was solved.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// A normal tool result, possibly empty.
    Success,
    /// The tool returned an error result.
    ToolError,
    /// Dispatch failed without a tool result.
    ProtocolError,
}

impl Outcome {
    const fn label(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::ToolError => "tool_error",
            Self::ProtocolError => "protocol_error",
        }
    }
}

/// One tool's usage within the requested window.
#[derive(Debug)]
pub struct ToolSummary {
    /// Registered name or the fixed unknown label.
    pub tool: String,
    /// All recorded calls.
    pub calls: u64,
    /// Normal results.
    pub successes: u64,
    /// Error results.
    pub tool_errors: u64,
    /// Dispatch failures.
    pub protocol_errors: u64,
    /// Median latency in milliseconds, averaging the middle pair for even counts.
    pub median_ms: f64,
    /// Nearest-rank 95th percentile in milliseconds.
    pub p95_ms: f64,
    /// Mean serialised size in bytes across available results.
    pub mean_bytes: Option<f64>,
}

/// Diagnostics omit local paths and database contents.
#[derive(Debug, Error)]
pub enum MetricsError {
    /// The parent directory is inaccessible.
    #[error("cannot access the metrics directory")]
    Directory(#[from] std::io::Error),
    /// The database is unavailable, busy or corrupt.
    #[error("cannot access the metrics database")]
    Database(#[from] rusqlite::Error),
    /// The database has another purpose or unsupported version.
    #[error("unrecognised metrics database or version")]
    Schema,
    /// Invalid reporting window.
    #[error("metrics window must be between 1 and {RETENTION_DAYS} days")]
    Window,
    /// A value cannot be represented in storage.
    #[error("metrics value out of range")]
    Range(#[from] std::num::TryFromIntError),
    /// Clock reading is outside the supported range.
    #[error("invalid metrics timestamp")]
    Timestamp,
}

fn timestamp_ms(time: SystemTime) -> Result<i64, MetricsError> {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
        .ok_or(MetricsError::Timestamp)
}

fn open(path: &Path, flags: OpenFlags) -> Result<Connection, MetricsError> {
    let db = Connection::open_with_flags(path, flags)?;
    db.busy_timeout(Duration::ZERO)?;
    Ok(db)
}

fn check_schema(db: &Connection, create: bool) -> Result<(), MetricsError> {
    let id: i64 = db.pragma_query_value(None, "application_id", |row| row.get(0))?;
    let version: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if (id, version) == (APPLICATION_ID, SCHEMA_VERSION) {
        return Ok(());
    }
    if !create || (id, version) != (0, 0) || db.prepare("SELECT 1 FROM sqlite_schema")?.exists([])?
    {
        return Err(MetricsError::Schema);
    }
    db.execute_batch(
        "CREATE TABLE metric (
            at_ms INTEGER NOT NULL,
            tool TEXT NOT NULL,
            outcome TEXT NOT NULL CHECK (outcome IN ('success', 'tool_error', 'protocol_error')),
            elapsed_us INTEGER NOT NULL CHECK (elapsed_us >= 0),
            bytes INTEGER CHECK (bytes >= 0)
        ) STRICT;
        CREATE INDEX metric_time ON metric(at_ms);",
    )?;
    db.pragma_update(None, "application_id", APPLICATION_ID)?;
    db.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    Ok(())
}

/// Append a completed call and expire old rows atomically.
///
/// The caller must
/// supply only registered names or a fixed label for unknown tools.
/// This performs blocking file I/O and should run off the dispatch thread.
///
/// # Errors
///
/// Returns an error for unsupported timestamps, numeric overflow, an
/// unrecognised database or a failed write, including lock contention.
pub fn record(
    path: &Path,
    at: SystemTime,
    tool: &str,
    outcome: Outcome,
    elapsed: Duration,
    bytes: Option<u64>,
) -> Result<(), MetricsError> {
    let at_ms = timestamp_ms(at)?;
    let elapsed_us = i64::try_from(elapsed.as_micros())?;
    let bytes = bytes.map(i64::try_from).transpose()?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut db = open(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    check_schema(&tx, true)?;
    tx.execute(
        "DELETE FROM metric WHERE at_ms < ?1",
        [at_ms - i64::from(RETENTION_DAYS) * DAY_MS],
    )?;
    tx.execute(
        "INSERT INTO metric (at_ms, tool, outcome, elapsed_us, bytes) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![at_ms, tool, outcome.label(), elapsed_us, bytes],
    )?;
    tx.commit()?;
    Ok(())
}

/// Delete only recorded calls. A missing file is already clear.
///
/// # Errors
///
/// Fails if the file is unrecognised or the database cannot be updated.
pub fn clear(path: &Path) -> Result<(), MetricsError> {
    if path.try_exists()? {
        let mut db = open(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_schema(&tx, false)?;
        tx.execute("DELETE FROM metric", [])?;
        tx.commit()?;
    }
    Ok(())
}

// Integer division selects the same middle rank twice for odd counts.
// AVG ignores NULL sizes, including a missing result on a protocol error.
const SUMMARY: &str = "
WITH ranked AS (
    SELECT *,
        row_number() OVER (PARTITION BY tool ORDER BY elapsed_us) AS rank,
        count(*) OVER (PARTITION BY tool) AS n
    FROM metric WHERE at_ms BETWEEN ?1 AND ?2
)
SELECT tool, count(*), sum(outcome = 'success'), sum(outcome = 'tool_error'),
       sum(outcome = 'protocol_error'),
       avg(elapsed_us) FILTER (WHERE rank IN ((n+1)/2, (n+2)/2)) / 1000.0,
       max(elapsed_us) FILTER (WHERE rank = (95*n+99)/100) / 1000.0,
       avg(bytes)
FROM ranked GROUP BY tool ORDER BY tool";

/// Return per-tool counts in name order over the last `days` 24-hour periods,
/// including both endpoints at millisecond precision. Missing history is empty.
///
/// # Errors
///
/// Fails for invalid timestamps, windows outside 1 to [`RETENTION_DAYS`],
/// unrecognised databases or read failures.
pub fn summary(path: &Path, now: SystemTime, days: u32) -> Result<Vec<ToolSummary>, MetricsError> {
    if !(1..=RETENTION_DAYS).contains(&days) {
        return Err(MetricsError::Window);
    }
    let end = timestamp_ms(now)?;
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    let db = open(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    check_schema(&db, false)?;
    let mut query = db.prepare(SUMMARY)?;
    let rows = query.query_and_then([end - i64::from(days) * DAY_MS, end], |row| {
        Ok(ToolSummary {
            tool: row.get(0)?,
            calls: u64::try_from(row.get::<_, i64>(1)?)?,
            successes: u64::try_from(row.get::<_, i64>(2)?)?,
            tool_errors: u64::try_from(row.get::<_, i64>(3)?)?,
            protocol_errors: u64::try_from(row.get::<_, i64>(4)?)?,
            median_ms: row.get(5)?,
            p95_ms: row.get(6)?,
            mean_bytes: row.get(7)?,
        })
    })?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: Duration = Duration::from_hours(24);

    fn instant() -> SystemTime {
        SystemTime::UNIX_EPOCH + DAY * 100
    }

    #[test]
    fn empty_history_needs_no_setup_and_invalid_windows_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing/metrics.sqlite3");
        assert!(summary(&path, instant(), 30).unwrap().is_empty());
        assert!(summary(&path, instant(), 0).is_err());
        assert!(summary(&path, instant(), RETENTION_DAYS + 1).is_err());
        clear(&path).unwrap();
        assert!(!path.parent().unwrap().exists());
    }

    #[test]
    fn aggregates_per_tool_with_nearest_rank_and_only_known_sizes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("local/metrics.sqlite3");
        for i in (1..=20).rev() {
            let (outcome, bytes) = match i {
                1 => (Outcome::ProtocolError, None),
                2 => (Outcome::ToolError, Some(5)),
                _ => (Outcome::Success, Some(24)),
            };
            record(
                &path,
                instant(),
                "a",
                outcome,
                Duration::from_micros(i * 500),
                bytes,
            )
            .unwrap();
        }
        record(&path, instant(), "b", Outcome::ProtocolError, DAY, None).unwrap();
        let rows = summary(&path, instant(), 1).unwrap();
        assert_eq!(rows.len(), 2);
        let a = &rows[0];
        assert_eq!(a.tool, "a");
        assert_eq!(
            (a.calls, a.successes, a.tool_errors, a.protocol_errors),
            (20, 18, 1, 1)
        );
        assert!((a.median_ms - 5.25).abs() < f64::EPSILON);
        assert!((a.p95_ms - 9.5).abs() < f64::EPSILON);
        assert_eq!(a.mean_bytes, Some(23.0));
        assert_eq!(rows[1].mean_bytes, None);
        assert!((rows[1].median_ms - 86_400_000.0).abs() < f64::EPSILON);
        clear(&path).unwrap();
        assert!(summary(&path, instant(), 30).unwrap().is_empty());
    }

    #[test]
    fn includes_both_boundaries_and_prunes_only_expired_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("metrics.sqlite3");
        let now = instant();
        let tick = Duration::from_millis(1);
        let oldest = now - DAY * RETENTION_DAYS;
        for at in [oldest - tick, oldest, now - DAY - tick, now - DAY, now] {
            record(&path, at, "a", Outcome::Success, tick, Some(1)).unwrap();
        }
        assert_eq!(summary(&path, now, 1).unwrap()[0].calls, 2);
        assert_eq!(summary(&path, now, RETENTION_DAYS).unwrap()[0].calls, 4);
        // Moving the reporting clock back excludes the newest call and
        // cannot make the pruned sample reappear.
        assert_eq!(
            summary(&path, now - tick, RETENTION_DAYS).unwrap()[0].calls,
            3
        );
    }

    #[test]
    fn refuses_to_adopt_or_clear_an_unrelated_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("metrics.sqlite3");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE metric(data); INSERT INTO metric VALUES (1)")
            .unwrap();
        assert!(record(&path, instant(), "a", Outcome::Success, DAY, None).is_err());
        assert!(clear(&path).is_err());
        assert!(summary(&path, instant(), 1).is_err());
        assert_eq!(
            db.query_row("SELECT data FROM metric", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    #[test]
    fn failed_writes_leave_previous_calls_intact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("metrics.sqlite3");
        record(&path, instant(), "a", Outcome::Success, DAY, None).unwrap();
        let db = Connection::open(&path).unwrap();
        db.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(record(&path, instant(), "a", Outcome::Success, DAY, None).is_err());
        assert_eq!(summary(&path, instant(), 1).unwrap()[0].calls, 1);
    }
}
