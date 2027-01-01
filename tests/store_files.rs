//! Which files each local store opens, refuses and changes: the Wiki database,
//! the request queue and the gap reports, in every mode each one offers.
//!
//! The stores are separate files with their own schemas and errors, so each
//! expected refusal is written out with its exact variant and text.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use osrs_mcp::gaps::{GapStore, GapStoreError};
use osrs_mcp::wiki::request_store::{RequestStore, RequestStoreError};
use osrs_mcp::wiki::{Store, StoreError};
use rusqlite::Connection;
use tempfile::TempDir;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Open for reading and writing, creating the file if needed.
    Create,
    /// Open an existing file for writing. Only the gap store has this.
    Update,
    /// Open an existing file for reading.
    Read,
}

/// A store's error variant with its fields, without the `SQLite` cause.
#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    Database(String),
    Newer {
        found: i64,
        supported: i64,
    },
    NotCurrent {
        found: i64,
        required: i64,
    },
    Corrupt(&'static str),
    /// Nothing an open should report.
    Unexpected(String),
}

type Opened = Result<(), (Refusal, String)>;

struct StoreFile {
    name: &'static str,
    latest: i64,
    modes: &'static [Mode],
    open: fn(Mode, &Path) -> Opened,
    /// The operation a failure names before the file is known to be usable.
    preparing: &'static str,
    /// Ends "database failure while <operation> ".
    noun: &'static str,
    /// Starts every message about a version.
    version_of: &'static str,
    /// Ends the message for a file that is not current.
    not_current_hint: &'static str,
    /// Starts the message for a file without the store's tables.
    holds: &'static str,
    /// Whether opening for writing checks the tables of a current file.
    checks_tables_when_creating: bool,
}

const STORES: [StoreFile; 3] = [
    StoreFile {
        name: "wiki",
        latest: 3,
        modes: &[Mode::Create, Mode::Read],
        open: open_wiki,
        preparing: "migrating",
        noun: "the store",
        version_of: "database",
        not_current_hint: "; only an import upgrades a database",
        holds: "the database",
        checks_tables_when_creating: false,
    },
    StoreFile {
        name: "queue",
        latest: 1,
        modes: &[Mode::Create, Mode::Read],
        open: open_queue,
        preparing: "preparing",
        noun: "the request queue",
        version_of: "request queue",
        not_current_hint: "",
        holds: "the request queue file",
        checks_tables_when_creating: false,
    },
    StoreFile {
        name: "gaps",
        latest: 1,
        modes: &[Mode::Create, Mode::Update, Mode::Read],
        open: open_gaps,
        preparing: "preparing",
        noun: "the gap reports",
        version_of: "gap report",
        not_current_hint: "",
        holds: "the gap report file",
        checks_tables_when_creating: true,
    },
];

fn no_update_mode() -> (Refusal, String) {
    let text = "only the gap store opens for update";
    (Refusal::Unexpected(text.to_owned()), text.to_owned())
}

fn open_wiki(mode: Mode, path: &Path) -> Opened {
    let opened = match mode {
        Mode::Create => Store::open(path),
        Mode::Read => Store::open_existing(path),
        Mode::Update => return Err(no_update_mode()),
    };
    opened.map(drop).map_err(|error| {
        let refusal = match &error {
            StoreError::Database { operation, .. } => Refusal::Database(operation.to_string()),
            &StoreError::UnsupportedSchema { found, supported } => {
                Refusal::Newer { found, supported }
            }
            &StoreError::NotCurrentSchema { found, required } => {
                Refusal::NotCurrent { found, required }
            }
            StoreError::Corrupt { what } => Refusal::Corrupt(what),
            other => Refusal::Unexpected(format!("{other:?}")),
        };
        (refusal, error.to_string())
    })
}

