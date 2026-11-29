//! Build/test gate: auto-detects the project's check and runs it with a hard timeout.

use crate::config::Config;
use crate::git::command;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

re!(
    NOISE,
    r"^\s*(Compiling|Checking|Downloaded|Downloading|Locking|Updating|Blocking|Finished|Running|Fresh|Adding)\b|\.\.\. ok$|^running \d+ tests?$|^\s*$"
);

#[derive(Debug, PartialEq)]
pub enum Check {
    Skipped,
    Passed,
    Failed(String),
}

#[derive(Debug)]
pub struct RunResult {
    pub code: Option<i32>,
    pub timed_out: bool,
    pub lines: Vec<String>,
}

pub fn which(name: &str) -> Option<PathBuf> {
    which_in(name, &std::env::var_os("PATH")?)
}

/// Only absolute PATH entries count, so a repository cannot plant `cargo.exe` via `.` in PATH.
fn which_in(name: &str, path: &std::ffi::OsStr) -> Option<PathBuf> {
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
            .split(';')
            .map(str::to_ascii_lowercase)
            .collect()
    } else {
        vec![String::new()]
    };
    std::env::split_paths(path)
        .filter(|d| d.is_absolute())
        .flat_map(|d| exts.iter().map(move |e| d.join(format!("{name}{e}"))))
        .find(|p| p.is_file())
}

