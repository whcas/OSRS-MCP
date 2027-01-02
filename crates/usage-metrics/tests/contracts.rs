//! Public contract tests for local usage metrics, through the crate API only.
//! Each test uses its own temporary files.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use rusqlite::Connection;
use usage_metrics::{MetricsError, Outcome, RETENTION_DAYS, clear, record, summary};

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

/// Creates a closed database holding what `sql` makes.
fn database(path: &Path, sql: &str) -> rusqlite::Result<()> {
    Connection::open(path)?.execute_batch(sql)
}

#[test]
fn a_file_with_another_purpose_is_refused_and_left_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    for (name, sql) in [
        ("other table", "CREATE TABLE notes(text)"),
        ("other application", "PRAGMA application_id = 1"),
        (
            "other application at the same version",
            "PRAGMA application_id = 1; PRAGMA user_version = 1",
        ),
        ("no application, same version", "PRAGMA user_version = 1"),
    ] {
        let path = dir.path().join(name);
        database(&path, sql).unwrap();
        let before = fs::read(&path).unwrap();

        for outcome in [
            record(&path, instant(), "a", Outcome::Success, DAY, None),
            clear(&path),
            summary(&path, instant(), 1).map(drop),
        ] {
            assert!(matches!(outcome, Err(MetricsError::Schema)), "{name}");
        }
        assert_eq!(fs::read(&path).unwrap(), before, "{name}");
    }
}

#[test]
fn clearing_neither_creates_a_file_nor_adopts_an_empty_one() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.sqlite3");
    clear(&missing).unwrap();
    assert!(!missing.exists());

    let empty = dir.path().join("empty.sqlite3");
    fs::write(&empty, "").unwrap();
    assert!(matches!(clear(&empty), Err(MetricsError::Schema)));
    assert_eq!(fs::read(&empty).unwrap(), b"");
}

#[test]
fn a_busy_file_is_an_error_without_waiting() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("metrics.sqlite3");
    record(&path, instant(), "a", Outcome::Success, DAY, None).unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();

    let start = Instant::now();
    assert!(record(&path, instant(), "a", Outcome::Success, DAY, None).is_err());
    assert!(clear(&path).is_err());
    // SQLite's own default here is to wait five seconds for each.
    assert!(start.elapsed() < Duration::from_secs(4));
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

#[test]
fn a_newer_version_is_refused_without_being_changed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("metrics.sqlite3");
    record(&path, instant(), "a", Outcome::Success, DAY, None).unwrap();
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "user_version", 2).unwrap();
    assert!(record(&path, instant(), "a", Outcome::Success, DAY, None).is_err());
    assert!(clear(&path).is_err());
    assert!(summary(&path, instant(), 1).is_err());
    let version: i64 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    let calls: i64 = db
        .query_row("SELECT count(*) FROM metric", [], |row| row.get(0))
        .unwrap();
    assert_eq!((version, calls), (2, 1));
}

#[test]
fn summaries_never_create_a_file_in_an_existing_directory() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("metrics.sqlite3");
    assert!(summary(&path, instant(), 30).unwrap().is_empty());
    assert!(!path.exists());
}
