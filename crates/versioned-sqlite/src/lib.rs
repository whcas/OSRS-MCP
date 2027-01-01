//! Rules for safely opening a `SQLite` file whose schema version is in
//! `PRAGMA user_version`.
//!
//! Three ways to open a file, each of which checks it before returning a
//! connection:
//!
//! - [`open_or_create`] creates a new file and migrates an older one;
//! - [`open_for_update`] opens a current file for writing;
//! - [`open_read_only`] opens a current file for reading.
//!
//! None of them adopts a file the store did not make: one that is newer, at a
//! negative version, or at version 0 with objects of its own is refused before
//! anything is written. The store keeps its schema, migrations, queries, path
//! and error messages.

use std::fmt;
use std::path::Path;

use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use thiserror::Error;

/// One step from schema version `n` to `n + 1`.
///
/// It runs inside the transaction of [`open_or_create`], so it must not begin,
/// commit or roll back one, and it does not set the version.
pub type Migration = fn(&Connection) -> rusqlite::Result<()>;

/// What [`open_or_create`] does with a file already at the current version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurrentFile<'a> {
    /// Refuses it if it lacks one of these tables.
    RequireTables(&'a [&'a str]),
    /// Accepts it without looking at its tables, so a file that lacks one only
    /// fails when it is used.
    Accept,
    /// As [`Self::Accept`], and writes the version it already has again. The
    /// contents stay the same, though `SQLite` updates its own bookkeeping in the
    /// file header. A file that cannot be written is therefore refused here, and
    /// not at the first write.
    AcceptAndRewriteVersion,
}

/// What was being done when `SQLite` failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Opening the file.
    Open,
    /// Switching on foreign keys.
    Configure,
    /// Taking the write lock, reading the version, migrating or committing in
    /// [`open_or_create`].
    Prepare,
    /// Reading the version of a file that must be current, or looking for its
    /// tables.
    Check,
}

impl fmt::Display for Step {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Open => "opening",
            Self::Configure => "configuring",
            Self::Prepare => "preparing",
            Self::Check => "checking",
        })
    }
}

/// Why a file was not opened.
///
/// Messages are fixed text and versions. Only the `SQLite` error behind
/// [`Self::Database`] may name the path.
#[derive(Debug, Error)]
pub enum OpenError {
    /// `SQLite` reported a failure.
    #[error("database failure while {step} the file")]
    Database {
        /// What was being done.
        step: Step,
        /// The underlying `SQLite` error.
        #[source]
        source: rusqlite::Error,
    },
    /// The file is at a later version than the store knows.
    #[error("schema version {found} is newer than the supported version {supported}")]
    Newer {
        /// The version in the file.
        found: i64,
        /// The latest version the store knows.
        supported: i64,
    },
    /// The file is not at the current version and may not be brought to it:
    /// the open never migrates, or the file is not the store's.
    #[error("schema version {found} is not the current version {required}")]
    NotCurrent {
        /// The version in the file.
        found: i64,
        /// The version the store needs.
        required: i64,
    },
    /// The file is at the current version but lacks one of the store's tables.
    #[error("a required table is missing")]
    MissingTable,
}

impl OpenError {
    const fn during(step: Step) -> impl FnOnce(rusqlite::Error) -> Self {
        move |source| Self::Database { step, source }
    }
}

/// Opens the file at `path` for reading and writing, creating it or bringing
/// it to the current version if needed.
///
/// The current version is the number of `migrations`, of which there must be at
/// least one: a new or empty file runs them all and a file at version `n` those
/// after the first `n`. They and the version are written in one transaction,
/// so a failure leaves the file as it was. A file that did not exist may be
/// left empty, which still counts as new.
///
/// A file another connection is writing is waited for, as long as `rusqlite`'s
/// default busy timeout. Foreign keys are enforced, during migrations too.
///
/// # Errors
///
/// Fails if the file cannot be opened or migrated, is newer, is not the
/// store's, or is refused by `current`.
pub fn open_or_create(
    path: &Path,
    migrations: &[Migration],
    current: CurrentFile<'_>,
) -> Result<Connection, OpenError> {
    let mut connection = Connection::open(path).map_err(OpenError::during(Step::Open))?;
    enforce_foreign_keys(&connection)?;
    prepare(&mut connection, migrations, current)?;
    Ok(connection)
}

