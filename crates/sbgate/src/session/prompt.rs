//! What is typed once connected: its commands, their help, and what Tab and
//! the grey hint tell. All of it is read from one definition of the commands
use std::path::PathBuf;

use clap::{Arg, Args, Command, CommandFactory, Parser, Subcommand, ValueEnum};

use super::manage::path_of;
use sbcommon::args::{
    How, InstallArgs, LogPick, ProfileAction, RemoveArgs, SecretAction, SettingAction,
    SystemAction, VariableAction, VersionAction, Which,
};
use sbcommon::look::{Look, Row};
use sbcommon::output::clean;

#[derive(Parser)]
#[command(
    name = "",
    no_binary_name = true,
    disable_help_subcommand = true,
    styles = sbcommon::look::HELP,
    max_term_width = 100
)]
pub struct Line {
    #[command(subcommand)]
    pub command: Do,
}

/// What a command is about; what is done to it comes after, as in the shell
#[derive(Subcommand)]
pub enum Do {
    /// The host's workers
    #[command(arg_required_else_help = true)]
    Worker {
        #[command(subcommand)]
        action: WorkerDo,
    },
    /// The log records of a worker, or SyncBridge's own
    #[command(arg_required_else_help = true)]
    Log {
        #[command(subcommand)]
        action: LogDo,
    },
    /// A worker's log channels: what its components receive and send
    #[command(arg_required_else_help = true)]
    Channel {
        #[command(subcommand)]
        action: ChannelDo,
    },
    /// A worker's configuration
    #[command(arg_required_else_help = true)]
    Profile {
        #[command(subcommand)]
        action: ProfileDo,
    },
    /// The packages on the host
    #[command(arg_required_else_help = true)]
    Package {
        #[command(subcommand)]
        action: PackageDo,
    },
    /// The variables the workers' configurations name: ${{ vars.NAME }}
    #[command(arg_required_else_help = true)]
    Variable {
        #[command(subcommand)]
        action: VariableAction,
    },
    /// The secrets they name: ${{ secrets.NAME }}
    #[command(arg_required_else_help = true)]
    Secret {
        #[command(subcommand)]
        action: SecretAction,
    },
    /// SyncBridge's settings, and its plugins'
    #[command(arg_required_else_help = true)]
    Setting {
        #[command(subcommand)]
        action: SettingAction,
    },
    /// The machine and what is in use of it; its restart, and SyncBridge's
    #[command(arg_required_else_help = true)]
    System {
        #[command(subcommand)]
        action: SystemDo,
    },
    /// SyncBridge's own versions on the host
    #[command(arg_required_else_help = true)]
    Version {
        #[command(subcommand)]
        action: VersionDo,
    },
    /// What a worker shows of its work
    #[command(arg_required_else_help = true)]
    Dashboard {
        #[command(subcommand)]
        action: DashboardDo,
    },
    /// What the cards of a worker's dashboards let be done
    #[command(arg_required_else_help = true)]
    Action {
        #[command(subcommand)]
        action: ActionDo,
    },
    /// The commands, or one command's parameters
    #[command(after_help = "Example: help log follow")]
    Help { command: Vec<String> },
    /// Holds the sign-in to Console for so long (3d, 2h, 30m)
    #[command(
        after_help = "With no time, tells until when it is held. Past the sign-in's longest time\n\
                      your second factor is asked for, in the browser. Leaving sbgate ends it.\n\n\
                      Examples: awake 3d\n          awake off"
    )]
    Awake {
        #[arg(value_name = "TIME|off", value_parser = held)]
        time: Option<Held>,
    },
    /// Signs in to Console anew, in the browser
    Login,
    /// Clears the screen
    Clear,
    /// Ends the connection (Ctrl-D too)
    #[command(alias = "quit")]
    Exit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    Minutes(i64),
    Off,
}

fn held(said: &str) -> Result<Held, String> {
    /* Console tells its own, which is less */
    const MOST: i64 = 365 * 24 * 60;
    let said = said.trim().to_lowercase();
    if said == "off" {
        return Ok(Held::Off);
    }
    let (number, unit) = said.split_at(said.find(|c: char| !c.is_ascii_digit()).unwrap_or(0));
    let each = match unit {
        "d" => 24 * 60,
        "h" => 60,
        "m" => 1,
        _ => return Err("a number of days, hours or minutes, as 3d, 2h or 30m; or off".into()),
    };
    let minutes = number.parse::<i64>().ok().and_then(|n| n.checked_mul(each));
    match minutes {
        Some(1..=MOST) => Ok(Held::Minutes(minutes.unwrap_or(1))),
        _ => Err("from 1m to 365d".into()),
    }
}

#[derive(Subcommand)]
pub enum WorkerDo {
    /// The workers, and what they do now
    List,
    /// One worker: its state, its components
    #[command(after_help = "Example: worker show hl7-router")]
    Show {
        /// Its name or id
        worker: String,
    },
    /// Starts workers
    #[command(after_help = "Example: worker start hl7-router \"lab sender\"")]
    Start(Which),
    /// Stops workers
    #[command(after_help = "Example: worker stop hl7-router")]
    Stop(Which),
    /// Stops workers and starts them again
    #[command(after_help = "Example: worker restart hl7-router")]
    Restart(Which),
    /// A new worker from a configuration, not started
    #[command(after_help = "Example: worker create hl7.json")]
    Create {
        /// As `profile show` gives it, or as the web UI exports it
        file: PathBuf,
    },
    /// Deletes a worker with its configuration and logs
    #[command(after_help = "Example: worker delete hl7-router")]
    Delete {
        /// Its name or id
        worker: String,
    },
    /// Whether a worker starts with SyncBridge
    #[command(after_help = "Example: worker autostart hl7-router on")]
    Autostart {
        /// Its name or id
        worker: String,
        #[arg(value_name = "ON|OFF")]
        turn: Turn,
    },
    /// Changes a worker's name, group, description or app version
    #[command(after_help = "Example: worker set hl7-router group \"Lab\"")]
    Set {
        /// Its name or id
        worker: String,
        what: Own,
        /// "" takes it away
        value: String,
    },
    /// Gives a running worker its priority and limits again, one changed
    /// outside SyncBridge taken back
    #[command(after_help = "Example: worker apply-limits hl7-router")]
    ApplyLimits {
        /// Its name or id
        worker: String,
    },
    /// Installs the packages of workers that wait for them, and starts none
    #[command(after_help = "Example: worker install --all")]
    Install(Which),
    /// Installs their packages anew, from nothing. One that runs is started again
    #[command(after_help = "Example: worker reinstall hl7-router")]
    Reinstall(Which),
    /// Installs the updates there are for what they run. One that runs is started again
    #[command(after_help = "Example: worker update hl7-router")]
    Update(Which),
    /// Carries configurations that wait for it to their app's newer version
    #[command(after_help = "Example: worker migrate hl7-router")]
    Migrate(Which),
}

