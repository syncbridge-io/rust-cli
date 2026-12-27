# CLAUDE.md

## Project

`sbgate`: the command line for SyncBridge Console's management API (`/v1`), in Rust. One program with
no library of SyncBridge's in it: it turns commands into HTTP requests. Commands, exit codes and
environment: [README.md](README.md).

## How to work here

- **Language**: talk to the user in Turkish; code, comments, commits and docs in English.
- **Commits**: Conventional Commits. No `Co-Authored-By` line. Commit and push only when asked. Work
  goes to `dev`; `main` takes pull requests from `dev` only, merged with a merge commit.
- **Checks** before a commit: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test`. With `SBGATE_API_REFERENCE=<reference.json>` the tests also hold what is sent to the
  API's own reference.
- A handoff note between sessions goes to `.claude/local/handoff.md` (git-ignored); a new session
  reads it first.

## Rules of the program

- A token is never printed, never taken as an argument, and goes only to the address it was added
  with. No redirect is followed.
- A change is never sent again when no answer came: it ends with exit code 6. `Does::Change` and
  `Does::Read` in `src/api.rs` tell them apart, by operation and not by HTTP method.
- Nothing is guessed: a host or worker name that more than one has is refused.
- What the API tells is cleaned of control characters before it reaches a terminal.
- Tests run the real program against a stand-in (`tests/common`), with made-up tokens and
  `SBGATE_STORE=file`: never the keychain of whoever runs them. Debug builds take
  `SBGATE_TEST_FASTER` to shorten waits; released ones do not read it.
