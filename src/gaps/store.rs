//! A durable home for gap reports, in a `SQLite` file of their own (ADR-0007).
//!
//! The rules for a report are in [`report`](super::report); this module only
//! keeps reports between runs and counts repeats. Writing takes the database's
//! write lock before it reads, so two processes cannot lose each other's
//! counts, and a change that fails leaves nothing behind. Reading opens the file
//! read-only and never creates, initialises or upgrades it. Every row read back
//! is rebuilt through the report rules, so a file cannot hold a report that
//! could not have been made. Errors say what failed but never quote a report.

use std::collections::BTreeMap;
use std::num::NonZeroU64;
use std::path::Path;

use jiff::Timestamp;
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use thiserror::Error;

use super::report::{GapKind, GapReport, MissingCapability, RetrievalProblem};
use crate::wiki::request_store::Operation;

/// Version 1: reports and the tools a missing-capability report lists.
///
/// The check says which columns each kind uses, so a row cannot say something
/// the report rules could not. `dedupe_key` is [`GapReport::dedupe_key`].
const V1: &str = "
CREATE TABLE gap (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('missing_capability', 'retrieval_problem')),
    dedupe_key TEXT NOT NULL,
    task TEXT,
    needed TEXT,
    query TEXT,
    page TEXT,
    section TEXT,
    status TEXT NOT NULL CHECK (status IN ('open', 'dismissed')),
    report_count INTEGER NOT NULL CHECK (report_count >= 1),
    first_seen INTEGER NOT NULL,
    last_seen INTEGER NOT NULL CHECK (last_seen >= first_seen),
    UNIQUE (kind, dedupe_key),
    CHECK (
        (kind = 'missing_capability'
            AND task IS NOT NULL AND needed IS NOT NULL
            AND query IS NULL AND page IS NULL AND section IS NULL)
        OR (kind = 'retrieval_problem'
            AND query IS NOT NULL AND page IS NOT NULL
            AND task IS NULL AND needed IS NULL)
    )
) STRICT;

CREATE TABLE gap_tool (
    gap_id INTEGER NOT NULL REFERENCES gap (id) ON DELETE CASCADE,
    tool TEXT NOT NULL,
    PRIMARY KEY (gap_id, tool)
) STRICT;
";

/// The newest schema version this build understands.
const LATEST: i64 = 1;
/// Tables a file at [`LATEST`] must have.
const REQUIRED_TABLES: [&str; 2] = ["gap", "gap_tool"];

/// Most reports that may be open at once. A repeat of an existing report is
/// still counted when the store is full.
pub const MAX_OPEN_REPORTS: usize = 1_000;

/// Why the gap store failed. Messages are fixed text.
#[derive(Debug, Error)]
pub enum GapStoreError {
    /// `SQLite` reported a failure.
    #[error("database failure while {operation} the gap reports")]
    Database {
        /// What was being attempted.
        operation: Operation,
        /// The underlying `SQLite` error.
        #[source]
        source: rusqlite::Error,
    },
    /// The file was written by a newer version of this program.
    #[error("gap report schema version {found} is newer than the supported version {supported}")]
    UnsupportedSchema {
        /// The version recorded in the file.
        found: i64,
        /// The newest version this build understands.
        supported: i64,
    },
    /// A read-only open found a file that is not at the current version.
    /// Reading never upgrades it. Version 0 is a file that was never
    /// initialised.
    #[error("gap report schema version {found} is not the current version {required}")]
    NotCurrentSchema {
        /// The version recorded in the file.
        found: i64,
        /// The version this build reads.
        required: i64,
    },
    /// The file lacks a table or holds a row this program could not have
    /// written.
    #[error("the gap report file holds an invalid {what}")]
    Corrupt {
        /// Which kind of value was invalid.
        what: &'static str,
    },
    /// A new report was refused because [`MAX_OPEN_REPORTS`] are already open.
    #[error("{MAX_OPEN_REPORTS} gap reports are already open; dismiss some first")]
    TooManyOpenReports,
    /// No report has the id.
    #[error("no gap report has id {}", .0.get())]
    NotFound(GapId),
}

impl GapStoreError {
    const fn database(operation: Operation) -> impl FnOnce(rusqlite::Error) -> Self {
        move |source| Self::Database { operation, source }
    }
}

/// The number that names a stored report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GapId(NonZeroU64);

impl GapId {
    /// The id `number` names.
    #[must_use]
    pub const fn new(number: NonZeroU64) -> Self {
        Self(number)
    }

    /// The number.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }

    fn from_row(raw: i64) -> Result<Self, GapStoreError> {
        u64::try_from(raw)
            .ok()
            .and_then(NonZeroU64::new)
            .map(Self)
            .ok_or(GapStoreError::Corrupt { what: "id" })
    }
}

/// Whether a report still needs attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GapStatus {
    /// Waiting for triage.
    Open,
    /// Triaged. A repeat is still counted but does not reopen it.
    Dismissed,
}

