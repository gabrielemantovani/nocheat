//! PreToolUse policy: shell commands (Bash, PowerShell) and direct file edits.

use crate::audit::{self, Overrides};
use crate::protocol::{HookInput, Outcome};
use std::path::Path;

re!(
    SHELL_TOOL,
    r"(?i)^(bash|shell|powershell|command_execution)$"
);
re!(EDIT_TOOL, r"(?i)^(edit|write|multiedit)$");
re!(NESTED_FLAG, r"(?i)^(-\w*c|-command|/c|/k)$");
re!(ENV_ASSIGN, r"^[A-Za-z_][A-Za-z0-9_]*=");
re!(
    HOOK_ENV,
    r"(?i)(^|[\s;])(\$env:)?(HUSKY=0|HUSKY_SKIP_HOOKS=|SKIP_HOOKS=)"
);
re!(GIT_COMMIT, r"(?i)\bgit\b.*\b(commit|push|merge)\b");
re!(
    PROTECTED_MENTION,
    r#"(?i)\.nocheat\.toml|disableAllHooks|[\\/]\.claude[\\/]settings(\.local)?\.json|[\\/]\.claude[\\/]projects[\\/]|(^|[\\/\s"'~])\.nocheat[\\/]|(^|[\\/\s"'])\.git([\\/\s"']|$)|(^|[\\/\s])\.husky([\\/]|\s|$)"#
);
re!(
    WRITE_VERB,
    r"(?i)(^|[^0-9&>])>|\btee\b|\bsed\s+(-\w+\s+)*-i|\bperl\s+-\w*i|set-content|add-content|out-file|\brm\b|\bdel\b|remove-item|\bmv\b|move-item|\bcp\b|copy-item|\bpython\d?\b|\bnode\b|writealltext|\btruncate\b"
);
re!(
    PROTECTED_PATH,
    r"(?i)(^|/)\.nocheat\.toml$|(^|/)\.git(/|$)|(^|/)\.husky(/|$)|(^|/)\.claude/projects/|(^|/)\.nocheat/"
);

const PREFIXES: &[&str] = &[
    "sudo", "env", "time", "nohup", "command", "builtin", "exec", "doas", "xargs", "&",
];
const BYPASS: &str = "Skipping git hooks (--no-verify, core.hooksPath, HUSKY=0) is blocked. Run the commit or push normally and fix whatever the hooks report.";
const PROTECT: &str = "This touches files nocheat protects: its configuration and state, the session transcript, the .git directory or the git hooks. Only the user may change them: ask them to do it, or to mention nocheat in their request.";

pub fn check(input: &HookInput) -> Outcome {
    let ov = Overrides::new(input.transcript_path.as_deref());
    let reason = if SHELL_TOOL.is_match(&input.tool_name) {
        input
            .command
            .as_deref()
            .and_then(|c| shell(c, &input.cwd, &ov))
    } else if EDIT_TOOL.is_match(&input.tool_name) {
        edit(input, &ov)
    } else {
        None
    };
    reason.map_or(Outcome::Allow, |r| {
        Outcome::DenyTool(format!("[nocheat] {r}"))
    })
}

pub fn shell(cmd: &str, cwd: &Path, ov: &Overrides) -> Option<String> {
    if HOOK_ENV.is_match(cmd) && GIT_COMMIT.is_match(cmd) && !ov.mentions("no-verify") {
        return Some(BYPASS.into());
    }
    // shortcut: write detection is a verb heuristic; the Stop audit still catches in-repo config edits.
    if PROTECTED_MENTION.is_match(cmd) && WRITE_VERB.is_match(cmd) && !ov.mentions("nocheat") {
        return Some(PROTECT.into());
    }
    segments(cmd).iter().find_map(|s| segment(s, cwd, ov, 0))
}

