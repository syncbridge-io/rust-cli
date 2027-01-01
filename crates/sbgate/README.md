# sbgate

Manages a [SyncBridge](https://syncbridge.io), live, from a terminal: Gate's web page as a prompt. It
connects to the SyncBridge of the same machine, or through Console to any host you are given there.
What happens to the workers is told as it happens, and logs and dashboards are shown live. One small
program, with nothing else to install. For scripts and CI jobs over many hosts there is
[sbconsole](https://github.com/syncbridge-io/rust-cli/tree/main/crates/sbconsole#readme).

```console
$ sbgate
User on localhost:5001: admin
Password of admin: ********
 ▄████▀     SyncBridge  sbgate
████▀ ▄     localhost:5001
▀██   ██▄   admin · 3 workers, 2 running
  ▀ ▄████
  ▄████▀    help lists the commands · Tab completes · exit leaves

> worker restart hl7-router
hl7-router: stopped
hl7-router: started
14:02:11 lab-sender: unhealthy: Connection refused
> worker dashboard live lab-sender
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
| `login [--url <address>]` | Opens your browser to sign in to Console with your second factor. `--url` is for a Console other than SyncBridge's own |
| `logout` | Signs out of Console |
| `host list [<text>...] [--tag <tag>] [--state <state>] [--sort <column> [--reverse]]` | Lists the hosts you can connect to |

- A host is told by its name, `workspace/name` or `owner/workspace/name`; or by the beginning of its id
  or of the id the list shows, 3 characters at least. What fits more than one is refused, and they are
  listed.
- On the host you may do what your user may do in Console's web page.
- An hour without use ends a sign-in, and 12 hours always, unless Console is set otherwise: `login`
  tells both. A command is use, or a key; a live log is not. 5 minutes before the end a
  panel tells so over the command line: any key goes on, and does nothing else. Where Console is not
  reached, the panel says that it was not put off. At the 12 hours `login` makes a new one, typed where
  you are.
- Typed while connected, `login` always asks for your password in the browser. To go on as another user, change
  the name there: that signs the one before out of the browser too. Commands, live logs and dashboards go on
  with the new user's rights, and the sbgates begun later are theirs. Who may not open the host does nothing there.
  On an engine without Console, exit and connect with `--user <name>`.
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
| `--host <host>` | A host in Console, or the local address of SyncBridge if it is not `localhost:5001`. Start the address with `http://` if it has no https |
| `--user <name>` | Username for SyncBridge on this machine. You are asked if you leave it out |
| `--stdin` | Reads commands from standard input, and the password for SyncBridge on this machine: see [In scripts](#in-scripts) |
| `--json`, `--yes`, `--utc` | Prints JSON; skips confirmation questions; shows times in UTC |

## The screen

```
────────────────────────────────────────────────────────────────
> worker show hl7-router
────────────────────────────────────────────────────────────────
● acme/north/lab-1 · 2 workers running
  Live log of hl7-router   live off: stop
```

It begins on an empty screen, with the logo where there is room for it; what was there is in the terminal's own scrolling, over it.
The command line stays at the bottom. Under it is the host, then a row for each thing that goes on beside,
with the command that stops it. A dashboard, `workers live` and `system live` take the whole screen but for these rows,
and have their keys at the top right. A question that does
not name the host begins with it. What is told goes above the command line, where the terminal's own scrolling
finds it. One goes on typing while a command runs: the next one waits for it. A log is live beside
the command line, one at a time.

| Key | |
| --- | --- |
| Tab | Completes, or lists all that fits |
| Right | At the end of the line, takes what is offered there in grey |
| Esc | Offers nothing more until the next letter |
| Up, Down, Ctrl-R | The commands typed before, also in earlier sessions; Ctrl-R the last one with what is typed in it |
| Ctrl-C | Stops what runs, and the lines that wait for it; else empties the line; else ends the live log |
| Ctrl-D | Leaves, on an empty line |

While one types, what may come next is listed over the line with what it does, and what is sure to come
is on it in grey. A worker is listed with its id, the first 3 characters of which name it too. Enter runs only what was typed. Files are not offered: Tab lists them.

The last 1000 commands are saved in `~/.config/sbgate/history` (`%APPDATA%\sbgate\history` on Windows), for all
hosts, in a file that you alone can read. A command that may contain a secret is not saved: what has `--set`, a setting that
was refused, and what is not a command at all. Start a command with a space to keep it out of the file. `history clear`
clears the file, and `SBGATE_HISTORY=off` saves nothing.

What is pasted comes as one line, and runs with Enter alone; on Windows also with a line break at its end. Where the output does not go to a terminal,
or `TERM` is `dumb`, the lines are read and answered one after another.

### To a file

```
> workers list > workers.json
> worker log show hl7-router --since 1h > router.log
> worker log live hl7-router >> router.log
```

What a command reads is written to a file with `>`, after what the file has with `>>`. The file is on
this computer. One whose name ends with `.json` or `.jsonl` gets the engine's own answer, a log's one record a line;
any other what the terminal would show, with no color. sbgate asks before it writes over a file, and one is left as it is
where the command fails. A live log is written as it comes, until `live off`. Notes and
errors stay in the terminal. What a command changes is not written, nor what takes the whole screen. A `>` that is
a part of a word is typed in quotes.

### The list of workers

```
> workers list
ID            STATE      NAME        CPU  MEMORY       UP  VERSION  APP         NOW
3f9a01bc22de  started    hl7-router  2.1%  148 MB  3 d 4 h  1.4.0 ↑  @acme/hl7   12 beds
c41d77aa0912  unhealthy  lab-sender  0.3%   50 MB   12 min  1.2.1    @acme/lab   Port 2575 is in use
```

`NOW` is what is wrong with a worker, else what it does. `↑` marks a version that has a newer one to update
to, and `UP` is the time since the worker started. `--sort cpu` and `--sort memory` begin with the one that uses the
most. In a narrow terminal the least needed columns are left out, `APP` first, and what is wrong goes under its worker;
a file gets all of them. `workers live` shows the same list on the whole screen as it changes, with the same options, until `q`: what they use is read
each 5 seconds, the rest as it is told. A user who may not see the machine's use gets the list without `CPU` and `MEMORY`.

## Commands once connected

A command says what it is about, then what is done to it: `workers list`, `package install`. The object
alone, as `worker`, tells what can be done to it. `workers` is the list, and what is done to more than one;
`worker` is always one. What belongs to a worker is under it: `worker log live`. SyncBridge has a log of
its own, under `system`: `system log live`.

`<worker>` is its name, its id, or the first characters of its id, 3 at least: `worker restart 3f9`. What fits
more than one is refused, and they are listed. A name is typed whole: with a part of it, the names near it are
told and nothing is done.

What waits for an approval, a worker's network connections and packet captures or a plugin, is told as you
connect and when more comes. What opens the most, or cuts all the rest, is asked first.

| Command | |
| --- | --- |
| `workers list\|live [<text>...] [--group <group>] [--state <state>] [--sort <column> [--reverse]]`, `worker show <worker>` | Lists workers, all of them or those that match; see [The list of workers](#the-list-of-workers). `worker show` shows one worker with its components |
| `worker start\|stop\|restart <worker>`; `workers start\|stop\|restart <worker>...`, `--all` or `--group <group>` | Starts, stops or restarts workers and waits up to 60 seconds. `--no-wait` returns right away |
| `workers template <app> [--save <file>]` | Generates a configuration for a new worker. Replace every `null` in it with a value |
| `workers create <file>`, `workers create --app <app> --name <name>`, `worker delete <worker>` | Creates a worker from a configuration file or an app, without starting it; deletes a worker. `--group <group>` sets the group of the new worker |
| `package contents [<text>...] [--kind app\|component] [--interface <package:Name>] [--sort <column> [--reverse]]` | Lists the installed apps and components, or only the components that implement an interface |
| `worker autostart <worker> on\|off` | Sets whether the worker starts together with SyncBridge |
| `worker set <worker> name\|group\|description\|icon\|app-version <value>` | Changes one of these fields. The rest of the configuration stays the same |
| `worker usage <worker>` | Shows CPU, memory, disk and network use, now and over the last hour |
| `worker install\|reinstall\|update\|migrate <worker>`; `workers` with the same, `<worker>...`, `--all` or `--group <group>` | Installs missing packages, installs all packages again, updates them, or converts the configuration to a newer app version. Waits up to 10 minutes; `--no-wait` returns right away |
| `worker apply-limits <worker>` | Restores the configured resource limits of a running worker after something outside SyncBridge changed them |
| `worker profile show <worker> [--save <file>]` | Prints the configuration as JSON with encrypted secrets, or saves it to a file |
| `worker profile set <worker> <file>` | Replaces the configuration with an edited file |
| `worker profile backups <worker>`, `worker profile restore <worker> <backup>` | Lists the backups taken before the configuration was converted to a newer app version; restores one |
| `worker log show <worker> [--level] [--since] [--lines] [--search] [--until] [--first]` | Shows recent log records, newest at the bottom. `--first` shows the oldest matching ones instead |
| `worker log live <worker>`, with the same options | Shows recent records, then new ones as they are written |
| `live`, `live off` | Shows which live log is open. `live off` closes it, as does Ctrl-C on an empty line. A dashboard, `workers live` and `system live` are closed with `q` |
| `worker log show\|live <worker> --channel <channel> [--direction in\|out\|info]` | Shows the records of a channel. `--direction` can be repeated. `--component <path>` shows the records of one component |
| `worker log clear <worker> [--channel <channel>]` | Deletes the records of the console channel, or of the given channel |
| `worker log channel list <worker>` | Lists log channels with their settings and record counts |
| `worker log channel on <worker> <channel> [--for 10m]`, `worker log channel off <worker> <channel>` | Turns a channel on or off. Channels record the data a component sends and receives |
| `worker log channel set <worker> <channel>` with `--level`, `--keep`, `--events`, `--error-stack` or `--max-size` | Changes the settings of a channel. `default` goes back to the default value |
| `worker permission list <worker>` | Lists network, disk and packet capture permissions and the requests waiting for an answer, each with an ID |
| `worker permission allow\|refuse <worker> <id>` | Approves or refuses a request. Its details are shown before you approve. The first 3 characters of the ID are enough |
| `worker permission allow\|refuse <worker> network <in\|out> <tcp\|udp\|any> <address> <port>` | Allows or blocks a connection at once. If one rule allows it and another blocks it, it is blocked. `--close-rest` also removes the rule that leaves the same direction open to everything |
| `worker permission allow <worker> disk <folder> <read\|write>`, `worker permission allow <worker> whole-disk` | Shares a folder, or the whole disk, with the worker. Takes effect when the worker restarts |
| `worker permission revoke <worker> <id>` | Removes a permission or a refusal, so the worker can ask again. A packet capture that is already running continues until it ends |
| `plugin list [<text>...] [--sort <column> [--reverse]]`, `plugin show <plugin>` | Lists plugins with their state and pending approvals; shows one plugin |
| `plugin approve <plugin>`, `plugin enable <plugin>` | Approves the permissions a plugin asks for, from the next start of SyncBridge. `enable` also starts the plugin now |
| `plugin action list <plugin>`, `plugin action run <plugin> <action> [--set <name>=<value>]...` | Lists a plugin's actions; runs one and waits for it to finish. If the plugin has a question, such as accepting a license, you can answer it right there |
| `plugin answer <plugin> [<choice>] [--question <id>] [--set <name>=<value>]...` | Answers a question a plugin is waiting on. The question is shown first |
| `worker dashboard show <worker>`, `worker dashboard live <worker>` | Shows a worker's dashboards, once or live |
| `worker dashboard action list <worker>`, `worker dashboard action run <worker> <widget> <card> <action>` | Lists the actions available on the dashboards; runs one |
| `package list [<text>...] [--sort <column> [--reverse]]`, `package install <name>[@<range>] [--plan]` | Lists installed packages with their newest version, the number of older versions, the number of workers that use them, and problems. `own` marks SyncBridge's own modules, which cannot be removed. `package install` installs a package from the registry |
| `package remove <name> [--version <version>]...` | Removes a package, or only the given versions |
| `package show <name>`, `package about <name>` | Shows the versions and contents of an installed package. For an app or a component (`package show @acme/hl7:Router`): its settings, the components it takes, and the installed ones that fit. `about` shows the README, license and versions from the Marketplace |
| `package search [<word>...]` with `--kind`, `--category`, `--sector`, `--publisher`, `--pricing`, `--interface`, `--min-rating`, `--own` or `--order` | Searches the Marketplace. `--limit` and `--skip` page through the results |
| `package upload <file>...` | Installs packages from files on this computer |
| `package install\|update ... --restart-workers` | Restarts the running workers that use the package after it is installed |
| `package auto-update <name> default\|manual\|major` | Chooses how a package is updated: the host's setting, never automatically, or every new version |
| `package history`, `package retry` | Shows the history of automatic updates; tries again to install missing SyncBridge modules |
| `package update <name>`, or `--all [--majors]` | Updates packages. `--majors` includes new major versions. The host has to be paired with Console |
| `variable list [<text>...] [--sort <column> [--reverse]]`, `show <name>`, `set <name> <value>`, `remove <name>` | Manages the variables used in worker configurations |
| `secret list [<text>...] [--sort <column> [--reverse]]`, `set <name> [--file <file>]`, `remove <name>` | Manages the secrets used in worker configurations |
| `setting list [<text>...]`, `show <key>`, `set <key> <value>`, `reset <key>` | Views and changes the settings of SyncBridge and its plugins |
| `system version list`, `show <version>`, `history`, `download <version>`, `remove <version>` | Lists the SyncBridge versions on the host; shows, downloads or removes one |
| `system version switch <version> [--force]`, `system version rollback` | Restarts SyncBridge with another version and waits for it. `--force` switches even if the version failed before |
| `system version upload <file>` | Adds a version from a release package |
| `system version move-workers` | Restarts, one after another, the workers that still run on the old version after a switch. Waits up to 10 minutes; `--no-wait` returns right away |
| `system show`, `system live` | Shows version, machine details and resource use, once or live |
| `system log show`, `system log live`, with `--level`, `--since`, `--lines` or `--search` | Shows the SyncBridge log. `show` also takes `--until` and `--first` |
| `system log clear`, or `--all` | Deletes the records of the SyncBridge log. `--all` also deletes those of every worker |
| `system log channel list`, `system log channel set` with `--level`, `--keep` or `--error-stack` | Shows and changes the settings of the SyncBridge log |
| `system restart [--stop-workers]`, `system reboot` | Restarts SyncBridge and waits until it is back; reboots the machine without waiting |
| `user list [<text>...] [--sort <column> [--reverse]]`, `user add <name> --role admin\|operator\|viewer`, `user remove <user>` | Manages the local users. Users of Console are managed there |
| `user set <user>` with `--role`, `--password`, `--disable`, `--enable` or `--unlock` | Changes a user. `--unlock` lets a user try again at once after too many wrong passwords |
| `password` | Changes your own password |
| `console show`, `console pair [--replace]`, `console unpair [--force]` | Shows the state of the connection to Console, and where the variables and secrets are kept; pairs the host with a code from Console; unpairs it. You cannot unpair a host you reached through Console |
| `console restore show`, `console restore retry`, `console restore forget <worker>` | Shows the workers being restored from Console after a reinstall; tries again; gives up on one |
| `console move keep mine\|console`, `console move retry` | After pairing, the host's variables and secrets move to Console. `keep` chooses which values to keep when they differ; `retry` tries a failed move again |
| `system update <version> [--plan]` | Updates the SyncBridge Linux package with apt. It does not go back by itself if the new version fails |
| `history clear` | Clears the saved commands |
| `help`, `clear`, `exit` | Shows all commands; `help worker` shows a group, `help worker start` one command |

**`<worker>`** is a worker's id, or its name when no other worker has it. Deleting, removing, stopping or
restarting all workers, and restarting, switching or updating SyncBridge ask first.

A secret's value is asked for and not shown, or read from a file; it is never typed on the command's
line, and never told. The same holds for a secret setting, such as a plugin's password, for a user's
password and for a pairing code; `--file <file>` reads these too, but not your own password. `--yes` does
not agree to what Console finds only then: `--replace`, that the workers it keeps take the place of those
here, and `--force`, that it is not told of the unpairing. Each is asked apart, or given. Once the engine
is paired, its variables and secrets are changed in Console.

The workers go on while SyncBridge restarts, where it runs in Docker or as the Linux package.
`--stop-workers` stops them too. The machine is restarted only where SyncBridge is the Linux package.

Tab completes commands, options, the names the command fits, and files. What is missing yet is shown in
grey. Over the command line stands what runs and for how long, once it takes more than a moment. Ctrl-C
stops it and goes back to the prompt: a request already sent is waited for. A lost connection is made again by itself, and
the row under the command line says `reconnecting` until then. A password not taken is asked for again, three times in all.

A password is kept nowhere, and the engine's session is ended on leaving. The engine of this machine
makes its own certificate, which is not checked, as the connection does not leave the machine.
Console's is.

## Colors

In a terminal, states and log levels have a color: green for what runs, cyan for what is on its way,
yellow for what needs a look, red for what failed, grey for what is stopped. The words always tell the
same; the logo's orange tells nothing. A file or another program gets no colors, and `NO_COLOR=1` turns them off.

## Older and newer engines

One sbgate works with engines of many versions. An engine tells which way of speaking it has, and the
oldest it still takes. Where the two have none in common, sbgate says which of them is to be
updated, before it asks for a password. Otherwise it goes on, whichever is the newer.

## Changing a configuration

```console
> worker profile show hl7-router --save hl7.json
> worker profile set hl7-router hl7.json
```

The file holds the revision that was read. If someone changed the configuration meanwhile, yours is
refused and nothing is lost. The file also tells which of the rows its worker added itself were read:
those added since are kept. A file of sbgate 0.1.1 tells nothing of them, and is refused where there are
such rows. A worker's own settings, as its autostart, are not changed with its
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