fn open_queue(mode: Mode, path: &Path) -> Opened {
    let opened = match mode {
        Mode::Create => RequestStore::open(path),
        Mode::Read => RequestStore::open_existing(path),
        Mode::Update => return Err(no_update_mode()),
    };
    opened.map(drop).map_err(|error| {
        let refusal = match &error {
            RequestStoreError::Database { operation, .. } => {
                Refusal::Database(operation.to_string())
            }
            &RequestStoreError::UnsupportedSchema { found, supported } => {
                Refusal::Newer { found, supported }
            }
            &RequestStoreError::NotCurrentSchema { found, required } => {
                Refusal::NotCurrent { found, required }
            }
            RequestStoreError::Corrupt { what } => Refusal::Corrupt(what),
            other => Refusal::Unexpected(format!("{other:?}")),
        };
        (refusal, error.to_string())
    })
}

fn open_gaps(mode: Mode, path: &Path) -> Opened {
    let opened = match mode {
        Mode::Create => GapStore::open(path),
        Mode::Update => GapStore::open_existing_for_update(path),
        Mode::Read => GapStore::open_existing(path),
    };
    opened.map(drop).map_err(|error| {
        let refusal = match &error {
            GapStoreError::Database { operation, .. } => Refusal::Database(operation.to_string()),
            &GapStoreError::UnsupportedSchema { found, supported } => {
                Refusal::Newer { found, supported }
            }
            &GapStoreError::NotCurrentSchema { found, required } => {
                Refusal::NotCurrent { found, required }
            }
            GapStoreError::Corrupt { what } => Refusal::Corrupt(what),
            other => Refusal::Unexpected(format!("{other:?}")),
        };
        (refusal, error.to_string())
    })
}

impl StoreFile {
    fn database(&self, operation: &str) -> Opened {
        Err((
            Refusal::Database(operation.to_owned()),
            format!("database failure while {operation} {}", self.noun),
        ))
    }

    fn newer(&self, found: i64) -> Opened {
        let supported = self.latest;
        Err((
            Refusal::Newer { found, supported },
            format!(
                "{} schema version {found} is newer than the supported version {supported}",
                self.version_of
            ),
        ))
    }

    fn not_current(&self, found: i64) -> Opened {
        let required = self.latest;
        Err((
            Refusal::NotCurrent { found, required },
            format!(
                "{} schema version {found} is not the current version {required}{}",
                self.version_of, self.not_current_hint
            ),
        ))
    }

    fn without_tables(&self) -> Opened {
        Err((
            Refusal::Corrupt("schema"),
            format!("{} holds an invalid schema", self.holds),
        ))
    }

    /// What a mode names when it cannot read the file's version.
    fn unreadable(&self, mode: Mode) -> Opened {
        self.database(if mode == Mode::Create {
            self.preparing
        } else {
            "reading"
        })
    }

    /// Runs `check` for each mode of each store.
    fn for_each_mode(check: impl Fn(&Self, Mode)) {
        for store in &STORES {
            for &mode in store.modes {
                check(store, mode);
            }
        }
    }
}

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
        self.directory.path().join("store.sqlite")
    }

    /// A current file of `store`, then `sql` run on it.
    fn current_then(store: &StoreFile, sql: &str) -> Self {
        let fixture = Self::new();
        (store.open)(Mode::Create, &fixture.path()).unwrap();
        fixture.run(sql);
        fixture
    }

    /// A database this program did not make.
    fn foreign(sql: &str) -> Self {
        let fixture = Self::new();
        fixture.run(sql);
        fixture
    }

    fn run(&self, sql: &str) {
        Connection::open(self.path())
            .unwrap()
            .execute_batch(sql)
            .unwrap();
    }

    fn version(&self) -> i64 {
        Connection::open(self.path())
            .unwrap()
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap()
    }

    /// The name and bytes of every file here, side files such as journals
    /// included.
    fn contents(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut files: Vec<_> = fs::read_dir(self.directory.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .map(|path| (path.clone(), fs::read(path).unwrap()))
            .collect();
        files.sort();
        files
    }

    /// Opens the file, and checks the outcome and that nothing changed.
    fn assert_untouched(&self, store: &StoreFile, mode: Mode, expected: &Opened, case: &str) {
        let before = self.contents();
        let opened = (store.open)(mode, &self.path());
        let name = store.name;
        assert_eq!(&opened, expected, "{name} {mode:?}: {case}");
        assert!(self.contents() == before, "{name} {mode:?} changed: {case}");
    }
}