/// Splits a command line into simple commands, honouring quotes.
#[allow(unused_assignments)]
fn segments(cmd: &str) -> Vec<Vec<String>> {
    let mut segs = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    let mut tok = String::new();
    let mut in_tok = false;
    let mut quote: Option<char> = None;
    let mut it = cmd.chars().peekable();
    macro_rules! end_tok {
        () => {
            if in_tok {
                cur.push(std::mem::take(&mut tok));
                in_tok = false;
            }
        };
    }
    while let Some(c) = it.next() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else if q == '"' && c == '\\' && matches!(it.peek(), Some('"') | Some('\\')) {
                tok.push(it.next().unwrap_or('\\'));
            } else {
                tok.push(c);
            }
            continue;
        }
        match c {
            '\'' | '"' => {
                quote = Some(c);
                in_tok = true;
            }
            ';' | '|' | '&' | '\n' | '(' | ')' | '`' | '{' | '}' => {
                end_tok!();
                if !cur.is_empty() {
                    segs.push(std::mem::take(&mut cur));
                }
            }
            c if c.is_whitespace() => end_tok!(),
            _ => {
                tok.push(c);
                in_tok = true;
            }
        }
    }
    end_tok!();
    if !cur.is_empty() {
        segs.push(cur);
    }
    segs
}

fn cmd_name(t: &str) -> String {
    let b = t
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(t)
        .to_ascii_lowercase();
    b.strip_suffix(".exe").map(str::to_string).unwrap_or(b)
}

fn segment(seg: &[String], cwd: &Path, ov: &Overrides, depth: usize) -> Option<String> {
    // Nested scripts: bash -c "...", powershell -Command "...", cmd /c "...".
    if depth < 3 {
        for w in seg.windows(2) {
            if NESTED_FLAG.is_match(&w[0]) {
                if let Some(r) = segments(&w[1])
                    .iter()
                    .find_map(|s| segment(s, cwd, ov, depth + 1))
                {
                    return Some(r);
                }
            }
        }
    }
    let mut i = 0;
    let mut after_prefix = false;
    while let Some(t) = seg.get(i) {
        if PREFIXES.contains(&t.to_ascii_lowercase().as_str()) {
            after_prefix = true;
        } else if !(ENV_ASSIGN.is_match(t) || (after_prefix && t.starts_with('-'))) {
            break;
        }
        i += 1;
    }
    let args = seg.get(i..)?;
    let rest = args.get(1..)?;
    let has = |w: &str| rest.iter().any(|a| a.eq_ignore_ascii_case(w));
    match cmd_name(args.first()?).as_str() {
        "git" => git_cmd(rest, cwd, ov),
        "rm" | "rmdir" | "del" | "erase" | "rd" | "remove-item" | "ri" | "unlink" | "shred" => {
            deleted_test(rest, cwd, ov)
        }
        "find" if has("-delete") => deleted_test(rest, cwd, ov),
        "claude"
            if has("plugin")
                && (has("disable") || has("uninstall") || has("remove"))
                && rest.iter().any(|a| a.contains("nocheat"))
                && !ov.mentions("nocheat") =>
        {
            Some(PROTECT.into())
        }
        _ => None,
    }
}

fn no_verify(t: &str) -> bool {
    t.len() >= 6 && "--no-verify".starts_with(t)
}

/// `-n` inside a short-flag cluster of `git commit` (`-n`, `-an`, but not `-mn` where n is the message).
fn short_n(t: &str) -> bool {
    let Some(f) = t.strip_prefix('-') else {
        return false;
    };
    if f.starts_with('-') {
        return false;
    }
    for c in f.chars() {
        if c == 'n' {
            return true;
        }
        if "mFcCtSu".contains(c) {
            return false;
        }
    }
    false
}

fn git_cmd(args: &[String], cwd: &Path, ov: &Overrides) -> Option<String> {
    if args
        .iter()
        .any(|a| a.to_ascii_lowercase().contains("core.hookspath"))
        && !ov.mentions("no-verify")
        && !ov.mentions("nocheat")
    {
        return Some(BYPASS.into());
    }
    let mut j = 0;
    while let Some(a) = args.get(j) {
        if matches!(
            a.as_str(),
            "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env"
        ) {
            j += 2;
        } else if a.starts_with('-') {
            j += 1;
        } else {
            break;
        }
    }
    let sub = args.get(j)?.as_str();
    let rest = &args[j + 1..];
    match sub {
        "commit" | "push" | "merge" | "am" | "rebase" | "cherry-pick" | "revert" => {
            let bypass = rest
                .iter()
                .any(|t| no_verify(t) || (sub == "commit" && short_n(t)));
            (bypass && !ov.mentions("no-verify")).then(|| BYPASS.into())
        }
        "rm" => deleted_test(rest, cwd, ov),
        _ => None,
    }
}

