use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

const AFTER: &str = "\
<worker> is a worker's id, or its name when no other worker has it.
<host> is a host's id or name; workspace/name or owner/workspace/name when
more than one has the name. SYNCBRIDGE_HOST tells it too. It may be left out
when the token reaches one host alone.

Exit codes: 0 done, 1 refused or failed, 2 wrong use, 3 Console or the host
not reached, 4 no token or one not taken, 5 the token has not the permission,
6 not known whether the change was made.";

/// Manages SyncBridge hosts and their workers from a terminal, with an
/// access token made in Console
#[derive(Parser)]
#[command(version, after_help = AFTER, max_term_width = 100, arg_required_else_help = true, disable_help_subcommand = true)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,

    #[command(flatten)]
    pub global: Global,
}

#[derive(Args)]
pub struct Global {
    /// The host the command is for
    #[arg(long, global = true, value_name = "HOST")]
    pub host: Option<String>,

    /// The kept token to use, by its name
    #[arg(long = "as", global = true, value_name = "NAME")]
    pub token: Option<String>,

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

#[derive(Subcommand)]
pub enum Command {
    /// The access tokens kept on this machine
    Token {
        #[command(subcommand)]
        action: TokenAction,
    },
    /// The hosts the token reaches
    Hosts {
        #[command(subcommand)]
        action: Option<HostAction>,
        /// Those of this workspace: its name, or owner/name
        #[arg(long)]
        workspace: Option<String>,
    },
    /// The host's alerts, newest first
    Alerts {
        #[command(subcommand)]
        action: Option<AlertAction>,
        /// Those not resolved
        #[arg(long)]
        open: bool,
    },
    /// The host's workers
    Workers {
        #[command(subcommand)]
        action: Option<WorkerAction>,
    },
    /// A worker's log records, oldest first
    Logs(LogArgs),
    /// The packages installed on the host
    Packages {
        #[command(subcommand)]
        action: Option<PackageAction>,
    },
}

#[derive(Subcommand)]
pub enum TokenAction {
    /// Keeps a token: asks for it, hidden, and checks it
    Add {
        /// What it is kept as (default: its name in Console)
        name: Option<String>,
        /// The API's address, if not SyncBridge's own
        #[arg(long)]
        url: Option<String>,
        /// Reads it from standard input: `pass show lab | sbgate token add --stdin`
        #[arg(long)]
        stdin: bool,
    },
    /// The tokens kept: never the tokens themselves
    List,
    /// What a token reaches, may do, and when it ends
    Show {
        /// Its name (default: the one in use)
        name: Option<String>,
    },
    /// Uses this token from now on
    Use { name: String },
    /// Forgets a token here. It is revoked in Console
    Remove { name: String },
}

#[derive(Subcommand)]
pub enum HostAction {
    /// One host, and whether it is connected
    Show,
    /// Opens no alerts for the host for a while
    Maintenance {
        /// For this long: 30m, 2h, 1d (30d at most)
        #[arg(
            long = "for",
            value_name = "TIME",
            required_unless_present = "end",
            conflicts_with = "end"
        )]
        time: Option<String>,
        /// Why, for whoever looks at the host
        #[arg(long, conflicts_with = "end")]
        note: Option<String>,
        /// Ends it
        #[arg(long)]
        end: bool,
    },
}

#[derive(Subcommand)]
pub enum AlertAction {
    /// Marks an alert as seen, in your name
    Seen { alert: String },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Start,
    Stop,
    Restart,
}

#[derive(Args)]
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
pub enum WorkerAction {
    /// One worker: its state, its components
    Show { worker: String },
    /// Starts workers
    Start(Which),
    /// Stops workers
    Stop(Which),
    /// Stops workers and starts them again
    Restart(Which),
    /// A new worker from a configuration, not started
    Create {
        /// As `workers profile` prints it, or as the web UI exports it
        #[arg(long, value_name = "FILE")]
        profile: PathBuf,
    },
    /// Prints a worker's configuration with its revision, its secrets sealed
    Profile {
        worker: String,
        /// Puts this in its place: what was printed, changed. Refused if the
        /// configuration was changed meanwhile
        #[arg(long, value_name = "FILE")]
        set: Option<PathBuf>,
    },
    /// Deletes a worker with its configuration and logs
    Delete { worker: String },
}

#[derive(Clone, Copy, ValueEnum)]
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

#[derive(Args)]
pub struct LogArgs {
    pub worker: String,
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
    /// Keeps reading what comes (Ctrl-C ends it)
    #[arg(long, short)]
    pub follow: bool,
}

#[derive(Subcommand)]
pub enum PackageAction {
    /// Installs a package from the registry, and what it needs
    Install {
        /// @org/name, or @org/name@^2.0.0
        package: String,
        /// Tells what would be downloaded, and installs nothing
        #[arg(long)]
        plan: bool,
        /// Does not wait for the end
        #[arg(long, conflicts_with = "plan")]
        no_wait: bool,
    },
    /// Removes a package, all its versions if none is told
    Remove {
        package: String,
        /// This version alone; may be given more than once
        #[arg(long, value_name = "VERSION")]
        version: Vec<String>,
    },
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    #[test]
    fn is_well_made() {
        super::Cli::command().debug_assert();
    }
}