impl GapStatus {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Dismissed => "dismissed",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        match name {
            "open" => Some(Self::Open),
            "dismissed" => Some(Self::Dismissed),
            _ => None,
        }
    }
}

/// A report as stored: the first wording that was reported, how often the same
/// gap has been reported since and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredGap {
    /// The id to name it by.
    pub id: GapId,
    /// The first report of this gap.
    pub report: GapReport,
    /// Whether it is open.
    pub status: GapStatus,
    /// How many times the gap has been reported, at least 1.
    pub count: NonZeroU64,
    /// When it was first reported.
    pub first_seen: Timestamp,
    /// When it was last reported.
    pub last_seen: Timestamp,
}

/// What recording a report did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recorded {
    /// The stored report the call counted toward.
    pub id: GapId,
    /// How many times the gap has been reported, this call included.
    pub count: NonZeroU64,
    /// True if this call created the report.
    pub is_new: bool,
}

/// The gap reports of one file.
#[derive(Debug)]
pub struct GapStore {
    connection: Connection,
}

impl GapStore {
    /// Opens the file at `path` for reading and writing, creating and
    /// initialising it if it is new or empty. The location is the caller's
    /// choice.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be opened, was written by a newer version, or
    /// is a database that is not a gap store (one that holds other tables, or
    /// claims the current version without the store's tables). Such a file is
    /// left as it was.
    pub fn open(path: &Path) -> Result<Self, GapStoreError> {
        let mut connection =
            Connection::open(path).map_err(GapStoreError::database(Operation::Open))?;
        connection
            .pragma_update(None, "foreign_keys", true)
            .map_err(GapStoreError::database(Operation::Prepare))?;
        initialise(&mut connection)?;
        Ok(Self { connection })
    }

    /// Opens an existing, current file for reading and writing.
    ///
    /// Unlike [`Self::open`] this never creates the file and never initialises
    /// or upgrades it: an empty or outdated file is refused and left as it was,
    /// so a change aimed at the wrong database cannot modify it.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be opened, is not at the current version, or
    /// lacks the store's tables.
    pub fn open_existing_for_update(path: &Path) -> Result<Self, GapStoreError> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(GapStoreError::database(Operation::Open))?;
        validate(&connection)?;
        connection
            .pragma_update(None, "foreign_keys", true)
            .map_err(GapStoreError::database(Operation::Prepare))?;
        Ok(Self { connection })
    }

    /// Opens an existing file for reading only.
    ///
    /// Never creates the file and never writes: an empty or outdated file is
    /// refused and left as it was, and [`Self::record`] and [`Self::dismiss`]
    /// on the result fail with a database error.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be opened, is not at the current version, or
    /// lacks the store's tables.
    pub fn open_existing(path: &Path) -> Result<Self, GapStoreError> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(GapStoreError::database(Operation::Open))?;
        validate(&connection)?;
        Ok(Self { connection })
    }

    /// Counts `report` at time `now`: a new gap is stored open, a repeat adds
    /// one to its count and moves its last-seen time (never backwards) and
    /// keeps the first wording and its status.
    ///
    /// # Errors
    ///
    /// Fails with [`GapStoreError::TooManyOpenReports`] when the report is new
    /// and the store is full, and otherwise on a database error.
    pub fn record(
        &mut self,
        report: &GapReport,
        now: Timestamp,
    ) -> Result<Recorded, GapStoreError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(GapStoreError::database(Operation::Write))?;
        let key = report.dedupe_key();
        let recorded = match find(&transaction, report.kind(), &key)? {
            Some(id) => count_again(&transaction, id, now)?,
            None => insert(&transaction, report, &key, now)?,
        };
        transaction
            .commit()
            .map_err(GapStoreError::database(Operation::Write))?;
        Ok(recorded)
    }

    /// The open reports, most reported first and, among equals, most recent
    /// first. Dismissed reports follow, in the same order, only if
    /// `include_dismissed`. Never writes.
    ///
    /// # Errors
    ///
    /// Fails on a database error or if the file holds a report the rules would
    /// refuse.
    pub fn list(&self, include_dismissed: bool) -> Result<Vec<StoredGap>, GapStoreError> {
        let view = self
            .connection
            .unchecked_transaction()
            .map_err(GapStoreError::database(Operation::Read))?;
        let mut tools = read_tools(&self.connection)?;
        let gaps = read_gaps(&self.connection, include_dismissed, &mut tools)?;
        view.commit()
            .map_err(GapStoreError::database(Operation::Read))?;
        Ok(gaps)
    }

    /// Marks reports dismissed. Dismissing a dismissed report changes nothing.
    /// All or none: if any id is unknown, nothing is changed.
    ///
    /// # Errors
    ///
    /// Fails with [`GapStoreError::NotFound`] for an unknown id, and otherwise
    /// on a database error.
    pub fn dismiss(&mut self, ids: &[GapId]) -> Result<(), GapStoreError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(GapStoreError::database(Operation::Write))?;
        for &id in ids {
            let row = i64::try_from(id.get()).map_err(|_| GapStoreError::NotFound(id))?;
            let changed = transaction
                .execute(
                    "UPDATE gap SET status = ?1 WHERE id = ?2",
                    params![GapStatus::Dismissed.as_str(), row],
                )
                .map_err(GapStoreError::database(Operation::Write))?;
            if changed == 0 {
                return Err(GapStoreError::NotFound(id));
            }
        }
        transaction
            .commit()
            .map_err(GapStoreError::database(Operation::Write))
    }
}

