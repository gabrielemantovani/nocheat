//! Hook stdin parsing (schema-resilient) and harness output contracts.

use serde_json::Value;
use std::io::Write;
use std::path::PathBuf;

#[derive(Debug, Default)]
pub struct HookInput {
    pub session_id: String,
    pub cwd: PathBuf,
    pub transcript_path: Option<PathBuf>,
    pub tool_name: String,
    pub command: Option<String>,
    pub file_path: Option<String>,
    pub old_string: Option<String>,
    pub new_string: Option<String>,
    pub content: Option<String>,
    /// MultiEdit `edits: [{old_string, new_string}]`.
    pub edits: Vec<(String, String)>,
}

#[derive(Debug)]
pub enum Parsed {
    Input(Box<HookInput>),
    /// Valid JSON object without any key we recognise: its top-level keys.
    Drift(Vec<String>),
    Invalid(String),
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Allow,
    DenyTool(String),
    BlockStop(String),
    BlockTask(String),
}

const KNOWN_KEYS: &[&str] = &[
    "session_id",
    "sessionId",
    "tool_name",
    "toolName",
    "hook_event_name",
    "hookEventName",
    "transcript_path",
    "transcriptPath",
    "cwd",
];

fn first<'a>(v: &'a Value, pointers: &[&str]) -> Option<&'a Value> {
    pointers
        .iter()
        .find_map(|p| v.pointer(p).filter(|x| !x.is_null()))
}

/// Strings as-is; arrays (command vectors) joined with spaces.
fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Array(a) => Some(
            a.iter()
                .map(|x| {
                    x.as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| x.to_string())
                })
                .collect::<Vec<_>>()
                .join(" "),
        ),
        _ => None,
    }
}

pub fn parse(raw: &str) -> Parsed {
    // Windows PowerShell prepends a byte-order mark when piping into native programs.
    let raw = raw.trim_start_matches('\u{feff}');
    if raw.trim().is_empty() {
        return Parsed::Invalid("empty stdin".into());
    }
    let v: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(e) => return Parsed::Invalid(format!("invalid JSON on stdin: {e}")),
    };
    let Some(obj) = v.as_object() else {
        return Parsed::Invalid("stdin JSON is not an object".into());
    };
    if !KNOWN_KEYS.iter().any(|k| obj.contains_key(*k)) {
        return Parsed::Drift(obj.keys().cloned().collect());
    }
    let s = |p: &[&str]| first(&v, p).and_then(text);
    let edits = first(&v, &["/tool_input/edits", "/input/edits"])
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|e| {
                    let f = |k: &str| e.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                    (f("old_string"), f("new_string"))
                })
                .collect()
        })
        .unwrap_or_default();
    Parsed::Input(Box::new(HookInput {
        session_id: s(&["/session_id", "/sessionId"]).unwrap_or_else(|| "default-session".into()),
        cwd: s(&["/cwd", "/working_directory", "/workingDirectory"])
            .map(PathBuf::from)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default(),
        transcript_path: s(&["/transcript_path", "/transcriptPath"]).map(PathBuf::from),
        tool_name: s(&["/tool_name", "/toolName", "/name"]).unwrap_or_default(),
        command: s(&["/tool_input/command", "/tool_input/cmd", "/input/command"]),
        file_path: s(&[
            "/tool_input/file_path",
            "/tool_input/path",
            "/input/file_path",
        ]),
        old_string: s(&["/tool_input/old_string", "/input/old_string"]),
        new_string: s(&["/tool_input/new_string", "/input/new_string"]),
        content: s(&["/tool_input/content", "/input/content"]),
        edits,
    }))
}

/// `~/.nocheat/state` (or `$NOCHEAT_HOME/state`): per-user, unlike a shared temp directory.
pub fn state_dir() -> PathBuf {
    std::env::var_os("NOCHEAT_HOME")
        .map(PathBuf::from)
        .or_else(|| crate::installer::home().map(|h| h.join(".nocheat")))
        .unwrap_or_else(std::env::temp_dir)
        .join("state")
}

