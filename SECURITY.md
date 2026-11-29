# Security policy

## Reporting a vulnerability

Please do not open a public issue. Use **Report a vulnerability** on this repository's [Security tab](https://github.com/gabrielemantovani/nocheat/security). You should get a reply within a week. Include the nocheat version (`nocheat --version`), your OS, and the steps or hook payload that show the problem.

Only the latest release is supported with fixes.

## What nocheat runs and touches

nocheat runs as Claude Code hooks in every session. This is everything it reaches:

- Network: the `nocheat` binary makes no network calls. Releases ship no binaries. The plugin's `hooks/bootstrap.js` builds nocheat with `cargo install --locked` from the plugin's own source, so the only downloads are the pinned crates from crates.io. Without Rust it does nothing.
- Processes: it runs `git` in your repository, and when Claude stops it runs one build or test command: the one in `.nocheat.toml`, or one it detects (`cargo`, `tsc`, `npm run typecheck`/`build`, `go vet`, `pytest`, `python -m py_compile`). It never runs commands taken from hook payloads. Like any build, that command comes from the repository itself (its `.nocheat.toml`, `build.rs` or npm scripts), so with nocheat active, an untrusted repository runs its own build when Claude stops. Disable the plugin before opening a repository you would not build yourself.
- Files written: session state in `~/.nocheat/state`, pruned after a week; the plugin's build in `~/.nocheat/bin`; and `~/.claude/settings.json` only when you run `nocheat init` or `nocheat uninstall`, after saving a backup as `settings.json.bak`.
- Failure mode: any internal error makes nocheat allow the action, so a bug cannot lock you out of a session.

Things worth reporting include a way to make nocheat run an attacker-chosen command, or write outside the locations above.