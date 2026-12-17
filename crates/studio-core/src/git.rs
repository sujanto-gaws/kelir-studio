//! What git says about the app's files. Everything here is optional: outside a
//! repository, or without git, the answer is `None`.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A file that differs from the last commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Modified,
    Added,
    Untracked,
    Deleted,
}

impl Change {
    pub fn name(self) -> &'static str {
        match self {
            Change::Modified => "modified",
            Change::Added => "added",
            Change::Untracked => "untracked",
            Change::Deleted => "deleted",
        }
    }
}

/// The current branch; empty when none is checked out.
pub fn branch(root: &Path) -> Option<String> {
    run(root, &["branch", "--show-current"], "").map(|s| s.trim().to_string())
}

/// The repository's own folder, `.git` unless it is a linked worktree.
pub fn dir(root: &Path) -> Option<PathBuf> {
    run(root, &["rev-parse", "--absolute-git-dir"], "")
        .map(|s| PathBuf::from(s.trim_end_matches(['\n', '\r'])))
}

/// The app's changed files, by their path in the app.
pub fn changes(root: &Path) -> Option<BTreeMap<String, Change>> {
    // Paths are given from the repository's root, wherever the app is in it.
    let prefix = run(root, &["rev-parse", "--show-prefix"], "")?;
    let prefix = prefix.trim_end_matches(['\n', '\r']);
    let status = run(
        root,
        &[
            "--no-optional-locks",
            // A repository can name a program to run here.
            "-c",
            "core.fsmonitor=false",
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "--untracked-files=all",
            "--",
            ".",
        ],
        "",
    )?;
    Some(
        status
            .split('\0')
            .filter_map(|entry| {
                let (code, path) = entry.split_at_checked(3)?;
                let change = match &code[..2] {
                    "??" => Change::Untracked,
                    c if c.contains('D') => Change::Deleted,
                    c if c.starts_with('A') => Change::Added,
                    _ => Change::Modified,
                };
                Some((path.strip_prefix(prefix)?.to_string(), change))
            })
            .collect(),
    )
}

/// Runs git in `root` and returns what it printed, or `None` when it failed.
pub(crate) fn run(root: &Path, args: &[&str], input: &str) -> Option<String> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let input = input.to_string();
    // Written beside the reading, so neither side waits on a full pipe.
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let out = child.wait_with_output().ok()?;
    let _ = writer.join();
    out.status
        .success()
        .then(|| String::from_utf8(out.stdout).ok())?
}
