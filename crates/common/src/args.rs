//! What is typed alike in the two programs
use std::path::PathBuf;

use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{Args, Command, Subcommand, ValueEnum};

use crate::narrow::{SettingsLike, ValuesLike};
use crate::output::Out;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Start,
    Stop,
    Restart,
}

#[derive(Args, Clone)]
pub struct Which {
    /// Worker names or IDs (the first 3 characters of an ID are enough)
    #[arg(
        value_name = "WORKER",
        required_unless_present_any = ["all", "group"],
        conflicts_with_all = ["all", "group"]
    )]
    pub names: Vec<String>,
    /// All workers on the host
    #[arg(long, conflicts_with = "group")]
    pub all: bool,
    /// All workers of a group (repeatable)
    #[arg(long)]
    pub group: Vec<String>,
    /// Don't wait for it to finish
    #[arg(long)]
    pub no_wait: bool,
}

/// What `worker` does is done to one alone: there is no `--all` to slip in
#[derive(Args, Clone)]
pub struct One {
    /// Worker name or ID (the first 3 characters of the ID are enough)
    pub worker: String,
    /// Don't wait for it to finish
    #[arg(long)]
    pub no_wait: bool,
}

impl Which {
    /// Chosen by more than their names: those it is not for are passed over
    pub fn is_wide(&self) -> bool {
        self.all || !self.group.is_empty()
    }
}

impl From<One> for Which {
    fn from(one: One) -> Self {
        Self {
            names: vec![one.worker],
            all: false,
            group: vec![],
            no_wait: one.no_wait,
        }
    }
}

/// An object said without what it is under, as `log show hl7` or `worker
/// channel list hl7`: told as it is typed, `worker log channel list hl7`
pub fn of_its_owner(commands: &Command, words: &[String]) -> Option<String> {
    let (mut of, mut under) = (commands, vec![]);
    while let Some(next) = words.get(under.len()).and_then(|w| of.find_subcommand(w)) {
        of = next;
        under.push(next.get_name());
    }
    let (object, rest) = words[under.len()..].split_first()?;
    let mut owners = owners_of(object, of, &under);
    let is_told = rest.iter().any(|w| w == "--system" || w == "--all");
    let of_system = |o: &Vec<&str>| o[0] == "system";
    /* A worker is named after what is done to its log: `log show hl7` */
    let fits = |o: &Vec<&str>| of_system(o) == is_told || !is_told && rest.len() < 2;
    if owners.iter().any(fits) {
        owners.retain(fits);
    }
    if owners.is_empty() {
        return None;
    }
    let rest = as_typed(rest.iter().filter(|w| *w != "--system"));
    let owners: Vec<_> = owners.iter().map(|o| o.join(" ")).collect();
    let all = |told: &dyn Fn(&String) -> String, between| {
        owners.iter().map(told).collect::<Vec<_>>().join(between)
    };
    Some(format!(
        "`{object}` is under {}: {}",
        all(&|o| format!("`{o}`"), " or "),
        all(&|o| format!("`{o} {object}{rest}`"), ", ")
    ))
}

/// The paths of what has such an object, beneath a command
fn owners_of<'a>(object: &str, of: &'a Command, under: &[&'a str]) -> Vec<Vec<&'a str>> {
    let mut found = vec![];
    for its in of.get_subcommands().filter(|c| c.has_subcommands()) {
        if its.get_name() == object && !under.is_empty() {
            found.push(under.to_vec());
        }
        let path = [under, &[its.get_name()]].concat();
        found.extend(owners_of(object, its, &path));
    }
    found
}

/// Each after a space, in quotes where it needs them
pub fn as_typed<'a>(words: impl IntoIterator<Item = &'a String>) -> String {
    let words = words.into_iter();
    let quoted = |w: &String| match w.is_empty() || w.contains(char::is_whitespace) {
        true => format!(" \"{w}\""),
        false => format!(" {w}"),
    };
    words.map(quoted).collect()
}

