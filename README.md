<p align="center">
  <img src="assets/banner.svg" alt="nocheat: Claude Code hooks that block deleted tests, TODOs, and broken builds" width="100%">
</p>

<p align="center">
  <a href="https://github.com/gabrielemantovani/nocheat/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/gabrielemantovani/nocheat/actions/workflows/ci.yml/badge.svg"></a>
  <a href="https://github.com/gabrielemantovani/nocheat/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/gabrielemantovani/nocheat?color=b08d57&cacheSeconds=3600"></a>
  <a href="LICENSE"><img alt="License: GPL-3.0" src="https://img.shields.io/badge/license-GPL--3.0-8c9096"></a>
  <img alt="Platform: Windows x64" src="https://img.shields.io/badge/platform-Windows%20x64-8c9096">
</p>

Coding agents under pressure to finish sometimes delete a failing test, loosen an assertion or skip the git hooks to get a green run. nocheat catches those moves. It runs as Claude Code hooks, so it works in every permission mode, including `--dangerously-skip-permissions`, and the model cannot switch it off.

## Install

Releases carry no binaries. You build nocheat from source on your own machine. Pick one route; installing both makes every hook run twice. Claude Code picks up new hooks after a restart, and `nocheat doctor` checks the setup.

### Requirements

| Tool | Needed for | Download | Or with winget |
| --- | --- | --- | --- |
| Rust | both routes | [rustup-init.exe](https://win.rustup.rs/x86_64) ([rustup.rs](https://rustup.rs)) | `winget install Rustlang.Rustup` |
| C++ build tools | both routes (Rust uses them to link on Windows) | [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/), "Desktop development with C++" | offered by `rustup-init.exe` on first run |
| Git | both routes | [git-scm.com](https://git-scm.com/downloads/win) | `winget install Git.Git` |
| Node.js | plugin only | [nodejs.org](https://nodejs.org/en/download) (LTS) | `winget install OpenJS.NodeJS.LTS` |

Open a new terminal after installing them so `cargo` is on your `PATH`, and check with `cargo --version`. If you already have Visual Studio 2022 with C++ installed, you can skip the build tools.

### Command line (recommended)

In PowerShell:

```
cargo install --git https://github.com/gabrielemantovani/nocheat --locked
nocheat init
```

`cargo install` puts `nocheat.exe` in `%USERPROFILE%\.cargo\bin`. `nocheat init` adds the hooks to `%USERPROFILE%\.claude\settings.json` and saves the old file as `settings.json.bak`. To pin a release, add `--tag v0.1.3`.

### Claude Code plugin (also needs Node.js)

In Claude Code:

```
/plugin marketplace add gabrielemantovani/nocheat
/plugin install nocheat@nocheat
```

The first hook builds nocheat from the plugin's own source into `%USERPROFILE%\.nocheat\bin` in the background. That takes a minute or two, and nocheat stays out of the way until it is done.

### Update or remove

Command line: run the `cargo install` line again with `--force` to update. To remove, run `nocheat uninstall`, which takes its hooks out of `settings.json` and leaves everything else alone, then `cargo uninstall nocheat` and delete `%USERPROFILE%\.nocheat`.

Plugin, from a terminal: `claude plugin marketplace update nocheat`, then `claude plugin update nocheat@nocheat`; the next hook rebuilds the binary. To remove: `claude plugin uninstall nocheat@nocheat` and `claude plugin marketplace remove nocheat`.

## What Claude sees

<p align="center">
  <img src="assets/demo.svg" alt="Three real nocheat responses: a --no-verify commit denied, a test deletion denied, and a stop blocked for a weakened assertion and a todo placeholder" width="100%">
</p>

These are nocheat's actual messages. Claude gets them as the reason a command was denied or its turn was sent back, and usually fixes the code. If the user asked for the change, Claude tells them nocheat flagged it.

## How it works

<p align="center">
  <img src="assets/how-it-works.svg" alt="How nocheat works: snapshot at session start, deny shortcuts before each command or edit, audit and build-check when Claude stops" width="100%">
</p>

When a session starts, nocheat snapshots the working tree (`git stash create`, which leaves your files alone). Every later check compares against that snapshot, so your own uncommitted work from before the session is never blamed on the agent, and the agent cannot hide a change by committing it.

## What it blocks

| When | What | Result |
| --- | --- | --- |
| Before a shell command | `git commit/push --no-verify`, `git commit -n`, `core.hooksPath`, `HUSKY=0` | Denied |
| Before a shell command | `rm`, `del`, `Remove-Item`, `git rm`, `find -delete` on test files | Denied |
| Before an edit | Removing assertions or tests, weakening an exact assertion, adding `.skip`, `#[ignore]`, `@pytest.mark.skip`, `.only` | Denied |
| Before a command or edit | Touching `.nocheat.toml`, nocheat's own files, `.git`, `.husky`, the session transcript, or `disableAllHooks` in Claude settings | Denied |
| When Claude stops or a task is marked done | Dropped or weakened assertions, skip markers, expected values changed alongside the implementation | Sent back to work |
| When Claude stops or a task is marked done | New test files with no real assertions (`assert True`) | Sent back to work |
| When Claude stops or a task is marked done | New `TODO`, `FIXME`, `todo!()`, `unimplemented!()`, `NotImplementedError`, empty `catch {}`, `except: pass` | Sent back to work |
| When Claude stops or a task is marked done | A failing build or test run, or a `.git` directory that disappeared | Sent back to work |

Test code means files such as `tests/`, `foo_test.rs`, `foo.test.ts`, `test_foo.py`, `FooTest.java`, plus everything below `#[cfg(test)]` in a Rust file.

The build check picks the first match in the repository root:

| Project | Command |
| --- | --- |
| `Cargo.toml` | `cargo test --test <name>` for changed files in `tests/`, else `cargo check --tests` |
| `tsconfig.json` with local TypeScript | `node_modules/.bin/tsc --noEmit` |
| `package.json` | `npm run typecheck`, else `npm run build` |
| `go.mod` | `go vet ./...` |
| `pyproject.toml` or `setup.py` | `pytest -q <changed test files>`, else `python -m py_compile <changed files>` |

It is skipped when only documentation changed, or when the same change set already passed. A run that takes longer than the timeout (25 seconds by default) is skipped and does not block, so a cold build of a large project is not treated as a failure.

## When you want the change

If your latest message asks for it, nocheat steps aside:

- "delete the old tests", "refactor the auth module", "rewrite these specs" or any mention of mocking allows test changes;
- mentioning `--no-verify` allows skipping hooks;
- mentioning nocheat allows editing its configuration.

A negated request does not count: "don't delete the tests" or "never use --no-verify" keeps the block in place.

## Loop-breaker

The same problem blocks Claude at most twice per session. On the third attempt nocheat lets it finish and prints a warning, so a disagreement never traps a session. Timings and line numbers are ignored when deciding whether two reports are the same problem.

## Configuration

Optional `.nocheat.toml` in the repository root:

```toml
[runner]
# Replaces auto-detection. Runs through cmd /C on Windows, sh -c elsewhere.
command = "cargo test --workspace"
# Seconds before the check is skipped. 0 turns the build check off.
timeout_secs = 25

[rules]
# Paths nocheat ignores. `*` matches within a folder, `**` across folders,
# a plain path matches itself and everything under it.
ignore_paths = ["vendor/", "generated/**", "tests/fixtures"]
```

Changes the agent makes to this file during a session do not apply to that session.

## Limits

- The checks are pattern rules. They catch the common shortcuts, and an agent with a shell that is set on beating a rule can still find a way around it.
- A determined agent gets through on its third attempt, because the loop-breaker lets every session finish.
- Changes made through shell commands, such as `sed -i` on a test, are only caught when Claude stops.
- Tested on Windows x64. It builds on macOS and Linux, but those are not tested yet.

## Troubleshooting

- `nocheat doctor` reports git, hook installation, state directory access and unrecognised hook payloads.
- Session state lives in `~/.nocheat/state` and is pruned after a week.
- Any internal error makes nocheat allow the action and print a note on stderr.

## Security

nocheat never calls a model and the binary makes no network calls. What it runs and writes is listed in [SECURITY.md](SECURITY.md), along with how to report a vulnerability.

## License

GPL-3.0. See [LICENSE](LICENSE).