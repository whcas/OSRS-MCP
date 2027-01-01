//! Public contract tests over a synthetic schema: which files each open
//! accepts, what it changes, and what happens when several open at once.

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Barrier;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use tempfile::TempDir;
use versioned_sqlite::{
    CurrentFile, Migration, OpenError, Step, open_for_update, open_or_create, open_read_only,
};

const LATEST: i64 = 2;
const TABLES: [&str; 2] = ["shelf", "book"];
const MIGRATIONS: [Migration; 2] = [create_shelf, create_book];

fn create_shelf(connection: &Connection) -> rusqlite::Result<()> {
    connection.execute_batch("CREATE TABLE shelf (id INTEGER PRIMARY KEY, name TEXT NOT NULL)")
}

fn create_book(connection: &Connection) -> rusqlite::Result<()> {
    connection.execute_batch(
        "CREATE TABLE book (title TEXT NOT NULL, shelf INTEGER REFERENCES shelf (id));
         INSERT INTO book SELECT 'about ' || name, id FROM shelf;",
    )
}

/// Changes the file in several ways, then fails.
fn fail_partway(connection: &Connection) -> rusqlite::Result<()> {
    connection.execute_batch(
        "CREATE TABLE half_done (x);
         INSERT INTO half_done VALUES (1);
         INSERT INTO no_such_table VALUES (1);",
    )
}

const EVERY_CURRENT: [CurrentFile<'static>; 3] = [
    CurrentFile::RequireTables(&TABLES),
    CurrentFile::Accept,
    CurrentFile::AcceptAndRewriteVersion,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Create(CurrentFile<'static>),
    Update,
    Read,
}

const EVERY_MODE: [Mode; 5] = [
    Mode::Create(EVERY_CURRENT[0]),
    Mode::Create(EVERY_CURRENT[1]),
    Mode::Create(EVERY_CURRENT[2]),
    Mode::Update,
    Mode::Read,
];

impl Mode {
    fn open(self, path: &Path) -> Result<Connection, OpenError> {
        match self {
            Self::Create(current) => open_or_create(path, &MIGRATIONS, current),
            Self::Update => open_for_update(path, LATEST, &TABLES),
            Self::Read => open_read_only(path, LATEST, &TABLES),
        }
    }

    /// The step that fails when the file's version cannot be read.
    const fn reading_the_version(self) -> Step {
        match self {
            Self::Create(_) => Step::Prepare,
            Self::Update | Self::Read => Step::Check,
        }
    }
}

/// A comparable form of [`OpenError`], without the `SQLite` cause.
#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    Database(Step),
    Newer { found: i64, supported: i64 },
    NotCurrent { found: i64, required: i64 },
    MissingTable,
}

const fn refusal(error: &OpenError) -> Refusal {
    match *error {
        OpenError::Database { step, .. } => Refusal::Database(step),
        OpenError::Newer { found, supported } => Refusal::Newer { found, supported },
        OpenError::NotCurrent { found, required } => Refusal::NotCurrent { found, required },
        OpenError::MissingTable => Refusal::MissingTable,
    }
}

const fn not_current(found: i64) -> Refusal {
    Refusal::NotCurrent {
        found,
        required: LATEST,
    }
}

struct Fixture {
    directory: TempDir,
}

#[expect(clippy::unwrap_used, reason = "fixture files must be readable")]
impl Fixture {
    fn new() -> Self {
        Self {
            directory: TempDir::new().unwrap(),
        }
    }

    /// A file made with plain `SQLite`.
    fn with(sql: &str) -> Self {
        let fixture = Self::new();
        fixture.plain().execute_batch(sql).unwrap();
        fixture
    }

    /// A current file holding one shelf, then `sql` run on it.
    fn current_then(sql: &str) -> Self {
        let fixture = Self::new();
        open_or_create(&fixture.path(), &MIGRATIONS, CurrentFile::Accept)
            .unwrap()
            .execute_batch("INSERT INTO shelf VALUES (1, 'maps')")
            .unwrap();
        fixture.plain().execute_batch(sql).unwrap();
        fixture
    }

    fn path(&self) -> PathBuf {
        self.directory.path().join("library.sqlite")
    }

    fn plain(&self) -> Connection {
        Connection::open(self.path()).unwrap()
    }

