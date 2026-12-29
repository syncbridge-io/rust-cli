# CLAUDE.md

## Project

Two command lines in Rust, with no library of SyncBridge's in them, in one Cargo workspace:

- `crates/sbgate`: an engine's API, this machine's own or a host's through Console's gate. It holds
  one live connection with a prompt on it (`src/session`). `src/signin.rs` is the sign-in to Console.
  [README](crates/sbgate/README.md)
- `crates/sbconsole`: Console's management API (`/v1`), a command an HTTP request or a few.
  [README](crates/sbconsole/README.md)
- `crates/release` (`sbrelease`): signs what the programs are told of a new version. Not released itself.
- `crates/common` (`sbcommon`): what both do alike. What only one needs stays in that one.

Each program has a version of its own.

## How to work here

- **Language**: talk to the user in Turkish; code, comments, commits and docs in English.
- **Commits**: Conventional Commits. No `Co-Authored-By` line. Commit and push only when asked. Work
  goes to `dev`; `main` takes pull requests from `dev` only, merged with a merge commit.
- **Checks** before a commit: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test`. With `SBCONSOLE_API_REFERENCE=<reference.json>` the tests also hold what is sent to the
  API's own reference, and with `SBGATE_CONTRACT=<sbgate-contract.md>` (the engine's `docs`) what
  `sbgate` asks of an engine to their contract. Something new asked of one is first a line there.
- A handoff note between sessions goes to `.claude/local/handoff.md` (git-ignored); a new session
  reads it first.

## Rules of the programs

- `sbconsole`: a token is never printed, never taken as an argument, and goes only to the address it
  was added with. No redirect is followed, but by the download of an update, which carries nothing of the
  user's.
- Nothing is installed unasked: `upgrade` does it, and what is told of a new version is taken by its signature
  alone (`crates/common/src/release.rs`). Only a person at a terminal is told, and no command waits for it.
  The private key is never in the repository, a log or an argument.
- A change is never sent again when no answer came: it ends with exit code 6. `Does::Change` and
  `Does::Read` in `crates/common/src/api.rs` tell them apart, by operation and not by HTTP method.
- Nothing is guessed: a host or worker name that more than one has is refused.
- What the API tells is cleaned of control characters before it reaches a terminal. Colors come from
  `crates/common/src/look.rs` alone, which paints after it cleans, and repeat what the words say.
- `sbgate` goes to an engine directly on this machine alone (`engine_address`): only there is a
  certificate not checked and a proxy not used. Its password and cookies are kept in memory only. Of
  the sign-in to Console, Console's own token (`sbgs_`) alone is kept and goes to Console alone; what
  Keycloak gives is traded once and revoked; the gate's cookie goes to the gate. Console decides when a
  sign-in ends: what sbgate does by itself is never told as use.
- `src/session/terminal.rs` alone writes to the terminal while the command line stands (`Shows` in
  `crates/common/src/output.rs`), and one thread alone reads its keys (`screen.rs`). Who draws the whole
  screen borrows it (`terminal::lend`). To see it by hand: the ignored test `stays`.
- A command is an object, in the singular, and an action: `worker list`, `log follow`. An option never
  turns a reading into a change. The two programs name a thing alike.
- The prompt's commands are defined once (`crates/sbgate/src/session/prompt.rs`, those `sbconsole` has
  too in `crates/common/src/args.rs`): help, completion and hints are read from
  there. What the socket's thread does never waits for an answer of the socket.
- Tests run the real programs against stand-ins, with made-up tokens and
  `SBGATE_STORE=file`, `SBCONSOLE_STORE=file`: never the keychain of whoever runs them. Debug builds take
  `SB_TEST_FASTER` to shorten waits; released ones do not read it.
