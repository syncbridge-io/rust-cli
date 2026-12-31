# sbconsole

Manages [SyncBridge](https://syncbridge.io) hosts and their workers from a terminal, a script or a
CI job, through SyncBridge Console's management API. One small program, with nothing else to
install. An engine on the same machine is managed live with
[sbgate](https://github.com/syncbridge-io/rust-cli/tree/main/crates/sbgate#readme).

```console
$ sbconsole worker restart hl7-router --host north/lab-1
hl7-router: restarted

$ sbconsole log follow hl7-router --level warn --since 10m
```

## Install

On Debian and Ubuntu, with apt, which also updates it:

```sh
sudo install -d -m 0755 /etc/apt/keyrings
sudo curl -fsSL https://apt.syncbridge.io/gpg.key -o /etc/apt/keyrings/syncbridge.asc
echo "ca852f7a2aa7d25543d04fea5389a0c97d3ac85b1a0a6252cbedb0a470d78b2f  /etc/apt/keyrings/syncbridge.asc" | sha256sum -c
sudo tee /etc/apt/sources.list.d/syncbridge.sources <<'EOF'
Types: deb
URIs: https://apt.syncbridge.io
Suites: stable
Components: main
Signed-By: /etc/apt/keyrings/syncbridge.asc
EOF
sudo apt update && sudo apt install sbconsole
```

The third line has to say `OK`: the key is the one the packages are signed with. `sudo apt remove sbconsole` removes
the program.

Elsewhere it is one file, into a folder of your own, so that `sbconsole upgrade` may replace it later. On macOS and Linux:

```sh
os=$(uname -s | sed 's/Darwin/macos/;s/Linux/linux/') arch=$(uname -m | sed 's/arm64/aarch64/')
curl -fL --create-dirs -o ~/.local/bin/sbconsole \
  "https://github.com/syncbridge-io/rust-cli/releases/download/sbconsole-v0.1.0/sbconsole-$os-$arch"
chmod +x ~/.local/bin/sbconsole && ~/.local/bin/sbconsole upgrade
```

If `sbconsole` is not found then, add `~/.local/bin` to your `PATH`. On Linux it needs glibc 2.30 or later:
Debian 11, Ubuntu 20.04, RHEL 9.

On Windows, in PowerShell; a terminal opened after it finds `sbconsole`:

```powershell
$arch = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'aarch64' } else { 'x86_64' }
$dir = "$env:LOCALAPPDATA\Programs\sbconsole"
New-Item -ItemType Directory -Force $dir | Out-Null
Invoke-WebRequest -UseBasicParsing -OutFile "$dir\sbconsole.exe" `
  "https://github.com/syncbridge-io/rust-cli/releases/download/sbconsole-v0.1.0/sbconsole-windows-$arch.exe"
$path = [Environment]::GetEnvironmentVariable('Path', 'User')
if ($path -notlike "*$dir*") { [Environment]::SetEnvironmentVariable('Path', "$path;$dir", 'User') }
& "$dir\sbconsole.exe" upgrade
```

`upgrade` brings it to the newest version. To remove it, delete the file.

## Begin

Make an access token in Console (**Account settings > Access tokens**), then:

```console
$ sbconsole token add
Access token (not shown):
Kept as "Night checks", good until 2027-01-26 09:00:00

$ sbconsole host list
ID            HOST              STATE   VERSION  WORKERS         LAST SEEN
9f3a51c07e42  acme/north/lab-1  online  1.44.0   2 of 3 started
```

The token is kept in the system's keychain (macOS, Windows, a Linux desktop). Where there is none,
as on a server, it is kept in a file that only your user can read, and `token add` says so. A token
is never taken as an argument, as it would stay in the shell's history.

In a script or a CI job nothing has to be kept:

```sh
export SYNCBRIDGE_TOKEN=...   # from the job's secrets
export SYNCBRIDGE_HOST=north/lab-1
sbconsole worker restart hl7-router --json
```

## Commands

A command says what it is about, then what is done to it: `worker list`, `package install`. The object
alone, as `sbconsole worker`, tells what can be done to it.

| Command | |
| --- | --- |
| `worker list`, `worker show <worker>` | The host's workers; one worker and its components |
| `worker start\|stop\|restart <worker>...`, or `--all` | Waits up to 60 seconds for the end; `--no-wait` does not |
| `worker create <file>`, `worker delete <worker>` | A new worker from a configuration; deletes one |
| `profile show <worker> [--save <file>]` | Prints the configuration with its revision, secrets sealed, or writes it to a file |
| `profile set <worker> <file>` | Puts a changed one in its place |
| `log show <worker> [--level] [--since] [--lines] [--search]` | The last log records, oldest first |
| `log follow <worker>`, with the same options | The last ones, then what comes |
| `package list`, `package install <name>[@<range>] [--plan]` | The packages on the host; installs one |
| `package remove <name> [--version <version>]...` | Removes a package |
| `variable list`, `show <name>`, `set <name> <value>`, `remove <name>` | The variables the host's workers name. With `--workspace <workspace>`, those a workspace has for all its hosts |
| `secret list`, `set <name> [--file <file>]`, `remove <name>` | The secrets they name. The value is asked for, hidden, or read from a file. It is sealed here, and only the host opens it. `--workspace <workspace>` as above |
| `setting list`, `show <key>`, `set <key> <value>`, `reset <key>` | SyncBridge's settings on the host. Its plugins' are changed on the host |
| `version list`, `show <version>`, `history`, `download <version>`, `remove <version>` | SyncBridge's own versions on the host |
| `version switch <version>`, `version rollback` | Restarts SyncBridge with another one, and waits for it |
| `system restart [--stop-workers]`, `system reboot` | Restarts SyncBridge, or the host's machine, and waits until the host is back |
| `system update <version> [--plan]` | Installs a version with apt, where SyncBridge was installed so. It is not on trial after, and does not go back by itself |
| `alert list [--open]`, `alert mark-seen <alert>` | The host's alerts |
| `host list [--workspace <name>]`, `host show` | The hosts the token reaches; one host |
| `host set name\|description\|location\|tags <value>` | Changes what Console tells of the host |
| `host delete --host <host>` | Deletes the host from Console. The host is told on the line, never taken from elsewhere |
| `workspace list`, `show <workspace>`, `create <name>`, `delete <workspace>` | The workspaces the token reaches |
| `workspace set <workspace> <setting> <value>` | Its display name, its alerts, how long they are kept, whether its workers' configurations are kept in Console |
| `access list <workspace>`, `add <workspace>`, `remove <workspace> <package>` | The private and paid packages a workspace may install. A package's code is asked for, hidden, or read with `--file` |
| `organization list`, `show <organization>`, `set <organization> <what> <value>` | The organizations the token reaches, and what their pages tell |
| `activity list` with `--host`, `--workspace` or `--organization [--packages]` | What was done, by whom, the newest first. `--kind`, `--before` and `--lines` narrow it |
| `maintenance start --for 2h [--note <why>]`, `maintenance end` | Opens no alerts for the host for a while |
| `token add [name] [--url <address>] [--stdin]` | Keeps a token, once it is checked |
| `token list`, `show [name]`, `use <name>`, `remove <name>` | The tokens kept here. `remove` forgets one, Console revokes it |

`sbconsole <command> --help` tells the rest.

- **`<worker>`** is a worker's id, or its name when no other worker has it.
- **The host** is given with `--host` or `SYNCBRIDGE_HOST`: its id, its name, `workspace/name` or
  `owner/workspace/name`. It may be left out when the token reaches one host alone. A name that more
  than one host has is refused, never guessed.
- **`<workspace>`** and **`<organization>`** are an id or a name, `owner/name` of a workspace.
- **`--yes`** (`-y`): deleting, removing, stopping or restarting all workers, and restarting,
  switching or updating SyncBridge ask first.
  With no terminal to ask on, they are refused without it.

## Colors

In a terminal, states and log levels have a color: green for what runs, cyan for what is on its way,
yellow for what needs a look, red for what failed, grey for what is stopped. The words always tell the
same. A file or another program gets no colors, and `NO_COLOR=1` turns them off.

## Changing a configuration

```sh
sbconsole profile show hl7-router --save hl7.json
# change hl7.json
sbconsole profile set hl7-router hl7.json
```

The file holds the revision that was read. If someone changed the configuration meanwhile, yours is
refused and nothing is lost. A worker's own settings, as its autostart, are not changed with its
configuration, but its resources are: what was left as it was is told.

## In scripts

`--json` prints the API's own answer on standard output, and an error on standard error as
`{"error":{"message","code","status"}}`. `log show --json` prints one record a line.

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
| `SBCONSOLE_UPDATE_CHECK=off` | Does not ask whether a newer version is out |
| `SBCONSOLE_STORE=file` | Leaves the keychain alone: `token add` keeps tokens in the file |
| `SBCONSOLE_CONFIG_DIR` | The folder for them (default `~/.config/sbconsole`, `%APPDATA%\sbconsole` on Windows) |

## Updates

```console
$ sbconsole upgrade
Downloading sbconsole 1.4.2, 6.8 MB
sbconsole 1.4.1 is now 1.4.2
```

Nothing is installed by itself. sbconsole asks GitHub once an hour at most, beside what you do, whether a newer
version is out, and tells it once a day. When yours is not safe any more it says so each time, and why.
What it downloads is signed, and is not taken without the signature.

- GitHub is told no more than the program and its version. Nothing is asked with `--json`, in a CI job, or
  where no terminal is. `SBCONSOLE_UPDATE_CHECK=off` turns it off.
- Where your user may not write to the program's folder, run it as one who may: `sudo sbconsole upgrade`.
- One that apt, Homebrew or winget installed is updated by them: `upgrade` changes nothing there, and names
  apt's command.

## License

[MIT](https://github.com/syncbridge-io/rust-cli/blob/main/LICENSE)