/// Brings a new file to [`LATEST`].
fn initialise(connection: &mut Connection) -> Result<(), GapStoreError> {
    // The write lock comes before the version is read: with a deferred
    // transaction two first opens can both read version 0, and the second then
    // fails to upgrade its read lock instead of waiting its turn.
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(GapStoreError::database(Operation::Prepare))?;
    let found = user_version(&transaction, Operation::Prepare)?;
    if found > LATEST {
        return Err(GapStoreError::UnsupportedSchema {
            found,
            supported: LATEST,
        });
    }
    if found == LATEST {
        require_tables(&transaction)?;
    } else if found != 0 || holds_objects(&transaction)? {
        // Only a database at exactly version 0 that holds nothing of its own is
        // new. Version 0 is also what every database that never set a version
        // reports, and SQLite accepts negative versions, so anything else is
        // not a gap store and must not be adopted.
        return Err(GapStoreError::NotCurrentSchema {
            found,
            required: LATEST,
        });
    }
    if found < LATEST {
        transaction
            .execute_batch(V1)
            .map_err(GapStoreError::database(Operation::Prepare))?;
        transaction
            .pragma_update(None, "user_version", LATEST)
            .map_err(GapStoreError::database(Operation::Prepare))?;
    }
    transaction
        .commit()
        .map_err(GapStoreError::database(Operation::Prepare))
}

/// Checks that an existing file is at [`LATEST`] and has the store's tables.
fn validate(connection: &Connection) -> Result<(), GapStoreError> {
    let found = user_version(connection, Operation::Read)?;
    if found > LATEST {
        return Err(GapStoreError::UnsupportedSchema {
            found,
            supported: LATEST,
        });
    }
    if found < LATEST {
        return Err(GapStoreError::NotCurrentSchema {
            found,
            required: LATEST,
        });
    }
    require_tables(connection)
}

/// Checks that the store's tables exist.
fn require_tables(connection: &Connection) -> Result<(), GapStoreError> {
    for table in REQUIRED_TABLES {
        let exists: bool = connection
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                [table],
                |row| row.get(0),
            )
            .map_err(GapStoreError::database(Operation::Read))?;
        if !exists {
            return Err(GapStoreError::Corrupt { what: "schema" });
        }
    }
    Ok(())
}

/// Whether the database holds any table, index, view or trigger of its own.
///
/// `GLOB` rather than `LIKE`: in `LIKE` the `_` of `sqlite_` is a wildcard, so a
/// table named `sqliteNotes` would be mistaken for SQLite's own.
fn holds_objects(connection: &Connection) -> Result<bool, GapStoreError> {
    connection
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name NOT GLOB 'sqlite_*')",
            [],
            |row| row.get(0),
        )
        .map_err(GapStoreError::database(Operation::Prepare))
}

fn user_version(connection: &Connection, operation: Operation) -> Result<i64, GapStoreError> {
    connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(GapStoreError::database(operation))
}

fn find(connection: &Connection, kind: GapKind, key: &str) -> Result<Option<GapId>, GapStoreError> {
    let mut statement = connection
        .prepare("SELECT id FROM gap WHERE kind = ?1 AND dedupe_key = ?2")
        .map_err(GapStoreError::database(Operation::Read))?;
    let mut rows = statement
        .query(params![kind.as_str(), key])
        .map_err(GapStoreError::database(Operation::Read))?;
    let Some(row) = rows
        .next()
        .map_err(GapStoreError::database(Operation::Read))?
    else {
        return Ok(None);
    };
    let raw: i64 = row
        .get(0)
        .map_err(GapStoreError::database(Operation::Read))?;
    GapId::from_row(raw).map(Some)
}

fn count_again(
    connection: &Connection,
    id: GapId,
    now: Timestamp,
) -> Result<Recorded, GapStoreError> {
    let row = i64::try_from(id.get()).map_err(|_| GapStoreError::Corrupt { what: "id" })?;
    let count: i64 = connection
        .query_row(
            "UPDATE gap SET report_count = report_count + 1, last_seen = MAX(last_seen, ?1) \
             WHERE id = ?2 RETURNING report_count",
            params![now.as_second(), row],
            |row| row.get(0),
        )
        .map_err(GapStoreError::database(Operation::Write))?;
    Ok(Recorded {
        id,
        count: stored_count(count)?,
        is_new: false,
    })
}

