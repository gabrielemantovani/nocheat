# Changelog

All notable changes to nocheat. Versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.3] - 2026-11-29

### Added

- `nocheat uninstall` removes nocheat's hooks from `~/.claude/settings.json` and leaves the rest of the file as it was.
- README and release notes give the install commands and where each file goes, plus how to update or remove.

### Changed

- Releases no longer attach a prebuilt `.exe`. You build nocheat from the tagged source with `cargo install`, and the plugin builds it from its own source instead of downloading one.

## [0.1.2] - 2026-11-29

### Fixed

- Overrides ignore negated requests: "don't delete the tests" or "never use --no-verify" no longer unlock the action they forbid. Found in a live Claude Code session test.

### Added

- Plugin icon, declared network hosts and marketplace description; `claude plugin validate --strict` passes.

## [0.1.1] - 2026-11-29

### Security

- Deny writes to the session transcript, so an agent cannot forge a user message that allows test changes.
- Deny removing or moving `.git`, and block at stop if it disappeared, instead of treating the folder as "not a repository".
- Move session state from the shared temp directory to `~/.nocheat/state`, and deny agent writes to `~/.nocheat`.
- Never resolve tools from relative `PATH` entries, and run the bootstrap's `cargo` fallback outside the repository so Windows cannot pick up a planted `cargo.exe`.

### Added

- README banner, real-output demo and how-it-works diagram.
- Security policy, issue templates and changelog.

## [0.1.0] - 2026-11-29

First release, Windows x64 and Claude Code.

- PreToolUse hook denies skipping git hooks (`--no-verify`, `git commit -n`, `core.hooksPath`, `HUSKY=0`), deleting test files, removing or weakening assertions, adding skip markers, and editing nocheat's own configuration or the repository's git hooks.
- Stop, SubagentStop and TaskCompleted hooks audit changes against a snapshot taken at session start, so committed changes are still checked and earlier uncommitted work is not blamed. They flag dropped or weakened assertions, shallow new tests, new placeholders, and a failing build or test run.
- Loop-breaker: the same problem blocks at most twice per session.
- `nocheat init` and `nocheat doctor` for installs without the plugin.
- Plugin bootstrap downloads the checksummed release binary, or builds from source in the background.

[Unreleased]: https://github.com/gabrielemantovani/nocheat/compare/v0.1.3...HEAD
[0.1.3]: https://github.com/gabrielemantovani/nocheat/compare/v0.1.2...v0.1.3
[0.1.2]: https://github.com/gabrielemantovani/nocheat/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/gabrielemantovani/nocheat/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/gabrielemantovani/nocheat/releases/tag/v0.1.0