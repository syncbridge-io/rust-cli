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
- Nothing is guessed: a host or worker name that more than one has is refused. An approval is given to what
  the engine tells waits for one, never to what was typed, and is told whole before it is asked.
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
- What takes long is seen to go on: at the prompt the screen tells the command that runs (`Runs` in `screen.rs`),
  elsewhere `crates/common/src/busy.rs` does on stderr, for a person at a terminal alone. After Ctrl-C a command
  that only reads sends no further request (`stops_when` in `api.rs`); a change goes on to its end.
- A command is an object, in the singular, and an action: `package list`. At the root is what the host
  has; what belongs to one of these is under its owner, as deep as it belongs: `worker log channel list`, `system version list`. One typed
  without its owner is told its place, read from the tree (`of_its_owner`). An option
  never tells whose it is, nor turns a reading into a change. The two programs name a thing alike. Workers alone have two objects, as
  the web UI has two pages: `workers` is the list and what is done to more than one (`--all`), `worker` is
  always one.
- Help is drawn by `crates/common/src/help.rs` alone, from the commands' definitions. A command's doc
  comment begins with one line of at most 64 characters, in the imperative, as git's and docker's do ("Start a worker"):
  the lists and completion show that alone. What else is to be known goes in paragraphs below it, which its page shows.
  A parameter is told in a few words ("Worker name or ID"). What narrows a list is "Filter by group", never "this group":
  an option does not point at its own value. A command and its text use one verb (`remove`: "Remove a variable"), and what is
  live is "Follow". A command with many options has 2 to 4 examples, each below a `# ` line that says what it does. What is told is what the engine does, as its API's own texts
  say it (`packages/syncbridge/engine/src/app/api-http` in `syncbridge`), in plain English and not in this file's style.
  A test refuses what breaks this; `cargo test -p sbgate --bin sbgate reads -- --ignored --nocapture` writes every page.
- What is typed at the prompt is kept in a file by `crates/sbgate/src/session/history.rs` alone, and only what `is_kept` takes:
  a new command or option that may be given a secret is refused there.
- `>` at the prompt writes an answer to a file (`crates/common/src/sheet.rs`): of what only reads (`WRITTEN` in
  `prompt.rs`), since a change tells what it asks about before it asks. A new reading's name goes there.
- The prompt's commands are defined once (`crates/sbgate/src/session/prompt.rs`, those `sbconsole` has
  too in `crates/common/src/args.rs`): help, completion and hints are read from
  there. What the socket's thread does never waits for an answer of the socket.
- Tests run the real programs against stand-ins, with made-up tokens and
  `SBGATE_STORE=file`, `SBCONSOLE_STORE=file`: never the keychain of whoever runs them. Debug builds take
  `SB_TEST_FASTER` to shorten waits; released ones do not read it.
