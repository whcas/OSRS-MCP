//! A durable home for the manual page request queue.
//!
//! The queue's rules live in [`queue`](super::queue); this module only keeps
//! its state between runs. The requests are in their own `SQLite` file, chosen
//! by the user, and not in the Wiki database (ADR-0006): reading the corpus
//! stays read-only for every tool, and a tool that records a request can write
//! the queue without being able to touch imported Wiki text.
//!
//! Each source's queue is stored whole. [`RequestStore::update`] runs a change
//! as one write transaction that re-reads the stored queue first, so two
//! processes cannot overwrite each other's requests and a change that fails
//! leaves nothing behind. Reading never creates, initialises or upgrades the
//! file. Errors say what failed but never quote a title or reason.

use std::collections::BTreeMap;
use std::num::NonZeroU64;
use std::path::Path;

use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use thiserror::Error;

use super::SourceId;
use super::queue::{QueueError, RequestQueue, RequestStatus, RequestTitle, StoredRequest};

/// Version 1: sources, requests and their reasons.
///
/// A request is keyed by its source and canonical title. `status` and the two
/// columns after it encode [`RequestStatus`]; the check says which columns each
/// status uses, so a row cannot say something the queue could not.
const V1: &str = "
CREATE TABLE source (
    id INTEGER PRIMARY KEY,
    site_name TEXT NOT NULL,
    db_name TEXT NOT NULL,
    base_url TEXT NOT NULL,
    UNIQUE (site_name, db_name, base_url)
) STRICT;

CREATE TABLE request (
    source_id INTEGER NOT NULL REFERENCES source (id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    priority INTEGER NOT NULL CHECK (priority BETWEEN 0 AND 255),
    status TEXT NOT NULL,
    revision INTEGER CHECK (revision IS NULL OR revision > 0),
    target TEXT,
    PRIMARY KEY (source_id, title),
    CHECK (
        (status IN ('satisfied', 'refresh') AND revision IS NOT NULL AND target IS NULL)
        OR (status IN ('requested', 'dismissed') AND revision IS NULL AND target IS NULL)
        OR (status = 'unresolved' AND target IS NOT NULL)
    )
) STRICT;

CREATE TABLE request_reason (
    source_id INTEGER NOT NULL,
    title TEXT NOT NULL,
    reason TEXT NOT NULL,
    PRIMARY KEY (source_id, title, reason),
    FOREIGN KEY (source_id, title) REFERENCES request (source_id, title) ON DELETE CASCADE
) STRICT;
";

/// The newest schema version this build understands.
const LATEST: i64 = 1;
/// Tables a queue file at [`LATEST`] must have.
const REQUIRED_TABLES: [&str; 3] = ["source", "request", "request_reason"];

/// What the store was doing when `SQLite` failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    /// Opening the file.
    Open,
    /// Applying connection settings or the schema.
    Prepare,
    /// Reading requests.
    Read,
    /// Writing requests.
    Write,
}

impl std::fmt::Display for Operation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Open => "opening",
            Self::Prepare => "preparing",
            Self::Read => "reading",
            Self::Write => "writing",
        })
    }
}