/// What of a worker is changed apart from its configuration
#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Own {
    Name,
    Group,
    Description,
    AppVersion,
}

#[derive(Subcommand)]
pub enum ProfileDo {
    #[command(flatten)]
    Shared(ProfileAction),
    /// The configurations kept from before they were carried to a newer version
    #[command(after_help = "Example: profile kept hl7-router")]
    Kept {
        /// Its name or id
        worker: String,
    },
    /// Takes one of those back, in place of the configuration it has
    #[command(after_help = "Example: profile restore hl7-router <kept>")]
    Restore {
        /// Its name or id
        worker: String,
        /// As `profile kept` names it
        kept: String,
    },
}

#[derive(Subcommand)]
pub enum ChannelDo {
    /// The channels, which are on, and what is kept of each
    #[command(after_help = "Example: channel list hl7-router")]
    List {
        /// Its name or id
        #[arg(required_unless_present = "system")]
        worker: Option<String>,
        /// SyncBridge's own log, and no worker's
        #[arg(long, conflicts_with = "worker")]
        system: bool,
    },
    /// Turns a channel on
    #[command(after_help = "Example: channel on hl7-router tcp/communication --for 10m")]
    On {
        /// Its name or id
        worker: String,
        channel: String,
        /// Off again after this long (30s, 10m, 2h, 1d)
        #[arg(long = "for", value_name = "TIME")]
        time: Option<String>,
    },
    /// Turns a channel off
    #[command(after_help = "Example: channel off hl7-router tcp/communication")]
    Off {
        /// Its name or id
        worker: String,
        channel: String,
    },
    /// Changes what a channel writes, and how long it is kept
    #[command(
        after_help = "Examples:\n  channel set hl7-router console --level debug --keep 3\n  \
                      channel set --system --level debug"
    )]
    Set(ChannelSet),
}

#[derive(Args)]
pub struct ChannelSet {
    /// Its name or id
    #[arg(required_unless_present = "system")]
    pub worker: Option<String>,
    #[arg(required_unless_present = "system")]
    pub channel: Option<String>,
    /// SyncBridge's own log, and no worker's: it has its console alone
    #[arg(long, conflicts_with_all = ["worker", "channel", "events", "max_size"])]
    pub system: bool,
    /// The least severe level written: the console's is the worker's
    #[arg(long, value_parser = ["fatal", "critical", "error", "warn", "info", "verbose", "trace", "debug", "default"])]
    pub level: Option<String>,
    /// The days its records are kept, or `default`
    #[arg(long, value_name = "DAYS")]
    pub keep: Option<String>,
    /// The events written, as `read,write`, or `default`: all
    #[arg(long, value_name = "EVENTS")]
    pub events: Option<String>,
    /// The console's: whether errors are written with their stacks
    #[arg(long, value_parser = ["on", "off", "default"])]
    pub error_stack: Option<String>,
    /// The console's: what the worker's whole log may take (512m, 2g), or `default`
    #[arg(long, value_name = "SIZE")]
    pub max_size: Option<String>,
}

