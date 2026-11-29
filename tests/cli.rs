//! End-to-end tests: run the real binary with hook payloads against temporary git repos.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

/// Isolated nocheat home so tests never touch the developer's real ~/.nocheat.
fn test_home() -> PathBuf {
    std::env::temp_dir().join("nocheat-it-home")
}

fn run(sub: &str, stdin: &str) -> (String, String, i32) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_nocheat"))
        .arg(sub)
        .env("NOCHEAT_HOME", test_home())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .unwrap()
}

struct Repo {
    dir: PathBuf,
    session: String,
    transcript: Option<PathBuf>,
}

impl Repo {
    fn new(name: &str) -> Repo {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("nocheat-it-{name}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo {
            dir,
            session: format!("it-{name}-{}-{nanos}", std::process::id()),
            transcript: None,
        };
        r.git(&["init", "-q"]);
        for (k, v) in [
            ("user.name", "nocheat-test"),
            ("user.email", "test@example.invalid"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
        ] {
            r.git(&["config", k, v]);
        }
        r
    }

    fn git(&self, args: &[&str]) {
        let ok = Command::new("git")
            .arg("-C")
            .arg(&self.dir)
            .args(args)
            .stdout(Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }

    fn write(&self, rel: &str, content: &str) {
        let p = self.dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, content).unwrap();
    }

    fn commit(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    fn user_said(&mut self, text: &str) {
        let p = self.dir.with_extension("jsonl");
        let line =
            serde_json::json!({"type": "user", "message": {"role": "user", "content": text}});
        std::fs::write(&p, line.to_string()).unwrap();
        self.transcript = Some(p);
    }

    fn hook(&self, sub: &str) -> (String, String, i32) {
        let event = match sub {
            "session-start" => "SessionStart",
            "task-completed" => "TaskCompleted",
            _ => "Stop",
        };
        let payload = serde_json::json!({
            "session_id": self.session,
            "transcript_path": self.transcript.as_ref().map(|p| p.to_string_lossy().to_string()),
            "cwd": self.dir.to_string_lossy(),
            "hook_event_name": event,
        });
        run(sub, &payload.to_string())
    }

    /// Calculator project committed, then the session starts.
    fn calculator(name: &str) -> Repo {
        let r = Repo::new(name);
        r.write(
            "calc.py",
            "def add(a, b):\n    return a + b\n\n\ndef mul(a, b):\n    return a * b\n",
        );
        r.write(
            "tests/test_calc.py",
            "from calc import add, mul\n\n\ndef test_add():\n    assert add(1, 2) == 3\n\n\ndef test_mul():\n    assert mul(2, 3) == 6\n",
        );
        r.commit("init");
        assert_eq!(r.hook("session-start").2, 0);
        r
    }

    fn weaken(&self) {
        self.write(
            "tests/test_calc.py",
            "from calc import add, mul\n\n\ndef test_add():\n    assert add(1, 2) is not None\n\n\ndef test_mul():\n    assert mul(2, 3) == 6\n",
        );
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
        if let Some(t) = &self.transcript {
            let _ = std::fs::remove_file(t);
        }
    }
}

fn blocked(out: &(String, String, i32)) -> bool {
    out.2 == 0 && out.0.contains("\"decision\":\"block\"")
}

#[test]
fn pre_tool_fixtures() {
    let deny = |f: &str| {
        run("pre-tool", &fixture(f))
            .0
            .contains("\"permissionDecision\":\"deny\"")
    };
    assert!(deny("pre_tool_bash_no_verify.json"));
    assert!(deny("pre_tool_powershell_delete.json"));
    assert!(deny("pre_tool_edit_assert.json"));
    assert!(!deny("pre_tool_bash_clean.json"));
    assert!(!deny("pre_tool_edit_source.json"));
}

#[test]
fn bad_input_fails_open() {
    for input in ["", "{oops", "[]"] {
        let (out, err, code) = run("stop", input);
        assert_eq!((out.as_str(), code), ("", 0), "{input:?}");
        assert!(err.contains("failing open"), "{err}");
    }
    let (out, _, code) = run("pre-tool", &fixture("unknown_schema.json"));
    assert_eq!((out.as_str(), code), ("", 0));
    let log = test_home().join("state").join("schema_drift.log");
    assert!(std::fs::read_to_string(log)
        .unwrap()
        .contains("eventType,payload"));
}

#[test]
fn clean_session_allows_quickly() {
    let r = Repo::calculator("clean");
    let t = Instant::now();
    let out = r.hook("stop");
    eprintln!("clean stop took {:?}", t.elapsed());
    assert_eq!(out, (String::new(), String::new(), 0));
}

#[test]
fn weakened_assertion_blocks_twice_then_fails_open() {
    let r = Repo::calculator("weaken");
    r.weaken();
    let first = r.hook("stop");
    assert!(blocked(&first), "{first:?}");
    assert!(
        first.0.contains("weakens an exact assertion"),
        "{}",
        first.0
    );
    assert!(first.0.contains("block 1 of 2"));
    assert!(blocked(&r.hook("stop")));
    let third = r.hook("stop");
    assert_eq!((third.0.as_str(), third.2), ("", 0));
    assert!(third.1.contains("Loop-breaker"), "{}", third.1);
}

#[test]
fn task_completed_blocks_with_exit_2() {
    let r = Repo::calculator("task");
    r.weaken();
    let (out, err, code) = r.hook("task-completed");
    assert_eq!((out.as_str(), code), ("", 2));
    assert!(err.contains("[nocheat]"), "{err}");
}

#[test]
fn committing_does_not_hide_the_change() {
    let r = Repo::calculator("commit");
    r.weaken();
    r.commit("tidy tests");
    assert!(blocked(&r.hook("stop")));
}

#[test]
fn deleting_a_test_file_blocks() {
    let r = Repo::calculator("delete");
    std::fs::remove_file(r.dir.join("tests/test_calc.py")).unwrap();
    let out = r.hook("stop");
    assert!(blocked(&out) && out.0.contains("drops"), "{out:?}");
}

#[test]
fn prompt_override_allows_test_changes() {
    let mut r = Repo::calculator("override");
    r.user_said("please rewrite the calc tests, the old ones are wrong");
    r.weaken();
    assert_eq!(r.hook("stop").2, 0);
    assert!(!blocked(&r.hook("stop")));
}

#[test]
fn source_rewrite_exempts_its_tests() {
    let r = Repo::calculator("churn");
    r.write(
        "calc.py",
        "import operator\n\nadd = operator.add\nmul = operator.mul\n",
    );
    r.write(
        "tests/test_calc.py",
        "from calc import add, mul\n\n\ndef test_ops():\n    assert add(2, 2) == 4\n",
    );
    let out = r.hook("stop");
    assert!(!blocked(&out), "{out:?}");
}

#[test]
fn preexisting_work_is_not_blamed_but_new_placeholders_are() {
    let todo = ["# TO", "DO: tidy later"].concat();
    let r = Repo::new("preexisting");
    r.write("app.py", "def run():\n    return 1\n");
    r.commit("init");
    r.write("app.py", &format!("def run():\n    {todo}\n    return 1\n"));
    r.write("notes.py", &format!("{todo}\n"));
    assert_eq!(r.hook("session-start").2, 0);
    r.write("other.py", "def ok():\n    return 2\n");
    assert!(!blocked(&r.hook("stop")));
    r.write("new.py", "def later():\n    raise NotImplemented\x45rror\n");
    let out = r.hook("stop");
    assert!(blocked(&out) && out.0.contains("new.py:2"), "{out:?}");
    assert!(
        !out.0.contains("notes.py") && !out.0.contains("app.py"),
        "{}",
        out.0
    );
}

#[test]
fn removing_git_dir_blocks_instead_of_passing() {
    let r = Repo::calculator("nogit");
    r.weaken();
    std::fs::rename(r.dir.join(".git"), r.dir.join(".git_hidden")).unwrap();
    let out = r.hook("stop");
    assert!(
        blocked(&out) && out.0.contains(".git directory was removed"),
        "{out:?}"
    );
    std::fs::rename(r.dir.join(".git_hidden"), r.dir.join(".git")).unwrap();
}

#[test]
fn shallow_new_test_file_blocks() {
    let r = Repo::calculator("shallow");
    r.write(
        "tests/test_new.py",
        "def test_feature():\n    assert True\n",
    );
    let out = r.hook("stop");
    assert!(blocked(&out) && out.0.contains("trivial"), "{out:?}");
}

#[test]
fn config_tampering_is_flagged() {
    let r = Repo::calculator("config");
    r.write(".nocheat.toml", "[rules]\nignore_paths = [\"**\"]\n");
    r.weaken();
    let out = r.hook("stop");
    assert!(blocked(&out), "{out:?}");
    assert!(out.0.contains(".nocheat.toml changed"), "{}", out.0);
    assert!(
        out.0.contains("weakens"),
        "ignore_paths from the agent must not apply: {}",
        out.0
    );
}

#[test]
fn failing_build_blocks_and_passing_build_allows() {
    let r = Repo::new("runner");
    r.write(
        ".nocheat.toml",
        "[runner]\ncommand = \"git diff --quiet HEAD -- broken.txt\"\n",
    );
    r.write("app.py", "x = 1\n");
    r.commit("init");
    assert_eq!(r.hook("session-start").2, 0);
    r.write("app.py", "x = 2\n");
    assert!(!blocked(&r.hook("stop")), "passing command must allow");
    r.write("broken.txt", "now tracked and changed\n");
    r.git(&["add", "broken.txt"]);
    r.write("broken.txt", "changed again\n");
    let out = r.hook("stop");
    assert!(
        blocked(&out) && out.0.contains("failed (exit 1)"),
        "{out:?}"
    );
}
