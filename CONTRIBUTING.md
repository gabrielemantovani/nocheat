# Contributing

Thanks for helping. To keep review time for real fixes, these rules are enforced by the PR template and CI.

## Bug fixes

- Open an issue or describe the bug in the PR: the hook payload or diff, what nocheat did, and what it should have done.
- Add a regression test that fails before your fix and passes after it. Rule changes go in the unit tests next to the rule (`src/audit.rs`, `src/pre_tool.rs`); hook behaviour goes in `tests/cli.rs`.

## Features and new rules

- Open an issue first and wait for agreement before writing code. New rules must show a real cheating pattern and a low false-positive rate on ordinary code.
- No model calls, no network access in the binary, and no new dependency without a strong reason.

## Before you push

```
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

## AI-assisted pull requests

They are welcome if a human has read every line of the diff, run the commands above, and can explain each change. Say in the PR which parts were generated. PRs that were clearly not run or not read are closed without review.