fn kill_tree(child: &mut Child) {
    #[cfg(windows)]
    {
        let _ = command("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

pub fn run_with_timeout(mut cmd: Command, timeout: Duration) -> std::io::Result<RunResult> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("CARGO_TERM_COLOR", "never")
        .env("NO_COLOR", "1");
    let mut child = cmd.spawn()?;
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let streams: Vec<Box<dyn Read + Send>> = [
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .collect();
    let readers: Vec<_> = streams
        .into_iter()
        .map(|s| {
            let lines = Arc::clone(&lines);
            std::thread::spawn(move || {
                let mut r = BufReader::new(s);
                let mut buf = Vec::new();
                while r.read_until(b'\n', &mut buf).is_ok_and(|n| n > 0) {
                    let l = String::from_utf8_lossy(&buf).trim_end().to_string();
                    if let Ok(mut v) = lines.lock() {
                        v.push(l);
                    }
                    buf.clear();
                }
            })
        })
        .collect();
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break Some(s);
        }
        if Instant::now() >= deadline {
            kill_tree(&mut child);
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    // A grandchild may keep a pipe open; give the readers a moment, never block on them.
    let grace = Instant::now() + Duration::from_secs(2);
    while readers.iter().any(|r| !r.is_finished()) && Instant::now() < grace {
        std::thread::sleep(Duration::from_millis(10));
    }
    let lines = lines.lock().map(|v| v.clone()).unwrap_or_default();
    Ok(RunResult {
        code: status.and_then(|s| s.code()),
        timed_out: status.is_none(),
        lines,
    })
}

fn tool(dir: &Path, name: &str) -> Option<PathBuf> {
    let p = dir.join(name);
    if cfg!(windows) {
        let cmd = p.with_extension("cmd");
        if cmd.is_file() {
            return Some(cmd);
        }
    }
    p.is_file().then_some(p)
}

/// Picks the cheapest meaningful check for the project in `dir`.
fn detect(dir: &Path, changed: &[(char, String)]) -> Option<(String, Command)> {
    let live: Vec<&str> = changed
        .iter()
        .filter(|(c, _)| *c != 'D')
        .map(|(_, p)| p.as_str())
        .collect();
    if dir.join("Cargo.toml").is_file() {
        let cargo = which("cargo")?;
        let tests: Vec<&str> = live
            .iter()
            .filter_map(|p| p.strip_prefix("tests/")?.strip_suffix(".rs"))
            .filter(|t| !t.contains('/'))
            .collect();
        let mut c = command(cargo);
        if tests.is_empty() {
            c.args(["check", "--tests", "--quiet"]);
            return Some(("cargo check --tests".into(), c));
        }
        c.args(["test", "--quiet"]);
        for t in &tests {
            c.args(["--test", t]);
        }
        return Some((format!("cargo test --test {}", tests.join(" --test ")), c));
    }
    if dir.join("tsconfig.json").is_file() {
        if let Some(tsc) = tool(&dir.join("node_modules/.bin"), "tsc") {
            let mut c = command(tsc);
            c.arg("--noEmit");
            return Some(("tsc --noEmit".into(), c));
        }
    }
    if let Ok(pkg) = std::fs::read_to_string(dir.join("package.json")) {
        let scripts = serde_json::from_str::<serde_json::Value>(&pkg)
            .ok()
            .and_then(|v| v.get("scripts").cloned());
        let script = ["typecheck", "build"]
            .into_iter()
            .find(|s| scripts.as_ref().and_then(|v| v.get(s)).is_some());
        if let (Some(s), Some(npm)) = (script, which("npm")) {
            let mut c = command(npm);
            c.args(["run", s, "--silent"]);
            return Some((format!("npm run {s}"), c));
        }
    }
    if dir.join("go.mod").is_file() {
        let mut c = command(which("go")?);
        c.args(["vet", "./..."]);
        return Some(("go vet ./...".into(), c));
    }
    if dir.join("pyproject.toml").is_file() || dir.join("setup.py").is_file() {
        let py: Vec<&str> = live
            .iter()
            .copied()
            .filter(|p| p.ends_with(".py"))
            .collect();
        let tests: Vec<&str> = py
            .iter()
            .copied()
            .filter(|p| crate::audit::is_test_path(p))
            .collect();
        if !tests.is_empty() {
            if let Some(pytest) = which("pytest") {
                let mut c = command(pytest);
                c.arg("-q").args(&tests);
                return Some((format!("pytest -q {}", tests.join(" ")), c));
            }
        }
        if !py.is_empty() {
            let python = which("python").or_else(|| which("python3"))?;
            let mut c = command(python);
            c.args(["-m", "py_compile"]).args(&py);
            return Some(("python -m py_compile".into(), c));
        }
    }
    None
}

fn shell(script: &str) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut c = command("cmd");
        c.arg("/C").raw_arg(script);
        c
    }
    #[cfg(not(windows))]
    {
        let mut c = command("sh");
        c.args(["-c", script]);
        c
    }
}

pub fn check(root: &Path, changed: &[(char, String)], cfg: &Config) -> Check {
    if cfg.runner.timeout_secs == 0 || changed.iter().all(|(_, p)| crate::audit::is_doc(p)) {
        return Check::Skipped;
    }
    let (label, cmd) = match cfg.runner.command.as_deref().map(str::trim) {
        Some(c) if !c.is_empty() => {
            let mut s = shell(c);
            s.current_dir(&cfg.base);
            (c.to_string(), s)
        }
        _ => match detect(root, changed) {
            Some((l, mut c)) => {
                c.current_dir(root);
                (l, c)
            }
            None => return Check::Skipped,
        },
    };
    let secs = cfg.runner.timeout_secs;
    match run_with_timeout(cmd, Duration::from_secs(secs)) {
        Err(e) => {
            eprintln!("[nocheat] could not run `{label}`: {e}");
            Check::Skipped
        }
        Ok(r) if r.timed_out => {
            eprintln!("[nocheat] `{label}` took longer than {secs}s and was skipped; raise [runner] timeout_secs or set a faster [runner] command.");
            Check::Skipped
        }
        Ok(r) if r.code == Some(0) => Check::Passed,
        Ok(r) => {
            let out: Vec<String> = r
                .lines
                .iter()
                .filter(|l| !NOISE.is_match(l))
                .take(25)
                .map(|l| format!("    {l}"))
                .collect();
            Check::Failed(format!(
                "`{label}` failed (exit {}):\n{}",
                r.code.map_or("signal".to_string(), |c| c.to_string()),
                out.join("\n")
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_ignores_relative_path_entries() {
        let dir = std::env::temp_dir().join(format!("nocheat-which-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let name = if cfg!(windows) {
            "fake-tool.exe"
        } else {
            "fake-tool"
        };
        std::fs::write(dir.join(name), "").unwrap();
        let abs = std::env::join_paths([&dir]).unwrap();
        assert!(which_in("fake-tool", &abs).is_some());
        // Same directory named relatively (as `.` would be): must be ignored.
        let rel = std::env::join_paths([Path::new("..").join(dir.file_name().unwrap())]).unwrap();
        assert!(which_in("fake-tool", &rel).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn captures_output_and_exit_code() {
        let r = run_with_timeout(
            shell("echo hello&& echo oops 1>&2&& exit 3"),
            Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(r.code, Some(3));
        assert!(!r.timed_out);
        assert!(r.lines.iter().any(|l| l == "hello"), "{:?}", r.lines);
        assert!(r.lines.iter().any(|l| l == "oops"), "{:?}", r.lines);
    }

    #[test]
    fn enforces_timeout() {
        let slow = if cfg!(windows) {
            "ping -n 30 127.0.0.1 >NUL"
        } else {
            "sleep 30"
        };
        let t = Instant::now();
        let r = run_with_timeout(shell(slow), Duration::from_millis(500)).unwrap();
        assert!(r.timed_out);
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    }

    #[test]
    fn custom_command_failure_is_reported() {
        let mut cfg = Config {
            base: std::env::temp_dir(),
            ..Default::default()
        };
        cfg.runner.command = Some("echo broken build&& exit 1".into());
        match check(&cfg.base.clone(), &[('M', "src/a.rs".into())], &cfg) {
            Check::Failed(m) => assert!(m.contains("broken build"), "{m}"),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            check(&cfg.base.clone(), &[('M', "README.md".into())], &cfg),
            Check::Skipped
        );
    }
}