/// Opens an existing file at version `latest` for reading and writing. Never
/// creates, initialises or migrates it. Foreign keys are enforced.
///
/// # Errors
///
/// Fails if the file cannot be opened, is not at version `latest`, or lacks one
/// of `tables`.
pub fn open_for_update(path: &Path, latest: i64, tables: &[&str]) -> Result<Connection, OpenError> {
    let connection = open_current(path, OpenFlags::SQLITE_OPEN_READ_WRITE, latest, tables)?;
    enforce_foreign_keys(&connection)?;
    Ok(connection)
}

/// Opens an existing file at version `latest` for reading only. Never creates
/// it, and every write through the connection fails.
///
/// # Errors
///
/// As [`open_for_update`].
pub fn open_read_only(path: &Path, latest: i64, tables: &[&str]) -> Result<Connection, OpenError> {
    open_current(path, OpenFlags::SQLITE_OPEN_READ_ONLY, latest, tables)
}

fn open_current(
    path: &Path,
    flags: OpenFlags,
    latest: i64,
    tables: &[&str],
) -> Result<Connection, OpenError> {
    let connection =
        Connection::open_with_flags(path, flags).map_err(OpenError::during(Step::Open))?;
    let found = read_version(&connection, Step::Check)?;
    refuse_newer(found, latest)?;
    // Version 0 is never current, whatever `latest` says: it is what every
    // database that never set a version reports.
    if found < latest || found < 1 {
        return Err(OpenError::NotCurrent {
            found,
            required: latest,
        });
    }
    require_tables(&connection, tables)?;
    Ok(connection)
}

/// Creates, migrates or accepts the file in one transaction.
fn prepare(
    connection: &mut Connection,
    migrations: &[Migration],
    current: CurrentFile<'_>,
) -> Result<(), OpenError> {
    let latest = i64::try_from(migrations.len()).unwrap_or(i64::MAX);
    // The write lock comes before the version is read: with a deferred
    // transaction two first opens can both read version 0, and the second then
    // fails to upgrade its read lock instead of waiting its turn.
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(OpenError::during(Step::Prepare))?;
    let found = read_version(&transaction, Step::Prepare)?;
    refuse_newer(found, latest)?;
    // Version 0 is also what every database that never set a version reports,
    // and SQLite accepts negative versions. Neither is a file to adopt.
    if found < 0 || (found == 0 && holds_objects(&transaction)?) {
        return Err(OpenError::NotCurrent {
            found,
            required: latest,
        });
    }
    if found < latest {
        for (migration, version) in migrations.iter().zip(1..) {
            if version > found {
                migration(&transaction).map_err(OpenError::during(Step::Prepare))?;
            }
        }
        write_version(&transaction, latest)?;
    } else {
        match current {
            CurrentFile::RequireTables(tables) => require_tables(&transaction, tables)?,
            CurrentFile::Accept => {}
            CurrentFile::AcceptAndRewriteVersion => write_version(&transaction, latest)?,
        }
    }
    transaction
        .commit()
        .map_err(OpenError::during(Step::Prepare))
}

fn enforce_foreign_keys(connection: &Connection) -> Result<(), OpenError> {
    connection
        .pragma_update(None, "foreign_keys", true)
        .map_err(OpenError::during(Step::Configure))
}

fn read_version(connection: &Connection, step: Step) -> Result<i64, OpenError> {
    connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(OpenError::during(step))
}

fn write_version(connection: &Connection, version: i64) -> Result<(), OpenError> {
    connection
        .pragma_update(None, "user_version", version)
        .map_err(OpenError::during(Step::Prepare))
}

const fn refuse_newer(found: i64, supported: i64) -> Result<(), OpenError> {
    if found > supported {
        return Err(OpenError::Newer { found, supported });
    }
    Ok(())
}

/// Whether the database holds any table, index, view or trigger of its own.
///
/// `GLOB` rather than `LIKE`: in `LIKE` the `_` of `sqlite_` is a wildcard, so a
/// table named `sqliteNotes` would be mistaken for SQLite's own.
fn holds_objects(connection: &Connection) -> Result<bool, OpenError> {
    connection
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name NOT GLOB 'sqlite_*')",
            [],
            |row| row.get(0),
        )
        .map_err(OpenError::during(Step::Prepare))
}

fn require_tables(connection: &Connection, tables: &[&str]) -> Result<(), OpenError> {
    for table in tables {
        let exists: bool = connection
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                [table],
                |row| row.get(0),
            )
            .map_err(OpenError::during(Step::Check))?;
        if !exists {
            return Err(OpenError::MissingTable);
        }
    }
    Ok(())
}