    /// The name and bytes of every file here, so a journal left behind counts.
    fn contents(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut files: Vec<_> = fs::read_dir(self.directory.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .map(|path| (path.clone(), fs::read(path).unwrap()))
            .collect();
        files.sort();
        files
    }

    #[track_caller]
    fn assert_refused(&self, mode: Mode, expected: &Refusal) {
        let before = self.contents();
        let error = mode.open(&self.path()).unwrap_err();
        assert_eq!(&refusal(&error), expected, "{mode:?}");
        assert!(self.contents() == before, "{mode:?} changed a refused file");
    }
}

#[expect(clippy::unwrap_used, reason = "fixture files must be readable")]
fn version(connection: &Connection) -> i64 {
    connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap()
}

#[expect(clippy::unwrap_used, reason = "fixture files must be readable")]
fn strings(connection: &Connection, sql: &str) -> Vec<String> {
    connection
        .prepare(sql)
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn object_names(connection: &Connection) -> Vec<String> {
    strings(connection, "SELECT name FROM sqlite_master ORDER BY name")
}

#[test]
fn a_missing_or_empty_file_is_created_at_the_latest_version() {
    for current in EVERY_CURRENT {
        for exists in [false, true] {
            let fixture = Fixture::new();
            if exists {
                fs::write(fixture.path(), b"").unwrap();
            }
            let connection = open_or_create(&fixture.path(), &MIGRATIONS, current).unwrap();
            assert_eq!(version(&connection), LATEST);
            assert_eq!(object_names(&connection), ["book", "shelf"]);
        }
    }
}

#[test]
fn an_older_file_runs_only_the_migrations_it_lacks_and_keeps_its_data() {
    let fixture = Fixture::new();
    drop(open_or_create(&fixture.path(), &MIGRATIONS[..1], CurrentFile::Accept).unwrap());
    fixture
        .plain()
        .execute_batch("INSERT INTO shelf VALUES (4, 'maps')")
        .unwrap();

    let connection = open_or_create(
        &fixture.path(),
        &MIGRATIONS,
        CurrentFile::RequireTables(&TABLES),
    )
    .unwrap();

    assert_eq!(version(&connection), LATEST);
    assert_eq!(strings(&connection, "SELECT name FROM shelf"), ["maps"]);
    assert_eq!(
        strings(&connection, "SELECT title FROM book"),
        ["about maps"]
    );
}

#[test]
fn a_migration_that_fails_partway_leaves_the_file_as_it_was() {
    for current in EVERY_CURRENT {
        // An older file, which the first of two further steps changes.
        let fixture = Fixture::with("CREATE TABLE shelf (id, name); PRAGMA user_version = 1;");
        let before = fixture.contents();
        let broken = [create_shelf, create_book, fail_partway];
        let error = open_or_create(&fixture.path(), &broken, current).unwrap_err();
        assert_eq!(refusal(&error), Refusal::Database(Step::Prepare));
        assert!(fixture.contents() == before, "{current:?} left changes");

        // A new file, which stays new.
        let fixture = Fixture::new();
        let error = open_or_create(&fixture.path(), &broken, current).unwrap_err();
        assert_eq!(refusal(&error), Refusal::Database(Step::Prepare));
        assert_eq!(object_names(&fixture.plain()), Vec::<String>::new());
        assert_eq!(version(&fixture.plain()), 0);
        open_or_create(&fixture.path(), &MIGRATIONS, current).unwrap();
    }
}

#[test]
fn a_current_file_is_opened_by_every_mode_with_its_data() {
    for mode in EVERY_MODE {
        let fixture = Fixture::current_then("");
        let before = fixture.contents();
        let connection = mode.open(&fixture.path()).unwrap();
        assert_eq!(strings(&connection, "SELECT name FROM shelf"), ["maps"]);
        assert_eq!(version(&connection), LATEST);
        drop(connection);
        let rewrites = mode == Mode::Create(CurrentFile::AcceptAndRewriteVersion);
        assert_eq!(fixture.contents() != before, rewrites, "{mode:?}");
    }
}

#[test]
fn only_an_open_that_may_create_makes_a_missing_file() {
    for mode in [Mode::Update, Mode::Read] {
        Fixture::new().assert_refused(mode, &Refusal::Database(Step::Open));
    }
}

#[test]
fn update_and_read_only_never_initialise_or_migrate() {
    for mode in [Mode::Update, Mode::Read] {
        let empty = Fixture::new();
        fs::write(empty.path(), b"").unwrap();
        empty.assert_refused(mode, &not_current(0));

        let older = Fixture::new();
        drop(open_or_create(&older.path(), &MIGRATIONS[..1], CurrentFile::Accept).unwrap());
        older.assert_refused(mode, &not_current(1));
    }
}

#[test]
fn a_newer_file_is_refused_unchanged() {
    for mode in EVERY_MODE {
        for found in [LATEST + 1, i64::from(i32::MAX)] {
            Fixture::current_then(&format!("PRAGMA user_version = {found}")).assert_refused(
                mode,
                &Refusal::Newer {
                    found,
                    supported: LATEST,
                },
            );
        }
    }
}

#[test]
fn an_unrelated_file_is_refused_unchanged() {
    for mode in EVERY_MODE {
        for objects in [
            "CREATE TABLE notes (body); INSERT INTO notes VALUES ('keep me')",
            // `_` is a wildcard in LIKE, so this name could pass for SQLite's own.
            "CREATE TABLE sqliteNotes (body)",
            "CREATE VIEW only_a_view AS SELECT 1",
            // The store's own tables do not make an unversioned file its own.
            "CREATE TABLE shelf (id, name); CREATE TABLE book (title, shelf)",
        ] {
            Fixture::with(objects).assert_refused(mode, &not_current(0));
        }
        for found in [-1, i64::from(i32::MIN)] {
            let negative = format!("PRAGMA user_version = {found}");
            Fixture::with(&negative).assert_refused(mode, &not_current(found));
            Fixture::current_then(&negative).assert_refused(mode, &not_current(found));
        }
    }
}

#[test]
fn an_unversioned_file_is_never_current_even_if_asked_for() {
    let fixture = Fixture::with("CREATE TABLE notes (body)");
    for open in [open_for_update, open_read_only] {
        let error = open(&fixture.path(), 0, &["notes"]).unwrap_err();
        let expected = Refusal::NotCurrent {
            found: 0,
            required: 0,
        };
        assert_eq!(refusal(&error), expected);
    }
}

#[test]
fn a_file_that_is_not_a_database_is_refused_unchanged() {
    for mode in EVERY_MODE {
        let fixture = Fixture::new();
        fs::write(fixture.path(), "not a database\n".repeat(100)).unwrap();
        fixture.assert_refused(mode, &Refusal::Database(mode.reading_the_version()));
    }
}

#[test]
fn a_current_file_without_a_table_is_refused_unless_told_to_accept_it() {
    for mode in EVERY_MODE {
        // A view does not stand in for the table.
        for sql in [
            "DROP TABLE book",
            "DROP TABLE book; CREATE VIEW book AS SELECT 1",
        ] {
            let fixture = Fixture::current_then(sql);
            if matches!(
                mode,
                Mode::Create(CurrentFile::Accept | CurrentFile::AcceptAndRewriteVersion)
            ) {
                let connection = mode.open(&fixture.path()).unwrap();
                assert_eq!(strings(&connection, "SELECT name FROM shelf"), ["maps"]);
            } else {
                fixture.assert_refused(mode, &Refusal::MissingTable);
            }
        }
    }
}

#[test]
fn a_read_only_connection_cannot_write_and_the_others_can() {
    for mode in EVERY_MODE {
        let fixture = Fixture::current_then("");
        let connection = mode.open(&fixture.path()).unwrap();
        let written = connection.execute("INSERT INTO shelf VALUES (2, 'atlases')", []);
        assert_eq!(written.is_ok(), mode != Mode::Read, "{mode:?}");
    }
}

#[test]
fn writable_connections_enforce_foreign_keys() {
    for mode in EVERY_MODE.into_iter().filter(|mode| *mode != Mode::Read) {
        let fixture = Fixture::current_then("");
        let connection = mode.open(&fixture.path()).unwrap();
        let orphan = connection.execute("INSERT INTO book VALUES ('lost', 99)", []);
        assert!(orphan.is_err(), "{mode:?}");
    }
}

#[test]
fn errors_say_what_failed_without_the_path() {
    let fixture = Fixture::new();
    let secret = fixture.directory.path().join("secret-name");
    for mode in EVERY_MODE {
        let error = mode.open(&secret.join("file")).unwrap_err();
        assert_eq!(
            error.to_string(),
            "database failure while opening the file",
            "{mode:?}"
        );
        assert!(error.source().is_some());
    }
    let failed = |step| {
        let source = rusqlite::Error::InvalidQuery;
        OpenError::Database { step, source }.to_string()
    };
    assert_eq!(
        [Step::Configure, Step::Prepare, Step::Check].map(failed),
        [
            "database failure while configuring the file",
            "database failure while preparing the file",
            "database failure while checking the file",
        ]
    );
    let newer = OpenError::Newer {
        found: 3,
        supported: 2,
    };
    let old = OpenError::NotCurrent {
        found: 1,
        required: 2,
    };
    assert_eq!(
        [newer, old, OpenError::MissingTable].map(|error| error.to_string()),
        [
            "schema version 3 is newer than the supported version 2",
            "schema version 1 is not the current version 2",
            "a required table is missing",
        ]
    );
}

#[test]
fn a_first_open_waits_for_another_that_is_still_creating_the_file() {
    let fixture = Fixture::new();
    let path = fixture.path();
    let first = fixture.plain();
    first.execute_batch("BEGIN IMMEDIATE").unwrap();
    for migration in MIGRATIONS {
        migration(&first).unwrap();
    }
    first
        .execute_batch("INSERT INTO shelf VALUES (1, 'maps'); PRAGMA user_version = 2;")
        .unwrap();
    std::thread::scope(|scope| {
        let second = scope.spawn(|| open_or_create(&path, &MIGRATIONS, CurrentFile::Accept));
        std::thread::sleep(Duration::from_millis(300));
        assert!(!second.is_finished(), "did not wait for the writer");
        first.execute_batch("COMMIT").unwrap();
        let second = second.join().unwrap().unwrap();
        assert_eq!(strings(&second, "SELECT name FROM shelf"), ["maps"]);
    });
}

/// Opens the file as a first open would and stores one row.
fn open_and_write(path: &Path) -> Result<(), String> {
    let connection = open_or_create(path, &MIGRATIONS, CurrentFile::RequireTables(&TABLES))
        .map_err(|error| format!("{error:?}"))?;
    connection
        .execute("INSERT INTO shelf (name) VALUES ('mine')", [])
        .map(drop)
        .map_err(|error| format!("{error:?}"))
}

fn rows(fixture: &Fixture) -> usize {
    strings(&fixture.plain(), "SELECT name FROM shelf").len()
}

#[test]
fn connections_opening_a_new_file_at_once_all_succeed_and_lose_nothing() {
    const OPENERS: usize = 8;
    for round in 0..20 {
        let fixture = Fixture::new();
        let path = fixture.path();
        let barrier = Barrier::new(OPENERS);
        let outcomes: Vec<_> = std::thread::scope(|scope| {
            let openers: Vec<_> = (0..OPENERS)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        open_and_write(&path)
                    })
                })
                .collect();
            openers
                .into_iter()
                .map(|opener| opener.join().unwrap())
                .collect()
        });
        assert_eq!(outcomes, vec![Ok(()); OPENERS], "round {round}");
        assert_eq!(rows(&fixture), OPENERS, "round {round}");
    }
}

