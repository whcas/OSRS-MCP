//! Exercise the real build script in a tiny offline crate so changes to Git
//! state can be tested without modifying the developer's checkout.

use std::fs;
use std::path::Path;
use std::process::Command;

fn run(root: &Path, command: &str, args: &[&str]) -> String {
    let mut process = Command::new(command);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            process.env_remove(key);
        }
    }
    let output = process
        .current_dir(root)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", root.join("no-global-config"))
        .env("CARGO_TARGET_DIR", root.join("target"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{command} {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn fixture(root: &Path) {
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='build-probe'\nversion='0.1.0'\nedition='2024'\n",
    )
    .unwrap();
    fs::write(root.join("build.rs"), include_str!("../build.rs")).unwrap();
    fs::write(
        root.join("src/main.rs"),
        r#"fn main() { println!("{}:{}", env!("OSRS_BUILD_COMMIT"), env!("OSRS_BUILD_DIRTY")); }"#,
    )
    .unwrap();
}

fn probe(root: &Path) -> String {
    run(root, env!("CARGO"), &["run", "--offline", "--quiet"])
}

fn commit(root: &Path) -> String {
    run(
        root,
        "git",
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=test@example.com",
            "commit",
            "--allow-empty",
            "-qm",
            "fixture",
        ],
    );
    run(root, "git", &["rev-parse", "HEAD"])
}

#[test]
fn incremental_builds_track_commits_and_staged_and_unstaged_edits() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fixture(root);
    let file = root.join("note");
    fs::write(&file, "original").unwrap();
    run(root, "git", &["init", "--quiet"]);
    run(root, "git", &["add", "."]);
    let first = commit(root);
    assert_eq!(probe(root), format!("{first}:false"));
    fs::write(&file, "edited").unwrap();
    assert_eq!(probe(root), format!("{first}:true"));
    fs::write(&file, "original").unwrap();
    assert_eq!(probe(root), format!("{first}:false"));
    fs::write(&file, "staged").unwrap();
    run(root, "git", &["add", "note"]);
    assert_eq!(probe(root), format!("{first}:true"));
    let second = commit(root);
    assert_eq!(probe(root), format!("{second}:false"));
}

#[test]
fn archive_inside_another_checkout_has_no_git_identity() {
    let temp = tempfile::tempdir().unwrap();
    let parent = temp.path();
    run(parent, "git", &["init", "--quiet"]);
    fs::write(parent.join("other"), "unrelated").unwrap();
    run(parent, "git", &["add", "other"]);
    commit(parent);
    let archive = parent.join("archive");
    fixture(&archive);
    assert_eq!(probe(&archive), ":");
}

#[test]
fn a_linked_worktree_tracks_its_own_branch_even_for_empty_commits() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fixture(root);
    run(root, "git", &["init", "--quiet"]);
    run(root, "git", &["add", "."]);
    let first = commit(root);
    run(root, "git", &["worktree", "add", "-b", "linked", "linked"]);
    let linked = root.join("linked");
    assert_eq!(probe(&linked), format!("{first}:false"));
    let second = commit(&linked);
    assert_ne!(first, second);
    assert_eq!(probe(&linked), format!("{second}:false"));
}
