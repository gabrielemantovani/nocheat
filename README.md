# nocheat

Hooks for Claude Code that block deleted tests, TODOs, and broken builds.

## Install

As a Claude Code plugin (needs Node.js on `PATH`):

```
/plugin marketplace add gabrielemantovani/nocheat
/plugin install nocheat@nocheat
```

Or as a standalone binary, wired into `~/.claude/settings.json`:

```
cargo install --git https://github.com/gabrielemantovani/nocheat
nocheat init
```

You can also download `nocheat-x86_64-pc-windows-msvc.exe` from [Releases](https://github.com/gabrielemantovani/nocheat/releases), rename it to `nocheat.exe`, put it on your `PATH` and run `nocheat init`. Use the plugin or `init`, not both. `nocheat doctor` checks the setup.

Prebuilt binaries are Windows x64 only for now. On other systems the plugin builds from source with `cargo` the first time it runs.

## The problem

Coding agents under pressure to finish sometimes make the checks pass instead of the code. They delete a failing test, change `assert_eq!(x, 3)` to `assert!(x.is_some())`, commit with `--no-verify`, leave `todo!()` behind, or say "all tests pass" without running them. nocheat runs as Claude Code hooks, so it works in every mode, including `--dangerously-skip-permissions`, and the model cannot skip it.

## What it blocks

| When | What | How |
| --- | --- | --- |
| Before a shell command | `git commit/push --no-verify`, `git commit -n`, `core.hooksPath`, `HUSKY=0` | Denies the command |
| Before a shell command | `rm`, `del`, `Remove-Item`, `git rm`, `find -delete` on test files | Denies the command |
| Before an edit | Removing assertions or tests, weakening an exact assertion, adding `.skip`, `#[ignore]`, `@pytest.mark.skip`, `.only` | Denies the edit |
| Before an edit | Changes to `.nocheat.toml`, `.git/hooks`, `.husky`, or `disableAllHooks` in Claude settings | Denies the edit |
| When Claude stops or a task is marked done | Dropped or weakened assertions, skip markers, expected values changed alongside the implementation | Sends Claude back to work |
| When Claude stops or a task is marked done | New test files with no real assertions (`assert True`) | Sends Claude back to work |
| When Claude stops or a task is marked done | New `TODO`, `FIXME`, `todo!()`, `unimplemented!()`, `NotImplementedError`, empty `catch {}`, `except: pass` | Sends Claude back to work |
| When Claude stops or a task is marked done | A failing build or test run (see below) | Sends Claude back to work |

Test code means files such as `tests/`, `foo_test.rs`, `foo.test.ts`, `test_foo.py`, `FooTest.java`, plus everything below `#[cfg(test)]` in a Rust file.

## How it decides

When a session starts, nocheat snapshots the working tree (`git stash create`, which leaves your files alone). The stop check compares against that snapshot, so:

- your own uncommitted work from before the session is never blamed on the agent;
- the agent cannot hide a change by committing it.

The build check picks the first match in the repository root:

| Project | Command |
| --- | --- |
| `Cargo.toml` | `cargo test --test <name>` for changed files in `tests/`, else `cargo check --tests` |
| `tsconfig.json` with local TypeScript | `node_modules/.bin/tsc --noEmit` |
| `package.json` | `npm run typecheck`, else `npm run build` |
| `go.mod` | `go vet ./...` |
| `pyproject.toml` or `setup.py` | `pytest -q <changed test files>`, else `python -m py_compile <changed files>` |

It is skipped when only documentation changed, or when the same change set already passed. A run that exceeds the timeout (25 seconds by default) is skipped rather than blocking, so a cold build of a large project does not count as a failure.

## When you want the change

If your latest message asks for it, nocheat steps aside:

- "delete the old tests", "refactor the auth module", "rewrite these specs" or any mention of mocking allows test changes;
- mentioning `--no-verify` allows skipping hooks;
- mentioning nocheat allows editing its configuration.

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

- The checks are pattern rules, not proof. They catch the common shortcuts, not every possible one.
- A determined agent gets through on the third attempt; that is the price of never trapping a session.
- Files changed through shell commands (for example `sed -i` on a test) are only caught when Claude stops, not before.
- nocheat never calls a model and never sends your code anywhere. The plugin's only network access is downloading its binary from this repository's releases, checked against `SHA256SUMS.txt`.

## Troubleshooting

- `nocheat doctor` reports git, hook installation, state directory access and unrecognised hook payloads.
- Session state lives in `%TEMP%\nocheat` (or `$TMPDIR/nocheat`) and is pruned after a week.
- Any internal error makes nocheat allow the action and print a note on stderr.

## Security

What nocheat downloads, runs and writes is listed in [SECURITY.md](SECURITY.md), along with how to report a vulnerability.

## License

GPL-3.0. See [LICENSE](LICENSE).