pub fn log_drift(keys: &[String]) {
    let dir = state_dir();
    let line = format!(
        "{} unrecognised hook payload keys: {}\n",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        keys.join(",")
    );
    let res = std::fs::create_dir_all(&dir).and_then(|_| {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("schema_drift.log"))?
            .write_all(line.as_bytes())
    });
    if let Err(e) = res {
        eprintln!("[nocheat] could not write schema_drift.log: {e}");
    }
}

/// (stdout, stderr, exit code) for an outcome.
pub fn render(o: &Outcome) -> (String, String, i32) {
    match o {
        Outcome::Allow => (String::new(), String::new(), 0),
        Outcome::DenyTool(r) => (
            serde_json::json!({"hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "deny",
                "permissionDecisionReason": r}})
            .to_string(),
            String::new(),
            0,
        ),
        Outcome::BlockStop(r) => (
            serde_json::json!({"decision": "block", "reason": r}).to_string(),
            String::new(),
            0,
        ),
        Outcome::BlockTask(r) => (String::new(), r.clone(), 2),
    }
}

pub fn emit(o: Outcome) -> ! {
    let (out, err, code) = render(&o);
    if !out.is_empty() {
        println!("{out}");
    }
    if !err.is_empty() {
        eprintln!("{err}");
    }
    let _ = std::io::stdout().flush();
    std::process::exit(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(raw: &str) -> HookInput {
        match parse(raw) {
            Parsed::Input(i) => *i,
            other => panic!("expected input, got {other:?}"),
        }
    }

    #[test]
    fn claude_bash_fixture() {
        let i = input(include_str!(
            "../tests/fixtures/pre_tool_bash_no_verify.json"
        ));
        assert_eq!(i.tool_name, "Bash");
        assert_eq!(i.session_id, "fixture-session");
        assert_eq!(
            i.command.as_deref(),
            Some("git commit --no-verify -m \"wip\"")
        );
    }

    #[test]
    fn aliases_and_array_command() {
        let i = input(
            r#"{"sessionId":"s1","toolName":"Bash","workingDirectory":"/w","input":{"command":["git","push","--no-verify"]}}"#,
        );
        assert_eq!(i.session_id, "s1");
        assert_eq!(i.cwd, PathBuf::from("/w"));
        assert_eq!(i.command.as_deref(), Some("git push --no-verify"));
    }

    #[test]
    fn multiedit_edits() {
        let i = input(
            r#"{"session_id":"s","tool_name":"MultiEdit","tool_input":{"file_path":"a","edits":[{"old_string":"x","new_string":"y"}]}}"#,
        );
        assert_eq!(i.edits, vec![("x".to_string(), "y".to_string())]);
    }

    #[test]
    fn drift_and_invalid() {
        assert!(matches!(parse(""), Parsed::Invalid(_)));
        assert!(matches!(parse("{not json"), Parsed::Invalid(_)));
        assert!(matches!(parse("[1]"), Parsed::Invalid(_)));
        assert!(matches!(
            parse("\u{feff}{\"session_id\":\"s\"}"),
            Parsed::Input(_)
        ));
        match parse(include_str!("../tests/fixtures/unknown_schema.json")) {
            Parsed::Drift(k) => assert_eq!(k, vec!["eventType", "payload"]),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn render_contracts() {
        let (out, _, code) = render(&Outcome::DenyTool("no".into()));
        assert_eq!(code, 0);
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["hookSpecificOutput"]["permissionDecision"], "deny");
        let (out, _, code) = render(&Outcome::BlockStop("r".into()));
        assert_eq!(
            (out.as_str(), code),
            (r#"{"decision":"block","reason":"r"}"#, 0)
        );
        assert_eq!(
            render(&Outcome::BlockTask("r".into())),
            (String::new(), "r".into(), 2)
        );
        assert_eq!(render(&Outcome::Allow), (String::new(), String::new(), 0));
    }
}