#[derive(Args)]
pub struct LogClear {
    /// Its name or id
    #[arg(required_unless_present_any = ["system", "all"])]
    pub worker: Option<String>,
    /// SyncBridge's own log, and no worker's
    #[arg(long, conflicts_with = "worker")]
    pub system: bool,
    /// Every log there is: SyncBridge's own and each worker's, all their channels
    #[arg(long, conflicts_with_all = ["worker", "system", "channel"])]
    pub all: bool,
    /// Of this channel, and not the console
    #[arg(long, conflicts_with = "system")]
    pub channel: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Way {
    In,
    Out,
    Info,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Turn {
    On,
    Off,
}

#[derive(Subcommand)]
pub enum LogDo {
    /// The last records, oldest first
    #[command(after_help = "Example: log show hl7-router --level warn --since 10m")]
    Show(LogOf),
    /// The last records, then what comes (Ctrl-C ends it)
    #[command(after_help = "Example: log follow hl7-router --channel tcp/communication")]
    Follow(LogOf),
    /// Removes the records of a log
    #[command(after_help = "Example: log clear hl7-router --channel tcp/communication")]
    Clear(LogClear),
}

#[derive(Args)]
pub struct LogOf {
    /// Its name or id
    #[arg(required_unless_present = "system")]
    pub worker: Option<String>,
    /// SyncBridge's own log, and no worker's
    #[arg(long, conflicts_with = "worker")]
    pub system: bool,
    /// Of this channel, and not the console (`channel list` tells them)
    #[arg(long, conflicts_with = "system")]
    pub channel: Option<String>,
    /// What a channel received (in), sent (out), or notes of it (info)
    #[arg(long, value_name = "WAY", requires = "channel")]
    pub direction: Option<Way>,
    /// Of this component alone: its path, as router/hl7
    #[arg(long, value_name = "PATH", conflicts_with = "system")]
    pub component: Option<String>,
    #[command(flatten)]
    pub pick: LogPick,
}

#[derive(Subcommand)]
pub enum SystemDo {
    /// The machine, SyncBridge on it, and what is in use now
    Show,
    /// What is in use, live (q closes it)
    Follow,
    #[command(flatten)]
    Shared(SystemAction),
    /// Restarts the machine itself: this one
    Reboot,
}

#[derive(Subcommand)]
pub enum VersionDo {
    #[command(flatten)]
    Shared(VersionAction),
    /// Takes a version from a file of this machine, and tries whether it runs here
    #[command(after_help = "Example: version upload syncbridge-1.44.0-linux-x64.tar.gz")]
    Upload {
        file: PathBuf,
        /// Does not wait for the end
        #[arg(long)]
        no_wait: bool,
    },
    /// Restarts SyncBridge with another version. Failing, it goes back by itself
    #[command(after_help = "Example: version switch 1.44.0")]
    Switch {
        /// One kept, or `factory`: the one it was installed with
        version: String,
        /// Though it was gone back from
        #[arg(long)]
        force: bool,
        /// Does not wait for the end
        #[arg(long)]
        no_wait: bool,
    },
    /// Restarts the workers that went on over a switch and still run with the
    /// version before, one after another
    #[command(after_help = "Example: version move-workers")]
    MoveWorkers {
        /// Does not wait for the end
        #[arg(long)]
        no_wait: bool,
    },
}

#[derive(Subcommand)]
pub enum DashboardDo {
    /// A worker's dashboards, as they are now
    #[command(after_help = "Example: dashboard show hl7-router")]
    Show {
        /// Its name or id
        worker: String,
    },
    /// A worker's dashboards, live (q closes them)
    #[command(after_help = "Example: dashboard follow hl7-router")]
    Follow {
        /// Its name or id
        worker: String,
    },
}

#[derive(Subcommand)]
pub enum ActionDo {
    /// The actions the cards have now
    #[command(after_help = "Example: action list hl7-router")]
    List {
        /// Its name or id
        worker: String,
    },
    /// Runs one. What its worker asks on the way is typed (Ctrl-C gives up)
    #[command(after_help = "Example: action run hl7-router ops/beds b1 free")]
    Run {
        /// Its name or id
        worker: String,
        /// As `action list` tells them
        widget: String,
        card: String,
        action: String,
    },
}

#[derive(Subcommand)]
pub enum PackageDo {
    /// The packages installed, their updates, and the workers that use them
    List,
    /// A package on the host: its versions, what each brings, its update
    #[command(after_help = "Example: package show @acme/hl7")]
    Show {
        /// Its name: @org/name
        package: String,
    },
    /// Finds apps and components in the Marketplace
    #[command(after_help = "Example: package search hl7 --kind component")]
    Search(Find),
    /// What the Marketplace tells of a package: its license, versions, README
    #[command(after_help = "Example: package about @acme/hl7")]
    About {
        /// Its name: @org/name
        package: String,
    },
    /// Installs a package from the registry, and what it needs
    #[command(after_help = "Example: package install @acme/hl7@^2.0.0 --plan")]
    Install(InstallHere),
    /// Installs packages from files of this machine, as syncbuild makes them
    #[command(after_help = "Example: package upload acme-hl7-2.0.0.zip")]
    Upload {
        #[arg(required = true)]
        file: Vec<PathBuf>,
    },
    /// Installs the newest version its workers take, or all such
    #[command(after_help = "Example: package update --all --plan")]
    Update(UpdateArgs),
    /// Whether a package is updated by itself
    #[command(after_help = "Example: package auto-update @acme/hl7 manual")]
    AutoUpdate {
        /// Its name: @org/name
        package: String,
        policy: Policy,
    },
    /// The updates made by themselves, and when the next ones may be
    History,
    /// Installs those of SyncBridge's own packages that are missing, now
    Retry,
    /// Removes a package, all its versions if none is told
    #[command(after_help = "Example: package remove @acme/hl7 --version 2.0.1")]
    Remove(RemoveArgs),
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Policy {
    /// As the settings tell of all packages
    Default,
    /// Its updates are told, and not installed by themselves
    Manual,
    /// Every new version, those no worker looks for too
    Major,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Kind {
    App,
    Component,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Pricing {
    Free,
    Commercial,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Order {
    /// The best scored first
    Rating,
    /// The lately updated first
    Updated,
}

macro_rules! sent_by_name {
    ($($what:ident { $($one:ident = $name:literal),* })*) => {$(
        impl $what {
            /// As the engine takes it
            pub fn name(self) -> &'static str {
                match self { $(Self::$one => $name),* }
            }
        }
    )*};
}
sent_by_name! {
    Policy { Default = "default", Manual = "manual", Major = "major" }
    Kind { App = "app", Component = "component" }
    Pricing { Free = "free", Commercial = "commercial" }
    Order { Rating = "rating", Updated = "updated" }
}

#[derive(Args)]
pub struct Find {
    /// None: all there are
    pub words: Vec<String>,
    #[arg(long)]
    pub kind: Option<Kind>,
    #[arg(long)]
    pub category: Option<String>,
    #[arg(long)]
    pub sector: Option<String>,
    /// Its organization
    #[arg(long)]
    pub publisher: Option<String>,
    #[arg(long)]
    pub pricing: Option<Pricing>,
    /// 0 to 5
    #[arg(long, value_name = "SCORE")]
    pub min_rating: Option<f64>,
    /// Those of this host's own organization alone
    #[arg(long)]
    pub own: bool,
    /// Instead of the most relevant first
    #[arg(long)]
    pub order: Option<Order>,
    /// This many at most
    #[arg(long, value_name = "COUNT", default_value_t = 20, value_parser = clap::value_parser!(u32).range(1..=200))]
    pub limit: u32,
}

#[derive(Args)]
pub struct InstallHere {
    #[command(flatten)]
    pub args: InstallArgs,
    /// Restarts the running workers it updates, once installed
    #[arg(long, conflicts_with = "plan")]
    pub restart_workers: bool,
}

#[derive(Args)]
pub struct UpdateArgs {
    /// Its name: @org/name
    #[arg(required_unless_present = "all", conflicts_with = "all")]
    pub package: Option<String>,
    /// Every package that has an update
    #[arg(long)]
    pub all: bool,
    #[command(flatten)]
    pub how: How,
    /// Restarts the running workers it updates, once installed
    #[arg(long, conflicts_with = "plan")]
    pub restart_workers: bool,
}

/// A word of the line: where it begins, what it says
#[derive(Debug, PartialEq, Eq)]
struct Word {
    at: usize,
    text: String,
    /// Its quote is not closed
    open: bool,
}

/// The words, with quotes of either kind around those that hold a space. No
/// character stands for another: a path of Windows stays one
fn words(line: &str) -> Vec<Word> {
    let mut out: Vec<Word> = vec![];
    let mut word: Option<Word> = None;
    let mut quote = None;
    for (at, c) in line.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            None if c.is_whitespace() => out.extend(word.take()),
            _ => {
                let word = word.get_or_insert(Word {
                    at,
                    text: String::new(),
                    open: false,
                });
                if quote.is_none() && matches!(c, '"' | '\'') {
                    quote = Some(c);
                } else {
                    word.text.push(c);
                }
            }
        }
    }
    if let Some(word) = &mut word {
        word.open = quote.is_some();
    }
    out.extend(word);
    out
}

/// What a line says; why not, when a quote is left open
pub fn split(line: &str) -> Result<Vec<String>, String> {
    let words = words(line);
    if words.last().is_some_and(|w| w.open) {
        return Err("A quote is not closed".into());
    }
    Ok(words.into_iter().map(|w| w.text).collect())
}

fn quoted(name: &str) -> Option<String> {
    let plain = !name.is_empty()
        && !name.starts_with('-')
        && !name
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\''));
    if plain {
        Some(name.to_owned())
    } else if !name.contains('"') {
        Some(format!("\"{name}\""))
    } else if !name.contains('\'') {
        Some(format!("'{name}'"))
    } else {
        None
    }
}

/// A worker, as completion needs it
#[derive(Clone, Debug)]
pub struct Named {
    pub id: String,
    pub name: String,
    pub runs: bool,
}

/// A package, as completion needs it
#[derive(Clone, Debug)]
pub struct Installed {
    pub name: String,
    /// SyncBridge's own: it is never removed
    pub own: bool,
}

/// What else is named
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Of {
    /// Of the worker so named
    Channels(String),
    /// What the Marketplace is narrowed by: its categories, sectors, publishers
    Facet(&'static str),
    Variables,
    Secrets,
    Versions,
    Settings,
}

/// One of them, as completion needs it
#[derive(Clone, Debug, Default)]
pub struct Other {
    pub name: String,
    /// A setting's, where they are a few
    pub values: Vec<String>,
}

impl Other {
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            values: vec![],
        }
    }
}

