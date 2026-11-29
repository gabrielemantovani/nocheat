//! Per-session state in `<temp>/nocheat/<session>.json`: baselines, block counts, passed runs.

use crate::git::Baseline;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::LazyLock;

pub const MAX_BLOCKS: u64 = 2;

static DIGITS: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\d+").unwrap());

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub baselines: BTreeMap<String, Baseline>,
    #[serde(default)]
    pub blocks: BTreeMap<String, u64>,
    /// Repo key -> fingerprint of the change set whose build/test run last passed.
    #[serde(default)]
    pub passed: BTreeMap<String, String>,
    #[serde(skip)]
    path: PathBuf,
}

pub fn sanitize(session: &str) -> String {
    let s: String = session
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(100)
        .collect();
    if s.is_empty() {
        "default-session".into()
    } else {
        s
    }
}

pub fn sha256(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}

impl State {
    pub fn load(session: &str) -> State {
        let path = crate::protocol::state_dir().join(format!("{}.json", sanitize(session)));
        let mut st: State = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        st.path = path;
        st
    }

    pub fn save(&self) -> std::io::Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&self.path, serde_json::to_string(self)?)
    }

    /// Increments and returns how many times this report has blocked in this session.
    /// Digits are normalised so timings and line numbers do not reset the counter.
    pub fn bump(&mut self, report: &str) -> u64 {
        let key = sha256(&DIGITS.replace_all(report, "#"));
        let n = self.blocks.entry(key).or_insert(0);
        *n += 1;
        *n
    }

    /// The baseline for this repo, snapshotting it now if the session has none yet.
    /// Returns (baseline, created_now).
    pub fn baseline(&mut self, root: &std::path::Path) -> (Baseline, bool) {
        let key = crate::git::root_key(root);
        if let Some(b) = self.baselines.get(&key) {
            return (b.clone(), false);
        }
        let b = crate::git::snapshot(root);
        self.baselines.insert(key, b.clone());
        (b, true)
    }
}

/// Deletes session files older than a week.
pub fn prune_old() {
    let Ok(dir) = std::fs::read_dir(crate::protocol::state_dir()) else {
        return;
    };
    let week = std::time::Duration::from_secs(7 * 24 * 3600);
    for e in dir.flatten() {
        let p = e.path();
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > week);
        if old && p.extension().is_some_and(|x| x == "json") {
            let _ = std::fs::remove_file(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_per_report_ignoring_digits() {
        let s = format!("state-test-{}", std::process::id());
        let mut st = State::load(&s);
        assert_eq!(st.bump("a failed in 0.12s"), 1);
        assert_eq!(st.bump("a failed in 3.40s"), 2);
        assert_eq!(st.bump("b"), 1);
        st.save().unwrap();
        let mut st = State::load(&s);
        assert_eq!(st.bump("a failed in 7.25s"), 3);
        let _ = std::fs::remove_file(&st.path);
    }

    #[test]
    fn sanitizes() {
        assert_eq!(sanitize("../../etc/passwd"), "etcpasswd");
        assert_eq!(sanitize("///"), "default-session");
    }
}