/// `follow` of 0.1.1, by the name it has now: `log follow x` is `log live x`
pub fn renamed(words: &[String]) -> Vec<String> {
    let mut words = words.to_vec();
    for at in 1..words.len() {
        let of_these = ["log", "dashboard", "system"].contains(&words[at - 1].as_str());
        if of_these && words[at] == "follow" {
            words[at] = "live".into();
            break;
        }
    }
    words
}

/// What was typed by its name of before is told the one of now
pub fn by_its_new_name(commands: &Command, words: &[String]) -> Option<String> {
    let first = words
        .iter()
        .position(|w| commands.find_subcommand(w).is_some())?;
    let words = &words[first..];
    let now = renamed(words);
    let at = words.iter().zip(&now).position(|(was, is)| was != is)?;
    let its = now[..=at]
        .iter()
        .try_fold(commands, |of, word| of.find_subcommand(word));
    its.map(|_| format!("`follow` is `live` now: `{}`", as_typed(&now).trim_start()))
}

/// `worker` is one, `workers` the list and what is done to more of them. What
/// was typed to the one that does not have it is told the other's name
pub fn of_the_other(e: &clap::Error, commands: &Command, words: &[String]) -> Option<String> {
    let of = words
        .iter()
        .position(|w| commands.find_subcommand(w).is_some())?;
    let said = |kind| match e.get(kind) {
        Some(ContextValue::String(said)) => Some(said.as_str()),
        _ => None,
    };
    let other = match words[of].as_str() {
        "worker" => "workers",
        "workers" => "worker",
        _ => return None,
    };
    let has = |action: &str| {
        let other = commands.find_subcommand(other);
        other.is_some_and(|c| c.find_subcommand(action).is_some())
    };
    let action = match e.kind() {
        ErrorKind::InvalidSubcommand => said(ContextKind::InvalidSubcommand)?,
        /* A second worker, or all of them */
        ErrorKind::UnknownArgument if other == "workers" => {
            let more = said(ContextKind::InvalidArg)?;
            if more.starts_with('-') && !["--all", "--group"].contains(&more) {
                return None;
            }
            words[of + 1..].iter().find(|w| !w.starts_with('-'))?
        }
        _ => return None,
    };
    let what = if other == "workers" {
        "`worker` is one worker"
    } else {
        "`workers` is the list, and more than one"
    };
    /* Not a word further on: `worker log start` */
    let follows = words
        .get(of + 1)
        .is_some_and(|w| w == action || w.starts_with('-'));
    (follows && has(action)).then(|| format!("{what}: this is `{other} {action}`"))
}