const OPENER_DIRECTORY: &str = "VERSIONED_SQLITE_TEST_OPENER_DIRECTORY";

/// One of the processes of the test below: says it is ready, waits for the
/// others, then opens the file and writes to it.
#[test]
#[ignore = "run by separate_processes_opening_a_new_file_at_once_all_succeed_and_lose_nothing"]
fn opener_process() {
    let Some(directory) = std::env::var_os(OPENER_DIRECTORY).map(PathBuf::from) else {
        return;
    };
    fs::write(directory.join(format!("ready-{}", std::process::id())), "").unwrap();
    wait_until(|| directory.join("go").exists());
    assert_eq!(open_and_write(&directory.join("library.sqlite")), Ok(()));
}

fn wait_until(done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_micros(200));
    }
}

#[test]
fn separate_processes_opening_a_new_file_at_once_all_succeed_and_lose_nothing() {
    const OPENERS: usize = 8;
    for round in 0..10 {
        let fixture = Fixture::new();
        let directory = fixture.directory.path();
        let openers: Vec<Child> = (0..OPENERS)
            .map(|_| {
                Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "opener_process", "--ignored"])
                    .env(OPENER_DIRECTORY, directory)
                    .stdout(Stdio::null())
                    .spawn()
                    .unwrap()
            })
            .collect();
        wait_until(|| fs::read_dir(directory).unwrap().count() == OPENERS);
        fs::write(directory.join("go"), "").unwrap();
        for mut opener in openers {
            assert!(opener.wait().unwrap().success(), "round {round}");
        }
        assert_eq!(rows(&fixture), OPENERS, "round {round}");
    }
}
