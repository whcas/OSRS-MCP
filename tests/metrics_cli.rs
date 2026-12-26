//! Exercise the CLI with a throwaway Unix home, independent of the working directory.
#![cfg(unix)]

use std::process::{Command, Output};
use std::time::{Duration, SystemTime};

use osrs_mcp::metrics::{Outcome, record};
use tempfile::TempDir;

fn run(home: &TempDir, args: &[&str]) -> Output {
    let cwd = TempDir::new().unwrap();
    Command::new(env!("CARGO_BIN_EXE_osrs-mcp"))
        .current_dir(cwd.path())
        .env("HOME", home.path())
        .arg("metrics")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn missing_history_stays_missing() {
    let home = TempDir::new().unwrap();
    let report = run(&home, &["summary"]);
    assert!(report.status.success());
    assert_eq!(report.stdout, b"No tool calls recorded in the last 30d.\n");
    assert!(run(&home, &["clear"]).status.success());
    assert!(!home.path().join(".osrs-mcp").exists());
}

#[test]
fn summary_and_clear_share_history_across_working_directories() {
    let home = TempDir::new().unwrap();
    let path = home.path().join(".osrs-mcp/metrics.sqlite3");
    let at = SystemTime::now() - Duration::from_secs(60);
    for (tool, outcome, elapsed_ms, bytes) in [
        ("wiki_page", Outcome::ToolError, 2, Some(20)),
        ("wiki_page", Outcome::Success, 5, Some(55)),
        ("unknown", Outcome::ProtocolError, 1, None),
    ] {
        record(
            &path,
            at,
            tool,
            outcome,
            Duration::from_millis(elapsed_ms),
            bytes,
        )
        .unwrap();
    }

    let report = run(&home, &["summary", "--since", "7d"]);
    assert!(report.status.success());
    assert!(report.stderr.is_empty());
    let text = String::from_utf8(report.stdout).unwrap();
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("Tool usage over the last 7d"));
    assert!(lines.next().unwrap().contains("Mean bytes"));
    let rows: Vec<_> = lines
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        .collect();
    assert_eq!(
        rows[0],
        ["unknown", "1", "0", "0", "1", "1.000", "1.000", "-"]
    );
    assert_eq!(
        rows[1],
        ["wiki_page", "2", "1", "1", "0", "3.500", "5.000", "37.5"]
    );

    assert!(run(&home, &["clear"]).status.success());
    assert_eq!(
        run(&home, &["summary"]).stdout,
        b"No tool calls recorded in the last 30d.\n"
    );
}

#[test]
fn inaccessible_history_is_an_error_without_exposing_paths_or_contents() {
    let home = TempDir::new().unwrap();
    let directory = home.path().join(".osrs-mcp");
    std::fs::create_dir(&directory).unwrap();
    let path = directory.join("metrics.sqlite3");
    std::fs::write(&path, "synthetic-private-content").unwrap();
    for action in ["summary", "clear"] {
        let result = run(&home, &[action]);
        assert_eq!(result.status.code(), Some(1));
        assert!(result.stdout.is_empty());
        let diagnostic = String::from_utf8(result.stderr).unwrap();
        assert!(!diagnostic.contains("synthetic-private-content"));
        assert!(!diagnostic.contains(home.path().to_str().unwrap()));
    }
    assert_eq!(std::fs::read(path).unwrap(), b"synthetic-private-content");
}
