//! What is typed alike in the two programs
use std::path::PathBuf;

use clap::{Args, Subcommand, ValueEnum};

use crate::output::Out;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Start,
    Stop,
    Restart,
}

#[derive(Args, Clone)]
pub struct Which {
    /// The workers
    #[arg(
        value_name = "WORKER",
        required_unless_present = "all",
        conflicts_with = "all"
    )]
    pub names: Vec<String>,
    /// Every worker of the host
    #[arg(long)]
    pub all: bool,
    /// Does not wait for the end
    #[arg(long)]
    pub no_wait: bool,
}

#[derive(Subcommand)]
pub enum ProfileAction {
    /// Prints a worker's configuration with its revision, its secrets sealed
    #[command(after_help = "Example: profile show hl7-router --save hl7.json")]
    Show {
        /// Its name or id
        worker: String,
        /// Writes it to this file, and prints nothing of it
        #[arg(long, value_name = "FILE")]
        save: Option<PathBuf>,
    },
    /// Puts another in its place. Refused if it was changed meanwhile
    #[command(after_help = "Example: profile set hl7-router hl7.json")]
    Set {
        /// Its name or id
        worker: String,
        /// What `profile show` gave, changed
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
    /// This level or more severe
    #[arg(long)]
    pub level: Option<Level>,
    /// From this long ago (30s, 10m, 2h, 1d) or this time
    #[arg(long, value_name = "TIME")]
    pub since: Option<String>,
    /// The last n records
    #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u32).range(1..=1000))]
    pub lines: u32,
    /// Those with these words
    #[arg(long, value_name = "WORDS")]
    pub search: Option<String>,
}

#[derive(Args)]
pub struct InstallArgs {
    /// @org/name, or @org/name@^2.0.0
    pub package: String,
    #[command(flatten)]
    pub how: How,
}

/// How packages are brought
#[derive(Args)]
pub struct How {
    /// Tells what would be downloaded, and installs nothing
    #[arg(long)]
    pub plan: bool,
    /// Does not wait for the end
    #[arg(long, conflicts_with = "plan")]
    pub no_wait: bool,
}

#[derive(Args)]
pub struct RemoveArgs {
    /// Its name: @org/name
    pub package: String,
    /// This version alone; may be given more than once
    #[arg(long, value_name = "VERSION")]
    pub version: Vec<String>,
}

#[derive(Subcommand)]
pub enum VariableAction {
    /// The variables, their values, and whose each is
    List,
    /// Prints a variable's value, whole
    #[command(after_help = "Example: variable show LAB_ADDRESS")]
    Show {
        #[arg(id = "variable", value_name = "NAME")]
        name: String,
    },
    /// Sets a variable: a new one, or another value
    #[command(after_help = "Example: variable set LAB_ADDRESS \"10.0.0.4 2575\"")]
    Set {
        /// Capital letters, digits and _
        #[arg(id = "variable", value_name = "NAME")]
        name: String,
        #[arg(allow_hyphen_values = true)]
        value: String,
    },
    /// Removes a variable
    #[command(after_help = "Example: variable remove LAB_ADDRESS")]
    Remove {
        #[arg(id = "variable", value_name = "NAME")]
        name: String,
    },
}

#[derive(Subcommand)]
pub enum SecretAction {
    /// The secrets' names, and whose each is. No value is told
    List,
    /// Sets a secret: its value is asked for, and not shown
    #[command(after_help = "Example: secret set LAB_PASSWORD")]
    Set {
        /// Capital letters, digits and _
        #[arg(id = "secret", value_name = "NAME")]
        name: String,
        /// Takes this file's text for it, without the line's end after it
        #[arg(long, value_name = "FILE")]
        file: Option<PathBuf>,
    },
    /// Removes a secret
    #[command(after_help = "Example: secret remove LAB_PASSWORD")]
    Remove {
        #[arg(id = "secret", value_name = "NAME")]
        name: String,
    },
}

#[derive(Subcommand)]
pub enum SettingAction {
    /// The settings, their values, and where each comes from
    List,
    /// One setting: what it does, what it may be
    #[command(after_help = "Example: setting show logs.store.retentionDays")]
    Show {
        #[arg(id = "setting", value_name = "KEY")]
        key: String,
    },
    /// Sets a setting. A secret one's value is asked for, and not shown
    #[command(after_help = "Example: setting set logs.store.maxSize 2g")]
    Set {
        #[arg(id = "setting", value_name = "KEY")]
        key: String,
        #[arg(id = "to", value_name = "VALUE", allow_hyphen_values = true)]
        value: Option<String>,
        /// Takes this file's text for it, without the line's end after it
        #[arg(long, value_name = "FILE", conflicts_with = "to")]
        file: Option<PathBuf>,
    },
    /// Takes back what was set: its default, or its configuration file's
    #[command(after_help = "Example: setting reset logs.level")]
    Reset {
        #[arg(id = "setting", value_name = "KEY")]
        key: String,
    },
}

#[derive(Subcommand)]
pub enum VersionAction {
    /// The versions kept on the host, and the newer one there is
    List,
    /// A version: its notes, and what switching to it would do to the workers
    #[command(after_help = "Example: version show 1.44.0")]
    Show {
        /// One kept, the newer one there is, or `factory`
        version: String,
    },
    /// The versions that ran, and why they changed
    History,
    /// Downloads a version from Console, and tries whether it runs here
    #[command(after_help = "Example: version download 1.44.0")]
    Download {
        /// As `version list` tells the newer one
        #[arg(id = "offered", value_name = "VERSION")]
        version: String,
        /// Does not wait for the end
        #[arg(long)]
        no_wait: bool,
    },
    /// Goes back to the version that ran before
    Rollback {
        /// Does not wait for the end
        #[arg(long)]
        no_wait: bool,
    },
    /// Removes a version that is not in use
    #[command(after_help = "Example: version remove 1.42.0")]
    Remove {
        /// As `version list` tells it
        version: String,
    },
}

#[derive(Subcommand)]
pub enum SystemAction {
    /// Restarts SyncBridge
    Restart {
        /// Stops the workers too. Those set to start by themselves start again
        #[arg(long)]
        stop_workers: bool,
        /// Does not wait for the end
        #[arg(long)]
        no_wait: bool,
    },
    /// Installs a version with the machine's own package manager (apt)
    #[command(after_help = "Example: system update 1.44.0 --plan")]
    Update {
        /// As `version list` tells the newer one
        #[arg(id = "offered", value_name = "VERSION")]
        version: String,
        /// Tries whether it would install, and changes nothing
        #[arg(long)]
        plan: bool,
        /// Does not wait for the end
        #[arg(long, conflicts_with = "plan")]
        no_wait: bool,
    },
}

/// How a command answers
#[derive(Args, Clone, Copy)]
pub struct Answer {
    /// The answer as JSON, for programs
    #[arg(long, global = true)]
    pub json: bool,

    /// Does it without asking (needed when no one is there to ask)
    #[arg(long, short, global = true)]
    pub yes: bool,

    /// Times in UTC, not this machine's time zone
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
