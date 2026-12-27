# sbgate

Manages [SyncBridge](https://syncbridge.io) hosts and their workers from a terminal, a script or a
CI job, through SyncBridge Console's management API. One small program, with nothing else to
install.

```console
$ sbgate workers restart hl7-router --host north/lab-1
hl7-router: restarted

$ sbgate logs hl7-router --level warn --since 10m --follow
```

## Begin

Make an access token in Console (**Account settings > Access tokens**), then:

```console
$ sbgate token add
Access token (not shown):
Kept as "Night checks", good until 2027-01-26 09:00:00

$ sbgate hosts
HOST              STATE   VERSION  WORKERS         LAST SEEN
acme/north/lab-1  online  1.44.0   2 of 3 started
```

The token is kept in the system's keychain (macOS, Windows, a Linux desktop). Where there is none,
as on a server, it is kept in a file that only your user can read, and `token add` says so. A token
is never taken as an argument, as it would stay in the shell's history.

In a script or a CI job nothing has to be kept:

```sh
export SYNCBRIDGE_TOKEN=...   # from the job's secrets
export SYNCBRIDGE_HOST=north/lab-1
sbgate workers restart hl7-router --json
```

## Commands

| Command | |
| --- | --- |
| `token add [name] [--url <address>] [--stdin]` | Keeps a token, once it is checked |
| `token list`, `show [name]`, `use <name>`, `remove <name>` | The tokens kept here. `remove` forgets one, Console revokes it |
| `hosts [--workspace <name>]`, `hosts show` | The hosts the token reaches; one host |
| `hosts maintenance --for 2h [--note <why>]`, `--end` | Opens no alerts for the host for a while |
| `alerts [--open]`, `alerts seen <alert>` | The host's alerts |
| `workers`, `workers show <worker>` | The host's workers; one worker and its components |
| `workers start\|stop\|restart <worker>...`, or `--all` | Waits up to 60 seconds for the end; `--no-wait` does not |
| `workers profile <worker>` | Prints the configuration with its revision, secrets sealed |
| `workers profile <worker> --set <file>` | Puts a changed one in its place |
| `workers create --profile <file>`, `workers delete <worker>` | A new worker; deletes one |
| `logs <worker> [--level] [--since] [--lines] [--search] [--follow]` | Log records, oldest first |
| `packages`, `packages install <name>[@<range>] [--plan]` | The packages on the host; installs one |
| `packages remove <name> [--version <version>]...` | Removes a package |

`sbgate <command> --help` tells the rest.

- **`<worker>`** is a worker's id, or its name when no other worker has it.
- **The host** is given with `--host` or `SYNCBRIDGE_HOST`: its id, its name, `workspace/name` or
  `owner/workspace/name`. It may be left out when the token reaches one host alone. A name that more
  than one host has is refused, never guessed.
- **`--yes`** (`-y`): deleting, removing a package, and stopping or restarting all workers ask first.
  With no terminal to ask on, they are refused without it.

### Changing a configuration

```sh
sbgate workers profile hl7-router > hl7.json
# change hl7.json
sbgate workers profile hl7-router --set hl7.json
```

The file holds the revision that was read. If someone changed the configuration meanwhile, yours is
refused and nothing is lost.

## In scripts

`--json` prints the API's own answer on standard output, and an error on standard error as
`{"error":{"message","code","status"}}`. `logs --json` prints one record a line.

| Exit code | |
| --- | --- |
| 0 | Done |
| 1 | Refused, or failed |
| 2 | Wrong use of the command |
| 3 | Console, or the host, was not reached |
| 4 | No token, or one that is not taken |
| 5 | The token has not the permission |
| 6 | Not known whether the change was made: no answer came. Look before trying again |

A change is never sent twice by itself, except when it was refused for too many requests.
One that was begun goes on to its end, though its output is no longer read.

## Environment

| Variable | |
| --- | --- |
| `SYNCBRIDGE_TOKEN` | The token to use, before any kept one |
| `SYNCBRIDGE_API_URL` | The API's address for `SYNCBRIDGE_TOKEN`. A kept token goes only to the address it was added with |
| `SYNCBRIDGE_HOST` | The host, when `--host` is not given |
| `SBGATE_STORE=file` | Leaves the keychain alone: `token add` keeps tokens in the file |
| `SBGATE_CONFIG_DIR` | The folder for them (default `~/.config/sbgate`, `%APPDATA%\sbgate` on Windows) |

## Build

Rust 1.89 or later, and a C compiler.

```sh
cargo build --release   # target/release/sbgate
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

The tests run the program against a stand-in for the API on this machine; they never touch your
keychain or your tokens. `SBGATE_API_REFERENCE=<file>` holds what the program sends to the API's own
reference as well.

## License

[MIT](LICENSE)
