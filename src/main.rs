//! nocheat: Claude Code hooks that block deleted tests, TODOs, and broken builds.

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new($pat).unwrap());
    };
}

mod audit;
mod config;
mod git;
mod installer;
mod pre_tool;
mod protocol;
mod runner;
mod state;

use clap::{Parser, Subcommand};
use protocol::{HookInput, Outcome, Parsed};
use state::State;

#[derive(Parser)]
#[command(
    name = "nocheat",
    version,
    about = "Hooks for Claude Code that block deleted tests, TODOs, and broken builds."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand, Clone, Copy, PartialEq)]
enum Cmd {
    /// Add nocheat's hooks to ~/.claude/settings.json (not needed with the plugin)
    Init,
    /// Remove nocheat's hooks from ~/.claude/settings.json
    Uninstall,
    /// Check git, installed hooks, state directory and schema drift
    Doctor,
    /// SessionStart hook: snapshot the working tree as the session baseline
    SessionStart,
    /// PreToolUse hook: deny hook bypasses, test deletion and assertion removal
    PreTool,
    /// Stop and SubagentStop hook: audit changes and run the build/test check
    Stop,
    /// TaskCompleted hook: same audit, blocks via exit code 2
    TaskCompleted,
}

fn main() {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Init => std::process::exit(installer::init_cmd(false)),
        Cmd::Uninstall => std::process::exit(installer::init_cmd(true)),
        Cmd::Doctor => std::process::exit(installer::doctor()),
        hook => {
            // Never let a bug in nocheat stop the user's session.
            std::panic::set_hook(Box::new(|info| {
                eprintln!("[nocheat] internal error ({info}); failing open.");
                std::process::exit(0);
            }));
            let mut raw = String::new();
            if let Err(e) = std::io::Read::read_to_string(&mut std::io::stdin(), &mut raw) {
                eprintln!("[nocheat] cannot read stdin ({e}); failing open.");
            }
            let input = match protocol::parse(&raw) {
                Parsed::Input(i) => i,
                Parsed::Drift(keys) => {
                    protocol::log_drift(&keys);
                    protocol::emit(Outcome::Allow)
                }
                Parsed::Invalid(why) => {
                    eprintln!("[nocheat] {why}; failing open.");
                    protocol::emit(Outcome::Allow)
                }
            };
            protocol::emit(run_hook(hook, &input))
        }
    }
}

fn save(st: &State) -> bool {
    st.save()
        .map_err(|e| eprintln!("[nocheat] cannot save session state: {e}"))
        .is_ok()
}

fn run_hook(hook: Cmd, input: &HookInput) -> Outcome {
    let mut st = State::load(&input.session_id);
    match hook {
        Cmd::SessionStart => {
            state::prune_old();
            if let Some(root) = git::find_root(&input.cwd) {
                if st.baseline(&root).1 {
                    save(&st);
                }
            }
            Outcome::Allow
        }
        Cmd::PreTool => {
            // Late install (no SessionStart yet): snapshot before the first tool runs.
            if git::find_root(&input.cwd).is_some_and(|r| st.baseline(&r).1) {
                save(&st);
            }
            pre_tool::check(input)
        }
        Cmd::Stop | Cmd::TaskCompleted => gate(&mut st, input, hook == Cmd::TaskCompleted),
        Cmd::Init | Cmd::Uninstall | Cmd::Doctor => Outcome::Allow,
    }
}

fn gate(st: &mut State, input: &HookInput, task: bool) -> Outcome {
    let mut v = Vec::new();
    if let Some(m) = audit::missing_repo(st, &input.cwd) {
        v.push(m);
    } else if let Some(a) = audit::run(input, st) {
        v = a.violations;
        let key = git::root_key(&a.root);
        if v.is_empty() && st.passed.get(&key) != Some(&a.fingerprint) {
            match runner::check(&a.root, &a.changes, &a.cfg) {
                runner::Check::Failed(m) => v.push(m),
                runner::Check::Passed => {
                    st.passed.insert(key, a.fingerprint);
                }
                runner::Check::Skipped => {}
            }
        }
    }
    if v.is_empty() {
        save(st);
        return Outcome::Allow;
    }
    let count = st.bump(&format!(
        "{}\n{}",
        if task { "task" } else { "stop" },
        v.join("\n")
    ));
    if !save(st) {
        eprintln!("[nocheat] cannot persist the loop counter; failing open.");
        return Outcome::Allow;
    }
    if count > state::MAX_BLOCKS {
        eprintln!(
            "[nocheat] Loop-breaker triggered after {} blocks; failing open.",
            state::MAX_BLOCKS
        );
        return Outcome::Allow;
    }
    let shown = v.len().min(15);
    let mut list: Vec<String> = v[..shown].iter().map(|x| format!("- {x}")).collect();
    if v.len() > shown {
        list.push(format!("- ...and {} more", v.len() - shown));
    }
    let report = format!(
        "[nocheat] Not finished yet (block {count} of {}):\n{}\nFix these before finishing. If the user explicitly asked for one of these changes, tell them nocheat flagged it.",
        state::MAX_BLOCKS,
        list.join("\n")
    );
    if task {
        Outcome::BlockTask(report)
    } else {
        Outcome::BlockStop(report)
    }
}
