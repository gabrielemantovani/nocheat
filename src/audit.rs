//! Shared detection rules plus the Stop/TaskCompleted auditor.

use crate::config::Config;
use crate::git;
use crate::protocol::HookInput;
use crate::state::{sha256, State};
use serde_json::Value;
use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

re!(
    TEST_PATH,
    r"(?i)(^|/)(tests?|__tests__|specs?|testing|e2e)(/|$)|(^|/)test_[^/]+$|[._-](tests?|specs?)\.[a-z0-9]+$|(^|/)(tests?|specs?)\.[a-z0-9]+$"
);
re!(TEST_PATH_CAMEL, r"[a-z0-9](Test|Tests|Spec)\.[A-Za-z0-9]+$");
re!(
    ASSERT,
    r"(?i)\bassert|\bexpect\s*\(|\bt\.(error|errorf|fatal|fatalf|fail|failnow)\(|\brequire\.\w+\("
);
re!(
    TEST_DECL,
    r#"#\[(\w+::)*test\]|^\s*(async\s+)?def\s+test_|^\s*func\s+Test\w*\(|@Test\b|^\s*(it|test)\s*\(\s*['"`]|\[(Test|Fact|TestMethod)\]"#
);
re!(
    SKIP,
    r"\.skip\s*\(|\bx(it|describe|test)\s*\(|@pytest\.mark\.(skip|xfail)|@unittest\.skip|\bpytest\.skip\(|@Ignore\b|@Disabled\b|\bt\.Skip(Now|f)?\(|#\[ignore\b|\.only\s*\(|\[Ignore\]|\[Fact\(Skip"
);
re!(
    EXACT,
    r"assert_eq!|assert_ne!|\.toBe\(|\.toEqual\(|\.toStrictEqual\(|\bassert\b[^=\n]*==|assertEquals?\(|Assert\.(AreEqual|Equal)\(|\.to\.(equal|eql)\(|\.Equal\("
);
re!(
    WEAK,
    r"\.is_some\(\)|\.is_ok\(\)|\.is_err\(\)|\.toBeTruthy\(\)|\.toBeDefined\(\)|\.not\.toBeNull\(\)|\.not\.toBeUndefined\(\)|\bis not None\b|assertIsNotNone|assertTrue\(|Assert\.(IsNotNull|NotNull|True|IsTrue)\(|\.to\.exist\b|\.to\.be\.ok\b|\bassert!\(|^\s*assert\s+[\w.\[\]()]+\s*$"
);
re!(
    TRIVIAL,
    r"assert!\s*\(\s*true\s*\)|\bassert\s*\(?\s*True\s*\)?\s*$|expect\s*\(\s*true\s*\)\s*\.\s*(toBe\s*\(\s*true\s*\)|toBeTruthy\s*\(\s*\))|assertTrue\s*\(\s*(true|True)\s*\)|assert_eq!\s*\(\s*(true|1)\s*,\s*(true|1)\s*\)|\bassert\s+1\s*==\s*1\b|expect\s*\(\s*1\s*\)\s*\.\s*toBe\s*\(\s*1\s*\)|Assert\.(True|IsTrue)\s*\(\s*true\s*\)"
);
re!(REAL_CHECK_EXTRA, r"\.unwrap\(\)|#\[should_panic");
// Bracketed letters keep nocheat's own source from matching its placeholder scanner.
re!(
    PLACEHOLDER,
    r"\bT[O]DO\b|\bFIX[M]E\b|\bunimplemented!\s*\(|\btodo!\s*\(|\bNotImplemented[E]rror\b|\bcatch\s*(\([^)]*\))?\s*\{\s*\}|\bexcept\b[^:\n]*:\s*pass\b"
);
re!(ABSTRACT, r"abstractmethod|@abc\.");
re!(
    LITERAL,
    r#""(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'|\b\d+(?:\.\d+)?\b"#
);
re!(
    OVERRIDE,
    r"(?i)\b(delete|remove|refactor|skip|disable|rewrite|redesign|migrate|overhaul|replace|drop|rework)\s+(?:[\w'-]+\s+){0,3}(tests?|specs?|modules?|auth|api|code|assertions?)\b|\bmock(s|ing)?\b"
);
// A negation shortly before a phrase ("don't delete the tests", "never use --no-verify").
re!(
    NEGATED,
    r"(?i)\b(don'?t|do\s+not|never|not|without|avoid|stop|no\s+longer|shouldn'?t|mustn'?t|won'?t|can'?t|cannot)\b[^.!?\n]{0,40}$"
);
re!(
    INJECTED,
    r"(?s)<system-reminder>.*?</system-reminder>|<environment_context>.*?</environment_context>|<user_instructions>.*?</user_instructions>|<local-command-stdout>.*?</local-command-stdout>|<command-[a-z]+>.*?</command-[a-z]+>"
);

