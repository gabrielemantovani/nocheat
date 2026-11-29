# Changelog

All notable changes to nocheat. Versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

- Security policy, issue templates and changelog.

## [0.1.0] - 2026-11-29

First release, Windows x64 and Claude Code.

- PreToolUse hook denies skipping git hooks (`--no-verify`, `git commit -n`, `core.hooksPath`, `HUSKY=0`), deleting test files, removing or weakening assertions, adding skip markers, and editing nocheat's own configuration or the repository's git hooks.
- Stop, SubagentStop and TaskCompleted hooks audit changes against a snapshot taken at session start, so committed changes are still checked and earlier uncommitted work is not blamed. They flag dropped or weakened assertions, shallow new tests, new placeholders, and a failing build or test run.
- Loop-breaker: the same problem blocks at most twice per session.
- `nocheat init` and `nocheat doctor` for installs without the plugin.
- Plugin bootstrap downloads the checksummed release binary, or builds from source in the background.

[Unreleased]: https://github.com/gabrielemantovani/nocheat/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/gabrielemantovani/nocheat/releases/tag/v0.1.0