#[derive(Subcommand)]
pub enum ProfileAction {
    /// Show a worker's configuration as JSON
    ///
    /// Secret values are encrypted. To change the configuration, save it to a file, edit the file
    /// and apply it with `worker profile set`.
    #[command(after_help = "Example: worker profile show hl7-router --save hl7.json")]
    Show {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
        /// File to write the configuration to, instead of the screen
        #[arg(long, value_name = "FILE")]
        save: Option<PathBuf>,
    },
    /// Replace a worker's configuration with an edited file
    ///
    /// If someone else has changed the configuration since you saved the file, the command is
    /// refused and nothing is changed.
    #[command(after_help = "Example: worker profile set hl7-router hl7.json")]
    Set {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
        /// Edited file from `worker profile show --save`
        file: PathBuf,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Level {
    Trace,
    Debug,
    Verbose,
    Info,
    Warn,
    Error,
    Critical,
    Fatal,
}

/// Which of the records
#[derive(Args, Clone)]
pub struct LogPick {
    /// Least severe level to show
    #[arg(long)]
    pub level: Option<Level>,
    /// Show records since a time (2027-01-01 14:00) or age (10m, 2h, 1d)
    #[arg(long, value_name = "TIME")]
    pub since: Option<String>,
    /// Number of records to show
    #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u32).range(1..=1000))]
    pub lines: u32,
    /// Filter by words. All must match
    #[arg(long, value_name = "WORDS")]
    pub search: Option<String>,
}

/// What is asked of records there are already, and not of those to come
#[derive(Args, Clone, Default)]
pub struct LogSpan {
    /// Show records before a time (2027-01-01 14:00) or age (10m, 2h, 1d)
    #[arg(long, value_name = "TIME")]
    pub until: Option<String>,
    /// Show the oldest matching records instead of the newest
    #[arg(long)]
    pub first: bool,
}

#[derive(Args)]
pub struct InstallArgs {
    /// Package name, with an optional version or range: @acme/hl7@^2.0.0
    pub package: String,
    #[command(flatten)]
    pub how: How,
}

/// How packages are brought
#[derive(Args)]
pub struct How {
    /// Show what would be downloaded without installing it
    #[arg(long)]
    pub plan: bool,
    /// Don't wait for it to finish
    #[arg(long, conflicts_with = "plan")]
    pub no_wait: bool,
}

#[derive(Args)]
pub struct RemoveArgs {
    /// Package name, for example @acme/hl7
    pub package: String,
    /// Version to remove, instead of all (repeatable)
    #[arg(long, value_name = "VERSION")]
    pub version: Vec<String>,
}

#[derive(Subcommand)]
pub enum VariableAction {
    /// List variables
    #[command(after_help = "Example: variable list lab --sort changed --reverse")]
    List(ValuesLike),
    /// Show the value of a variable
    #[command(after_help = "Example: variable show LAB_ADDRESS")]
    Show {
        /// Variable name
        #[arg(id = "variable", value_name = "NAME")]
        name: String,
    },
    /// Create a variable or change its value
    #[command(after_help = "Example: variable set LAB_ADDRESS \"10.0.0.4 2575\"")]
    Set {
        /// Variable name: capital letters, digits and _, starting with a letter
        #[arg(id = "variable", value_name = "NAME")]
        name: String,
        /// New value
        #[arg(allow_hyphen_values = true)]
        value: String,
    },
    /// Remove a variable
    ///
    /// Workers that use it will not start until it is set again.
    #[command(after_help = "Example: variable remove LAB_ADDRESS")]
    Remove {
        /// Variable name
        #[arg(id = "variable", value_name = "NAME")]
        name: String,
    },
}

#[derive(Subcommand)]
pub enum SecretAction {
    /// List secrets, without their values
    #[command(after_help = "Example: secret list lab")]
    List(ValuesLike),
    /// Create a secret or change its value
    ///
    /// Asks for the value and does not show it as you type. Nobody can read a secret back once it
    /// is saved.
    #[command(after_help = "Example: secret set LAB_PASSWORD")]
    Set {
        /// Secret name: capital letters, digits and _, starting with a letter
        #[arg(id = "secret", value_name = "NAME")]
        name: String,
        /// File to read the value from. A line break at the end is ignored
        #[arg(long, value_name = "FILE")]
        file: Option<PathBuf>,
    },
    /// Remove a secret
    ///
    /// Workers that use it will not start until it is set again.
    #[command(after_help = "Example: secret remove LAB_PASSWORD")]
    Remove {
        /// Secret name
        #[arg(id = "secret", value_name = "NAME")]
        name: String,
    },
}

#[derive(Subcommand)]
pub enum SettingAction {
    /// List settings and their values
    #[command(after_help = "Example: setting list logs")]
    List(SettingsLike),
    /// Show a setting's description and allowed values
    #[command(after_help = "Example: setting show logs.store.retentionDays")]
    Show {
        /// Setting key from `setting list`
        #[arg(id = "setting", value_name = "KEY")]
        key: String,
    },
    /// Change a setting
    ///
    /// Some settings take effect at once, others after a restart; you are told which.
    #[command(after_help = "Example: setting set logs.store.maxSize 2g")]
    Set {
        /// Setting key from `setting list`
        #[arg(id = "setting", value_name = "KEY")]
        key: String,
        /// New value. Leave it out for a secret setting; you are asked for it
        #[arg(id = "to", value_name = "VALUE", allow_hyphen_values = true)]
        value: Option<String>,
        /// File to read the value from. A line break at the end is ignored
        #[arg(long, value_name = "FILE", conflicts_with = "to")]
        file: Option<PathBuf>,
    },
    /// Reset a setting to its default
    ///
    /// If config.yml has a value for the setting, that value is used instead of the default.
    #[command(after_help = "Example: setting reset logs.level")]
    Reset {
        /// Setting key from `setting list`
        #[arg(id = "setting", value_name = "KEY")]
        key: String,
    },
}

#[derive(Subcommand)]
pub enum VersionAction {
    /// List SyncBridge versions, including a newer one if available
    #[command(display_order = 0)]
    List,
    /// Show release notes and how a version affects the workers
    #[command(after_help = "Example: system version show 1.44.0")]
    #[command(display_order = 1)]
    Show {
        /// Version from `system version list`, or `factory` for the one SyncBridge was installed
        /// with
        version: String,
    },
    /// Show the history of version changes
    #[command(display_order = 7)]
    History,
    /// Download a new version from Console
    ///
    /// The version is downloaded and checked but not used yet. To use it, run `system version
    /// switch`.
    #[command(after_help = "Example: system version download 1.44.0")]
    #[command(display_order = 2)]
    Download {
        /// New version shown by `system version list`
        #[arg(id = "offered", value_name = "VERSION")]
        version: String,
        /// Don't wait for it to finish
        #[arg(long)]
        no_wait: bool,
    },
    /// Go back to the previous version and restart SyncBridge
    #[command(display_order = 4)]
    Rollback {
        /// Don't wait for it to finish
        #[arg(long)]
        no_wait: bool,
    },
    /// Remove a version that is not in use
    #[command(after_help = "Example: system version remove 1.42.0")]
    #[command(display_order = 5)]
    Remove {
        /// Version from `system version list`
        version: String,
    },
}

#[derive(Subcommand)]
pub enum SystemAction {
    /// Restart SyncBridge
    ///
    /// In Docker and with the Linux package, workers keep running and SyncBridge comes back by
    /// itself. Otherwise it only stops, and has to be started again on the host.
    Restart {
        /// Stop the workers too. Workers with autostart start again
        #[arg(long)]
        stop_workers: bool,
        /// Don't wait for it to finish
        #[arg(long)]
        no_wait: bool,
    },
    /// Update the SyncBridge Linux package with apt
    ///
    /// SyncBridge stops during the installation and starts again when it ends. Unlike `system
    /// version switch`, it does not go back by itself if the new version fails.
    #[command(after_help = "Examples:\n\
                      # See what would be installed\n\
                      system update 1.44.0 --plan\n\
                      # Update to a version\n\
                      system update 1.44.0")]
    Update {
        /// New version shown by `system version list`
        #[arg(id = "offered", value_name = "VERSION")]
        version: String,
        /// Check whether the version can be installed without installing it
        #[arg(long)]
        plan: bool,
        /// Don't wait for it to finish
        #[arg(long, conflicts_with = "plan")]
        no_wait: bool,
    },
}

/// How a command answers
#[derive(Args, Clone, Copy)]
pub struct Answer {
    /// Print the result as JSON
    #[arg(long, global = true)]
    pub json: bool,

    /// Skip confirmation questions. Required in scripts
    #[arg(long, short, global = true)]
    pub yes: bool,

    /// Show times in UTC instead of local time
    #[arg(long, global = true)]
    pub utc: bool,
}

impl From<Answer> for Out {
    fn from(a: Answer) -> Self {
        Self {
            json: a.json,
            utc: a.utc,
            yes: a.yes,
        }
    }
}