/// Why the request store failed. Messages are fixed text.
#[derive(Debug, Error)]
pub enum RequestStoreError {
    /// `SQLite` reported a failure.
    #[error("database failure while {operation} the request queue")]
    Database {
        /// What was being attempted.
        operation: Operation,
        /// The underlying `SQLite` error.
        #[source]
        source: rusqlite::Error,
    },
    /// The file was written by a newer version of this program.
    #[error("request queue schema version {found} is newer than the supported version {supported}")]
    UnsupportedSchema {
        /// The version recorded in the file.
        found: i64,
        /// The newest version this build understands.
        supported: i64,
    },
    /// A read-only open found a file that is not at the current version.
    /// Reading never upgrades it. Version 0 is a file that was never
    /// initialised.
    #[error("request queue schema version {found} is not the current version {required}")]
    NotCurrentSchema {
        /// The version recorded in the file.
        found: i64,
        /// The version this build reads.
        required: i64,
    },
    /// The file is at the right version but lacks a table or holds a row this
    /// program could not have written.
    #[error("the request queue file holds an invalid {what}")]
    Corrupt {
        /// Which kind of value was invalid.
        what: &'static str,
    },
    /// A revision id is too large for the database's integer type.
    #[error("a revision id is too large to store")]
    IdentifierTooLarge,
    /// The change was refused by the queue's rules; nothing was stored.
    #[error(transparent)]
    Queue(#[from] QueueError),
}

impl RequestStoreError {
    const fn database(operation: Operation) -> impl FnOnce(rusqlite::Error) -> Self {
        move |source| Self::Database { operation, source }
    }
}

/// The request queues of every source, in one `SQLite` file.
#[derive(Debug)]
pub struct RequestStore {
    connection: Connection,
}

impl RequestStore {
    /// Opens the file at `path` for reading and writing, creating and
    /// initialising it if needed.
    ///
    /// The location is the caller's choice; nothing here picks a default.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be opened or was written by a newer version.
    pub fn open(path: &Path) -> Result<Self, RequestStoreError> {
        let mut connection =
            Connection::open(path).map_err(RequestStoreError::database(Operation::Open))?;
        connection
            .pragma_update(None, "foreign_keys", true)
            .map_err(RequestStoreError::database(Operation::Prepare))?;
        initialise(&mut connection)?;
        Ok(Self { connection })
    }

    /// Opens an existing file for reading only.
    ///
    /// Unlike [`Self::open`] this never creates the file and never writes: an
    /// empty or outdated file is refused and left as it was, and
    /// [`Self::update`] on the result fails with a database error.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be opened, is not at the current version, or
    /// lacks the queue's tables.
    pub fn open_existing(path: &Path) -> Result<Self, RequestStoreError> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(RequestStoreError::database(Operation::Open))?;
        validate(&connection)?;
        Ok(Self { connection })
    }

    /// The stored queue of `source`: empty if it has none. Never writes.
    ///
    /// # Errors
    ///
    /// Fails on a database error or if the file holds a request the queue's
    /// rules would refuse.
    pub fn load(&self, source: &SourceId) -> Result<RequestQueue, RequestStoreError> {
        let view = self
            .connection
            .unchecked_transaction()
            .map_err(RequestStoreError::database(Operation::Read))?;
        let queue = match find_source(&self.connection, source)? {
            Some(source_key) => read_queue(&self.connection, source_key)?,
            None => RequestQueue::default(),
        };
        view.commit()
            .map_err(RequestStoreError::database(Operation::Read))?;
        Ok(queue)
    }

    /// Applies `change` to the stored queue of `source` as one transaction.
    ///
    /// The write lock is taken before the queue is read, so the change sees
    /// every earlier update and no later one can be lost. If `change` fails,
    /// or anything else does, the stored queue is as it was. Keep `change`
    /// short: other writers wait for it.
    ///
    /// # Errors
    ///
    /// Fails with [`RequestStoreError::Queue`] when `change` fails, and
    /// otherwise on a database error.
    pub fn update<T>(
        &mut self,
        source: &SourceId,
        change: impl FnOnce(&mut RequestQueue) -> Result<T, QueueError>,
    ) -> Result<T, RequestStoreError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(RequestStoreError::database(Operation::Write))?;
        let source_key = match find_source(&transaction, source)? {
            Some(source_key) => source_key,
            None => insert_source(&transaction, source)?,
        };
        let mut queue = read_queue(&transaction, source_key)?;
        let outcome = change(&mut queue)?;
        write_queue(&transaction, source_key, &queue)?;
        transaction
            .commit()
            .map_err(RequestStoreError::database(Operation::Write))?;
        Ok(outcome)
    }
}

/// Brings a new or older file to [`LATEST`].
fn initialise(connection: &mut Connection) -> Result<(), RequestStoreError> {
    // The write lock comes before the version is read: with a deferred
    // transaction two first opens can both read version 0, and the second then
    // fails to upgrade its read lock instead of waiting its turn.
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(RequestStoreError::database(Operation::Prepare))?;
    let found = user_version(&transaction, Operation::Prepare)?;
    if found > LATEST {
        return Err(RequestStoreError::UnsupportedSchema {
            found,
            supported: LATEST,
        });
    }
    if found != LATEST && (found != 0 || holds_objects(&transaction)?) {
        // Only a database at exactly version 0 that holds nothing of its own is
        // new. Version 0 is also what every database that never set a version
        // reports, and SQLite accepts negative versions, so anything else is
        // not a queue file and must not be adopted.
        return Err(RequestStoreError::NotCurrentSchema {
            found,
            required: LATEST,
        });
    }
    if found < LATEST {
        transaction
            .execute_batch(V1)
            .map_err(RequestStoreError::database(Operation::Prepare))?;
        transaction
            .pragma_update(None, "user_version", LATEST)
            .map_err(RequestStoreError::database(Operation::Prepare))?;
    }
    transaction
        .commit()
        .map_err(RequestStoreError::database(Operation::Prepare))
}

