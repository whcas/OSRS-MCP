//! Capture local Git identity for `server_info` without requiring Git to build.

use std::io::{self, Write};
use std::path::Path;
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        // A source archive can itself be unpacked inside an unrelated checkout.
        .args(["--git-dir=.git", "--work-tree=.", "--no-optional-locks"])
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

fn watch(path: &str) -> io::Result<()> {
    // Never allow a filename to inject another Cargo instruction.
    if !path.contains(['\n', '\r']) {
        writeln!(io::stdout(), "cargo::rerun-if-changed={path}")?;
    }
    Ok(())
}

fn watch_checkout() -> io::Result<()> {
    // Git resolves the separate HEAD and common branch refs of a linked worktree.
    let mut paths = vec!["rev-parse", "--git-path", "HEAD", "--git-path", "index"];
    let branch = git(&["symbolic-ref", "-q", "HEAD"]);
    if let Some(name) = &branch {
        paths.extend(["--git-path", name.trim()]);
    }
    if let Some(files) = git(&paths) {
        for path in files.lines() {
            watch(path)?;
        }
    }
    // The index alone doesn't change when editing or reverting an unstaged file.
    if let Some(files) = git(&["ls-files", "-z"]) {
        for path in files.split_terminator('\0') {
            watch(path)?;
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    watch("build.rs")?;
    if Path::new(".git").exists() {
        watch_checkout()?;
    }
    let commit = git(&["rev-parse", "--verify", "HEAD"]);
    let sha = commit.as_deref().map(str::trim).filter(|value| {
        matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit())
    });
    let dirty = sha
        .and_then(|_| git(&["status", "--porcelain", "--untracked-files=no"]))
        .map_or(
            "",
            |changes| if changes.is_empty() { "false" } else { "true" },
        );
    writeln!(
        io::stdout(),
        "cargo::rustc-env=OSRS_BUILD_COMMIT={}",
        sha.unwrap_or_default()
    )?;
    writeln!(io::stdout(), "cargo::rustc-env=OSRS_BUILD_DIRTY={dirty}")
}
