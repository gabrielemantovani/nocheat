//! `nocheat init` (merge hooks into ~/.claude/settings.json) and `nocheat doctor`.

use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

pub const MATCHER: &str = "Bash|PowerShell|Edit|Write|MultiEdit";

/// (event, matcher, subcommand, timeout seconds)
const EVENTS: &[(&str, Option<&str>, &str, u64)] = &[
    ("SessionStart", None, "session-start", 30),
    ("PreToolUse", Some(MATCHER), "pre-tool", 30),
    ("Stop", None, "stop", 60),
    ("SubagentStop", None, "stop", 60),
    ("TaskCompleted", None, "task-completed", 60),
];

re!(OURS, r#"(?i)nocheat(\.exe)?["']?(\s|$)"#);

pub fn home() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var)
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

/// Current executable with forward slashes, safe to embed in JSON on Windows.
pub fn exe_path() -> String {
    std::env::current_exe()
        .map(|p| {
            p.to_string_lossy()
                .trim_start_matches(r"\\?\")
                .replace('\\', "/")
        })
        .unwrap_or_else(|_| "nocheat".into())
}

fn is_ours(h: &Value) -> bool {
    h.get("command")
        .and_then(Value::as_str)
        .is_some_and(|c| OURS.is_match(c))
}

/// Idempotently replaces nocheat's handlers in a Claude Code settings object.
/// With `exe` = None it only removes them (uninstall).
pub fn merge_claude(settings: &mut Value, exe: Option<&str>) -> Result<(), String> {
    let root = settings
        .as_object_mut()
        .ok_or("settings.json is not a JSON object")?;
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("\"hooks\" in settings.json is not an object")?;
    let mut emptied = Vec::new();
    for (event, matcher, sub, timeout) in EVENTS {
        let arr = hooks
            .entry(*event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or(format!("hooks.{event} in settings.json is not an array"))?;
        for g in arr.iter_mut() {
            if let Some(hs) = g.get_mut("hooks").and_then(Value::as_array_mut) {
                hs.retain(|h| !is_ours(h));
            }
        }
        arr.retain(|g| {
            g.get("hooks")
                .and_then(Value::as_array)
                .is_none_or(|h| !h.is_empty())
        });
        let Some(exe) = exe else {
            if arr.is_empty() {
                emptied.push(*event);
            }
            continue;
        };
        let mut group = Map::new();
        if let Some(m) = matcher {
            group.insert("matcher".into(), json!(m));
        }
        group.insert(
            "hooks".into(),
            json!([{"type": "command", "command": exe, "args": [sub], "timeout": timeout}]),
        );
        arr.push(Value::Object(group));
    }
    for event in emptied {
        hooks.remove(event);
    }
    Ok(())
}

/// Writes (or with `exe` = None, removes) nocheat's hooks in `~/.claude/settings.json`.
pub fn write_hooks(home: &Path, exe: Option<&str>) -> Result<PathBuf, String> {
    let path = home.join(".claude").join("settings.json");
    let mut v: Value = match std::fs::read_to_string(&path) {
        Ok(s) if !s.trim().is_empty() => serde_json::from_str(&s).map_err(|e| {
            format!(
                "{} is not valid JSON ({e}); leaving it untouched",
                path.display()
            )
        })?,
        Ok(_) => json!({}),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    merge_claude(&mut v, exe)?;
    let io = |e: std::io::Error| format!("cannot write {}: {e}", path.display());
    std::fs::create_dir_all(path.parent().unwrap_or(home)).map_err(io)?;
    if path.exists() {
        std::fs::copy(&path, path.with_extension("json.bak")).map_err(io)?;
    }
    let text = serde_json::to_string_pretty(&v).map_err(|e| e.to_string())? + "\n";
    std::fs::write(&path, text).map_err(io)?;
    Ok(path)
}

fn plugin_installed(home: &Path) -> bool {
    std::fs::read_to_string(home.join(".claude/plugins/installed_plugins.json"))
        .is_ok_and(|s| s.contains("\"nocheat@"))
}

pub fn init_cmd(remove: bool) -> i32 {
    let Some(home) = home() else {
        eprintln!("[nocheat] cannot find your home directory");
        return 1;
    };
    let exe = exe_path();
    match write_hooks(&home, (!remove).then_some(exe.as_str())) {
        Ok(p) if remove => {
            println!(
                "nocheat hooks removed from {} (previous file saved as settings.json.bak).",
                p.display()
            );
            println!("Restart Claude Code so the change takes effect. You can then delete {exe} and ~/.nocheat.");
            0
        }
        Ok(p) => {
            println!(
                "nocheat hooks written to {} (previous file saved as settings.json.bak).",
                p.display()
            );
            if plugin_installed(&home) {
                println!("warning: the nocheat plugin is also installed, so every hook would run twice. Use one or the other.");
            }
            println!("Restart Claude Code (or open /hooks) so it picks up the new hooks.");
            0
        }
        Err(e) => {
            eprintln!("[nocheat] {e}");
            1
        }
    }
}

pub fn doctor() -> i32 {
    let mut failed = false;
    let mut report = |level: &str, msg: String| {
        failed |= level == "FAIL";
        println!("{level:<5} {msg}");
    };
    match crate::git::command("git").arg("--version").output() {
        Ok(o) if o.status.success() => {
            report("ok", String::from_utf8_lossy(&o.stdout).trim().to_string())
        }
        _ => report(
            "FAIL",
            "git not found on PATH; nocheat's audit needs it".into(),
        ),
    }
    report("ok", format!("binary: {}", exe_path()));
    let Some(home) = home() else {
        report("FAIL", "cannot find home directory".into());
        return 1;
    };
    let settings = home.join(".claude").join("settings.json");
    let events: Vec<&str> = std::fs::read_to_string(&settings)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .map(|v| {
            EVENTS
                .iter()
                .map(|e| e.0)
                .filter(|ev| {
                    v.pointer(&format!("/hooks/{ev}"))
                        .and_then(Value::as_array)
                        .is_some_and(|groups| {
                            groups.iter().any(|g| {
                                g.get("hooks")
                                    .and_then(Value::as_array)
                                    .is_some_and(|hs| hs.iter().any(is_ours))
                            })
                        })
                })
                .collect()
        })
        .unwrap_or_default();
    let plugin = plugin_installed(&home);
    match (events.len(), plugin) {
        (0, false) => report(
            "FAIL",
            "no nocheat hooks found: install the plugin or run `nocheat init`".into(),
        ),
        (0, true) => report("ok", "installed as a Claude Code plugin".into()),
        (n, false) if n == EVENTS.len() => report(
            "ok",
            format!("hooks in {} for all {n} events", settings.display()),
        ),
        (n, false) => report(
            "warn",
            format!(
                "hooks in {} for only {n}/{} events: re-run `nocheat init`",
                settings.display(),
                EVENTS.len()
            ),
        ),
        (_, true) => report(
            "warn",
            "both the plugin and settings.json hooks are active; every hook runs twice".into(),
        ),
    }
    let dir = crate::protocol::state_dir();
    let probe = dir.join("doctor-probe");
    match std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&probe, "ok")) {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            report("ok", format!("state directory writable: {}", dir.display()));
        }
        Err(e) => report("FAIL", format!("cannot write {}: {e}", dir.display())),
    }
    match std::fs::read_to_string(dir.join("schema_drift.log")) {
        Ok(log) if !log.trim().is_empty() => report(
            "warn",
            format!(
                "{} unrecognised hook payload(s); latest: {}",
                log.lines().count(),
                log.lines().last().unwrap_or("")
            ),
        ),
        _ => report("ok", "no schema drift recorded".into()),
    }
    i32::from(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_is_idempotent_and_keeps_user_hooks() {
        let mut v = json!({
            "model": "opus",
            "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "node other.js"}]}]}
        });
        let exe = "C:/Users/me/.cargo/bin/nocheat.exe";
        merge_claude(&mut v, Some(exe)).unwrap();
        merge_claude(&mut v, Some(exe)).unwrap();
        assert_eq!(v["model"], "opus");
        let stop = v["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2, "{stop:?}");
        assert_eq!(stop[0]["hooks"][0]["command"], "node other.js");
        assert_eq!(stop[1]["hooks"][0]["command"], exe);
        assert_eq!(stop[1]["hooks"][0]["args"], json!(["stop"]));
        let pre = &v["hooks"]["PreToolUse"][0];
        assert_eq!(pre["matcher"], MATCHER);
        assert_eq!(pre["hooks"][0]["args"], json!(["pre-tool"]));
        assert_eq!(
            v["hooks"]["TaskCompleted"][0]["hooks"][0]["args"],
            json!(["task-completed"])
        );
        assert_eq!(
            v["hooks"]["SessionStart"][0]["hooks"][0]["args"],
            json!(["session-start"])
        );
    }

    #[test]
    fn uninstall_removes_only_nocheat() {
        let mut v = json!({
            "model": "opus",
            "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "node other.js"}]}]}
        });
        merge_claude(&mut v, Some("C:/bin/nocheat.exe")).unwrap();
        merge_claude(&mut v, None).unwrap();
        assert_eq!(
            v,
            json!({
                "model": "opus",
                "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "node other.js"}]}]}
            })
        );
    }

    #[test]
    fn init_writes_forward_slashes_and_backup() {
        let home = std::env::temp_dir().join(format!("nocheat-home-{}", std::process::id()));
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::write(home.join(".claude/settings.json"), "{\"theme\":\"dark\"}").unwrap();
        let p = write_hooks(&home, Some("C:/Program Files/nocheat/nocheat.exe")).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("C:/Program Files/nocheat/nocheat.exe"));
        assert!(!text.contains('\\'));
        assert!(home.join(".claude/settings.json.bak").exists());
        std::fs::write(home.join(".claude/settings.json"), "{broken").unwrap();
        assert!(write_hooks(&home, Some("x")).is_err());
        assert_eq!(
            std::fs::read_to_string(home.join(".claude/settings.json")).unwrap(),
            "{broken"
        );
        let _ = std::fs::remove_dir_all(home);
    }
}