#[test]
fn only_an_open_that_may_create_makes_a_missing_file() {
    StoreFile::for_each_mode(|store, mode| {
        let fixture = Fixture::new();
        if mode == Mode::Create {
            assert_eq!((store.open)(mode, &fixture.path()), Ok(()));
            assert_eq!(fixture.version(), store.latest, "{}", store.name);
        } else {
            fixture.assert_untouched(store, mode, &store.database("opening"), "missing");
        }
    });
}

#[test]
fn a_path_that_cannot_be_opened_is_an_opening_failure() {
    StoreFile::for_each_mode(|store, mode| {
        let fixture = Fixture::new();
        let missing = fixture.directory.path().join("absent/store.sqlite");
        let expected = store.database("opening");
        assert_eq!((store.open)(mode, &missing), expected, "{}", store.name);
        let directory = fixture.directory.path();
        assert_eq!((store.open)(mode, directory), expected, "{}", store.name);
        assert_eq!(fixture.contents(), []);
    });
}

#[test]
fn only_an_open_that_may_create_initialises_an_empty_file() {
    StoreFile::for_each_mode(|store, mode| {
        let fixture = Fixture::new();
        fs::write(fixture.path(), b"").unwrap();
        if mode == Mode::Create {
            assert_eq!((store.open)(mode, &fixture.path()), Ok(()));
            assert_eq!(fixture.version(), store.latest, "{}", store.name);
            assert_eq!((store.open)(Mode::Read, &fixture.path()), Ok(()));
        } else {
            fixture.assert_untouched(store, mode, &store.not_current(0), "empty");
        }
    });
}

#[test]
fn every_mode_opens_a_current_file() {
    StoreFile::for_each_mode(|store, mode| {
        let fixture = Fixture::current_then(store, "");
        if store.name == "wiki" && mode == Mode::Create {
            // This open rewrites the version it found, so only the header's
            // change counters differ.
            let before = fixture.contents();
            assert_eq!((store.open)(mode, &fixture.path()), Ok(()));
            let after = fixture.contents();
            assert_eq!(after.len(), 1);
            let changed: Vec<usize> = (0..before[0].1.len())
                .filter(|&at| before[0].1[at] != after[0].1[at])
                .collect();
            assert_eq!(changed, [27, 95]);
            assert_eq!(fixture.version(), store.latest);
        } else {
            fixture.assert_untouched(store, mode, &Ok(()), "current");
        }
    });
}

#[test]
fn a_newer_file_is_refused_unchanged() {
    StoreFile::for_each_mode(|store, mode| {
        for found in [store.latest + 1, i64::from(i32::MAX)] {
            let fixture = Fixture::current_then(store, &format!("PRAGMA user_version = {found};"));
            fixture.assert_untouched(store, mode, &store.newer(found), "newer");
        }
    });
}

#[test]
fn a_file_at_a_negative_version_is_refused_unchanged() {
    StoreFile::for_each_mode(|store, mode| {
        for found in [-1, i64::from(i32::MIN)] {
            let pragma = format!("PRAGMA user_version = {found};");
            let expected = store.not_current(found);
            Fixture::foreign(&pragma).assert_untouched(store, mode, &expected, "no tables");
            Fixture::current_then(store, &pragma).assert_untouched(
                store,
                mode,
                &expected,
                "the store's tables",
            );
        }
    });
}

#[test]
fn an_unrelated_database_is_refused_unchanged() {
    let foreign = [
        "CREATE TABLE notes (body TEXT); INSERT INTO notes VALUES ('keep me');",
        // `_` is a wildcard in LIKE, so this name could pass for SQLite's own.
        "CREATE TABLE sqliteNotes (body TEXT);",
        "CREATE VIEW only_a_view AS SELECT 1 AS one;",
    ];
    StoreFile::for_each_mode(|store, mode| {
        for sql in foreign {
            Fixture::foreign(sql).assert_untouched(store, mode, &store.not_current(0), sql);
        }
        // Even the store's own tables do not make an unversioned file current.
        Fixture::current_then(store, "PRAGMA user_version = 0;").assert_untouched(
            store,
            mode,
            &store.not_current(0),
            "the store's tables",
        );
    });
}