/// The names there are now
pub struct Known<'a> {
    pub workers: &'a [Named],
    /// Asked for where one is to be typed alone
    pub packages: &'a dyn Fn() -> Vec<Installed>,
    pub others: &'a dyn Fn(Of) -> Vec<Other>,
}

/// What the words before the one typed have settled
struct Typed<'a> {
    command: &'a Command,
    /// An option that waits for its value
    option: Option<&'a Arg>,
    used: Vec<&'a str>,
    given: Vec<String>,
}

impl<'a> Typed<'a> {
    fn of(command: &'a Command, words: &[Word]) -> Self {
        let mut typed = Self {
            command,
            option: None,
            used: vec![],
            given: vec![],
        };
        for word in words {
            if typed.option.take().is_some() {
                continue;
            }
            let (name, value) = match word.text.split_once('=') {
                Some((name, _)) => (name, true),
                None => (word.text.as_str(), false),
            };
            if let Some(arg) = options(command).find(|a| is_named(a, name)) {
                typed.used.push(arg.get_id().as_str());
                if takes_value(arg) && !value {
                    typed.option = Some(arg);
                }
            } else {
                typed.given.push(word.text.clone());
            }
        }
        typed
    }

    /// Those not given yet
    fn missing(&self) -> impl Iterator<Item = &'a Arg> {
        let given = self.command.get_positionals().skip(self.given.len());
        given.filter(|a| !self.is_excluded(a))
    }

    /// Not to be given beside an option that is: a worker, after `--system`
    fn is_excluded(&self, arg: &Arg) -> bool {
        options(self.command)
            .filter(|o| self.used.contains(&o.get_id().as_str()))
            .flat_map(|o| self.command.get_arg_conflicts_with(o))
            .any(|a| a.get_id() == arg.get_id())
    }

    /// The parameter a word without a dash would be
    fn next(&self) -> Option<&'a Arg> {
        let mut left = self.given.len();
        for arg in self.command.get_positionals() {
            if left == 0 || is_many(arg) {
                return Some(arg).filter(|a| !self.is_excluded(a));
            }
            left -= 1;
        }
        None
    }

    fn unused(&self) -> impl Iterator<Item = &'a Arg> {
        options(self.command).filter(|a| !self.used.contains(&a.get_id().as_str()))
    }
}

fn options(command: &Command) -> impl Iterator<Item = &Arg> {
    command
        .get_arguments()
        .filter(|a| a.get_long().is_some() && a.get_id() != "help")
}

fn is_named(arg: &Arg, name: &str) -> bool {
    name.strip_prefix("--")
        .is_some_and(|n| arg.get_long() == Some(n))
        || arg.get_short().is_some_and(|s| name == format!("-{s}"))
}

fn takes_value(arg: &Arg) -> bool {
    arg.get_action().takes_values()
}

fn is_many(arg: &Arg) -> bool {
    arg.get_num_args().is_some_and(|n| n.max_values() > 1)
        || matches!(arg.get_action(), clap::ArgAction::Append)
}

fn value_of(arg: &Arg) -> String {
    let name = arg
        .get_value_names()
        .and_then(|n| n.first())
        .map(ToString::to_string)
        .unwrap_or_else(|| arg.get_id().to_string());
    format!("<{}>", name.to_lowercase())
}

/// One of what may come next: what is written, and what is shown of it
#[derive(Debug, PartialEq, Eq)]
pub struct Next {
    pub text: String,
    pub shown: String,
}

impl Next {
    fn plain(text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            shown: text.clone(),
            text,
        }
    }
}

/// The command the words name, and how many of them do: an object alone, as
/// `worker`, or with what is done to it. None if there is no such command
fn named<'a>(commands: &'a Command, words: &[Word]) -> Option<(&'a Command, usize)> {
    let (mut command, mut count) = (commands, 0);
    while command.has_subcommands()
        && let Some(word) = words.get(count)
    {
        command = command.find_subcommand(&word.text)?;
        count += 1;
    }
    Some((command, count))
}

fn names(command: &Command) -> impl Iterator<Item = &str> {
    command.get_subcommands().map(Command::get_name)
}

