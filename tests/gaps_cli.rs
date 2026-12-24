//! The `gaps` commands through the built binary: triage reports a client
//! recorded, with synthetic reports and a throwaway file.

use std::path::PathBuf;
use std::process::{Command, Output};

use jiff::Timestamp;
use osrs_mcp::gaps::{GapReport, GapStore, MissingCapability, RetrievalProblem};
use tempfile::TempDir;

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_osrs-mcp"))
        .args(args)
        .env_remove("OSRS_MCP_GAP_REPORTS")
        .output()
        .expect("binary runs")
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

/// A report file with a capability gap reported twice and a retrieval problem
/// reported once.
fn seeded() -> (TempDir, PathBuf) {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("gaps.sqlite");
    let mut store = GapStore::open(&path).unwrap();
    let capability = GapReport::MissingCapability(
        MissingCapability::new(
            "screen alchs for a 100-item batch",
            ["item_price"],
            "screen candidates by price and volume",
        )
        .unwrap(),
    );
    let retrieval = GapReport::RetrievalProblem(
        RetrievalProblem::new("fairy ring code", "Fairy rings", Some("Codes")).unwrap(),
    );
    let at = |seconds| Timestamp::from_second(seconds).unwrap();
    store.record(&capability, at(100)).unwrap();
    store.record(&retrieval, at(150)).unwrap();
    store.record(&capability, at(200)).unwrap();
    (directory, path)
}

#[test]
fn list_shows_open_reports_most_reported_first() {
    let (_directory, path) = seeded();
    let output = run(&["gaps", "list", "--reports", path.to_str().unwrap()]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.starts_with("2 gap reports, most reported first\n"));
    let capability = text.find("missing capability, reported 2 times").unwrap();
    let retrieval = text.find("retrieval problem, reported 1 time").unwrap();
    assert!(capability < retrieval);
    assert!(text.contains("needed: screen candidates by price and volume"));
    assert!(text.contains("page: Fairy rings"));
}

#[test]
fn the_file_can_come_from_the_environment() {
    let (_directory, path) = seeded();
    let output = Command::new(env!("CARGO_BIN_EXE_osrs-mcp"))
        .args(["gaps", "list"])
        .env("OSRS_MCP_GAP_REPORTS", &path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).contains("2 gap reports"));
}

#[test]
fn dismissing_removes_a_report_from_the_default_list_and_all_shows_it_again() {
    let (_directory, path) = seeded();
    let file = path.to_str().unwrap();
    let dismissed = run(&["gaps", "dismiss", "1", "--reports", file]);
    assert!(dismissed.status.success(), "{}", stderr(&dismissed));
    assert_eq!(stdout(&dismissed), "Dismissed #1\n");

    let open = stdout(&run(&["gaps", "list", "--reports", file]));
    assert!(open.starts_with("1 gap report, most reported first\n"));
    assert!(!open.contains("missing capability"));

    let all = stdout(&run(&["gaps", "list", "--all", "--reports", file]));
    assert!(all.starts_with("2 gap reports"));
    assert!(all.contains("(dismissed)"));
}

#[test]
fn dismissing_an_unknown_id_fails_and_changes_nothing() {
    let (_directory, path) = seeded();
    let file = path.to_str().unwrap();
    let output = run(&["gaps", "dismiss", "1", "99", "--reports", file]);
    assert!(!output.status.success());
    assert_eq!(stderr(&output), "osrs-mcp: no gap report has id 99\n");
    assert!(stdout(&run(&["gaps", "list", "--reports", file])).starts_with("2 gap reports"));
}

#[test]
fn a_missing_file_is_reported_and_not_created() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("absent.sqlite");
    for args in [["gaps", "list"], ["gaps", "dismiss"]] {
        let mut full = args.to_vec();
        if args[1] == "dismiss" {
            full.push("1");
        }
        full.extend(["--reports", path.to_str().unwrap()]);
        let output = run(&full);
        assert!(!output.status.success());
        assert!(stderr(&output).contains("does not exist"), "{args:?}");
    }
    assert!(!path.exists());
}

#[test]
fn an_empty_file_lists_no_reports() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("gaps.sqlite");
    drop(GapStore::open(&path).unwrap());
    let output = run(&["gaps", "list", "--reports", path.to_str().unwrap()]);
    assert!(output.status.success());
    assert_eq!(stdout(&output), "No gap reports.\n");
}

#[test]
fn listing_never_changes_the_file() {
    let (_directory, path) = seeded();
    let before = std::fs::read(&path).unwrap();
    let output = run(&["gaps", "list", "--all", "--reports", path.to_str().unwrap()]);
    assert!(output.status.success());
    assert_eq!(std::fs::read(&path).unwrap(), before);
}