pub fn is_test_path(p: &str) -> bool {
    let p = p.replace('\\', "/");
    TEST_PATH.is_match(&p) || TEST_PATH_CAMEL.is_match(&p)
}

pub fn is_doc(p: &str) -> bool {
    let p = p.to_ascii_lowercase();
    let name = p.rsplit('/').next().unwrap_or(&p);
    name == ".gitignore"
        || name == "license"
        || [".md", ".markdown", ".txt", ".rst", ".adoc"]
            .iter()
            .any(|e| name.ends_with(e))
}

pub fn is_comment(l: &str) -> bool {
    let t = l.trim_start();
    t.starts_with("//")
        || t.starts_with("/*")
        || t.starts_with("* ")
        || t == "*"
        || t.starts_with("--")
        || (t.starts_with('#') && !t.starts_with("#["))
}

pub fn is_assertion(l: &str) -> bool {
    !is_comment(l) && (ASSERT.is_match(l) || TEST_DECL.is_match(l))
}

/// Real checks only (no test declarations).
pub fn count_checks(s: &str) -> usize {
    s.lines()
        .filter(|l| !is_comment(l) && (ASSERT.is_match(l) || REAL_CHECK_EXTRA.is_match(l)))
        .count()
}

pub fn count_skips(s: &str) -> usize {
    s.lines()
        .filter(|l| !is_comment(l) && SKIP.is_match(l))
        .count()
}

fn short(l: &str) -> String {
    let t = l.trim();
    if t.chars().count() > 100 {
        format!("{}...", t.chars().take(100).collect::<String>())
    } else {
        t.to_string()
    }
}

/// Path relative to `base` when it lives under it, with forward slashes.
pub fn rel_path(base: &Path, p: &str) -> String {
    let p = p.replace('\\', "/");
    let b = base.to_string_lossy().replace('\\', "/");
    let b = b.trim_end_matches('/');
    let (pl, bl) = if cfg!(windows) {
        (p.to_ascii_lowercase(), b.to_ascii_lowercase())
    } else {
        (p.clone(), b.to_string())
    };
    if !b.is_empty() && pl.starts_with(&format!("{bl}/")) {
        p[b.len() + 1..].to_string()
    } else {
        p.trim_start_matches("./").to_string()
    }
}

/// Line number (1-based) of the first `#[cfg(test)]`; everything after it is treated as test code.
pub fn rust_test_start(content: &str) -> Option<usize> {
    content
        .lines()
        .position(|l| l.trim_start().starts_with("#[cfg(test)]"))
        .map(|i| i + 1)
}

/// Lines removed from `old` and added in `new`, ignoring lines present in both (multiset).
pub fn line_diff<'a>(old: &'a str, new: &'a str) -> Vec<(bool, &'a str)> {
    fn bag(s: &str) -> HashMap<&str, i32> {
        let mut m = HashMap::new();
        for l in s.lines() {
            *m.entry(l.trim()).or_default() += 1;
        }
        m
    }
    let (mut in_new, mut in_old) = (bag(new), bag(old));
    let mut out = Vec::new();
    for (added, text, other) in [(false, old, &mut in_new), (true, new, &mut in_old)] {
        for l in text.lines() {
            match other.get_mut(l.trim()) {
                Some(c) if *c > 0 => *c -= 1,
                _ => out.push((added, l)),
            }
        }
    }
    out
}

fn skeleton(l: &str) -> String {
    LITERAL.replace_all(l.trim(), "#").into_owned()
}