/// Where the word at the cursor begins, and what may stand there
pub fn complete(commands: &Command, line: &str, known: &Known) -> (usize, Vec<Next>) {
    let mut before = words(line);
    let ends = line.ends_with(char::is_whitespace) && !before.last().is_some_and(|w| w.open);
    let word = match before.last() {
        Some(_) if !ends => before.pop(),
        _ => None,
    };
    let (at, said) = word.map_or((line.len(), String::new()), |w| (w.at, w.text));
    let begins = |t: &str| t.to_lowercase().starts_with(&said.to_lowercase());

    let Some((command, count)) = named(commands, &before) else {
        return (at, vec![]);
    };
    if command.has_subcommands() {
        let found = names(command).filter(|n| begins(n));
        return (at, found.map(Next::plain).collect());
    }
    let typed = Typed::of(command, &before[count..]);

    let of_names = |of: Of| {
        let names = (known.others)(of).into_iter().map(|o| o.name);
        let names = names.filter(|n| begins(n));
        names
            .filter(|n| clean(n) == *n)
            .map(Next::plain)
            .collect::<Vec<_>>()
    };
    let channels = || match typed.given.first() {
        Some(worker) => of_names(Of::Channels(worker.to_string())),
        None => vec![],
    };
    if let Some(option) = typed.option {
        if option.get_id() == "channel" {
            return (at, channels());
        }
        let facet = match option.get_id().as_str() {
            "category" => Some("categories"),
            "sector" => Some("sectors"),
            "publisher" => Some("publishers"),
            _ => None,
        };
        if let Some(facet) = facet {
            return (at, of_names(Of::Facet(facet)));
        }
        if option.get_id() == "save" || option.get_id() == "file" {
            return (at, files(&said));
        }
        let values = option.get_possible_values();
        let found = values.iter().map(|v| v.get_name()).filter(|n| begins(n));
        return (at, found.map(Next::plain).collect());
    }
    let options = || {
        let names = typed
            .unused()
            .filter_map(|a| a.get_long())
            .map(|n| format!("--{n}"));
        names
            .filter(|n| n.starts_with(&said))
            .map(Next::plain)
            .collect()
    };
    if said.starts_with('-') {
        return (at, options());
    }
    let next = typed.next();
    let found = match next.map(|a| a.get_id().as_str()) {
        Some("channel") => channels(),
        Some("variable") => of_names(Of::Variables),
        Some("secret") => of_names(Of::Secrets),
        Some("version") => of_names(Of::Versions),
        Some("setting") => of_names(Of::Settings),
        Some("to") => {
            let settings = (known.others)(Of::Settings);
            let of = settings
                .into_iter()
                .find(|s| typed.given.first() == Some(&s.name));
            let values = of.map(|s| s.values).unwrap_or_default().into_iter();
            values.filter(|v| begins(v)).map(Next::plain).collect()
        }
        Some("worker" | "names") => {
            let fits = |w: &&Named| match command.get_name() {
                "start" => !w.runs,
                "stop" | "restart" => w.runs,
                _ => true,
            } && !typed.given.iter().any(|g| {
                *g == w.id || g.to_lowercase() == w.name.to_lowercase()
            });
            let fit = known.workers.iter().filter(fits).collect();
            worker_names(fit, known.workers, &begins)
        }
        Some("file") => files(&said),
        /* What may be installed is not known here */
        Some("package") if command.get_name() != "install" => (known.packages)()
            .into_iter()
            .filter(|p| !(p.own && command.get_name() == "remove") && begins(&p.name))
            .filter_map(|p| {
                let shown = clean(&p.name);
                Some(Next {
                    text: quoted(&shown)?,
                    shown,
                })
            })
            .collect(),
        Some("command") => match named(commands, &before[count..]) {
            Some((of, _)) => names(of).filter(|n| begins(n)).map(Next::plain).collect(),
            None => vec![],
        },
        /* All is given but the options */
        None if said.is_empty() => options(),
        /* `on` or `off` */
        Some(_) => {
            let values = next.map(Arg::get_possible_values).unwrap_or_default();
            let names = values.iter().map(|v| v.get_name());
            names.filter(|n| begins(n)).map(Next::plain).collect()
        }
        _ => vec![],
    };
    (at, found)
}

/// What a folder holds that begins as the path does. A folder's own end is a
/// `/`, to go on from; hidden ones are told when asked for
fn files(said: &str) -> Vec<Next> {
    let cut = said
        .rfind(std::path::is_separator)
        .map_or(0, |separator| separator + 1);
    let (folder, begun) = said.split_at(cut);
    let place = if folder.is_empty() { "." } else { folder };
    let Ok(entries) = std::fs::read_dir(path_of(place.as_ref())) else {
        return vec![];
    };
    let mut found: Vec<Next> = entries
        .flatten()
        .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path().is_dir())))
        .filter(|(name, _)| {
            name.starts_with(begun)
                && (begun.starts_with('.') || !name.starts_with('.'))
                && !name.chars().any(char::is_control)
        })
        .filter_map(|(name, is_folder)| {
            let mut text = quoted(&format!("{folder}{name}"))?;
            let mut shown = name;
            if is_folder {
                shown.push('/');
                /* Its quote is left open: more comes */
                let quote = text.pop().filter(|q| matches!(q, '"' | '\''));
                if quote.is_none() {
                    text = format!("{folder}{shown}");
                } else {
                    text.push('/');
                }
            }
            Some(Next { text, shown })
        })
        .collect();
    found.sort_by(|a, b| a.shown.cmp(&b.shown));
    found
}

/// By their names; by their ids where a name does not tell one apart, or an
/// id is what is typed
fn worker_names(fit: Vec<&Named>, all: &[Named], begins: &impl Fn(&str) -> bool) -> Vec<Next> {
    let by_name: Vec<_> = fit
        .iter()
        .filter(|w| !w.name.is_empty() && begins(&w.name))
        .map(|w| {
            let shown = clean(&w.name);
            let alone = all
                .iter()
                .filter(|o| o.name.to_lowercase() == w.name.to_lowercase())
                .count()
                == 1;
            match quoted(&shown).filter(|_| alone && shown == w.name) {
                Some(text) => Next { text, shown },
                None => Next {
                    text: w.id.clone(),
                    shown: format!("{shown} ({})", w.id),
                },
            }
        })
        .collect();
    if !by_name.is_empty() {
        return by_name;
    }
    fit.iter()
        .filter(|w| begins(&w.id))
        .map(|w| Next::plain(w.id.clone()))
        .collect()
}

/// What is missing yet: ` <worker>`, and the options there are
pub fn hint(commands: &Command, line: &str) -> Option<String> {
    let words = words(line);
    let ends = line.ends_with(char::is_whitespace);
    if words.last()?.open {
        return None;
    }
    let space = if ends { "" } else { " " };
    let (command, count) = named(commands, &words)?;
    if command.has_subcommands() {
        let names: Vec<_> = names(command).collect();
        return Some(format!("{space}{}", names.join("|")));
    }
    /* A word half typed may be anything yet, but the command itself */
    if !ends && words.len() > count {
        return None;
    }
    let typed = Typed::of(command, &words[count..]);
    let mut missing = vec![];
    if let Some(option) = typed.option {
        missing.push(value_of(option));
    } else {
        missing.extend(typed.missing().map(value_of));
        missing.extend(typed.unused().map(|a| {
            let name = a.get_long().unwrap_or_default();
            if takes_value(a) {
                format!("[--{name} {}]", value_of(a))
            } else {
                format!("[--{name}]")
            }
        }));
    }
    if missing.is_empty() {
        return None;
    }
    Some(format!("{space}{}", missing.join(" ")))
}

