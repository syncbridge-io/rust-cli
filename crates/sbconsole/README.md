# sbconsole

Manages [SyncBridge](https://syncbridge.io) hosts and their workers from a terminal, a script or a
CI job, through SyncBridge Console's management API. One small program, with nothing else to
install. An engine on the same machine is managed live with
[sbgate](https://github.com/syncbridge-io/rust-cli/tree/main/crates/sbgate#readme).

```console
$ sbconsole worker restart hl7-router --host north/lab-1
hl7-router: restarted

$ sbconsole worker log live hl7-router --level warn --since 10m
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

A command says what it is about, then what is done to it: `workers list`, `package install`. The object
alone, as `sbconsole worker`, tells what can be done to it. `workers` is the list, and what is done to more
than one; `worker` is always one. What belongs to a worker is under it: `worker log live`.

| Command | |
| --- | --- |
| `workers list [<text>...] [--group <group>] [--state <state>] [--sort <column> [--reverse]]`, `worker show <worker>` | Lists workers, all of them or those that match, with their problems. `↑` marks a version that can be updated; columns that do not fit the terminal are left out. `worker show` shows one worker with its components |
| `worker start\|stop\|restart <worker>`; `workers start\|stop\|restart <worker>...`, `--all` or `--group <group>` | Starts, stops or restarts workers and waits up to 60 seconds. `--no-wait` returns right away |
| `workers create <file>`, `worker delete <worker>` | Creates a worker from a configuration file, without starting it; deletes a worker |
| `worker profile show <worker> [--save <file>]` | Prints the configuration as JSON with encrypted secrets, or saves it to a file |
| `worker profile set <worker> <file>` | Replaces the configuration with an edited file |
| `worker log show <worker> [--level] [--since] [--lines] [--search] [--until] [--first]` | Shows recent log records, newest at the bottom. `--first` shows the oldest matching ones instead |
| `worker log live <worker>`, with the same options | Shows recent records, then new ones as they are written |
| `package list [<text>...] [--sort <column> [--reverse]]`, `package install <name>[@<range>] [--plan]` | Lists installed packages with their newest version, the number of older versions, the number of workers that use them, and problems. `--json` includes all versions and workers. `package install` installs a package from the registry |
| `package remove <name> [--version <version>]...` | Removes a package, or only the given versions |
| `variable list [<text>...] [--sort <column> [--reverse]]`, `show <name>`, `set <name> <value>`, `remove <name>` | Manages the variables used in worker configurations. `--workspace <workspace>` works on the variables shared by all hosts of a workspace |
| `secret list [<text>...] [--sort <column> [--reverse]]`, `set <name> [--file <file>]`, `remove <name>` | Manages the secrets used in worker configurations. The value is asked for or read from a file, and encrypted before it is sent. `--workspace <workspace>` as above |
| `setting list [<text>...]`, `show <key>`, `set <key> <value>`, `reset <key>` | Views and changes the SyncBridge settings of a host. Plugin settings are changed on the host |
| `system version list`, `show <version>`, `history`, `download <version>`, `remove <version>` | Lists the SyncBridge versions on the host; shows, downloads or removes one |
| `system version switch <version>`, `system version rollback` | Restarts SyncBridge with another version and waits for it |
| `system restart [--stop-workers]`, `system reboot` | Restarts SyncBridge, or reboots the host's machine, and waits until the host is back |
| `system update <version> [--plan]` | Updates the SyncBridge Linux package with apt. It does not go back by itself if the new version fails |
| `alert list [--open\|--resolved] [--before <id>] [--lines <n>]`, `alert mark-seen <alert>` | Lists a host's alerts; marks one as seen |
| `host list [<text>...] [--tag <tag>] [--state <state>] [--workspace <name>] [--sort <column> [--reverse]]`, `host show` | Lists hosts, all of them or those that match; shows one |
| `host set name\|description\|location\|tags <value>` | Changes the host's details in Console |
| `host delete --host <host>` | Deletes the host from Console. The host has to be given with `--host` |
| `workspace list`, `show <workspace>`, `create <name>`, `delete <workspace>` | Lists, shows, creates and deletes workspaces |
| `workspace set <workspace> <setting> <value>` | Changes the display name, alert rules, retention period or configuration backup of a workspace |
| `access list <workspace>`, `add <workspace>`, `remove <workspace> <package>` | Manages the private and paid packages of a workspace. The access code is asked for or read with `--file` |
| `organization list`, `show <organization>`, `set <organization> <what> <value>` | Lists organizations; shows or edits an organization's page |
| `activity list` with `--host`, `--workspace` or `--organization [--packages]` | Lists activity, newest first. Filter it with `--kind`, `--before` and `--lines` |
| `maintenance start --for 2h [--note <why>]`, `maintenance end` | Pauses the alerts of a host for a while; turns them back on early |
| `token add [name] [--url <address>] [--stdin]` | Checks an access token and saves it |
| `token list`, `show [name]`, `use <name>`, `remove <name>` | Manages the saved tokens. `remove` deletes one from this computer; to revoke it, use Console |

`sbconsole <command> --help` tells the rest.

- **`<worker>`** is a worker's name when no other worker has it, its id, or the first characters of its id, 3 at
  least. What fits more than one is refused, and they are listed.
- **The host** is given with `--host` or `SYNCBRIDGE_HOST`: its name, `workspace/name`,
  `owner/workspace/name`, or its id. It may be left out when the token reaches one host alone. A name that more
  than one host has is refused, never guessed.
- **`<workspace>`** and **`<organization>`** are a name, `owner/name` of a workspace, or an id.
- **An id** of a host, a workspace or an organization may be told by its first characters, or by those of
  the short id the lists show, 3 at least. A whole name goes before a part of an id.
- **`<text>`** narrows a list to those with each of its words in their names, group, tags and the like. A
  filter takes a whole value; given twice, either fits.
- **A name** is typed whole: with a part of it, the names near it are told and nothing is done.
- **`--yes`** (`-y`): deleting, removing, stopping or restarting all workers, and restarting,
  switching or updating SyncBridge ask first.
  With no terminal to ask on, they are refused without it.

## Colors

While an answer takes long, a line in the terminal says so, and is gone when the answer comes.

In a terminal, states and log levels have a color: green for what runs, cyan for what is on its way,
yellow for what needs a look, red for what failed, grey for what is stopped. The words always tell the
same. A file or another program gets no colors, and `NO_COLOR=1` turns them off.

## Changing a configuration

```sh
sbconsole worker profile show hl7-router --save hl7.json
# change hl7.json
sbconsole worker profile set hl7-router hl7.json
```

The file holds the revision that was read. If someone changed the configuration meanwhile, yours is
refused and nothing is lost. A worker's own settings, as its autostart, are not changed with its
configuration, but its resources are: what was left as it was is told.

## In scripts

`--json` prints the API's own answer on standard output, and an error on standard error as
`{"error":{"message","code","status"}}`. `worker log show --json` prints one record a line.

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
| `SYNCBRIDGE_TOKEN` | Access token to use. Overrides the saved ones |
| `SYNCBRIDGE_API_URL` | API address for `SYNCBRIDGE_TOKEN`. A saved token is sent only to the address it was added with |
| `SYNCBRIDGE_HOST` | Host to use when `--host` is not given |
| `SBCONSOLE_UPDATE_CHECK=off` | Turns off the check for new versions |
| `SBCONSOLE_STORE=file` | Saves tokens in a file instead of the keychain |
| `SBCONSOLE_CONFIG_DIR` | Folder of that file (default `~/.config/sbconsole`, `%APPDATA%\sbconsole` on Windows) |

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