/// Whether the database holds any table, index, view or trigger of its own.
///
/// `GLOB` rather than `LIKE`: in `LIKE` the `_` of `sqlite_` is a wildcard, so a
/// table named `sqliteNotes` would be mistaken for SQLite's own.
///
/// Version 0 is what every database that never set a version reports, so it
/// does not by itself mean the file is new.
fn holds_objects(connection: &Connection) -> Result<bool, RequestStoreError> {
    connection
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name NOT GLOB 'sqlite_*')",
            [],
            |row| row.get(0),
        )
        .map_err(RequestStoreError::database(Operation::Prepare))
}

/// Checks that an existing file is at [`LATEST`] and has the queue's tables.
fn validate(connection: &Connection) -> Result<(), RequestStoreError> {
    let found = user_version(connection, Operation::Read)?;
    if found > LATEST {
        return Err(RequestStoreError::UnsupportedSchema {
            found,
            supported: LATEST,
        });
    }
    if found < LATEST {
        return Err(RequestStoreError::NotCurrentSchema {
            found,
            required: LATEST,
        });
    }
    for table in REQUIRED_TABLES {
        let exists: bool = connection
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                [table],
                |row| row.get(0),
            )
            .map_err(RequestStoreError::database(Operation::Read))?;
        if !exists {
            return Err(RequestStoreError::Corrupt { what: "schema" });
        }
    }
    Ok(())
}

fn user_version(connection: &Connection, operation: Operation) -> Result<i64, RequestStoreError> {
    connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(RequestStoreError::database(operation))
}

fn find_source(
    connection: &Connection,
    source: &SourceId,
) -> Result<Option<i64>, RequestStoreError> {
    let mut statement = connection
        .prepare("SELECT id FROM source WHERE site_name = ?1 AND db_name = ?2 AND base_url = ?3")
        .map_err(RequestStoreError::database(Operation::Read))?;
    let mut rows = statement
        .query(params![
            source.site_name(),
            source.db_name().unwrap_or_default(),
            source.base_url()
        ])
        .map_err(RequestStoreError::database(Operation::Read))?;
    rows.next()
        .map_err(RequestStoreError::database(Operation::Read))?
        .map(|row| row.get(0))
        .transpose()
        .map_err(RequestStoreError::database(Operation::Read))
}

fn insert_source(connection: &Connection, source: &SourceId) -> Result<i64, RequestStoreError> {
    connection
        .execute(
            "INSERT INTO source (site_name, db_name, base_url) VALUES (?1, ?2, ?3)",
            params![
                source.site_name(),
                source.db_name().unwrap_or_default(),
                source.base_url()
            ],
        )
        .map_err(RequestStoreError::database(Operation::Write))?;
    Ok(connection.last_insert_rowid())
}

/// The stored requests of one source as a validated queue.
fn read_queue(connection: &Connection, source_key: i64) -> Result<RequestQueue, RequestStoreError> {
    let mut reasons = read_reasons(connection, source_key)?;
    let mut statement = connection
        .prepare(
            "SELECT title, priority, status, revision, target FROM request
             WHERE source_id = ?1 ORDER BY title",
        )
        .map_err(RequestStoreError::database(Operation::Read))?;
    let rows = statement
        .query_map([source_key], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })
        .map_err(RequestStoreError::database(Operation::Read))?;
    let mut requests = Vec::new();
    for row in rows {
        let (title, priority, status, revision, target) =
            row.map_err(RequestStoreError::database(Operation::Read))?;
        let title = RequestTitle::parse(&title).map_err(|_| corrupt("title"))?;
        let stored = StoredRequest {
            reasons: reasons.remove(title.as_str()).unwrap_or_default(),
            priority: u8::try_from(priority).map_err(|_| corrupt("priority"))?,
            status: decode_status(&status, revision, target.as_deref())?,
        };
        requests.push((title, stored));
    }
    RequestQueue::restore(requests).map_err(|_| corrupt("queue"))
}

