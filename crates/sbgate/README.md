# sbgate

Manages a [SyncBridge](https://syncbridge.io), live, from a terminal: Gate's web page as a prompt. It
connects to the SyncBridge of the same machine, or through Console to any host you are given there.
What happens to the workers is told as it happens, and logs and dashboards are followed live. One small
program, with nothing else to install. For scripts and CI jobs over many hosts there is
[sbconsole](https://github.com/syncbridge-io/rust-cli/tree/main/crates/sbconsole#readme).

```console
$ sbgate
User on localhost:5001: admin
Password of admin: ********
Connected to localhost:5001 as admin. Workers: 3, running: 2
"help" lists the commands, Tab completes them. "exit" ends the connection.
localhost:5001> worker restart hl7-router
hl7-router: stopped
hl7-router: started
14:02:11 lab-sender: unhealthy: Connection refused
localhost:5001> dashboard follow lab-sender
```

With no host told, it is the SyncBridge of this machine, and a user of its own signs in.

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
sudo apt update && sudo apt install sbgate
```

The third line has to say `OK`: the key is the one the packages are signed with. `sudo apt remove sbgate` removes
the program.

Elsewhere it is one file, into a folder of your own, so that `sbgate upgrade` may replace it later. On macOS and Linux:

```sh
os=$(uname -s | sed 's/Darwin/macos/;s/Linux/linux/') arch=$(uname -m | sed 's/arm64/aarch64/')
curl -fL --create-dirs -o ~/.local/bin/sbgate \
  "https://github.com/syncbridge-io/rust-cli/releases/download/sbgate-v0.1.0/sbgate-$os-$arch"
chmod +x ~/.local/bin/sbgate && ~/.local/bin/sbgate upgrade
```

If `sbgate` is not found then, add `~/.local/bin` to your `PATH`. On Linux it needs glibc 2.30 or later:
Debian 11, Ubuntu 20.04, RHEL 9.

On Windows, in PowerShell; a terminal opened after it finds `sbgate`:

```powershell
$arch = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'aarch64' } else { 'x86_64' }
$dir = "$env:LOCALAPPDATA\Programs\sbgate"
New-Item -ItemType Directory -Force $dir | Out-Null
Invoke-WebRequest -UseBasicParsing -OutFile "$dir\sbgate.exe" `
  "https://github.com/syncbridge-io/rust-cli/releases/download/sbgate-v0.1.0/sbgate-windows-$arch.exe"
$path = [Environment]::GetEnvironmentVariable('Path', 'User')
if ($path -notlike "*$dir*") { [Environment]::SetEnvironmentVariable('Path', "$path;$dir", 'User') }
& "$dir\sbgate.exe" upgrade
```

`upgrade` brings it to the newest version. To remove it, delete the file.

## A host of Console's

```console
$ sbgate login
The sign-in goes on in your browser. If it does not open, go to:
https://...
Without two-step verification, you are asked to set it up there. Waiting...
Signed in as eve, until 2026-12-29 01:10:00 at the latest. It ends after 1 hour without use

$ sbgate host list
ID            HOST              STATE   VERSION  LAST SEEN
9f3a51c07e42  acme/north/lab-1  online  1.44.0

$ sbgate --host lab-1
```

| Command | |
| --- | --- |
| `login [--url <address>]` | Opens your browser, where you sign in with your user of Console and its second factor. `--url`: a Console other than SyncBridge's own |
| `logout` | Ends the sign-in, in Console too |
| `host list` | The hosts you are given |

- A host is told by its name, `workspace/name` or `owner/workspace/name`; or by the beginning of its id
  or of the id the list shows, 4 characters at least. What fits more than one is refused, and they are
  listed.
- On the host you may do what your user may do in Console's web page.
- An hour without use ends a sign-in, and 12 hours always, unless Console is set otherwise: `login`
  tells both. A command is use, or a key; a log that is followed is not. 5 minutes before the end a
  panel tells so over the command line: any key goes on, and does nothing else. Where Console is not
  reached, the panel says that it was not put off. At the 12 hours `login` makes a new one, typed where
  you are.
- `awake 3d` holds it for so long, 7 days at most unless Console is set otherwise, and `awake off` ends
  that; so does leaving the sbgate it was typed in. Past the 12 hours your second factor is asked for,
  in the browser. The computer has to stay awake by itself.
- Console lists your sign-ins by the name of the computer and of the program, which `login` sends. The computer's is the short one, with no
  domain.
- All the sbgates of your user on a machine share the sign-in. It is kept in the system's keychain; where
  there is none, in a file only your user can read, and `login` says so. With none, `sbgate --host lab-1`
  begins one by itself.
- The browser has to be on the same machine: over SSH alone one cannot sign in.
- A proxy of the environment (`HTTPS_PROXY`) is used, one spoken to by `http://`.

## Options

| Option | |
| --- | --- |
| `--host <host>` | This machine's engine, if it is not `localhost:5001`; `http://` is told where it has no https. Or a host of Console's |
| `--user <name>` | Who signs in to this machine's engine; asked for, if not told |
| `--stdin` | Reads the commands from standard input, and the password for this machine's engine: see [In scripts](#in-scripts) |
| `--json`, `--yes`, `--utc` | Answers as JSON; asks nothing first; times in UTC |

## The screen

The command line stays at the bottom, and what is told goes above it, where the terminal's own scrolling
finds it. One goes on typing while a command runs: the next one waits for it. A log is followed beside
the command line, one at a time.

| Key | |
| --- | --- |
| Tab | Completes, or lists what fits |
| Up, Down, Ctrl-R | The lines typed before; Ctrl-R the last one with what is typed in it |
| Ctrl-C | Stops what runs, and the lines that wait for it; else empties the line; else ends the log that is followed |
| Ctrl-D | Leaves, on an empty line |

What is pasted comes as one line, and runs with Enter alone; on Windows also with a line break at its end. Where the output does not go to a terminal,
or `TERM` is `dumb`, the lines are read and answered one after another.

## Commands once connected

A command says what it is about, then what is done to it: `worker list`, `package install`. The object
alone, as `worker`, tells what can be done to it.

| Command | |
| --- | --- |
| `worker list`, `worker show <worker>` | The workers; one worker and its components |
| `worker start\|stop\|restart <worker>...`, or `--all` | Waits up to 60 seconds for the end; `--no-wait` does not |
| `worker create <file>`, `worker delete <worker>` | A new worker from a configuration; deletes one |
| `worker autostart <worker> on\|off` | Whether it starts with SyncBridge |
| `worker set <worker> name\|group\|description\|app-version <value>` | Changes that alone, not the rest of its configuration |
| `worker install`, `reinstall`, `update`, `migrate <worker>...`, or `--all` | Installs a worker's packages, installs them anew, updates them, or carries its configuration to its app's newer version. Waits up to 10 minutes; `--no-wait` does not |
| `worker apply-limits <worker>` | Gives a running worker its priority and limits again, one changed outside SyncBridge taken back |
| `profile show <worker> [--save <file>]` | Prints the configuration with its revision, secrets sealed, or writes it to a file |
| `profile set <worker> <file>` | Puts a changed one in its place |
| `profile kept <worker>`, `profile restore <worker> <kept>` | The configurations kept from before they were carried; takes one back |
| `log show <worker> [--level] [--since] [--lines] [--search]` | The last log records, oldest first |
| `log follow <worker>`, with the same options | The last ones, then what comes |
| `log show\|follow <worker> --channel <channel> [--direction in\|out\|info]` | A channel's records. `--component <path>` picks a component's |
| `log clear <worker> [--channel <channel>]`, or `--system` | Removes the records. `--all`: of every log there is |
| `log show --system`, `log follow --system` | SyncBridge's own log |
| `channel list <worker>`, or `--system` | A worker's log channels, or SyncBridge's own |
| `channel on <worker> <channel> [--for 10m]`, `channel off <worker> <channel>` | Writes what a component receives and sends, or stops it |
| `channel set <worker> <channel>` with `--level`, `--keep`, `--events`, `--error-stack` or `--max-size` | What it writes, and how long it is kept; `default` takes one back. `channel set --system` with `--level`, `--keep` or `--error-stack`: of SyncBridge's own log |
| `dashboard show <worker>`, `dashboard follow <worker>` | What a worker shows of its work |
| `action list <worker>`, `action run <worker> <widget> <card> <action>` | What the cards of its dashboards let be done. What the worker asks on the way is typed |
| `package list`, `package install <name>[@<range>] [--plan]` | The packages installed; installs one |
| `package remove <name> [--version <version>]...` | Removes a package |
| `package show <name>`, `package about <name>` | What is on the host of a package; what the Marketplace tells of it: license, versions, README |
| `package search [<word>...]` with `--kind`, `--category`, `--sector`, `--publisher`, `--pricing`, `--min-rating`, `--own` or `--order` | Finds apps and components in the Marketplace |
| `package upload <file>...` | Installs packages from files of this machine |
| `package install\|update ... --restart-workers` | Restarts the running workers it updates, once installed |
| `package auto-update <name> default\|manual\|major` | Whether a package is updated by itself |
| `package history`, `package retry` | The updates made by themselves; installs SyncBridge's own packages that are missing |
| `package update <name>`, or `--all` | Only an engine paired with Console knows of updates |
| `variable list`, `show <name>`, `set <name> <value>`, `remove <name>` | The variables the workers name |
| `secret list`, `set <name> [--file <file>]`, `remove <name>` | The secrets they name |
| `setting list`, `show <key>`, `set <key> <value>`, `reset <key>` | SyncBridge's settings, and its plugins' |
| `version list`, `show <version>`, `history`, `download <version>`, `remove <version>` | SyncBridge's own versions |
| `version switch <version> [--force]`, `version rollback` | Restarts SyncBridge with another one, and waits for it. `--force`: though it was gone back from |
| `version upload <file>` | Takes a version from a file, and tries whether it runs here |
| `version move-workers` | Restarts the workers that went on over a switch and still run with the version before, one after another, and waits up to 10 minutes; `--no-wait` does not. `worker show` tells such a one |
| `system show`, `system follow` | The machine, and what is in use of it: processor, memory, disk, network, each worker's share |
| `system restart [--stop-workers]`, `system reboot` | Restarts SyncBridge and waits until it is back; restarts the machine, which is not waited for |
| `system update <version> [--plan]` | Installs a version with apt, where SyncBridge was installed so. It is not on trial after, and does not go back by itself |
| `help`, `clear`, `exit` | `help <command>` tells one's parameters |

**`<worker>`** is a worker's id, or its name when no other worker has it. Deleting, removing, stopping or
restarting all workers, and restarting, switching or updating SyncBridge ask first.

A secret's value is asked for and not shown, or read from a file; it is never typed on the command's
line, and never told. The same holds for a secret setting, such as a plugin's password. Once the engine
is paired, its variables and secrets are changed in Console.

The workers go on while SyncBridge restarts, where it runs in Docker or as the Linux package.
`--stop-workers` stops them too. The machine is restarted only where SyncBridge is the Linux package.

Tab completes commands, options, the names the command fits, and files. What is missing yet is shown in
grey. Ctrl-C ends what runs and goes back to the prompt. A lost connection is made again by itself, and
the prompt is yellow until then. A password not taken is asked for again, three times in all.

A password is kept nowhere, and the engine's session is ended on leaving. The engine of this machine
makes its own certificate, which is not checked, as the connection does not leave the machine.
Console's is.

## Colors

In a terminal, states and log levels have a color: green for what runs, cyan for what is on its way,
yellow for what needs a look, red for what failed, grey for what is stopped. The words always tell the
same. A file or another program gets no colors, and `NO_COLOR=1` turns them off.

## Older and newer engines

One sbgate works with engines of many versions. An engine tells which way of speaking it has, and the
oldest it still takes. Where the two have none in common, sbgate says which of them is to be
updated, before it asks for a password. Otherwise it goes on, whichever is the newer.

## Changing a configuration

```console
localhost:5001> profile show hl7-router --save hl7.json
localhost:5001> profile set hl7-router hl7.json
```

The file holds the revision that was read. If someone changed the configuration meanwhile, yours is
refused and nothing is lost. A worker's own settings, as its autostart, are not changed with its
configuration, but its resources are: what was left as it was is told.

## In scripts

With `--stdin`, the first line is the password, and each line after it a command. Nothing is asked:
what would ask first is refused without `--yes`.

```sh
{ pass show syncbridge/admin; echo "worker restart hl7-router"; } | sbgate --user admin --stdin --yes
```

For a host of Console's no password is read: every line is a command, and `--user` is refused. The
sign-in is the one `sbgate login` kept; with none it ends with 4. A job that no one signs in for uses
sbconsole and an access token.

`--json` prints the engine's own answer on standard output, and an error on standard error as
`{"error":{"message","code","status"}}`.

| Exit code | |
| --- | --- |
| 0 | Done |
| 1 | Refused, or failed |
| 2 | Wrong use of a command |
| 3 | The engine, the host or Console was not reached |
| 4 | Not signed in, or the sign-in was not taken |
| 5 | The user has not the permission |
| 6 | Not known whether the change was made: no answer came. Look before trying again |

Of many commands, the worst of their codes. A change is never sent twice by itself, except when it was
refused for too many requests.

## Updates

```console
$ sbgate upgrade
Downloading sbgate 1.4.2, 6.8 MB
sbgate 1.4.1 is now 1.4.2
```

Nothing is installed by itself. sbgate asks GitHub once an hour at most, beside what you do, whether a newer
version is out, and tells it once a day. When yours is not safe any more it says so each time, and why.
What it downloads is signed, and is not taken without the signature.

- GitHub is told no more than the program and its version. Nothing is asked with `--json`, in a CI job, or
  where no terminal is. `SBGATE_UPDATE_CHECK=off` turns it off.
- Where your user may not write to the program's folder, run it as one who may: `sudo sbgate upgrade`.
- One that apt, Homebrew or winget installed is updated by them: `upgrade` changes nothing there, and names
  apt's command.

## License

[MIT](https://github.com/syncbridge-io/rust-cli/blob/main/LICENSE)