pub fn commands() -> Command {
    let mut commands = Line::command();
    commands.build();
    commands
}

/// Its name, what it takes, what it does
fn row_of(name: String, command: &Command) -> (String, String, String) {
    let mut usage = String::new();
    for arg in command.get_positionals() {
        let value = value_of(arg);
        usage += &if name == "help" {
            format!(" [{}]", &value[1..value.len() - 1])
        } else {
            format!(" {value}{}", if is_many(arg) { "..." } else { "" })
        };
    }
    let about = command.get_about().map(ToString::to_string);
    (name, usage, about.unwrap_or_default())
}

/// `help`: each command, what it takes, what it does
pub fn overview() -> Row {
    let commands = commands();
    let mut rows: Vec<(String, String, String)> = vec![];
    for c in commands.get_subcommands() {
        if c.has_subcommands() {
            let of = c.get_name();
            rows.extend(
                c.get_subcommands()
                    .map(|a| row_of(format!("{of} {}", a.get_name()), a)),
            );
        } else {
            rows.push(row_of(c.get_name().to_owned(), c));
        }
    }
    let width = rows
        .iter()
        .map(|(n, u, _)| n.len() + u.len())
        .max()
        .unwrap_or(0);
    let mut out = Row::default();
    for (name, usage, about) in rows {
        let left = width - name.len();
        out = out
            .and(format!("  {name}"), Look::Info)
            .and(format!("{usage:<left$}"), Look::Dim)
            .lines(format!("   {about}\n"), Look::Plain);
    }
    out.lines(
        "\n\"help log follow\" tells the parameters of one. Tab completes commands, options and names.",
        Look::Plain,
    )
}

/// Those that `start x`, or `list workers`, may have meant
fn meant(words: &[String]) -> Vec<String> {
    let commands = commands();
    let Some(action) = words.first().map(|w| w.to_lowercase()) else {
        return vec![];
    };
    if commands.find_subcommand(&action).is_some() {
        return vec![];
    }
    let of: Vec<_> = commands
        .get_subcommands()
        .filter(|c| c.find_subcommand(&action).is_some())
        .map(Command::get_name)
        .collect();
    let told = words.get(1).map(|w| w.to_lowercase());
    let told = told.map(|w| w.strip_suffix('s').unwrap_or(&w).to_owned());
    let one = of.iter().find(|o| told.as_deref() == Some(**o)).copied();
    one.map_or(of, |o| vec![o])
        .iter()
        .map(|o| format!("{o} {action}"))
        .collect()
}

/// `secret set NAME` with more after it: what may be the secret itself, which
/// is neither kept in the history nor told back
pub fn tells_a_secret(words: &[String]) -> bool {
    let set =
        words.first().is_some_and(|w| w == "secret") && words.get(1).is_some_and(|w| w == "set");
    set && words.len() > 3 && Line::try_parse_from(words).is_err()
}

/// What is wrong with a line, in the prompt's own words
pub fn wrong(e: &clap::Error, words: &[String]) -> String {
    if tells_a_secret(words) {
        return "A secret is not typed on the command's line: `secret set <name>` asks for it, \
                `--file <file>` reads it"
            .into();
    }
    let meant = meant(words);
    if !meant.is_empty() {
        return format!(
            "What it is about comes first: {}\n\n\"help\" lists the commands",
            meant.join(", ")
        );
    }
    let told = e.to_string();
    let told = told.strip_prefix("error: ").unwrap_or(&told);
    let told = told.split("\nFor more information").next().unwrap_or(told);
    let told: Vec<&str> = told
        .lines()
        .filter(|l| *l != "Usage: <COMMAND>")
        .map(str::trim_end)
        .collect();
    let told = told.join("\n").replace("subcommand", "command");
    format!("{}\n\n\"help\" lists the commands", told.trim_end())
}

type Asked<T> = Box<dyn Fn() -> T>;

/// What the command line asks as one types
pub struct Assistant {
    pub commands: Command,
    pub workers: Asked<Vec<Named>>,
    pub packages: Asked<Vec<Installed>>,
    pub others: Box<dyn Fn(Of) -> Vec<Other>>,
    /// A command has run: what was learned before it may be so no more
    pub forgets: Asked<()>,
    pub color: bool,
}

impl Assistant {
    pub fn forget(&self) {
        (self.forgets)();
    }

    /// What may come where the cursor is, and from where it is put
    pub fn complete(&self, line: &str, at: usize) -> (usize, Vec<Next>) {
        let known = Known {
            workers: &(self.workers)(),
            packages: &*self.packages,
            others: &*self.others,
        };
        let (from, mut found) = complete(&self.commands, &line[..at], &known);
        if let [one] = found.as_mut_slice()
            && at == line.len()
            && !one.text.ends_with('/')
        {
            one.text.push(' ');
        }
        (from, found)
    }

    /// The line in its colors, and what is missing of it after it
    pub fn drawn(&self, line: &str, at: usize) -> Row {
        let (mut out, mut told) = (Row::default(), 0);
        for (from, end, look) in looks(&self.commands, line) {
            out = out.and(&line[told..from], Look::Plain);
            out = out.and(&line[from..end], look);
            told = end;
        }
        out = out.and(&line[told..], Look::Plain);
        /* With no color it would read as if it were typed */
        if self.color
            && at == line.len()
            && !line.is_empty()
            && let Some(missing) = hint(&self.commands, line)
        {
            out = out.and(missing, Look::Dim);
        }
        out
    }
}