const fn corrupt(what: &'static str) -> RequestStoreError {
    RequestStoreError::Corrupt { what }
}

/// The reasons of every request of one source, by title.
fn read_reasons(
    connection: &Connection,
    source_key: i64,
) -> Result<BTreeMap<String, Vec<String>>, RequestStoreError> {
    let mut statement = connection
        .prepare(
            "SELECT title, reason FROM request_reason WHERE source_id = ?1 ORDER BY title, reason",
        )
        .map_err(RequestStoreError::database(Operation::Read))?;
    let rows = statement
        .query_map([source_key], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(RequestStoreError::database(Operation::Read))?;
    let mut reasons: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in rows {
        let (title, reason) = row.map_err(RequestStoreError::database(Operation::Read))?;
        reasons.entry(title).or_default().push(reason);
    }
    Ok(reasons)
}

/// Replaces the stored requests of one source with `queue`.
fn write_queue(
    connection: &Connection,
    source_key: i64,
    queue: &RequestQueue,
) -> Result<(), RequestStoreError> {
    let write = RequestStoreError::database(Operation::Write);
    connection
        .execute("DELETE FROM request WHERE source_id = ?1", [source_key])
        .map_err(write)?;
    for (title, request) in queue.iter() {
        let (status, revision, target) = encode_status(request.status())?;
        connection
            .prepare(
                "INSERT INTO request (source_id, title, priority, status, revision, target)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .and_then(|mut insert| {
                insert.execute(params![
                    source_key,
                    title.as_str(),
                    request.priority(),
                    status,
                    revision,
                    target
                ])
            })
            .map_err(RequestStoreError::database(Operation::Write))?;
        for reason in request.reasons() {
            connection
                .prepare(
                    "INSERT INTO request_reason (source_id, title, reason) VALUES (?1, ?2, ?3)",
                )
                .and_then(|mut insert| insert.execute(params![source_key, title.as_str(), reason]))
                .map_err(RequestStoreError::database(Operation::Write))?;
        }
    }
    Ok(())
}

/// A revision as `SQLite`'s signed integer; ids this large are not `MediaWiki`'s.
fn stored_revision(revision: NonZeroU64) -> Result<i64, RequestStoreError> {
    i64::try_from(revision.get()).map_err(|_| RequestStoreError::IdentifierTooLarge)
}

/// A status as its stored columns: name, revision and target.
fn encode_status(
    status: &RequestStatus,
) -> Result<(&'static str, Option<i64>, Option<&str>), RequestStoreError> {
    Ok(match status {
        RequestStatus::Requested => ("requested", None, None),
        RequestStatus::Satisfied(revision) => {
            ("satisfied", Some(stored_revision(*revision)?), None)
        }
        RequestStatus::Dismissed => ("dismissed", None, None),
        RequestStatus::RefreshRequested(baseline) => {
            ("refresh", Some(stored_revision(*baseline)?), None)
        }
        RequestStatus::UnresolvedTarget { target, newer_than } => (
            "unresolved",
            newer_than.map(stored_revision).transpose()?,
            Some(target.as_str()),
        ),
    })
}