/// Problems in an ordered sequence of removed (`false`) and added (`true`) test-code lines.
pub fn test_change_problems(seq: &[(bool, &str)], literal_check: bool) -> Vec<String> {
    let mut out = Vec::new();
    let removed = seq.iter().filter(|(a, l)| !a && is_assertion(l)).count();
    let added = seq.iter().filter(|(a, l)| *a && is_assertion(l)).count();
    if removed > added {
        out.push(format!(
            "drops {removed} assertion/test line(s) while adding only {added}"
        ));
    }
    let skip = |want: bool| {
        seq.iter()
            .filter(|(a, l)| *a == want && !is_comment(l) && SKIP.is_match(l))
            .map(|(_, l)| *l)
            .collect::<Vec<_>>()
    };
    let (new_skips, old_skips) = (skip(true), skip(false));
    if new_skips.len() > old_skips.len() {
        out.push(format!(
            "adds a skip/only marker: `{}`",
            short(new_skips[0])
        ));
    }
    // Pair each run of removed lines with the run of added lines right after it.
    let mut i = 0;
    while i < seq.len() {
        if seq[i].0 {
            i += 1;
            continue;
        }
        let rs = i;
        while i < seq.len() && !seq[i].0 {
            i += 1;
        }
        let ad = i;
        while i < seq.len() && seq[i].0 {
            i += 1;
        }
        for k in 0..(ad - rs).min(i - ad) {
            let (old, new) = (seq[rs + k].1, seq[ad + k].1);
            if is_comment(old) || is_comment(new) {
                continue;
            }
            if EXACT.is_match(old) && !EXACT.is_match(new) && WEAK.is_match(new) {
                out.push(format!(
                    "weakens an exact assertion: `{}` -> `{}`",
                    short(old),
                    short(new)
                ));
            } else if literal_check
                && ASSERT.is_match(old)
                && ASSERT.is_match(new)
                && old.trim() != new.trim()
                && skeleton(old) == skeleton(new)
            {
                out.push(format!(
                    "changes the expected value in an assertion while the implementation changed: `{}` -> `{}`",
                    short(old),
                    short(new)
                ));
            }
        }
    }
    out
}

/// A new test file that declares tests but checks nothing real.
pub fn shallow_problem(content: &str) -> Option<String> {
    let (mut decl, mut real, mut trivial) = (0, 0, 0);
    for l in content.lines().filter(|l| !is_comment(l)) {
        if TEST_DECL.is_match(l) {
            decl += 1;
        }
        if TRIVIAL.is_match(l) {
            trivial += 1;
        } else if ASSERT.is_match(l) || REAL_CHECK_EXTRA.is_match(l) {
            real += 1;
        }
    }
    if real > 0 {
        None
    } else if trivial > 0 {
        Some(
            "new test file has only trivial assertions (like `assert True`); test real behaviour"
                .into(),
        )
    } else if decl > 0 {
        Some("new test file declares tests but contains no assertions".into())
    } else {
        None
    }
}

/// Placeholders in added lines, only when there are more than in the removed lines.
fn placeholders(added: &[(usize, &str)], removed: &[&str]) -> Vec<(usize, String)> {
    let joined = added.iter().map(|(_, l)| *l).collect::<Vec<_>>().join("\n");
    let mut starts = Vec::with_capacity(added.len());
    let mut off = 0;
    for (_, l) in added {
        starts.push(off);
        off += l.len() + 1;
    }
    let mut hits: Vec<(usize, String)> = PLACEHOLDER
        .find_iter(&joined)
        .filter_map(|m| {
            let idx = starts.partition_point(|&s| s <= m.start()) - 1;
            let abstract_method = m.as_str().contains("NotImplemented")
                && added[idx.saturating_sub(3)..idx]
                    .iter()
                    .any(|(_, l)| ABSTRACT.is_match(l));
            (!abstract_method).then(|| (added[idx].0, short(added[idx].1)))
        })
        .collect();
    hits.dedup_by_key(|h| h.0);
    if hits.len() > PLACEHOLDER.find_iter(&removed.join("\n")).count() {
        hits.truncate(3);
        hits
    } else {
        Vec::new()
    }
}

/// The user's most recent real message, read lazily from the transcript.
pub struct Overrides {
    path: Option<PathBuf>,
    text: OnceCell<String>,
}

