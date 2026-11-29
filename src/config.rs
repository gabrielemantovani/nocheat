//! Optional `.nocheat.toml`, found by walking up from cwd to the repository root.

use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    pub runner: Runner,
    pub rules: Rules,
    /// Directory holding `.nocheat.toml` (or the start dir); ignore_paths are relative to it.
    #[serde(skip)]
    pub base: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct Runner {
    /// Replaces auto-detection. Run through `cmd /C` on Windows, `sh -c` elsewhere.
    pub command: Option<String>,
    /// 0 disables the runner.
    pub timeout_secs: u64,
}

impl Default for Runner {
    fn default() -> Self {
        Runner {
            command: None,
            timeout_secs: 25,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Rules {
    /// `*` within a path segment, `**` across segments, otherwise a path prefix.
    pub ignore_paths: Vec<String>,
}

/// Parses config text; malformed input falls back to defaults with a warning.
pub fn parse(text: &str, base: &Path) -> Config {
    let mut cfg = toml::from_str::<Config>(text).unwrap_or_else(|e| {
        eprintln!(
            "[nocheat] ignoring malformed .nocheat.toml in {}: {e}",
            base.display()
        );
        Config::default()
    });
    cfg.base = base.to_path_buf();
    cfg
}

pub fn load(start: &Path) -> Config {
    for dir in start.ancestors() {
        if let Ok(text) = std::fs::read_to_string(dir.join(".nocheat.toml")) {
            return parse(&text, dir);
        }
        if dir.join(".git").exists() {
            break;
        }
    }
    Config {
        base: start.to_path_buf(),
        ..Config::default()
    }
}

impl Config {
    /// `rel` is relative to `base`. `.nocheat.toml` itself is never ignored.
    pub fn ignored(&self, rel: &str) -> bool {
        let rel = rel.replace('\\', "/");
        let rel = rel.trim_start_matches("./");
        !rel.ends_with(".nocheat.toml")
            && self.rules.ignore_paths.iter().any(|p| glob_match(p, rel))
    }
}

fn glob_match(pat: &str, path: &str) -> bool {
    let pat = pat.replace('\\', "/");
    let pat = pat.trim_start_matches("./");
    if !pat.contains('*') {
        return path == pat || path.starts_with(&format!("{}/", pat.trim_end_matches('/')));
    }
    let mut re = String::from("^");
    let mut rest = pat;
    while let Some(c) = rest.chars().next() {
        if let Some(r) = rest.strip_prefix("**") {
            re.push_str(".*");
            rest = r;
        } else {
            if c == '*' {
                re.push_str("[^/]*");
            } else {
                re.push_str(&regex::escape(&c.to_string()));
            }
            rest = &rest[c.len_utf8()..];
        }
    }
    re.push_str("(/.*)?$");
    regex::Regex::new(&re).is_ok_and(|r| r.is_match(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert!(glob_match("vendor", "vendor/a/b.rs"));
        assert!(glob_match("vendor/", "vendor/a.rs"));
        assert!(!glob_match("vendor", "vendored/a.rs"));
        assert!(glob_match("*.snap", "x.snap"));
        assert!(!glob_match("*.snap", "dir/x.snap"));
        assert!(glob_match("**/*.snap", "dir/x.snap"));
        assert!(glob_match("tests/fixtures/**", "tests/fixtures/a/b.json"));
    }

    #[test]
    fn parses_toml_and_protects_itself() {
        let c: Config = toml::from_str(
            "[runner]\ncommand = \"make check\"\n[rules]\nignore_paths = [\"gen/\", \"**\"]\n",
        )
        .unwrap();
        assert_eq!(c.runner.command.as_deref(), Some("make check"));
        assert_eq!(c.runner.timeout_secs, 25);
        assert!(c.ignored("gen/x.rs"));
        assert!(c.ignored(".\\gen\\x.rs"));
        assert!(!c.ignored(".nocheat.toml"));
    }
}