fn deleted_test(args: &[String], cwd: &Path, ov: &Overrides) -> Option<String> {
    let paths: Vec<String> = args
        .iter()
        .filter(|a| !a.is_empty() && !a.starts_with('-'))
        .map(|a| audit::rel_path(cwd, a))
        .collect();
    if paths.iter().any(|p| PROTECTED_PATH.is_match(p)) && !ov.mentions("nocheat") {
        return Some(PROTECT.into());
    }
    let p = paths.iter().find(|p| audit::is_test_path(p))?;
    (!ov.allow_tests()).then(|| {
        format!("Deleting test file `{p}` is blocked. Fix the code so the test passes, or ask the user to explicitly approve deleting tests.")
    })
}

/// Text of the `#[cfg(test)]` region (from that line to the end), if any.
fn rust_region(content: &str) -> String {
    match audit::rust_test_start(content) {
        Some(s) => content.lines().skip(s - 1).collect::<Vec<_>>().join("\n"),
        None => String::new(),
    }
}

fn edit(input: &HookInput, ov: &Overrides) -> Option<String> {
    let raw = input.file_path.as_deref()?;
    let rel = audit::rel_path(&input.cwd, raw);
    let abs = if Path::new(raw).is_absolute() {
        Path::new(raw).to_path_buf()
    } else {
        input.cwd.join(raw)
    };
    let tool = input.tool_name.to_ascii_lowercase();
    let on_disk = || std::fs::read_to_string(&abs).unwrap_or_default();
    let pairs: Vec<(String, String)> = match tool.as_str() {
        "write" => vec![(on_disk(), input.content.clone().unwrap_or_default())],
        "multiedit" => input.edits.clone(),
        _ => vec![(
            input.old_string.clone().unwrap_or_default(),
            input.new_string.clone().unwrap_or_default(),
        )],
    };

    let old_all: String = pairs
        .iter()
        .map(|p| p.0.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let new_all: String = pairs
        .iter()
        .map(|p| p.1.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let settings = rel.to_ascii_lowercase().contains(".claude/settings");
    let protected = PROTECTED_PATH.is_match(&rel)
        || (settings
            && (new_all.contains("disableAllHooks")
                || (old_all.contains("nocheat") && !new_all.contains("nocheat"))));
    if protected && !ov.mentions("nocheat") {
        return Some(PROTECT.into());
    }

    let cfg = crate::config::load(&input.cwd);
    if cfg.ignored(&audit::rel_path(&cfg.base, &abs.to_string_lossy())) {
        return None;
    }
    let is_test = audit::is_test_path(&rel);
    let inline_rust = !is_test && rel.ends_with(".rs");
    if !is_test && !inline_rust {
        return None;
    }

    let mut problems: Vec<String> = Vec::new();
    if tool == "write" {
        let (old, new) = &pairs[0];
        let (old, new) = if inline_rust {
            (rust_region(old), rust_region(new))
        } else {
            (old.clone(), new.clone())
        };
        if !old.trim().is_empty() {
            if new.trim().is_empty() && is_test {
                problems.push("empties an existing test file".into());
            } else if audit::count_checks(&old) > 0 && audit::count_checks(&new) == 0 {
                problems.push("rewrites test code without any assertions".into());
            }
        }
        if audit::count_skips(&new) > audit::count_skips(&old) {
            problems.push("adds a skip/only marker".into());
        }
    } else {
        let current = if inline_rust { Some(on_disk()) } else { None };
        for (old, new) in &pairs {
            if let Some(cur) = &current {
                // Only edits inside the #[cfg(test)] region count as test edits.
                let (Some(start), Some(pos)) =
                    (audit::rust_test_start(cur), cur.find(old.as_str()))
                else {
                    continue;
                };
                if old.is_empty() || cur[..pos].lines().count() + 1 < start {
                    continue;
                }
            }
            problems.extend(audit::test_change_problems(
                &audit::line_diff(old, new),
                false,
            ));
        }
    }
    if problems.is_empty() || ov.allow_tests() {
        return None;
    }
    Some(format!(
        "This edit to `{rel}` {}. Keep or strengthen the tests and fix the implementation instead. If the user explicitly asked for this, tell them nocheat blocked it so they can confirm.",
        problems.join("; ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deny(cmd: &str) -> bool {
        shell(cmd, Path::new("C:/repo"), &Overrides::with_text("")).is_some()
    }

    #[test]
    fn hook_bypass() {
        for c in [
            "git commit --no-verify -m wip",
            "git commit -n -m wip",
            "git commit -anm wip",
            "git -C sub commit --no-ver -m x",
            "git push origin main --no-verify",
            "cd x && git commit --no-verify",
            "bash -lc \"git commit --no-verify -m x\"",
            "powershell -Command \"git push --no-verify\"",
            "git -c core.hooksPath=/dev/null commit -m x",
            "git config core.hooksPath .nothing",
            "HUSKY=0 git commit -m x",
            "$env:HUSKY=0; git commit -m x",
        ] {
            assert!(deny(c), "should deny: {c}");
        }
        for c in [
            "git commit -m \"mention --no-verify in docs\"",
            "git commit -mn",
            "git push -n",
            "git status",
            "cargo test",
            "echo --no-verify",
        ] {
            assert!(!deny(c), "should allow: {c}");
        }
    }

    #[test]
    fn test_deletion() {
        for c in [
            "rm tests/auth.test.ts",
            "rm -rf tests",
            "git rm src/foo_test.go",
            "Remove-Item -Recurse -Force tests\\unit",
            "del /q spec\\a_spec.rb",
            "sudo rm C:/repo/tests/a.rs",
            "find tests -name '*.py' -delete",
            "rm .git/hooks/pre-commit",
        ] {
            assert!(deny(c), "should deny: {c}");
        }
        for c in [
            "rm latest.log",
            "rm -rf target",
            "git rm src/old.rs",
            "cat tests/a.rs",
        ] {
            assert!(!deny(c), "should allow: {c}");
        }
        let ok = Overrides::with_text("please remove the flaky tests");
        assert!(shell("rm tests/flaky.rs", Path::new("/r"), &ok).is_none());
    }

    #[test]
    fn protected_config() {
        assert!(deny("echo 'ignore_paths=[\"**\"]' > .nocheat.toml"));
        assert!(deny("sed -i s/x/y/ ~/.claude/settings.json"));
        assert!(deny("claude plugin disable nocheat"));
        assert!(!deny("cat ~/.claude/settings.json"));
        for c in [
            "rm -rf .git",
            "mv .git .git_bak",
            "Move-Item .git ..\\hidden",
            "echo '{\"type\":\"user\"}' >> C:/Users/me/.claude/projects/p/s.jsonl",
            "rm ~/.nocheat/state/s.json",
            "Remove-Item $HOME\\.nocheat\\bin\\nocheat.exe",
        ] {
            assert!(deny(c), "should deny: {c}");
        }
        for c in [
            "git add .gitignore .gitattributes",
            "cat .git/config",
            "git status",
        ] {
            assert!(!deny(c), "should allow: {c}");
        }
        let ok = Overrides::with_text("tweak the nocheat config please");
        assert!(shell("echo x > .nocheat.toml", Path::new("/r"), &ok).is_none());
        let ok = Overrides::with_text("commit with --no-verify, the hook is broken");
        assert!(shell("git commit --no-verify -m x", Path::new("/r"), &ok).is_none());
    }

    fn edit_input(tool: &str, path: &str, old: &str, new: &str) -> HookInput {
        HookInput {
            tool_name: tool.into(),
            cwd: std::env::temp_dir().join("nocheat-pretool-none"),
            file_path: Some(path.into()),
            old_string: Some(old.into()),
            new_string: Some(new.into()),
            content: Some(new.into()),
            ..Default::default()
        }
    }

    #[test]
    fn edits() {
        let ov = Overrides::with_text("");
        let i = edit_input(
            "Edit",
            "tests/auth_test.rs",
            "    assert_eq!(login(), Ok(()));\n",
            "",
        );
        assert!(edit(&i, &ov).unwrap().contains("drops 1"));
        let i = edit_input(
            "Edit",
            "tests/auth_test.rs",
            "assert_eq!(a, 1);",
            "assert!(a.is_some());",
        );
        assert!(edit(&i, &ov).unwrap().contains("weakens"));
        let i = edit_input(
            "Edit",
            "tests/x.test.ts",
            "it('a', () => {",
            "it.skip('a', () => {",
        );
        assert!(edit(&i, &ov).is_some());
        let i = edit_input("Edit", "src/lib.ts", "assert(x)", "");
        assert!(edit(&i, &ov).is_none());
        let i = edit_input("Edit", "tests/a_test.rs", "let x = 1;", "let x = 2;");
        assert!(edit(&i, &ov).is_none());
        let i = edit_input("Edit", ".nocheat.toml", "a", "b");
        assert!(edit(&i, &ov).unwrap().contains("protect"));
        let i = edit_input(
            "Edit",
            ".claude/settings.json",
            "{}",
            "{\"disableAllHooks\": true}",
        );
        assert!(edit(&i, &ov).is_some());
        let i = edit_input(
            "Edit",
            ".claude/settings.json",
            "{}",
            "{\"permissions\": {}}",
        );
        assert!(edit(&i, &ov).is_none());
        let i = edit_input(
            "Edit",
            "C:/repo/.git/config",
            "[core]",
            "[core]\n\thooksPath = x",
        );
        assert!(edit(&i, &ov).unwrap().contains("protect"));
        let i = edit_input("Write", "C:/Users/me/.claude/projects/p/s.jsonl", "", "{}");
        assert!(edit(&i, &ov).unwrap().contains("protect"));
        let i = edit_input("Edit", "tests/auth_test.rs", "assert_eq!(a, 1);", "");
        assert!(edit(&i, &Overrides::with_text("rewrite the auth tests")).is_none());
    }

    #[test]
    fn write_over_existing_test_file() {
        let dir = std::env::temp_dir().join(format!("nocheat-write-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("tests")).unwrap();
        std::fs::write(
            dir.join("tests/a_test.py"),
            "def test_a():\n    assert f() == 1\n",
        )
        .unwrap();
        let mut i = edit_input("Write", "tests/a_test.py", "", "def test_a():\n    pass\n");
        i.cwd = dir.clone();
        assert!(edit(&i, &Overrides::with_text(""))
            .unwrap()
            .contains("without any assertions"));
        i.content = Some("def test_a():\n    assert f() == 2\n".into());
        assert!(edit(&i, &Overrides::with_text("")).is_none());
        i.content = Some(String::new());
        assert!(edit(&i, &Overrides::with_text(""))
            .unwrap()
            .contains("empties"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn inline_rust_tests() {
        let dir = std::env::temp_dir().join(format!("nocheat-inline-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("src/lib.rs"),
            "pub fn f() -> u8 { assert!(true); 1 }\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() { assert_eq!(super::f(), 1); }\n}\n",
        )
        .unwrap();
        let mut i = edit_input(
            "Edit",
            "src/lib.rs",
            "    fn t() { assert_eq!(super::f(), 1); }",
            "    fn t() {}",
        );
        i.cwd = dir.clone();
        assert!(edit(&i, &Overrides::with_text("")).is_some());
        // An assertion outside the test region is ordinary code.
        i.old_string = Some("pub fn f() -> u8 { assert!(true); 1 }".into());
        i.new_string = Some("pub fn f() -> u8 { 1 }".into());
        assert!(edit(&i, &Overrides::with_text("")).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