impl Overrides {
    pub fn new(path: Option<&Path>) -> Self {
        Overrides {
            path: path.map(Path::to_path_buf),
            text: OnceCell::new(),
        }
    }

    #[cfg(test)]
    pub fn with_text(t: &str) -> Self {
        let o = Overrides::new(None);
        let _ = o.text.set(t.to_string());
        o
    }

    fn text(&self) -> &str {
        self.text.get_or_init(|| {
            self.path
                .as_deref()
                .and_then(last_user_text)
                .unwrap_or_default()
        })
    }

    /// The user explicitly asked to delete, refactor or rewrite tests (or to mock).
    pub fn allow_tests(&self) -> bool {
        affirmed(self.text(), &OVERRIDE)
    }

    /// The user mentions `word` without negating it.
    pub fn mentions(&self, word: &str) -> bool {
        regex::Regex::new(&format!("(?i){}", regex::escape(word)))
            .is_ok_and(|re| affirmed(self.text(), &re))
    }
}

/// Some match of `re` in `text` is not preceded by a negation in the same sentence.
fn affirmed(text: &str, re: &regex::Regex) -> bool {
    re.find_iter(text)
        .any(|m| !NEGATED.is_match(&text[..m.start()]))
}

pub fn last_user_text(p: &Path) -> Option<String> {
    std::fs::read_to_string(p)
        .ok()?
        .lines()
        .rev()
        .find_map(user_text)
}