#[test]
fn a_file_that_is_not_a_database_is_refused_unchanged() {
    StoreFile::for_each_mode(|store, mode| {
        let fixture = Fixture::new();
        fs::write(fixture.path(), "not a database\n".repeat(100)).unwrap();
        fixture.assert_untouched(store, mode, &store.unreadable(mode), "text");
    });
}

#[test]
fn a_current_file_without_the_tables_is_refused_unless_opened_to_create() {
    StoreFile::for_each_mode(|store, mode| {
        let fixture = Fixture::foreign(&format!("PRAGMA user_version = {};", store.latest));
        if mode == Mode::Create && !store.checks_tables_when_creating {
            assert_eq!((store.open)(mode, &fixture.path()), Ok(()));
            let tables: i64 = Connection::open(fixture.path())
                .unwrap()
                .query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0))
                .unwrap();
            assert_eq!(tables, 0, "{}", store.name);
        } else {
            fixture.assert_untouched(store, mode, &store.without_tables(), "no tables");
        }
    });
}

#[test]
fn a_migration_that_fails_partway_leaves_the_wiki_database_unchanged() {
    // A current file marked version 2: the step to version 3 rebuilds the chunk
    // table and only then finds that its index already exists.
    let wiki = &STORES[0];
    let fixture = Fixture::current_then(wiki, "PRAGMA user_version = 2;");
    fixture.assert_untouched(wiki, Mode::Read, &wiki.not_current(2), "older");
    fixture.assert_untouched(wiki, Mode::Create, &wiki.database("migrating"), "older");
}

#[test]
fn opening_to_create_waits_for_another_writer_to_finish() {
    for store in &STORES {
        let fixture = Fixture::new();
        let path = fixture.path();
        let writer = Connection::open(&path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        std::thread::scope(|scope| {
            let opener = scope.spawn(|| (store.open)(Mode::Create, &path));
            std::thread::sleep(Duration::from_millis(200));
            assert!(!opener.is_finished(), "{} did not wait", store.name);
            writer.execute_batch("COMMIT").unwrap();
            assert_eq!(opener.join().unwrap(), Ok(()), "{}", store.name);
        });
    }
}

const OPENER_STORE: &str = "OSRS_MCP_TEST_OPENER_STORE";
const OPENER_DIRECTORY: &str = "OSRS_MCP_TEST_OPENER_DIRECTORY";

/// One of the processes of the test below: says it is ready, waits for the
/// others, then opens the store's file.
#[test]
#[ignore = "run in separate processes by separate_processes_opening_a_new_file_at_once_all_succeed"]
fn opener_process() {
    let (Ok(name), Some(directory)) = (
        std::env::var(OPENER_STORE),
        std::env::var_os(OPENER_DIRECTORY).map(PathBuf::from),
    ) else {
        return;
    };
    let store = STORES.iter().find(|store| store.name == name).unwrap();
    fs::write(directory.join(format!("ready-{}", std::process::id())), "").unwrap();
    wait_until(|| directory.join("go").exists());
    let opened = (store.open)(Mode::Create, &directory.join("store.sqlite"));
    assert_eq!(opened, Ok(()));
}

fn wait_until(done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_micros(200));
    }
}

#[test]
fn separate_processes_opening_a_new_file_at_once_all_succeed() {
    const OPENERS: usize = 6;
    for store in &STORES {
        for round in 0..5 {
            let fixture = Fixture::new();
            let directory = fixture.directory.path();
            let openers: Vec<Child> = (0..OPENERS)
                .map(|_| {
                    Command::new(std::env::current_exe().unwrap())
                        .args(["--exact", "opener_process", "--ignored"])
                        .env(OPENER_STORE, store.name)
                        .env(OPENER_DIRECTORY, directory)
                        .stdout(std::process::Stdio::null())
                        .spawn()
                        .unwrap()
                })
                .collect();
            wait_until(|| fs::read_dir(directory).unwrap().count() == OPENERS);
            fs::write(directory.join("go"), "").unwrap();
            for mut opener in openers {
                assert!(
                    opener.wait().unwrap().success(),
                    "{} round {round}",
                    store.name
                );
            }
            assert_eq!(fixture.version(), store.latest);
        }
    }
}