/// The command being typed, word by word: where each stands, and its look.
/// One half typed is not wrong yet
fn looks(commands: &Command, line: &str) -> Vec<(usize, usize, Look)> {
    let mut out = vec![];
    let mut command = commands;
    for word in words(line) {
        let end = word.at + word.text.len();
        if !command.has_subcommands() || line.get(word.at..end) != Some(word.text.as_str()) {
            break;
        }
        if let Some(found) = command.find_subcommand(&word.text) {
            out.push((word.at, end, Look::Info));
            command = found;
            continue;
        }
        let half = end == line.len()
            && command
                .get_subcommands()
                .flat_map(|c| std::iter::once(c.get_name()).chain(c.get_all_aliases()))
                .any(|n| n.starts_with(&word.text));
        out.push((word.at, end, if half { Look::Plain } else { Look::Error }));
        break;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some() -> Vec<Named> {
        [
            ("a1", "hl7-router", true),
            ("b2", "lab sender", false),
            ("c3", "lab-archive", true),
            ("d4", "twin", true),
            ("e5", "Twin", true),
        ]
        .map(|(id, name, runs)| Named {
            id: id.into(),
            name: name.into(),
            runs,
        })
        .to_vec()
    }

    fn tab(line: &str) -> Vec<String> {
        let own = |name: &str, own| Installed {
            name: name.into(),
            own,
        };
        let known = Known {
            workers: &some(),
            packages: &|| vec![own("@acme/hl7", false), own("@syncbridge/builtins", true)],
            others: &|of| match of {
                Of::Facet(of) => vec![Other::named(format!("{of}-one"))],
                Of::Channels(w) if w == "router" => {
                    ["console", "tcp/communication"].map(Other::named).to_vec()
                }
                Of::Channels(_) => vec![],
                Of::Variables => ["LAB_ADDRESS", "LAB_PORT"].map(Other::named).to_vec(),
                Of::Secrets => vec![Other::named("LAB_PASSWORD")],
                Of::Versions => ["1.42.0", "factory"].map(Other::named).to_vec(),
                Of::Settings => vec![
                    Other {
                        name: "logs.level".into(),
                        values: vec!["warn".into(), "info".into()],
                    },
                    Other::named("timeZone"),
                ],
            },
        };
        let (at, found) = complete(&commands(), line, &known);
        found
            .into_iter()
            .map(|n| format!("{}{}", &line[..at], n.text))
            .collect()
    }

    #[test]
    fn is_well_made() {
        Line::command().debug_assert();
    }

    #[test]
    fn splits_a_line() {
        let ok = |l: &str| split(l).unwrap();
        assert_eq!(ok("  start  a b "), ["start", "a", "b"]);
        assert_eq!(ok("show \"lab sender\""), ["show", "lab sender"]);
        assert_eq!(ok("show 'a \"b\" c'x"), ["show", "a \"b\" cx"]);
        assert_eq!(ok(r"show C:\x\y"), ["show", r"C:\x\y"]);
        assert_eq!(ok("show \"\""), ["show", ""]);
        assert_eq!(ok(""), Vec::<String>::new());
        assert!(split("show \"lab").is_err());
    }

    #[test]
    fn completes_commands() {
        assert_eq!(tab("w"), ["worker"]);
        assert_eq!(tab("").len(), 17);
        assert_eq!(tab("worker re"), ["worker restart", "worker reinstall"]);
        assert_eq!(tab("worker st"), ["worker start", "worker stop"]);
        assert_eq!(tab("log "), ["log show", "log follow", "log clear"]);
        assert_eq!(tab("help lo"), ["help log", "help login"]);
        assert_eq!(tab("help log f"), ["help log follow"]);
        assert!(tab("help log follow ").is_empty());
        assert!(tab("nonsense ").is_empty() && tab("worker nonsense ").is_empty());
    }

    #[test]
    fn completes_workers_that_fit() {
        assert_eq!(tab("worker start "), ["worker start \"lab sender\""]);
        assert_eq!(
            tab("worker stop l"),
            ["worker stop lab-archive"],
            "one that does not run is not stopped"
        );
        assert_eq!(
            tab("log show LAB"),
            ["log show \"lab sender\"", "log show lab-archive"]
        );
        assert_eq!(tab("log show \"lab s"), ["log show \"lab sender\""]);
        assert_eq!(tab("log show 'lab s"), ["log show \"lab sender\""]);
        assert_eq!(
            tab("worker stop lab-archive h"),
            ["worker stop lab-archive hl7-router"]
        );
        assert!(tab("worker stop hl7-router h").is_empty(), "given already");
        assert_eq!(
            tab("worker show tw"),
            ["worker show d4", "worker show e5"],
            "two of one name, by their ids"
        );
        assert_eq!(tab("worker show a"), ["worker show a1"]);
        assert!(tab("worker show hl7-router l").is_empty(), "it takes one");
    }

    #[test]
    fn completes_options_and_their_values() {
        assert_eq!(
            tab("log show hl7-router --le"),
            ["log show hl7-router --level"]
        );
        assert_eq!(
            tab("log show hl7-router --level w"),
            ["log show hl7-router --level warn"]
        );
        assert!(
            !tab("log show hl7-router ").is_empty(),
            "the options are left"
        );
        assert!(
            !tab("log show hl7-router --level warn --")
                .iter()
                .any(|t| t.ends_with("--level"))
        );
        assert!(tab("log show hl7-router --since ").is_empty());
        assert_eq!(
            tab("log show --level warn hl"),
            ["log show --level warn hl7-router"]
        );
    }

    #[test]
    fn completes_packages() {
        assert_eq!(tab("package update ").len(), 2);
        assert_eq!(
            tab("package update @s"),
            ["package update @syncbridge/builtins"]
        );
        assert_eq!(
            tab("package remove "),
            ["package remove @acme/hl7"],
            "not its own"
        );
        assert_eq!(tab("package auto-update x ma").len(), 2);
        assert_eq!(
            tab("package search hl7 --category c"),
            ["package search hl7 --category categories-one"]
        );
        assert!(tab("package install @").is_empty());
    }

    #[test]
    fn completes_other_names() {
        assert_eq!(tab("variable show lab_p"), ["variable show LAB_PORT"]);
        assert_eq!(tab("secret remove "), ["secret remove LAB_PASSWORD"]);
        assert_eq!(tab("version switch f"), ["version switch factory"]);
        assert!(
            tab("version download ").is_empty(),
            "those kept are not brought"
        );
        assert_eq!(
            tab("worker autostart hl7-router o"),
            [
                "worker autostart hl7-router on",
                "worker autostart hl7-router off"
            ]
        );
        assert!(tab("variable set LAB_PORT ").is_empty(), "any value");
        assert_eq!(
            tab("channel on router t"),
            ["channel on router tcp/communication"]
        );
        assert_eq!(
            tab("log show router --channel c"),
            ["log show router --channel console"]
        );
        assert_eq!(tab("setting reset l"), ["setting reset logs.level"]);
        assert_eq!(
            tab("setting set logs.level w"),
            ["setting set logs.level warn"]
        );
        assert!(tab("setting set timeZone ").is_empty());
        assert!(
            !tab("log follow --system ")
                .iter()
                .any(|t| t.contains("router")),
            "no worker beside it"
        );
    }

    #[test]
    fn takes_any_value_but_no_secret() {
        let value = |line: &str| {
            let words = split(line).unwrap();
            match Line::try_parse_from(&words).ok()?.command {
                Do::Variable {
                    action: VariableAction::Set { value, .. },
                } => Some(value),
                _ => None,
            }
        };
        assert_eq!(value("variable set A -5").as_deref(), Some("-5"));
        assert_eq!(value("variable set A --x").as_deref(), Some("--x"));
        assert_eq!(value("variable set A \"\"").as_deref(), Some(""));
        for line in ["secret set A hunter2", "secret set A --value=hunter2"] {
            let words = split(line).unwrap();
            assert!(tells_a_secret(&words), "{line}");
            let told = wrong(&Line::try_parse_from(&words).err().unwrap(), &words);
            assert!(!told.contains("hunter2"), "{told}");
        }
        assert!(!tells_a_secret(&split("secret set A --file x").unwrap()));
    }

    #[test]
    fn completes_files() {
        let dir = std::env::temp_dir().join(format!("sbgate files {}", std::process::id()));
        std::fs::create_dir_all(dir.join("in one")).unwrap();
        for name in ["hl7.json", ".hidden", "in one/x.json"] {
            std::fs::write(dir.join(name), "{}").unwrap();
        }
        let dir_told = dir.display().to_string();
        let set = |rest: &str| {
            let line = format!("profile set hl7-router \"{dir_told}/{rest}");
            let found = tab(&line);
            found
                .iter()
                .map(|f| f.rsplit_once(&format!("{dir_told}/")).unwrap().1.to_owned())
                .collect::<Vec<_>>()
        };
        let told = (set(""), set("h"), set(".h"), set("in one/"), set("no"));
        let saves = tab(&format!("profile show hl7-router --save \"{dir_told}/h"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(told.0, ["hl7.json\"", "in one/"]);
        assert_eq!(told.1, ["hl7.json\""]);
        assert_eq!(told.2, [".hidden\""]);
        assert_eq!(told.3, ["in one/x.json\""]);
        assert!(told.4.is_empty());
        assert!(saves[0].ends_with("hl7.json\""));
    }

    #[test]
    fn hints_what_is_missing() {
        let hint = |l: &str| hint(&commands(), l).unwrap_or_default();
        assert_eq!(
            hint("worker"),
            " list|show|start|stop|restart|create|delete|autostart|set|apply-limits|install|reinstall|update|migrate"
        );
        assert_eq!(hint("worker autostart "), "<worker> <on|off>");
        assert_eq!(hint("worker autostart x "), "<on|off>");
        assert_eq!(hint("secret set"), " <name> [--file <file>]");
        assert_eq!(hint("log "), "show|follow|clear");
        assert_eq!(hint("worker sh"), "");
        assert_eq!(hint("worker show"), " <worker>");
        assert_eq!(hint("worker show "), "<worker>");
        assert_eq!(hint("worker show x"), "");
        assert_eq!(hint("worker show x "), "");
        assert_eq!(hint("worker restart"), " <worker> [--all] [--no-wait]");
        assert!(hint("log show x ").contains("[--level <level>] [--since <time>]"));
        assert!(hint("log show ").starts_with("<worker> [--system]"));
        assert!(!hint("log show --system ").contains("<worker>"));
        assert_eq!(hint("log show x --since "), "<time>");
        assert_eq!(hint("worker list"), "");
        assert_eq!(hint("wor"), "");
        assert_eq!(hint(""), "");
    }

    #[test]
    fn tells_what_is_wrong() {
        let wrong = |l: &str| {
            let words = split(l).unwrap();
            wrong(&Line::try_parse_from(&words).err().unwrap(), &words)
        };
        let told = wrong("worker restrat x");
        assert!(told.starts_with("unrecognized command 'restrat'"), "{told}");
        assert!(
            told.contains("'restart'") && !told.contains("--help"),
            "{told}"
        );
        assert!(wrong("worker start").contains("Usage: worker start <WORKER>..."));
        assert!(wrong("workers").contains("'worker'"));
        /* The action before its object, or with none */
        assert!(wrong("start x").contains("first: worker start\n"));
        assert!(wrong("list workers").contains("first: worker list\n"));
        assert!(wrong("follow x").contains("first: log follow, system follow, dashboard follow\n"));
        assert!(wrong("follow logs x").contains("first: log follow\n"));
    }

    #[test]
    fn colors_the_command_as_it_is_typed() {
        let look = |line: &str| looks(&commands(), line);
        assert_eq!(
            look(" log show hl7"),
            [(1, 4, Look::Info), (5, 9, Look::Info)]
        );
        assert_eq!(look("quit"), [(0, 4, Look::Info)]);
        assert_eq!(look("wo"), [(0, 2, Look::Plain)]);
        assert_eq!(look("wo "), [(0, 2, Look::Error)]);
        assert_eq!(look("worker lo"), [(0, 6, Look::Info), (7, 9, Look::Error)]);
        assert_eq!(look("şu"), [(0, 3, Look::Error)]);
        assert_eq!(look("\"log\" x"), []);
        assert_eq!(look(""), []);
    }

    #[test]
    fn tells_every_command() {
        let told = overview().plain();
        for told_of in [
            "worker list ",
            "worker start <worker>...",
            "log follow <worker>",
            "dashboard show <worker>",
            "help [command]",
            "clear ",
            "exit ",
        ] {
            assert!(told.contains(&format!("  {told_of}")), "{told_of}: {told}");
        }
    }
    #[test]
    fn draws_the_line_in_its_colors() {
        let assistant = |color| Assistant {
            commands: commands(),
            workers: Box::new(Vec::new),
            packages: Box::new(Vec::new),
            others: Box::new(|_| vec![]),
            forgets: Box::new(|| {}),
            color,
        };
        let line = "worker show";
        let drawn = assistant(true).drawn(line, line.len());
        let looks: Vec<Look> = drawn.0.iter().map(|(_, look)| *look).collect();
        assert!(looks.iter().any(|l| !matches!(l, Look::Plain | Look::Dim)));
        assert!(looks.contains(&Look::Dim) && drawn.plain().len() > line.len());
        /* The hint is not there where it would read as typed, nor within */
        assert_eq!(assistant(false).drawn(line, line.len()).plain(), line);
        assert_eq!(assistant(true).drawn(line, 3).plain(), line);
    }
}