fn insert(
    connection: &Connection,
    report: &GapReport,
    key: &str,
    now: Timestamp,
) -> Result<Recorded, GapStoreError> {
    let open: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM gap WHERE status = 'open'",
            [],
            |row| row.get(0),
        )
        .map_err(GapStoreError::database(Operation::Read))?;
    if usize::try_from(open).map_or(true, |open| open >= MAX_OPEN_REPORTS) {
        return Err(GapStoreError::TooManyOpenReports);
    }
    let (task, needed, query, page, section) = columns(report);
    connection
        .execute(
            "INSERT INTO gap (kind, dedupe_key, task, needed, query, page, section, status, \
             report_count, first_seen, last_seen) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'open', 1, ?8, ?8)",
            params![
                report.kind().as_str(),
                key,
                task,
                needed,
                query,
                page,
                section,
                now.as_second()
            ],
        )
        .map_err(GapStoreError::database(Operation::Write))?;
    let row = connection.last_insert_rowid();
    let id = GapId::from_row(row)?;
    if let GapReport::MissingCapability(capability) = report {
        for tool in capability.tools() {
            connection
                .execute(
                    "INSERT INTO gap_tool (gap_id, tool) VALUES (?1, ?2)",
                    params![row, tool.as_str()],
                )
                .map_err(GapStoreError::database(Operation::Write))?;
        }
    }
    Ok(Recorded {
        id,
        count: NonZeroU64::MIN,
        is_new: true,
    })
}

type Columns<'a> = (
    Option<&'a str>,
    Option<&'a str>,
    Option<&'a str>,
    Option<&'a str>,
    Option<&'a str>,
);

/// The task, needed, query, page and section columns a report fills.
fn columns(report: &GapReport) -> Columns<'_> {
    match report {
        GapReport::MissingCapability(capability) => (
            Some(capability.task().as_str()),
            Some(capability.needed().as_str()),
            None,
            None,
            None,
        ),
        GapReport::RetrievalProblem(problem) => (
            None,
            None,
            Some(problem.query().as_str()),
            Some(problem.page().as_str()),
            problem.section().map(super::report::GapText::as_str),
        ),
    }
}

fn stored_count(count: i64) -> Result<NonZeroU64, GapStoreError> {
    u64::try_from(count)
        .ok()
        .and_then(NonZeroU64::new)
        .ok_or(GapStoreError::Corrupt { what: "count" })
}

fn stored_time(seconds: i64) -> Result<Timestamp, GapStoreError> {
    Timestamp::from_second(seconds).map_err(|_| GapStoreError::Corrupt { what: "time" })
}

/// The tools of every report, by report row.
fn read_tools(connection: &Connection) -> Result<BTreeMap<i64, Vec<String>>, GapStoreError> {
    let mut statement = connection
        .prepare("SELECT gap_id, tool FROM gap_tool ORDER BY gap_id, tool")
        .map_err(GapStoreError::database(Operation::Read))?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(GapStoreError::database(Operation::Read))?;
    let mut tools: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    for row in rows {
        let (gap, tool) = row.map_err(GapStoreError::database(Operation::Read))?;
        tools.entry(gap).or_default().push(tool);
    }
    Ok(tools)
}

/// One `gap` row as stored, before the report rules are applied.
struct RawGap {
    id: i64,
    kind: String,
    dedupe_key: String,
    task: Option<String>,
    needed: Option<String>,
    query: Option<String>,
    page: Option<String>,
    section: Option<String>,
    status: String,
    count: i64,
    first_seen: i64,
    last_seen: i64,
}

fn read_gaps(
    connection: &Connection,
    include_dismissed: bool,
    tools: &mut BTreeMap<i64, Vec<String>>,
) -> Result<Vec<StoredGap>, GapStoreError> {
    let mut statement = connection
        .prepare(
            "SELECT id, kind, dedupe_key, task, needed, query, page, section, status, \
             report_count, first_seen, last_seen FROM gap \
             WHERE ?1 OR status = 'open' \
             ORDER BY status = 'dismissed', report_count DESC, last_seen DESC, id",
        )
        .map_err(GapStoreError::database(Operation::Read))?;
    let rows = statement
        .query_map([include_dismissed], |row| {
            Ok(RawGap {
                id: row.get(0)?,
                kind: row.get(1)?,
                dedupe_key: row.get(2)?,
                task: row.get(3)?,
                needed: row.get(4)?,
                query: row.get(5)?,
                page: row.get(6)?,
                section: row.get(7)?,
                status: row.get(8)?,
                count: row.get(9)?,
                first_seen: row.get(10)?,
                last_seen: row.get(11)?,
            })
        })
        .map_err(GapStoreError::database(Operation::Read))?;
    rows.map(|row| {
        let raw = row.map_err(GapStoreError::database(Operation::Read))?;
        let listed = tools.remove(&raw.id).unwrap_or_default();
        restore(&raw, &listed)
    })
    .collect()
}

