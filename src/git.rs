//! Git helpers and the session-start baseline snapshot.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// A `Command` that never flashes a console window on Windows.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

pub fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = command("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "core.quotepath=off"])
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Repository root by walking up to a `.git` entry; no process spawn.
pub fn find_root(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|d| d.join(".git").exists())
        .map(Path::to_path_buf)
}

pub fn root_key(root: &Path) -> String {
    let s = root.to_string_lossy().replace('\\', "/");
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s
    }
}

/// Cheap change detector for untracked files: size + mtime.
pub fn stamp(p: &Path) -> Option<String> {
    let m = std::fs::metadata(p).ok()?;
    let t = m
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some(format!("{}-{t}", m.len()))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Baseline {
    /// Commit holding the working tree at session start (`git stash create`, else HEAD).
    pub commit: String,
    pub head: String,
    /// Untracked files present at session start; they are the user's, not the agent's.
    pub untracked: BTreeSet<String>,
}

pub fn snapshot(root: &Path) -> Baseline {
    let head = git(root, &["rev-parse", "--verify", "-q", "HEAD"])
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    // shortcut: the stash commit is unreferenced, so `git gc` may prune it after ~2 weeks; fine for a session.
    let stash = git(root, &["stash", "create"])
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let commit = if !stash.is_empty() {
        stash
    } else if !head.is_empty() {
        head.clone()
    } else {
        EMPTY_TREE.to_string()
    };
    let untracked = git(root, &["ls-files", "--others", "--exclude-standard", "-z"])
        .unwrap_or_default()
        .split('\0')
        .filter(|p| !p.is_empty())
        .take(20_000)
        .map(str::to_string)
        .collect();
    Baseline {
        commit,
        head,
        untracked,
    }
}

#[derive(Debug, Default)]
pub struct Status {
    pub head: String,
    pub dirty: bool,
    pub untracked: Vec<String>,
}

pub fn status(root: &Path) -> Option<Status> {
    let s = git(
        root,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--untracked-files=all",
        ],
    )?;
    let mut st = Status::default();
    let mut skip = false;
    for e in s.split('\0') {
        if std::mem::take(&mut skip) || e.is_empty() {
            continue;
        }
        if let Some(oid) = e.strip_prefix("# branch.oid ") {
            st.head = if oid == "(initial)" {
                String::new()
            } else {
                oid.to_string()
            };
        } else if e.starts_with('#') {
            continue;
        } else if let Some(p) = e.strip_prefix("? ") {
            st.untracked.push(p.to_string());
        } else {
            st.dirty = true;
            skip = e.starts_with("2 "); // renames carry the original path as the next entry
        }
    }
    Some(st)
}

/// `git diff --name-status -z` against `base`: (status letter, path).
pub fn changed_since(root: &Path, base: &str) -> Vec<(char, String)> {
    let s = git(
        root,
        &["diff", base, "-M", "--name-status", "-z", "--no-ext-diff"],
    )
    .unwrap_or_default();
    let mut out = Vec::new();
    let mut it = s.split('\0').filter(|e| !e.is_empty());
    while let Some(code) = it.next() {
        let c = code.chars().next().unwrap_or('M');
        if c == 'R' || c == 'C' {
            it.next();
        }
        if let Some(p) = it.next() {
            out.push((c, p.to_string()));
        }
    }
    out
}