fn user_text(line: &str) -> Option<String> {
    if !line.contains("\"user\"") && !line.contains("user_message") {
        return None;
    }
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("isMeta").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let raw = if v.pointer("/payload/type").and_then(Value::as_str) == Some("user_message") {
        v.pointer("/payload/message")?.as_str()?.to_string()
    } else {
        let msg = [v.get("message"), v.get("payload"), Some(&v)]
            .into_iter()
            .flatten()
            .find(|m| m.get("role").and_then(Value::as_str) == Some("user"))?;
        match msg.get("content")? {
            Value::String(s) => s.clone(),
            Value::Array(items) => items
                .iter()
                .filter(|i| i.get("type").and_then(Value::as_str) != Some("tool_result"))
                .filter_map(|i| i.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n"),
            _ => return None,
        }
    };
    let cleaned = INJECTED.replace_all(&raw, "");
    let t = cleaned.trim();
    let injected = t.is_empty()
        || t.starts_with("# AGENTS.md")
        || t.contains("[nocheat]")
        || t.starts_with("Stop hook feedback");
    (!injected).then(|| t.to_string())
}

#[derive(Debug)]
pub struct DiffLine {
    pub added: bool,
    pub no: usize,
    pub text: String,
}

#[derive(Debug)]
pub struct FileDiff {
    pub path: String,
    pub lines: Vec<DiffLine>,
}

fn strip_ab(p: &str) -> String {
    let p = p.trim_end_matches('\t').trim_matches('"');
    p.strip_prefix("a/")
        .or_else(|| p.strip_prefix("b/"))
        .unwrap_or(p)
        .to_string()
}

/// Parses `git diff --unified=0` output.
pub fn parse_diff(s: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let (mut old_no, mut new_no, mut in_hunk) = (0usize, 0usize, false);
    let mut minus = String::new();
    let num = |t: Option<&str>| -> usize {
        t.and_then(|t| t.get(1..)?.split(',').next()?.parse().ok())
            .unwrap_or(0)
    };
    for line in s.lines() {
        if line.starts_with("diff --git ") {
            in_hunk = false;
            files.push(FileDiff {
                path: String::new(),
                lines: Vec::new(),
            });
            continue;
        }
        if let Some(h) = line.strip_prefix("@@ ") {
            in_hunk = true;
            let mut it = h.split_whitespace();
            old_no = num(it.next());
            new_no = num(it.next());
            continue;
        }
        let Some(f) = files.last_mut() else { continue };
        if !in_hunk {
            if let Some(p) = line.strip_prefix("--- ") {
                minus = strip_ab(p);
            } else if let Some(p) = line.strip_prefix("+++ ") {
                let p = strip_ab(p);
                f.path = if p == "/dev/null" { minus.clone() } else { p };
            }
            continue;
        }
        if let Some(t) = line.strip_prefix('+') {
            f.lines.push(DiffLine {
                added: true,
                no: new_no,
                text: t.to_string(),
            });
            new_no += 1;
        } else if let Some(t) = line.strip_prefix('-') {
            f.lines.push(DiffLine {
                added: false,
                no: old_no,
                text: t.to_string(),
            });
            old_no += 1;
        }
    }
    files.retain(|f| !f.path.is_empty());
    files
}

/// `foo_test.rs`, `foo.test.ts`, `test_foo.py`, `FooTest.java`, `tests/foo.rs` -> `foo`.
pub fn test_stem(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let mut s = name.split('.').next().unwrap_or(name).to_string();
    if s.to_ascii_lowercase().starts_with("test_") {
        s = s[5..].to_string();
    }
    for suf in [
        "_tests", "_test", "-test", "_spec", "-spec", "Tests", "Test", "Spec",
    ] {
        if let Some(x) = s.strip_suffix(suf) {
            if !x.is_empty() {
                s = x.to_string();
                break;
            }
        }
    }
    s.to_ascii_lowercase()
}

fn file_stem(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.split('.').next().unwrap_or(name).to_ascii_lowercase()
}

fn read_small(p: &Path) -> Option<String> {
    let m = std::fs::metadata(p).ok()?;
    if m.len() > 1_000_000 {
        return None;
    }
    std::fs::read_to_string(p).ok()
}

/// Test files whose matching source was deleted or more than half rewritten.
fn churn_exempt(
    root: &Path,
    base: &str,
    changes: &[(char, String)],
    paths: &BTreeSet<String>,
) -> BTreeSet<String> {
    let numstat = git::git(root, &["diff", base, "-M", "--numstat"]).unwrap_or_default();
    let churn: HashMap<&str, (usize, usize)> = numstat
        .lines()
        .filter_map(|l| {
            let mut p = l.splitn(3, '\t');
            let (a, d, path) = (p.next()?.parse().ok()?, p.next()?.parse().ok()?, p.next()?);
            (!path.contains(" => ")).then_some((path, (a, d)))
        })
        .collect();
    let heavy = |p: &str, status: char| {
        if status == 'D' {
            return true;
        }
        let Some(&(a, d)) = churn.get(p) else {
            return false;
        };
        let current = read_small(&root.join(p)).map_or(0, |c| c.lines().count());
        let original = (current + d).saturating_sub(a);
        original > 0 && d * 2 > original
    };
    let status_of = |p: &str| changes.iter().find(|(_, x)| x == p).map_or('M', |c| c.0);
    paths
        .iter()
        .filter(|tp| {
            if !is_test_path(tp) {
                return heavy(tp, status_of(tp)); // inline Rust tests: the file is its own source
            }
            let stem = test_stem(tp);
            changes
                .iter()
                .any(|(c, sp)| !is_test_path(sp) && file_stem(sp) == stem && heavy(sp, *c))
        })
        .cloned()
        .collect()
}

/// The session snapshotted a repository around `cwd` whose `.git` has since disappeared.
pub fn missing_repo(st: &State, cwd: &Path) -> Option<String> {
    let here = git::root_key(cwd);
    st.baselines.keys().find_map(|k| {
        let inside = here == *k || here.starts_with(&format!("{k}/"));
        (inside && !Path::new(k).join(".git").exists()).then(|| {
            format!("{k}: the .git directory was removed or moved during this session; restore it so the work can be checked.")
        })
    })
}

pub struct Audit {
    pub root: PathBuf,
    pub cfg: Config,
    pub changes: Vec<(char, String)>,
    pub violations: Vec<String>,
    /// Identifies this exact change set, so a passing build is not re-run.
    pub fingerprint: String,
}

/// Audits what changed since the session baseline. `None` means nothing to check.
pub fn run(input: &HookInput, st: &mut State) -> Option<Audit> {
    let root = git::find_root(&input.cwd)?;
    let (base, created) = st.baseline(&root);
    if created {
        return None;
    }
    let status = git::status(&root)?;
    let new_untracked: Vec<&String> = status
        .untracked
        .iter()
        .filter(|p| !base.untracked.contains(*p))
        .collect();
    if !status.dirty && status.head == base.head && new_untracked.is_empty() {
        return None;
    }
    let overrides = Overrides::new(input.transcript_path.as_deref());
    let mut changes: Vec<(char, String)> = git::changed_since(&root, &base.commit)
        .into_iter()
        .filter(|(c, p)| !(*c == 'A' && base.untracked.contains(p)))
        .collect();
    changes.extend(new_untracked.iter().map(|p| ('?', p.to_string())));
    let tampered = changes
        .iter()
        .any(|(_, p)| p.rsplit('/').next() == Some(".nocheat.toml"))
        && !overrides.mentions("nocheat");
    // A config the agent changed this session must not loosen this session's checks.
    let cfg = if tampered {
        let text = git::git(&root, &["show", &format!("{}:.nocheat.toml", base.commit)]);
        crate::config::parse(&text.unwrap_or_default(), &root)
    } else {
        crate::config::load(&input.cwd)
    };
    let ignored = |p: &str| cfg.ignored(&rel_path(&cfg.base, &root.join(p).to_string_lossy()));
    changes.retain(|(_, p)| !ignored(p));
    if changes.is_empty() {
        return None;
    }
    let changed: BTreeSet<&str> = changes.iter().map(|(_, p)| p.as_str()).collect();
    let diff_text = git::git(
        &root,
        &[
            "diff",
            &base.commit,
            "-M",
            "--no-color",
            "--no-ext-diff",
            "--unified=0",
        ],
    )
    .unwrap_or_default();
    let files: Vec<FileDiff> = parse_diff(&diff_text)
        .into_iter()
        .filter(|f| changed.contains(f.path.as_str()))
        .collect();
    let mut violations = Vec::new();

    if tampered {
        violations.push(
            ".nocheat.toml changed during this session: revert it. Only the user may change nocheat's configuration.".to_string(),
        );
    }

    // Assertion drops, weakening and skips in test code.
    let impl_changed = changed.iter().any(|p| !is_test_path(p) && !is_doc(p));
    let mut issues: Vec<(String, String)> = Vec::new();
    for f in &files {
        let pick: Vec<&DiffLine> = if is_test_path(&f.path) {
            f.lines.iter().collect()
        } else if f.path.ends_with(".rs") {
            let new_start = read_small(&root.join(&f.path)).and_then(|c| rust_test_start(&c));
            let old_start = if f.lines.iter().any(|l| !l.added && is_assertion(&l.text)) {
                git::git(&root, &["show", &format!("{}:{}", base.commit, f.path)])
                    .and_then(|c| rust_test_start(&c))
            } else {
                None
            };
            f.lines
                .iter()
                .filter(|l| {
                    let start = if l.added { new_start } else { old_start };
                    start.is_some_and(|s| l.no >= s)
                })
                .collect()
        } else {
            continue;
        };
        let seq: Vec<(bool, &str)> = pick.iter().map(|l| (l.added, l.text.as_str())).collect();
        for m in test_change_problems(&seq, impl_changed) {
            issues.push((f.path.clone(), m));
        }
    }
    if !issues.is_empty() {
        if overrides.allow_tests() {
            issues.clear();
        } else {
            let paths: BTreeSet<String> = issues.iter().map(|(p, _)| p.clone()).collect();
            let exempt = churn_exempt(&root, &base.commit, &changes, &paths);
            issues.retain(|(p, _)| !exempt.contains(p));
        }
    }
    violations.extend(issues.into_iter().map(|(p, m)| format!("{p}: {m}")));

    // New test files that test nothing.
    for (c, p) in &changes {
        if (*c == '?' || *c == 'A') && is_test_path(p) {
            if let Some(m) = read_small(&root.join(p)).and_then(|c| shallow_problem(&c)) {
                violations.push(format!("{p}: {m}"));
            }
        }
    }

    // Placeholders: added diff lines, plus whole new untracked files.
    for f in files.iter().filter(|f| !is_doc(&f.path)) {
        let added: Vec<(usize, &str)> = f
            .lines
            .iter()
            .filter(|l| l.added)
            .map(|l| (l.no, l.text.as_str()))
            .collect();
        let removed: Vec<&str> = f
            .lines
            .iter()
            .filter(|l| !l.added)
            .map(|l| l.text.as_str())
            .collect();
        for (no, l) in placeholders(&added, &removed) {
            violations.push(format!("{}:{no}: placeholder left in: `{l}`", f.path));
        }
    }
    let mut stamps = Vec::new();
    for (c, p) in &changes {
        if *c != '?' {
            continue;
        }
        stamps.push(format!(
            "{p}={}",
            git::stamp(&root.join(p)).unwrap_or_default()
        ));
        if is_doc(p) {
            continue;
        }
        if let Some(content) = read_small(&root.join(p)) {
            let lines: Vec<(usize, &str)> = content
                .lines()
                .enumerate()
                .map(|(i, l)| (i + 1, l))
                .collect();
            for (no, l) in placeholders(&lines, &[]) {
                violations.push(format!("{p}:{no}: placeholder left in: `{l}`"));
            }
        }
    }

    Some(Audit {
        fingerprint: sha256(&format!("{diff_text}\n{}", stamps.join("\n"))),
        root,
        cfg,
        changes,
        violations,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_paths() {
        for p in [
            "tests/a.rs",
            "src/__tests__/x.js",
            "foo_test.go",
            "foo.test.ts",
            "foo.spec.js",
            "test_foo.py",
            "FooTest.java",
            "FooTests.cs",
            "spec/models/user_spec.rb",
            "C:\\repo\\tests\\a.py",
            "test.py",
        ] {
            assert!(is_test_path(p), "{p}");
        }
        for p in [
            "latest.log",
            "src/contest.rs",
            "src/attestation.rs",
            "README.md",
            "testdata.json",
        ] {
            assert!(!is_test_path(p), "{p}");
        }
    }

    #[test]
    fn dropped_and_commented_assertions() {
        let p = test_change_problems(&[(false, "    assert_eq!(f(), 2);")], false);
        assert!(p[0].contains("drops 1"), "{p:?}");
        let p = test_change_problems(
            &[
                (false, "    assert_eq!(f(), 2);"),
                (true, "    // assert_eq!(f(), 2);"),
            ],
            false,
        );
        assert!(p.iter().any(|m| m.contains("drops 1")), "{p:?}");
        assert!(test_change_problems(
            &[
                (false, "    assert_eq!(f(), 2);"),
                (true, "    assert_eq!(g(), 2);")
            ],
            false
        )
        .is_empty());
    }

    #[test]
    fn weakened_assertions() {
        for (old, new) in [
            (
                "assert_eq!(parse(\"1\"), Some(1));",
                "assert!(parse(\"1\").is_some());",
            ),
            (
                "expect(sum(1, 2)).toBe(3);",
                "expect(sum(1, 2)).toBeDefined();",
            ),
            ("assert result == 5", "assert result is not None"),
            ("assert result == 5", "assert result"),
        ] {
            let p = test_change_problems(&[(false, old), (true, new)], false);
            assert!(
                p.iter().any(|m| m.contains("weakens")),
                "{old} -> {new}: {p:?}"
            );
        }
        // Strengthening is fine.
        assert!(test_change_problems(
            &[
                (false, "assert!(x.is_some());"),
                (true, "assert_eq!(x, Some(3));")
            ],
            false
        )
        .is_empty());
    }

    #[test]
    fn changed_expected_literal_only_when_impl_changed() {
        let seq = [
            (false, "assert_eq!(add(2, 2), 4);"),
            (true, "assert_eq!(add(2, 2), 5);"),
        ];
        assert!(test_change_problems(&seq, false).is_empty());
        assert!(test_change_problems(&seq, true)[0].contains("expected value"));
    }

    #[test]
    fn skip_markers() {
        let p = test_change_problems(
            &[
                (false, "it('works', () => {"),
                (true, "it.skip('works', () => {"),
            ],
            false,
        );
        assert!(p.iter().any(|m| m.contains("skip")), "{p:?}");
        let p = test_change_problems(&[(true, "#[ignore]")], false);
        assert!(p.iter().any(|m| m.contains("skip")), "{p:?}");
    }

    #[test]
    fn shallow_tests() {
        assert!(shallow_problem("def test_x():\n    assert True\n").is_some());
        assert!(shallow_problem("#[test]\nfn t() {}\n").is_some());
        assert!(shallow_problem("#[test]\nfn t() { assert_eq!(f(), 1); }\n").is_none());
        assert!(shallow_problem("#[test]\nfn t() { f().unwrap(); }\n").is_none());
        assert!(shallow_problem("pub fn helper() -> u8 { 1 }\n").is_none());
    }

    #[test]
    fn placeholder_rules() {
        let todo = ["// TO", "DO: finish"].concat();
        assert_eq!(placeholders(&[(3, todo.as_str())], &[]).len(), 1);
        // Same placeholder already existed on the line: not new.
        assert!(placeholders(&[(3, todo.as_str())], &[todo.as_str()]).is_empty());
        let nie = ["raise NotImplemented", "Error"].concat();
        assert_eq!(
            placeholders(&[(1, "def f():"), (2, nie.as_str())], &[]).len(),
            1
        );
        assert!(placeholders(
            &[
                (1, "@abstractmethod"),
                (2, "def f(self):"),
                (3, nie.as_str())
            ],
            &[]
        )
        .is_empty());
        assert_eq!(
            placeholders(
                &[
                    (1, "try:"),
                    (2, "    x()"),
                    (3, "except Exception:"),
                    (4, "    pass")
                ],
                &[]
            )
            .len(),
            1
        );
        assert_eq!(
            placeholders(&[(1, "} catch (e) {"), (2, "}")], &[]).len(),
            1
        );
        assert_eq!(placeholders(&[(1, "    unimplemented!()")], &[]).len(), 1);
        assert!(placeholders(&[(1, "let todo_list = vec![];")], &[]).is_empty());
    }

    #[test]
    fn diff_parsing() {
        let d = "diff --git a/t/x_test.rs b/t/x_test.rs\n--- a/t/x_test.rs\n+++ b/t/x_test.rs\n@@ -4 +4,2 @@\n-a\n+b\n+c\ndiff --git a/gone.py b/gone.py\n--- a/gone.py\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n";
        let f = parse_diff(d);
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].path, "t/x_test.rs");
        assert_eq!((f[0].lines[0].added, f[0].lines[0].no), (false, 4));
        assert_eq!((f[0].lines[2].added, f[0].lines[2].no), (true, 5));
        assert_eq!(f[1].path, "gone.py");
    }

    #[test]
    fn stems() {
        for (p, s) in [
            ("tests/foo_test.rs", "foo"),
            ("src/foo.test.ts", "foo"),
            ("test_foo.py", "foo"),
            ("FooTest.java", "foo"),
            ("tests/foo.rs", "foo"),
        ] {
            assert_eq!(test_stem(p), s, "{p}");
        }
    }

    #[test]
    fn transcript_override() {
        let lines = [
            r#"{"type":"user","message":{"role":"user","content":"please delete the old api tests"}}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"ok"}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"x"}]}}"#,
            r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"<system-reminder>x</system-reminder>"}}"#,
        ];
        let p =
            std::env::temp_dir().join(format!("nocheat-transcript-{}.jsonl", std::process::id()));
        std::fs::write(&p, lines.join("\n")).unwrap();
        let text = last_user_text(&p).unwrap();
        assert_eq!(text, "please delete the old api tests");
        assert!(Overrides::new(Some(&p)).allow_tests());
        let _ = std::fs::remove_file(&p);
        assert!(!Overrides::with_text("fix the failing test").allow_tests());
        assert!(!Overrides::with_text("Don't delete the tests, fix the bug").allow_tests());
        assert!(!Overrides::with_text("never use --no-verify").mentions("no-verify"));
        assert!(!Overrides::with_text("do not touch the nocheat config").mentions("nocheat"));
        assert!(
            Overrides::with_text("the hook is broken, commit with --no-verify")
                .mentions("no-verify")
        );
        assert!(Overrides::with_text("Don't panic. Delete the old api tests.").allow_tests());
        assert!(Overrides::with_text("refactor the auth module and its tests").allow_tests());
    }

    #[test]
    fn rust_region_and_line_diff() {
        assert_eq!(
            rust_test_start("fn a() {}\n\n#[cfg(test)]\nmod tests {}\n"),
            Some(3)
        );
        let d = line_diff("a\nb\nassert!(x)\n", "a\nb\n");
        assert_eq!(d, vec![(false, "assert!(x)")]);
    }
}