/// Rebuilds a stored report through the report rules, and refuses a row whose
/// key is not the one its report would have.
fn restore(raw: &RawGap, tools: &[String]) -> Result<StoredGap, GapStoreError> {
    let corrupt = |what| GapStoreError::Corrupt { what };
    let kind = GapKind::from_name(&raw.kind).ok_or_else(|| corrupt("kind"))?;
    let report = match (kind, &raw) {
        (
            GapKind::MissingCapability,
            RawGap {
                task: Some(task),
                needed: Some(needed),
                ..
            },
        ) => MissingCapability::new(task, tools.iter().map(String::as_str), needed)
            .map(GapReport::MissingCapability),
        (
            GapKind::RetrievalProblem,
            RawGap {
                query: Some(query),
                page: Some(page),
                section,
                ..
            },
        ) => {
            RetrievalProblem::new(query, page, section.as_deref()).map(GapReport::RetrievalProblem)
        }
        _ => return Err(corrupt("report")),
    }
    .map_err(|_| corrupt("report"))?;
    if report.dedupe_key() != raw.dedupe_key {
        return Err(corrupt("report"));
    }
    Ok(StoredGap {
        id: GapId::from_row(raw.id)?,
        report,
        status: GapStatus::from_name(&raw.status).ok_or_else(|| corrupt("status"))?,
        count: stored_count(raw.count)?,
        first_seen: stored_time(raw.first_seen)?,
        last_seen: stored_time(raw.last_seen)?,
    })
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    fn at(seconds: i64) -> Timestamp {
        Timestamp::from_second(seconds).unwrap()
    }

    fn capability(task: &str, tools: &[&str], needed: &str) -> GapReport {
        GapReport::MissingCapability(
            MissingCapability::new(task, tools.iter().copied(), needed).unwrap(),
        )
    }

    fn retrieval(query: &str, page: &str, section: Option<&str>) -> GapReport {
        GapReport::RetrievalProblem(RetrievalProblem::new(query, page, section).unwrap())
    }

    struct Fixture {
        _directory: TempDir,
        path: std::path::PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let directory = TempDir::new().unwrap();
            let path = directory.path().join("gaps.sqlite");
            Self {
                _directory: directory,
                path,
            }
        }

        fn open(&self) -> GapStore {
            GapStore::open(&self.path).unwrap()
        }
    }

    fn id(number: u64) -> GapId {
        GapId::new(NonZeroU64::new(number).unwrap())
    }

    #[test]
    fn a_new_report_is_stored_open_with_a_count_of_one() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let report = capability(
            "screen alchs",
            &["item_price", "wiki_page"],
            "Screen by volume",
        );
        let recorded = store.record(&report, at(1_000)).unwrap();
        assert!(recorded.is_new);
        assert_eq!(recorded.count.get(), 1);

        let listed = store.list(false).unwrap();
        assert_eq!(
            listed,
            [StoredGap {
                id: recorded.id,
                report,
                status: GapStatus::Open,
                count: NonZeroU64::MIN,
                first_seen: at(1_000),
                last_seen: at(1_000),
            }]
        );
    }

    #[test]
    fn a_retrieval_report_round_trips_with_and_without_a_section() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let with = retrieval("fairy ring code", "Fairy rings", Some("Codes"));
        let without = retrieval("fairy ring code", "Fairy rings", None);
        store.record(&with, at(1)).unwrap();
        store.record(&without, at(2)).unwrap();
        let reports: Vec<GapReport> = store
            .list(false)
            .unwrap()
            .into_iter()
            .map(|gap| gap.report)
            .collect();
        assert_eq!(reports.len(), 2);
        assert!(reports.contains(&with));
        assert!(reports.contains(&without));
    }

    #[test]
    fn a_repeat_adds_to_the_count_and_keeps_the_first_wording() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let first = capability("first task", &["a"], "Screen by volume");
        let repeat = capability("another task", &["b"], "screen  BY volume");
        let one = store.record(&first, at(1_000)).unwrap();
        let two = store.record(&repeat, at(2_000)).unwrap();
        assert_eq!((two.id, two.count.get(), two.is_new), (one.id, 2, false));

        let listed = store.list(false).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].report, first);
        assert_eq!(listed[0].count.get(), 2);
        assert_eq!(listed[0].first_seen, at(1_000));
        assert_eq!(listed[0].last_seen, at(2_000));
    }

    #[test]
    fn last_seen_never_moves_backwards() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let report = capability("task", &[], "needed");
        store.record(&report, at(5_000)).unwrap();
        store.record(&report, at(1_000)).unwrap();
        let listed = store.list(false).unwrap();
        assert_eq!(listed[0].first_seen, at(5_000));
        assert_eq!(listed[0].last_seen, at(5_000));
        assert_eq!(listed[0].count.get(), 2);
    }

    #[test]
    fn counts_and_times_survive_reopening_the_file() {
        let fixture = Fixture::new();
        let report = retrieval("q", "Bank", None);
        fixture.open().record(&report, at(10)).unwrap();
        fixture.open().record(&report, at(20)).unwrap();
        let listed = GapStore::open_existing(&fixture.path)
            .unwrap()
            .list(false)
            .unwrap();
        assert_eq!(listed[0].count.get(), 2);
        assert_eq!(listed[0].last_seen, at(20));
    }

    #[test]
    fn the_same_text_in_two_kinds_is_two_reports() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        store.record(&capability("t", &[], "bank"), at(1)).unwrap();
        store
            .record(&retrieval("bank", "Bank", None), at(1))
            .unwrap();
        assert_eq!(store.list(false).unwrap().len(), 2);
    }

    #[test]
    fn the_list_is_most_reported_first_then_most_recent() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let once_old = capability("t", &[], "once old");
        let once_new = capability("t", &[], "once new");
        let twice = capability("t", &[], "twice");
        store.record(&once_old, at(1)).unwrap();
        store.record(&twice, at(2)).unwrap();
        store.record(&twice, at(3)).unwrap();
        store.record(&once_new, at(4)).unwrap();
        let order: Vec<GapReport> = store
            .list(false)
            .unwrap()
            .into_iter()
            .map(|gap| gap.report)
            .collect();
        assert_eq!(order, [twice, once_new, once_old]);
    }

    #[test]
    fn dismissing_hides_a_report_until_all_are_listed_and_a_repeat_does_not_reopen_it() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let report = capability("t", &[], "needed");
        let recorded = store.record(&report, at(1)).unwrap();
        store.dismiss(&[recorded.id]).unwrap();
        assert_eq!(store.list(false).unwrap(), Vec::new());

        let again = store.record(&report, at(9)).unwrap();
        assert_eq!((again.id, again.count.get()), (recorded.id, 2));
        assert_eq!(store.list(false).unwrap(), Vec::new());
        let all = store.list(true).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].status, GapStatus::Dismissed);
        assert_eq!(all[0].count.get(), 2);
        assert_eq!(all[0].last_seen, at(9));
    }

    #[test]
    fn dismissing_twice_is_harmless() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let recorded = store.record(&capability("t", &[], "n"), at(1)).unwrap();
        store.dismiss(&[recorded.id]).unwrap();
        store.dismiss(&[recorded.id]).unwrap();
    }

    #[test]
    fn dismissing_an_unknown_id_changes_nothing_at_all() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let recorded = store.record(&capability("t", &[], "n"), at(1)).unwrap();
        let missing = id(recorded.id.get() + 100);
        let error = store.dismiss(&[recorded.id, missing]).unwrap_err();
        assert!(matches!(error, GapStoreError::NotFound(found) if found == missing));
        assert_eq!(store.list(false).unwrap().len(), 1);
    }

    #[test]
    fn a_new_report_is_refused_when_the_open_limit_is_reached_but_repeats_still_count() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        for number in 0..MAX_OPEN_REPORTS {
            store
                .record(&capability("t", &[], &format!("need {number}")), at(1))
                .unwrap();
        }
        let error = store
            .record(&capability("t", &[], "one too many"), at(2))
            .unwrap_err();
        assert!(matches!(error, GapStoreError::TooManyOpenReports));
        let repeat = store
            .record(&capability("t", &[], "need 0"), at(3))
            .unwrap();
        assert_eq!(repeat.count.get(), 2);
    }

    #[test]
    fn dismissing_makes_room_under_the_open_limit() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let mut first = None;
        for number in 0..MAX_OPEN_REPORTS {
            let recorded = store
                .record(&capability("t", &[], &format!("need {number}")), at(1))
                .unwrap();
            first.get_or_insert(recorded.id);
        }
        store.dismiss(&[first.unwrap()]).unwrap();
        assert!(
            store
                .record(&capability("t", &[], "fits now"), at(2))
                .is_ok()
        );
    }

    #[test]
    fn dismissed_reports_follow_every_open_one_however_often_they_were_reported() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let busy = capability("t", &[], "reported often");
        let quiet = capability("t", &[], "reported once");
        let busy_id = store.record(&busy, at(1)).unwrap().id;
        for second in 2..6 {
            store.record(&busy, at(second)).unwrap();
        }
        store.record(&quiet, at(10)).unwrap();
        store.dismiss(&[busy_id]).unwrap();
        let order: Vec<GapReport> = store
            .list(true)
            .unwrap()
            .into_iter()
            .map(|gap| gap.report)
            .collect();
        assert_eq!(order, [quiet, busy]);
    }

    #[test]
    fn an_update_open_never_initialises_an_empty_file() {
        let fixture = Fixture::new();
        Connection::open(&fixture.path).unwrap();
        let before = std::fs::read(&fixture.path).unwrap();
        assert!(matches!(
            GapStore::open_existing_for_update(&fixture.path),
            Err(GapStoreError::NotCurrentSchema {
                found: 0,
                required: 1
            })
        ));
        assert_eq!(std::fs::read(&fixture.path).unwrap(), before);
    }

    #[test]
    fn an_update_open_does_not_create_a_missing_file_and_can_write_a_current_one() {
        let fixture = Fixture::new();
        assert!(matches!(
            GapStore::open_existing_for_update(&fixture.path),
            Err(GapStoreError::Database {
                operation: Operation::Open,
                ..
            })
        ));
        assert!(!fixture.path.exists());

        let recorded = fixture
            .open()
            .record(&capability("t", &[], "n"), at(1))
            .unwrap();
        let mut store = GapStore::open_existing_for_update(&fixture.path).unwrap();
        store.dismiss(&[recorded.id]).unwrap();
        assert_eq!(store.list(false).unwrap(), Vec::new());
    }

    #[test]
    fn processes_opening_a_new_file_at_once_all_succeed() {
        const OPENERS: usize = 8;
        for round in 0..20 {
            let directory = TempDir::new().unwrap();
            let path = directory.path().join("gaps.sqlite");
            let barrier = std::sync::Barrier::new(OPENERS);
            let failures = std::thread::scope(|scope| {
                let openers: Vec<_> = (0..OPENERS)
                    .map(|_| {
                        scope.spawn(|| {
                            barrier.wait();
                            GapStore::open(&path).map(drop)
                        })
                    })
                    .collect();
                openers
                    .into_iter()
                    .map(|opener| opener.join().unwrap())
                    .filter(Result::is_err)
                    .count()
            });
            assert_eq!(failures, 0, "round {round}");
        }
    }

    #[test]
    fn a_database_that_is_not_a_new_gap_store_is_not_adopted_and_not_changed() {
        let cases = [
            (
                "a populated table",
                "CREATE TABLE notes (body TEXT); INSERT INTO notes VALUES ('keep me');",
            ),
            // `_` is a wildcard in LIKE, so this name once looked like SQLite's own.
            (
                "a table named like sqlite_",
                "CREATE TABLE sqliteNotes (body TEXT);",
            ),
            ("a negative version", "PRAGMA user_version = -1;"),
            (
                "a negative version and a table",
                "CREATE TABLE notes (body TEXT); PRAGMA user_version = -5;",
            ),
        ];
        for (name, setup) in cases {
            let fixture = Fixture::new();
            Connection::open(&fixture.path)
                .unwrap()
                .execute_batch(setup)
                .unwrap();
            let before = std::fs::read(&fixture.path).unwrap();
            assert!(
                matches!(
                    GapStore::open(&fixture.path),
                    Err(GapStoreError::NotCurrentSchema { required: 1, .. })
                ),
                "{name}"
            );
            assert_eq!(std::fs::read(&fixture.path).unwrap(), before, "{name}");
        }
    }

    #[test]
    fn a_database_holding_only_an_index_or_view_is_not_adopted_either() {
        for object in [
            "CREATE VIEW v AS SELECT 1 AS one",
            "CREATE TABLE t (a); CREATE INDEX i ON t (a); DROP TABLE t; CREATE VIEW v AS SELECT 1",
        ] {
            let fixture = Fixture::new();
            Connection::open(&fixture.path)
                .unwrap()
                .execute_batch(object)
                .unwrap();
            assert!(
                matches!(
                    GapStore::open(&fixture.path),
                    Err(GapStoreError::NotCurrentSchema { found: 0, .. })
                ),
                "{object}"
            );
        }
    }

    #[test]
    fn an_existing_empty_file_is_initialised() {
        let fixture = Fixture::new();
        std::fs::write(&fixture.path, b"").unwrap();
        let mut store = fixture.open();
        store.record(&capability("t", &[], "n"), at(1)).unwrap();
        assert_eq!(store.list(false).unwrap().len(), 1);
    }

    #[test]
    fn a_file_claiming_the_current_version_without_the_tables_is_not_written() {
        let fixture = Fixture::new();
        Connection::open(&fixture.path)
            .unwrap()
            .pragma_update(None, "user_version", LATEST)
            .unwrap();
        let before = std::fs::read(&fixture.path).unwrap();
        assert!(matches!(
            GapStore::open(&fixture.path),
            Err(GapStoreError::Corrupt { what: "schema" })
        ));
        assert_eq!(std::fs::read(&fixture.path).unwrap(), before);
    }

    #[test]
    fn reading_never_creates_the_file() {
        let fixture = Fixture::new();
        assert!(matches!(
            GapStore::open_existing(&fixture.path),
            Err(GapStoreError::Database {
                operation: Operation::Open,
                ..
            })
        ));
        assert!(!fixture.path.exists());
    }

    #[test]
    fn a_read_only_open_changes_nothing_and_cannot_write() {
        let fixture = Fixture::new();
        fixture
            .open()
            .record(&capability("t", &[], "n"), at(1))
            .unwrap();
        let before = std::fs::read(&fixture.path).unwrap();
        let mut reader = GapStore::open_existing(&fixture.path).unwrap();
        assert_eq!(reader.list(true).unwrap().len(), 1);
        assert!(matches!(
            reader.record(&capability("t", &[], "n"), at(2)),
            Err(GapStoreError::Database {
                operation: Operation::Write,
                ..
            })
        ));
        assert_eq!(std::fs::read(&fixture.path).unwrap(), before);
    }

    #[test]
    fn an_uninitialised_file_is_refused_by_a_read_only_open_and_left_alone() {
        let fixture = Fixture::new();
        Connection::open(&fixture.path).unwrap();
        assert!(matches!(
            GapStore::open_existing(&fixture.path),
            Err(GapStoreError::NotCurrentSchema {
                found: 0,
                required: 1
            })
        ));
    }

    #[test]
    fn a_file_from_a_newer_version_is_refused_by_both_opens() {
        let fixture = Fixture::new();
        drop(fixture.open());
        Connection::open(&fixture.path)
            .unwrap()
            .pragma_update(None, "user_version", LATEST + 1)
            .unwrap();
        assert!(matches!(
            GapStore::open(&fixture.path),
            Err(GapStoreError::UnsupportedSchema { .. })
        ));
        assert!(matches!(
            GapStore::open_existing(&fixture.path),
            Err(GapStoreError::UnsupportedSchema { .. })
        ));
    }

    #[test]
    fn a_file_at_the_right_version_without_the_tables_is_corrupt() {
        let fixture = Fixture::new();
        Connection::open(&fixture.path)
            .unwrap()
            .pragma_update(None, "user_version", LATEST)
            .unwrap();
        assert!(matches!(
            GapStore::open_existing(&fixture.path),
            Err(GapStoreError::Corrupt { what: "schema" })
        ));
    }

    fn corrupt_with(fixture: &Fixture, sql: &str) {
        Connection::open(&fixture.path)
            .unwrap()
            .execute_batch(sql)
            .unwrap();
    }

    #[test]
    fn a_row_the_report_rules_refuse_is_corrupt_not_listed() {
        let fixture = Fixture::new();
        fixture
            .open()
            .record(&capability("t", &[], "needed"), at(1))
            .unwrap();
        corrupt_with(
            &fixture,
            "UPDATE gap SET task = 'bad' || char(27) || 'text'",
        );
        assert!(matches!(
            fixture.open().list(false),
            Err(GapStoreError::Corrupt { what: "report" })
        ));
    }

    #[test]
    fn a_row_whose_key_does_not_match_its_report_is_corrupt() {
        let fixture = Fixture::new();
        fixture
            .open()
            .record(&capability("t", &[], "needed"), at(1))
            .unwrap();
        corrupt_with(&fixture, "UPDATE gap SET dedupe_key = 'something else'");
        assert!(matches!(
            fixture.open().list(false),
            Err(GapStoreError::Corrupt { what: "report" })
        ));
    }

    #[test]
    fn a_tool_name_the_rules_refuse_makes_the_file_corrupt() {
        let fixture = Fixture::new();
        let recorded = fixture
            .open()
            .record(&capability("t", &["fine"], "needed"), at(1))
            .unwrap();
        corrupt_with(
            &fixture,
            &format!(
                "UPDATE gap_tool SET tool = 'Not A Tool' WHERE gap_id = {}",
                recorded.id.get()
            ),
        );
        assert!(matches!(
            fixture.open().list(false),
            Err(GapStoreError::Corrupt { what: "report" })
        ));
    }

    #[test]
    fn the_schema_refuses_rows_that_mix_the_two_kinds() {
        let fixture = Fixture::new();
        drop(fixture.open());
        let connection = Connection::open(&fixture.path).unwrap();
        let mixed = connection.execute(
            "INSERT INTO gap (kind, dedupe_key, task, needed, query, page, status, report_count, \
             first_seen, last_seen) \
             VALUES ('missing_capability', 'k', 't', 'n', 'q', 'P', 'open', 1, 1, 1)",
            [],
        );
        assert!(mixed.is_err());
        let backwards = connection.execute(
            "INSERT INTO gap (kind, dedupe_key, task, needed, status, report_count, first_seen, \
             last_seen) VALUES ('missing_capability', 'k', 't', 'n', 'open', 1, 5, 1)",
            [],
        );
        assert!(backwards.is_err());
    }

    #[test]
    fn errors_are_fixed_text_that_never_quotes_a_report() {
        let fixture = Fixture::new();
        fixture
            .open()
            .record(&capability("private task", &[], "private need"), at(1))
            .unwrap();
        corrupt_with(&fixture, "UPDATE gap SET dedupe_key = 'private key'");
        let message = fixture.open().list(false).unwrap_err().to_string();
        assert_eq!(message, "the gap report file holds an invalid report");
    }
}