fn decode_status(
    status: &str,
    revision: Option<i64>,
    target: Option<&str>,
) -> Result<RequestStatus, RequestStoreError> {
    let revision = revision
        .map(|revision| {
            u64::try_from(revision)
                .ok()
                .and_then(NonZeroU64::new)
                .ok_or_else(|| corrupt("revision"))
        })
        .transpose()?;
    match (status, revision, target) {
        ("requested", None, None) => Ok(RequestStatus::Requested),
        ("dismissed", None, None) => Ok(RequestStatus::Dismissed),
        ("satisfied", Some(revision), None) => Ok(RequestStatus::Satisfied(revision)),
        ("refresh", Some(baseline), None) => Ok(RequestStatus::RefreshRequested(baseline)),
        ("unresolved", newer_than, Some(target)) => Ok(RequestStatus::UnresolvedTarget {
            target: RequestTitle::parse(target).map_err(|_| corrupt("target"))?,
            newer_than,
        }),
        _ => Err(corrupt("status")),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use tempfile::TempDir;

    use super::*;

    struct Fixture {
        directory: TempDir,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                directory: TempDir::new().unwrap(),
            }
        }

        fn path(&self) -> PathBuf {
            self.directory.path().join("requests.sqlite")
        }

        fn open(&self) -> RequestStore {
            RequestStore::open(&self.path()).unwrap()
        }
    }

    fn source(name: &str) -> SourceId {
        SourceId::new(
            name.to_owned(),
            Some("wiki".to_owned()),
            "https://wiki.example/w/Main_Page".to_owned(),
        )
        .unwrap()
    }

    fn title(text: &str) -> RequestTitle {
        RequestTitle::parse(text).unwrap()
    }

    fn revision(number: u64) -> NonZeroU64 {
        NonZeroU64::new(number).unwrap()
    }

    /// Every request of a queue as plain values, for comparing queues.
    fn snapshot(queue: &RequestQueue) -> Vec<(String, Vec<String>, u8, RequestStatus)> {
        queue
            .iter()
            .map(|(title, request)| {
                (
                    title.as_str().to_owned(),
                    request.reasons().map(str::to_owned).collect(),
                    request.priority(),
                    request.status().clone(),
                )
            })
            .collect()
    }

    /// A queue with a request in each state the queue can reach.
    fn busy_queue(queue: &mut RequestQueue) -> Result<(), QueueError> {
        queue.request(title("Lost ledger"), "Page is missing", Some(2))?;
        queue.request(title("lost_ledger"), "Needed for the quest", Some(5))?;
        queue.request(title("Iron ledger"), "Page is missing", None)?;
        queue.record_import(&title("Iron ledger"), &title("Iron ledger"), revision(30))?;
        queue.request(title("Old ledger"), "No longer wanted", Some(1))?;
        queue.dismiss(&title("Old ledger"))?;
        queue.request_refresh(
            title("Fresh ledger"),
            "Revision is old",
            Some(3),
            revision(12),
        )?;
        queue.request(title("Template:Hours"), "Redirect target", Some(4))?;
        queue.mark_unresolved(&title("Template:Hours"), title("Template:Opening hours"))?;
        Ok(())
    }

    #[test]
    fn requests_of_every_status_survive_a_restart_exactly() {
        let fixture = Fixture::new();
        let wiki = source("Example Wiki");
        let before = {
            let mut store = fixture.open();
            store.update(&wiki, busy_queue).unwrap();
            snapshot(&store.load(&wiki).unwrap())
        };
        assert_eq!(before.len(), 5);

        // A new process: a new connection to the same file.
        let reopened = RequestStore::open_existing(&fixture.path()).unwrap();
        assert_eq!(snapshot(&reopened.load(&wiki).unwrap()), before);
        let lost = before
            .iter()
            .find(|entry| entry.0 == "Lost ledger")
            .unwrap();
        assert_eq!(lost.1, ["Needed for the quest", "Page is missing"]);
        assert_eq!(lost.2, 5);
    }

    #[test]
    fn a_stored_queue_keeps_working_after_a_restart() {
        let fixture = Fixture::new();
        let wiki = source("Example Wiki");
        fixture.open().update(&wiki, busy_queue).unwrap();

        let mut store = fixture.open();
        let satisfied = store
            .update(&wiki, |queue| {
                queue.record_import(
                    &title("Template:Hours"),
                    &title("Template:Opening hours"),
                    revision(9),
                )
            })
            .unwrap();
        assert!(satisfied);
        // A refresh needs a revision newer than the stored baseline.
        let stale = store
            .update(&wiki, |queue| {
                queue.record_import(&title("Fresh ledger"), &title("Fresh ledger"), revision(12))
            })
            .unwrap();
        assert!(!stale);
        let queue = store.load(&wiki).unwrap();
        assert_eq!(
            queue.get(&title("Template:Hours")).unwrap().status(),
            &RequestStatus::Satisfied(revision(9))
        );
        assert_eq!(
            queue.get(&title("Fresh ledger")).unwrap().status(),
            &RequestStatus::RefreshRequested(revision(12))
        );
    }

    #[test]
    fn a_change_the_queue_refuses_stores_nothing() {
        let fixture = Fixture::new();
        let wiki = source("Example Wiki");
        let mut store = fixture.open();
        store.update(&wiki, busy_queue).unwrap();
        let before = snapshot(&store.load(&wiki).unwrap());

        let outcome = store.update(&wiki, |queue| {
            queue.request(title("Half done"), "Added before the failure", None)?;
            queue.dismiss(&title("Never requested"))
        });
        assert!(matches!(
            outcome,
            Err(RequestStoreError::Queue(QueueError::UnknownRequest))
        ));
        assert_eq!(snapshot(&store.load(&wiki).unwrap()), before);
    }

    #[test]
    fn sources_keep_separate_queues_and_an_unknown_source_is_empty() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let first = source("First Wiki");
        let second = source("Second Wiki");
        store
            .update(&first, |queue| queue.request(title("Axe"), "Needed", None))
            .unwrap();
        store
            .update(&second, |queue| {
                queue.request(title("Axe"), "Other reason", Some(7))
            })
            .unwrap();

        let first_queue = store.load(&first).unwrap();
        let second_queue = store.load(&second).unwrap();
        let reasons = |queue: &RequestQueue| {
            queue
                .get(&title("Axe"))
                .unwrap()
                .reasons()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(reasons(&first_queue), ["Needed"]);
        assert_eq!(reasons(&second_queue), ["Other reason"]);
        assert_eq!(snapshot(&store.load(&source("Third Wiki")).unwrap()), []);
    }

    #[test]
    fn a_source_is_told_apart_by_its_database_name_and_url_too() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let plain = source("Example Wiki");
        let other_url = SourceId::new(
            "Example Wiki".to_owned(),
            Some("wiki".to_owned()),
            "https://mirror.example/w/Main_Page".to_owned(),
        )
        .unwrap();
        store
            .update(&plain, |queue| queue.request(title("Axe"), "Needed", None))
            .unwrap();
        assert_eq!(snapshot(&store.load(&other_url).unwrap()), []);
    }

    #[test]
    fn two_stores_on_one_file_do_not_lose_each_others_requests() {
        let fixture = Fixture::new();
        let wiki = source("Example Wiki");
        let mut first = fixture.open();
        let mut second = fixture.open();
        first
            .update(&wiki, |queue| {
                queue.request(title("Axe"), "From the first", None)
            })
            .unwrap();
        // The second store has not read anything yet; its update re-reads.
        second
            .update(&wiki, |queue| {
                queue.request(title("Pick"), "From the second", None)
            })
            .unwrap();
        first
            .update(&wiki, |queue| {
                queue.request(title("Saw"), "From the first again", None)
            })
            .unwrap();

        let titles: Vec<String> = snapshot(&second.load(&wiki).unwrap())
            .into_iter()
            .map(|entry| entry.0)
            .collect();
        assert_eq!(titles, ["Axe", "Pick", "Saw"]);
    }

    #[test]
    fn a_writer_waits_for_another_writers_transaction_instead_of_overwriting_it() {
        let fixture = Fixture::new();
        let wiki = source("Example Wiki");
        let mut store = fixture.open();
        store
            .update(&wiki, |queue| queue.request(title("Axe"), "Needed", None))
            .unwrap();

        store
            .update(&wiki, |_| {
                // While one update is open, another connection cannot start a
                // write transaction (it fails at once as busy).
                let rival = Connection::open(fixture.path()).unwrap();
                rival.busy_timeout(std::time::Duration::ZERO).unwrap();
                let attempt = rival.execute_batch("BEGIN IMMEDIATE");
                assert!(attempt.is_err());
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn the_queue_limit_applies_to_what_is_stored() {
        let fixture = Fixture::new();
        let wiki = source("Example Wiki");
        let mut store = fixture.open();
        store
            .update(&wiki, |queue| {
                for number in 0..1_000 {
                    queue.request(title(&format!("Page {number}")), "Needed", None)?;
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(store.load(&wiki).unwrap().iter().len(), 1_000);

        let overflow = store.update(&wiki, |queue| {
            queue.request(title("One more"), "Needed", None)
        });
        assert!(matches!(
            overflow,
            Err(RequestStoreError::Queue(QueueError::TooManyRequests))
        ));
        // A repeat of a stored title is still accepted.
        store
            .update(&wiki, |queue| {
                queue.request(title("Page 7"), "Another reason", None)
            })
            .unwrap();
        assert_eq!(store.load(&wiki).unwrap().iter().len(), 1_000);
    }

    #[test]
    fn loading_an_unknown_source_writes_nothing() {
        let fixture = Fixture::new();
        drop(fixture.open());
        let before = fs::read(fixture.path()).unwrap();
        let store = RequestStore::open_existing(&fixture.path()).unwrap();
        assert_eq!(snapshot(&store.load(&source("Example Wiki")).unwrap()), []);
        assert_eq!(fs::read(fixture.path()).unwrap(), before);
    }

    #[test]
    fn a_read_only_store_cannot_be_updated() {
        let fixture = Fixture::new();
        drop(fixture.open());
        let mut store = RequestStore::open_existing(&fixture.path()).unwrap();
        let outcome = store.update(&source("Example Wiki"), |queue| {
            queue.request(title("Axe"), "Needed", None)
        });
        assert!(matches!(outcome, Err(RequestStoreError::Database { .. })));
    }

    #[test]
    fn opening_for_reading_never_creates_or_changes_a_file() {
        let fixture = Fixture::new();
        assert!(matches!(
            RequestStore::open_existing(&fixture.path()),
            Err(RequestStoreError::Database {
                operation: Operation::Open,
                ..
            })
        ));
        assert!(!fixture.path().exists());

        fs::write(fixture.path(), b"").unwrap();
        assert!(matches!(
            RequestStore::open_existing(&fixture.path()),
            Err(RequestStoreError::NotCurrentSchema {
                found: 0,
                required: 1
            })
        ));
        assert_eq!(fs::read(fixture.path()).unwrap(), b"");
    }

    #[test]
    fn a_newer_file_and_a_file_without_tables_are_refused() {
        let fixture = Fixture::new();
        let connection = Connection::open(fixture.path()).unwrap();
        connection.pragma_update(None, "user_version", 1).unwrap();
        drop(connection);
        assert!(matches!(
            RequestStore::open_existing(&fixture.path()),
            Err(RequestStoreError::Corrupt { what: "schema" })
        ));

        Connection::open(fixture.path())
            .unwrap()
            .pragma_update(None, "user_version", 2)
            .unwrap();
        assert!(matches!(
            RequestStore::open_existing(&fixture.path()),
            Err(RequestStoreError::UnsupportedSchema { found: 2, .. })
        ));
        assert!(matches!(
            RequestStore::open(&fixture.path()),
            Err(RequestStoreError::UnsupportedSchema { found: 2, .. })
        ));
    }

    /// Writes rows the store itself could not have written.
    fn tamper(fixture: &Fixture, sql: &str) {
        let connection = Connection::open(fixture.path()).unwrap();
        connection
            .execute_batch(&format!("PRAGMA ignore_check_constraints = ON; {sql}"))
            .unwrap();
    }

    #[test]
    fn rows_the_queue_could_not_have_reached_are_corrupt_and_do_not_leak_their_content() {
        let wiki = source("Example Wiki");
        let source_row = "INSERT INTO source VALUES (1, 'Example Wiki', 'wiki', \
                          'https://wiki.example/w/Main_Page');";
        let cases = [
            (
                "INSERT INTO request VALUES (1, 'Secret title', 1, 'bogus', NULL, NULL); \
                 INSERT INTO request_reason VALUES (1, 'Secret title', 'secret reason');",
                "status",
            ),
            (
                "INSERT INTO request VALUES (1, 'Secret|title', 1, 'requested', NULL, NULL); \
                 INSERT INTO request_reason VALUES (1, 'Secret|title', 'secret reason');",
                "title",
            ),
            (
                "INSERT INTO request VALUES (1, 'Secret title', 1, 'requested', NULL, NULL);",
                "queue",
            ),
            (
                "INSERT INTO request VALUES (1, 'Secret title', 1, 'unresolved', NULL, 'Secret title'); \
                 INSERT INTO request_reason VALUES (1, 'Secret title', 'secret reason');",
                "queue",
            ),
        ];
        for (rows, what) in cases {
            let fixture = Fixture::new();
            drop(fixture.open());
            tamper(&fixture, &format!("{source_row} {rows}"));
            let store = RequestStore::open_existing(&fixture.path()).unwrap();
            let error = store.load(&wiki).unwrap_err();
            assert!(
                matches!(&error, RequestStoreError::Corrupt { what: found } if *found == what),
                "{rows}: {error:?}"
            );
            assert!(!error.to_string().contains("ecret"), "{error}");
        }
    }

    #[test]
    fn the_schema_refuses_contradictory_status_columns() {
        let fixture = Fixture::new();
        let connection = fixture.open().connection;
        connection
            .execute_batch("INSERT INTO source VALUES (1, 'Wiki', '', 'https://wiki.example/');")
            .unwrap();
        for row in [
            "(1, 'A', 1, 'requested', 5, NULL)",
            "(1, 'A', 1, 'satisfied', NULL, NULL)",
            "(1, 'A', 1, 'dismissed', NULL, 'B')",
            "(1, 'A', 1, 'unresolved', NULL, NULL)",
            "(1, 'A', 300, 'requested', NULL, NULL)",
            "(1, 'A', 1, 'satisfied', 0, NULL)",
        ] {
            let outcome = connection.execute_batch(&format!("INSERT INTO request VALUES {row}"));
            assert!(outcome.is_err(), "{row}");
        }
    }

    #[test]
    fn a_revision_too_large_for_the_database_is_refused_not_dropped() {
        let fixture = Fixture::new();
        let wiki = source("Example Wiki");
        let mut store = fixture.open();
        let outcome = store.update(&wiki, |queue| {
            queue.request(title("Axe"), "Needed", None)?;
            queue.request(title("Pick"), "Needed", None)?;
            queue.mark_unresolved(&title("Axe"), title("Pick"))?;
            queue.request_refresh(title("Axe"), "Old", None, revision(u64::MAX))
        });
        assert!(matches!(
            outcome,
            Err(RequestStoreError::IdentifierTooLarge)
        ));
        assert_eq!(snapshot(&store.load(&wiki).unwrap()), []);
    }

    #[test]
    fn errors_have_fixed_messages() {
        let errors = [
            RequestStoreError::UnsupportedSchema {
                found: 2,
                supported: 1,
            },
            RequestStoreError::NotCurrentSchema {
                found: 0,
                required: 1,
            },
            RequestStoreError::Corrupt { what: "title" },
            RequestStoreError::IdentifierTooLarge,
            RequestStoreError::Queue(QueueError::TooManyRequests),
        ];
        let messages: Vec<String> = errors.iter().map(ToString::to_string).collect();
        assert_eq!(
            messages,
            [
                "request queue schema version 2 is newer than the supported version 1",
                "request queue schema version 0 is not the current version 1",
                "the request queue file holds an invalid title",
                "a revision id is too large to store",
                "request queue already has 1000 entries",
            ]
        );
    }

    #[test]
    fn processes_opening_a_new_file_at_once_all_succeed() {
        const OPENERS: usize = 8;
        for round in 0..20 {
            let directory = TempDir::new().unwrap();
            let path = directory.path().join("queue.sqlite");
            let barrier = std::sync::Barrier::new(OPENERS);
            let failures = std::thread::scope(|scope| {
                let openers: Vec<_> = (0..OPENERS)
                    .map(|_| {
                        scope.spawn(|| {
                            barrier.wait();
                            RequestStore::open(&path).map(drop)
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
    fn a_database_that_is_not_a_new_store_is_not_adopted_and_not_changed() {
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
            Connection::open(fixture.path())
                .unwrap()
                .execute_batch(setup)
                .unwrap();
            let before = fs::read(fixture.path()).unwrap();
            assert!(
                matches!(
                    RequestStore::open(&fixture.path()),
                    Err(RequestStoreError::NotCurrentSchema { .. })
                ),
                "{name}"
            );
            assert_eq!(fs::read(fixture.path()).unwrap(), before, "{name}");
        }
    }

    #[test]
    fn an_existing_empty_file_is_initialised() {
        let fixture = Fixture::new();
        fs::write(fixture.path(), b"").unwrap();
        fixture.open();
    }
}
