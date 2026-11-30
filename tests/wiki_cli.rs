//! End-to-end check of the `wiki` commands through the built binary, using a
//! small synthetic export written to a temporary directory. It needs no
//! network, no real Wiki content and no local data.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

const NAMESPACE: &str = "http://www.mediawiki.org/xml/export-0.11/";
const DATABASE_ENV: &str = "OSRS_MCP_WIKI_DB";

/// One synthetic page: id, title, revision, redirect target and text.
struct Page(u64, &'static str, u64, Option<&'static str>, &'static str);

fn export_xml(pages: &[Page]) -> String {
    let mut body = String::new();
    for Page(id, title, revision, redirect, text) in pages {
        let redirect = redirect.map_or_else(String::new, |target| {
            format!("<redirect title=\"{target}\" />")
        });
        let _ = write!(
            body,
            "<page><title>{title}</title><ns>0</ns><id>{id}</id>{redirect}<revision>\
             <id>{revision}</id><timestamp>2026-03-04T05:06:07Z</timestamp>\
             <model>wikitext</model><format>text/x-wiki</format>\
             <text bytes=\"{}\" xml:space=\"preserve\">{text}</text></revision></page>",
            text.len()
        );
    }
    format!(
        "<mediawiki xmlns=\"{NAMESPACE}\" version=\"0.11\" xml:lang=\"en\">\
         <siteinfo><sitename>Example Wiki</sitename><dbname>examplewiki</dbname>\
         <base>https://wiki.example/w/Main_Page</base><generator>MediaWiki 1.45.3</generator>\
         <case>first-letter</case><namespaces><namespace key=\"0\" case=\"first-letter\" />\
         </namespaces></siteinfo>{body}</mediawiki>"
    )
}

struct Workspace {
    directory: TempDir,
}

impl Workspace {
    fn new() -> Self {
        Self {
            directory: TempDir::new().expect("temporary directory"),
        }
    }

    fn database(&self) -> PathBuf {
        self.directory.path().join("wiki.sqlite")
    }

    fn export(&self, name: &str, pages: &[Page]) -> PathBuf {
        let path = self.directory.path().join(name);
        fs::write(&path, export_xml(pages)).expect("write export");
        path
    }

    fn run(args: &[&str]) -> Run {
        let output = Command::new(env!("CARGO_BIN_EXE_osrs-mcp"))
            .args(args)
            .env_remove(DATABASE_ENV)
            .output()
            .expect("binary should start");
        Run::new(output)
    }

    fn run_with_db(&self, args: &[&str]) -> Run {
        let database = self.database();
        let mut all = args.to_vec();
        all.extend(["--db", database.to_str().expect("UTF-8 path")]);
        Self::run(&all)
    }

    fn import(&self, path: &Path) -> Run {
        self.run_with_db(&["wiki", "import", path.to_str().expect("UTF-8 path")])
    }
}

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Run {
    fn new(output: Output) -> Self {
        Self {
            code: output.status.code(),
            stdout: String::from_utf8(output.stdout).expect("stdout is UTF-8"),
            stderr: String::from_utf8(output.stderr).expect("stderr is UTF-8"),
        }
    }
}

fn first_export(workspace: &Workspace) -> PathBuf {
    workspace.export(
        "first.xml",
        &[
            Page(1, "Axe", 10, None, "== Uses ==\nChops trees and logs."),
            Page(2, "Hatchet", 20, Some("Axe"), "#REDIRECT [[Axe]]"),
            Page(
                3,
                "Dangling",
                30,
                Some("Gone page"),
                "#REDIRECT [[Gone page]]",
            ),
        ],
    )
}

#[test]
fn import_search_and_page_work_end_to_end_on_a_synthetic_export() {
    let workspace = Workspace::new();
    let export = first_export(&workspace);

    let imported = workspace.import(&export);
    assert_eq!(imported.code, Some(0), "stderr: {}", imported.stderr);
    assert!(imported.stdout.contains("Imported pages from Example Wiki"));
    assert!(imported.stdout.contains("3 pages, 2 of them redirects"));
    assert!(
        imported
            .stdout
            .contains("Stored: 3 added, 0 replaced, 0 unchanged")
    );
    assert!(workspace.database().is_file());

    let again = workspace.import(&export);
    assert_eq!(again.code, Some(0));
    assert!(
        again
            .stdout
            .contains("Stored: 0 added, 0 replaced, 3 unchanged")
    );

    let found = workspace.run_with_db(&["wiki", "search", "trees", "logs"]);
    assert_eq!(found.code, Some(0), "stderr: {}", found.stderr);
    assert!(found.stdout.contains("1. Axe > Uses"), "{}", found.stdout);
    assert!(
        found.stdout.contains("page 1, revision 10"),
        "{}",
        found.stdout
    );
    assert!(found.stdout.contains("Chops trees and logs."));

    let none = workspace.run_with_db(&["wiki", "search", "trees", "absentword"]);
    assert_eq!(none.code, Some(0));
    assert_eq!(none.stdout, "No matches.\n");

    let direct = workspace.run_with_db(&["wiki", "page", "axe"]);
    assert_eq!(direct.code, Some(0), "stderr: {}", direct.stderr);
    assert!(
        direct.stdout.starts_with("Axe\npage 1, revision 10"),
        "{}",
        direct.stdout
    );

    let redirected = workspace.run_with_db(&["wiki", "page", "Hatchet"]);
    assert_eq!(redirected.code, Some(0));
    assert!(
        redirected
            .stdout
            .starts_with("Axe (redirected from Hatchet)\n"),
        "{}",
        redirected.stdout
    );
    assert!(redirected.stdout.contains("Chops trees and logs."));
}

#[test]
fn a_title_that_does_not_lead_to_a_page_fails_with_a_specific_message() {
    let workspace = Workspace::new();
    workspace.import(&first_export(&workspace));

    let unknown = workspace.run_with_db(&["wiki", "page", "Nothing here"]);
    assert_eq!(unknown.code, Some(1));
    assert_eq!(unknown.stdout, "");
    assert!(
        unknown.stderr.contains("No page has that title."),
        "{}",
        unknown.stderr
    );

    let dangling = workspace.run_with_db(&["wiki", "page", "Dangling"]);
    assert_eq!(dangling.code, Some(1));
    assert_eq!(dangling.stdout, "");
    assert!(
        dangling
            .stderr
            .contains("\"Gone page\", which is not in the database"),
        "{}",
        dangling.stderr
    );
}

#[test]
fn a_stale_revision_fails_the_whole_import_and_leaves_the_database_as_it_was() {
    let workspace = Workspace::new();
    workspace.import(&first_export(&workspace));
    let stale = workspace.export(
        "stale.xml",
        &[
            Page(4, "Pick", 40, None, "Mines rocks."),
            Page(1, "Axe", 5, None, "Older text."),
        ],
    );

    let failed = workspace.import(&stale);
    assert_eq!(failed.code, Some(1));
    assert_eq!(failed.stdout, "");
    assert!(
        failed.stderr.contains("newer than offered revision"),
        "{}",
        failed.stderr
    );
    assert!(
        !failed.stderr.contains("Axe"),
        "no title in errors: {}",
        failed.stderr
    );

    let rocks = workspace.run_with_db(&["wiki", "search", "rocks"]);
    assert_eq!(
        rocks.stdout, "No matches.\n",
        "the first page of the failed file was kept"
    );
    let page = workspace.run_with_db(&["wiki", "page", "Axe"]);
    assert!(page.stdout.contains("Chops trees and logs."));
}

#[test]
fn an_updated_export_replaces_the_page_and_search_follows() {
    let workspace = Workspace::new();
    workspace.import(&first_export(&workspace));
    let newer = workspace.export(
        "newer.xml",
        &[Page(1, "Axe", 11, None, "Now it fells timber.")],
    );

    let updated = workspace.import(&newer);
    assert_eq!(updated.code, Some(0), "stderr: {}", updated.stderr);
    assert!(
        updated
            .stdout
            .contains("Stored: 0 added, 1 replaced, 0 unchanged")
    );

    let old = workspace.run_with_db(&["wiki", "search", "trees"]);
    assert_eq!(old.stdout, "No matches.\n");
    let new = workspace.run_with_db(&["wiki", "search", "timber"]);
    assert!(new.stdout.contains("revision 11"), "{}", new.stdout);
}

#[test]
fn reading_commands_never_create_a_missing_database() {
    let workspace = Workspace::new();
    for args in [["wiki", "search", "trees"], ["wiki", "page", "Axe"]] {
        let run = workspace.run_with_db(&args);
        assert_eq!(run.code, Some(1));
        assert!(
            run.stderr.contains("database file does not exist"),
            "{}",
            run.stderr
        );
    }
    assert!(!workspace.database().exists());
}

#[test]
fn a_bad_export_file_fails_cleanly_without_creating_a_database() {
    let workspace = Workspace::new();
    let missing = workspace.directory.path().join("absent.xml");
    let run = workspace.import(&missing);
    assert_eq!(run.code, Some(1));
    assert!(
        run.stderr.contains("export file could not be opened"),
        "{}",
        run.stderr
    );

    let garbage = workspace.directory.path().join("garbage.xml");
    fs::write(&garbage, "not xml at all").expect("write file");
    let run = workspace.import(&garbage);
    assert_eq!(run.code, Some(1));
    assert!(run.stderr.contains("could not be read"), "{}", run.stderr);
    assert!(!workspace.database().exists());
}

#[test]
fn the_database_can_come_from_the_environment_instead_of_a_flag() {
    let workspace = Workspace::new();
    let export = first_export(&workspace);
    let output = Command::new(env!("CARGO_BIN_EXE_osrs-mcp"))
        .args(["wiki", "import", export.to_str().expect("UTF-8 path")])
        .env(DATABASE_ENV, workspace.database())
        .output()
        .expect("binary should start");
    assert_eq!(output.status.code(), Some(0));
    assert!(workspace.database().is_file());
}

#[test]
fn missing_or_invalid_arguments_are_usage_errors_on_stderr_only() {
    for args in [
        &["wiki", "search", "--db", "x.sqlite"][..],
        &["wiki", "search", "word", "--db", "x.sqlite", "--limit", "0"][..],
        &["wiki", "page", "Axe"][..],
        &["wiki", "frobnicate"][..],
    ] {
        let run = Workspace::run(args);
        assert_eq!(run.code, Some(2), "{args:?}: {}", run.stderr);
        assert_eq!(run.stdout, "", "{args:?}");
        assert!(!run.stderr.is_empty(), "{args:?}");
    }
}

#[test]
fn querying_an_existing_empty_file_fails_and_leaves_it_unchanged() {
    let workspace = Workspace::new();
    fs::write(workspace.database(), b"").expect("write file");
    for args in [["wiki", "search", "trees"], ["wiki", "page", "Axe"]] {
        let run = workspace.run_with_db(&args);
        assert_eq!(run.code, Some(1), "{args:?}: {}", run.stderr);
        assert_eq!(run.stdout, "", "{args:?}");
        assert!(
            run.stderr.contains("not the current version"),
            "{}",
            run.stderr
        );
        assert_eq!(
            fs::metadata(workspace.database())
                .expect("file remains")
                .len(),
            0,
            "{args:?} must not initialise the file"
        );
    }
    let entries: Vec<_> = fs::read_dir(workspace.directory.path())
        .expect("list directory")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(
        entries,
        ["wiki.sqlite"],
        "no journal or other file appeared"
    );
}

const EVAL_WORKSHOP: &str =
    "== Tools ==\nHammers and saws live here.\n== Supplies ==\nNails, screws and glue.";
const EVAL_GARDEN: &str = "== Planting ==\nSeeds go in the soil in spring.";

fn eval_dataset() -> String {
    let page = |title: &str, sections: &[&str]| {
        serde_json::json!({
            "title": title, "requested_as": [], "oldid": null, "last_modified": null,
            "revision_basis": "not_observed", "headings_complete": true,
            "observed_sections": sections, "note": null
        })
    };
    let query = |id: &str, text: &str, judgements: &serde_json::Value| {
        serde_json::json!({
            "id": id, "category": "lookup", "mode": "mode_independent", "query": text,
            "intent": "Exercise the evaluation command", "references": "verified",
            "relevance": "provisional", "tags": [], "judgements": judgements,
            "notes": "Synthetic independent judgements"
        })
    };
    serde_json::json!({
        "format_version": 1,
        "dataset_id": "synthetic-cli",
        "dataset_version": "1.0.0",
        "created": "2026-01-01",
        "source": {
            "site": "https://workshop.example", "observed_on": "2026-01-01",
            "method": "original fixture", "licence_note": "synthetic records"
        },
        "modes": {"mode_independent": "Independent"},
        "grades": {"1": "Supporting", "2": "Essential"},
        "pages": [
            page("Workshop", &["Tools", "Supplies"]),
            page("Garden", &["Planting"]),
            page("Orchard", &["Overview"]),
        ],
        "queries": [
            query("q001", "hammers saws", &serde_json::json!([
                {"page": "Workshop", "section": "Tools", "grade": 2}
            ])),
            query("q002", "seeds spring", &serde_json::json!([
                {"page": "Garden", "section": "Planting", "grade": 2},
                {"page": "Orchard", "section": null, "grade": 2}
            ])),
        ],
        "retired_query_ids": []
    })
    .to_string()
}

fn eval_workspace() -> (Workspace, PathBuf) {
    let workspace = Workspace::new();
    let export = workspace.export(
        "eval.xml",
        &[
            Page(1, "Workshop", 7, None, EVAL_WORKSHOP),
            Page(2, "Garden", 3, None, EVAL_GARDEN),
        ],
    );
    assert_eq!(workspace.import(&export).code, Some(0));
    let dataset = workspace.directory.path().join("dataset.json");
    fs::write(&dataset, eval_dataset()).expect("write dataset");
    (workspace, dataset)
}

#[test]
fn eval_scores_a_synthetic_dataset_and_lists_the_pages_to_request() {
    let (workspace, dataset) = eval_workspace();
    let dataset = dataset.to_str().expect("UTF-8 path");
    let args = [
        "wiki",
        "eval",
        "--dataset",
        dataset,
        "--corpus-kind",
        "synthetic",
    ];

    let report = workspace.run_with_db(&args);
    assert_eq!(report.code, Some(0), "stderr: {}", report.stderr);
    assert!(
        report.stdout.starts_with(
            "Retrieval evaluation: synthetic-cli 1.0.0\nCorpus: synthetic, source Example Wiki"
        ),
        "{}",
        report.stdout
    );
    assert!(
        report.stdout.contains("Provisional, overall: 2 queries"),
        "{}",
        report.stdout
    );
    assert!(
        report
            .stdout
            .contains("Essential targets available: 2 of 3 (page missing 1,"),
        "{}",
        report.stdout
    );
    assert!(report.stdout.contains("q001 1 hits;"), "{}", report.stdout);
    assert_eq!(report.stderr, "");

    let mut titles = args.to_vec();
    titles.push("--missing-titles");
    let missing = workspace.run_with_db(&titles);
    assert_eq!(missing.code, Some(0), "stderr: {}", missing.stderr);
    assert_eq!(missing.stdout, "Orchard\n");
}

#[test]
fn eval_never_changes_the_database() {
    let (workspace, dataset) = eval_workspace();
    let before = fs::read(workspace.database()).expect("read database");
    let run = workspace.run_with_db(&[
        "wiki",
        "eval",
        "--dataset",
        dataset.to_str().expect("UTF-8 path"),
        "--corpus-kind",
        "real",
    ]);
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert!(run.stdout.contains("Corpus: real,"), "{}", run.stdout);
    assert_eq!(
        fs::read(workspace.database()).expect("read database"),
        before
    );
}

#[test]
fn eval_failures_and_usage_errors_are_reported_on_stderr() {
    let (workspace, dataset) = eval_workspace();
    let dataset = dataset.to_str().expect("UTF-8 path");

    for (args, code) in [
        (vec!["wiki", "eval", "--dataset", dataset], 2),
        (vec!["wiki", "eval", "--corpus-kind", "real"], 2),
        (
            vec![
                "wiki",
                "eval",
                "--dataset",
                dataset,
                "--corpus-kind",
                "real",
                "--k",
                "0",
            ],
            2,
        ),
        (
            vec![
                "wiki",
                "eval",
                "--dataset",
                dataset,
                "--corpus-kind",
                "real",
                "--k",
                "51",
            ],
            2,
        ),
    ] {
        let run = workspace.run_with_db(&args);
        assert_eq!(run.code, Some(code), "{args:?}: {}", run.stderr);
        assert_eq!(run.stdout, "", "{args:?}");
        assert!(!run.stderr.is_empty(), "{args:?}");
    }

    let missing = workspace.directory.path().join("absent.json");
    let run = workspace.run_with_db(&[
        "wiki",
        "eval",
        "--dataset",
        missing.to_str().expect("UTF-8 path"),
        "--corpus-kind",
        "real",
    ]);
    assert_eq!(run.code, Some(1));
    assert_eq!(run.stdout, "");
    assert!(
        run.stderr.contains("dataset file could not be read"),
        "{}",
        run.stderr
    );
}

#[test]
fn eval_on_an_empty_database_file_fails_and_leaves_it_unchanged() {
    let workspace = Workspace::new();
    let dataset = workspace.directory.path().join("dataset.json");
    fs::write(&dataset, eval_dataset()).expect("write dataset");
    fs::write(workspace.database(), b"").expect("write file");
    let run = workspace.run_with_db(&[
        "wiki",
        "eval",
        "--dataset",
        dataset.to_str().expect("UTF-8 path"),
        "--corpus-kind",
        "real",
    ]);
    assert_eq!(run.code, Some(1));
    assert!(
        run.stderr.contains("not the current version"),
        "{}",
        run.stderr
    );
    assert_eq!(
        fs::metadata(workspace.database())
            .expect("file remains")
            .len(),
        0
    );
}
