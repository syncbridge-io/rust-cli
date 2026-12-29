use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

use sbcommon::args::{
    Answer, InstallArgs, LogPick, ProfileAction, RemoveArgs, SecretAction, SettingAction,
    SystemAction, VariableAction, VersionAction, Which,
};

const AFTER: &str = "\
<worker> is a worker's id, or its name when no other worker has it.
<host> is a host's id or name; workspace/name or owner/workspace/name when
more than one has the name. SYNCBRIDGE_HOST tells it too. It may be left out
when the token reaches one host alone.
<workspace> and <organization> are an id or a name; owner/name of a workspace.

Exit codes: 0 done, 1 refused or failed, 2 wrong use, 3 Console or the host
not reached, 4 no token or one not taken, 5 the token has not the permission,
6 not known whether the change was made.";

/// Manages SyncBridge hosts and their workers from a terminal, with an
/// access token made in Console
#[derive(Parser)]
#[command(version, styles = sbcommon::look::HELP, after_help = AFTER, max_term_width = 100, arg_required_else_help = true, disable_help_subcommand = true)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,

    #[command(flatten)]
    pub global: Global,
}

#[derive(Args)]
pub struct Global {
    /// The host the command is for: its name, workspace/name, or the beginning
    /// of its id
    #[arg(long, global = true, value_name = "HOST")]
    pub host: Option<String>,

    /// The kept token to use, by its name
    #[arg(long = "as", global = true, value_name = "NAME")]
    pub token: Option<String>,

    #[command(flatten)]
    pub answer: Answer,
}

/// What a command is about; what is done to it comes after
#[derive(Subcommand)]
pub enum Command {
    /// The host's workers
    #[command(arg_required_else_help = true)]
    Worker {
        #[command(subcommand)]
        action: WorkerAction,
    },
    /// A worker's configuration
    #[command(arg_required_else_help = true)]
    Profile {
        #[command(subcommand)]
        action: ProfileAction,
    },
    /// A worker's log records
    #[command(arg_required_else_help = true)]
    Log {
        #[command(subcommand)]
        action: LogAction,
    },
    /// The packages on the host
    #[command(arg_required_else_help = true)]
    Package {
        #[command(subcommand)]
        action: PackageAction,
    },
    /// The variables the host's workers name: ${{ vars.NAME }}
    #[command(arg_required_else_help = true)]
    Variable {
        /// Those of a workspace, for all its hosts, and no host's own
        #[arg(long, global = true, value_name = "WORKSPACE")]
        workspace: Option<String>,
        #[command(subcommand)]
        action: VariableAction,
    },
    /// The secrets the host's workers name: ${{ secrets.NAME }}
    #[command(arg_required_else_help = true)]
    Secret {
        /// Those of a workspace, for all its hosts, and no host's own
        #[arg(long, global = true, value_name = "WORKSPACE")]
        workspace: Option<String>,
        #[command(subcommand)]
        action: SecretAction,
    },
    /// SyncBridge's settings on the host
    #[command(arg_required_else_help = true)]
    Setting {
        #[command(subcommand)]
        action: SettingAction,
    },
    /// SyncBridge's own versions on the host
    #[command(arg_required_else_help = true)]
    Version {
        #[command(subcommand)]
        action: VersionCommand,
    },
    /// SyncBridge on the host, or its machine: restarts, updates by apt
    #[command(arg_required_else_help = true)]
    System {
        #[command(subcommand)]
        action: SystemCommand,
    },
    /// The host's alerts
    #[command(arg_required_else_help = true)]
    Alert {
        #[command(subcommand)]
        action: AlertAction,
    },
    /// The hosts the token reaches
    #[command(arg_required_else_help = true)]
    Host {
        #[command(subcommand)]
        action: HostAction,
    },
    /// A time in which no alerts are opened for the host
    #[command(arg_required_else_help = true)]
    Maintenance {
        #[command(subcommand)]
        action: MaintenanceAction,
    },
    /// The workspaces the token reaches, and their settings
    #[command(arg_required_else_help = true)]
    Workspace {
        #[command(subcommand)]
        action: WorkspaceAction,
    },
    /// The private and paid packages a workspace may install
    #[command(arg_required_else_help = true)]
    Access {
        #[command(subcommand)]
        action: AccessAction,
    },
    /// The organizations the token reaches
    #[command(arg_required_else_help = true)]
    Organization {
        #[command(subcommand)]
        action: OrganizationAction,
    },
    /// What was done, by whom: on a host, in a workspace or an organization
    #[command(arg_required_else_help = true)]
    Activity {
        #[command(subcommand)]
        action: ActivityAction,
    },
    /// The access tokens kept on this machine
    #[command(arg_required_else_help = true)]
    Token {
        #[command(subcommand)]
        action: TokenAction,
    },
    /// Installs the newest sbconsole in this one's place
    Upgrade {
        /// Asks alone what the newest is, and keeps it: sbconsole starts it itself
        #[arg(long, hide = true)]
        look: bool,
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
        /// Reads it from standard input: `pass show lab | sbconsole token add --stdin`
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
    /// The hosts, and whether they are connected
    List {
        /// Those of this workspace: its name, or owner/name
        #[arg(long)]
        workspace: Option<String>,
    },
    /// One host: its state, its version
    Show,
    /// Changes a host's name, description, location or tags in Console
    #[command(after_help = "Example: host set tags \"lab, north\" --host lab-1")]
    Set {
        what: HostField,
        /// "" takes it away. Tags have commas between them
        #[arg(allow_hyphen_values = true)]
        value: String,
    },
    /// Deletes a host from Console: the one told with --host
    #[command(after_help = "Example: host delete --host acme/north/lab-1")]
    Delete,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HostField {
    /// Letters, digits, . _ -
    Name,
    /// What it is for, in a line
    Description,
    /// One its workspace has already
    Location,
    /// All of them
    Tags,
}

#[derive(Subcommand)]
pub enum WorkspaceAction {
    /// The workspaces, and what the token may do in them
    List,
    /// One workspace, with its settings if the token may change them
    #[command(after_help = "Example: workspace show acme/north")]
    Show {
        /// Its name, owner/name or id
        workspace: String,
    },
    /// A new workspace of an organization
    #[command(after_help = "Example: workspace create north --display-name \"North site\"")]
    Create {
        /// Small letters, digits and -
        name: String,
        /// Whose (default: the only one the token reaches)
        #[arg(long)]
        organization: Option<String>,
        /// What people see (default: its name)
        #[arg(long, value_name = "NAME")]
        display_name: Option<String>,
    },
    /// Changes a workspace's display name, or one of its settings
    #[command(after_help = "Example: workspace set north alert-lost-after 10")]
    Set {
        /// Its name, owner/name or id
        workspace: String,
        what: WorkspaceField,
        value: String,
    },
    /// Deletes a workspace with its hosts. Its owners can restore it for 30 days
    #[command(after_help = "Example: workspace delete acme/north")]
    Delete {
        /// Its name, owner/name or id
        workspace: String,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum WorkspaceField {
    DisplayName,
    /// on or off: a host's lost link opens an alert
    AlertHostLost,
    /// The minutes a link is lost before that
    AlertLostAfter,
    /// on or off: a worker's problem opens an alert
    AlertWorkerProblem,
    /// The days resolved alerts and activity are kept
    RetentionDays,
    /// on or off: its workers' configurations are kept in Console
    WorkerBackup,
}

#[derive(Subcommand)]
pub enum AccessAction {
    /// The packages, and until when
    #[command(after_help = "Example: access list acme/north")]
    List {
        /// Its name, owner/name or id
        workspace: String,
    },
    /// Adds a package by its publisher's code: asked for, and not shown
    #[command(after_help = "Example: access add acme/north")]
    Add {
        /// Its name, owner/name or id
        workspace: String,
        /// Takes the code from this file
        #[arg(long, value_name = "FILE")]
        file: Option<PathBuf>,
    },
    /// Takes a package back from the workspace
    #[command(after_help = "Example: access remove acme/north @acme/hl7")]
    Remove {
        /// Its name, owner/name or id
        workspace: String,
        /// Its name: @org/name
        package: String,
    },
}

#[derive(Subcommand)]
pub enum OrganizationAction {
    /// The organizations, and what the token may do in them
    List,
    /// One organization, as its page tells it
    #[command(after_help = "Example: organization show acme")]
    Show {
        /// Its name or id
        organization: String,
    },
    /// Changes what an organization's page tells
    #[command(after_help = "Example: organization set acme readme --file README.md")]
    Set {
        /// Its name or id
        organization: String,
        what: OrganizationField,
        /// "" takes it away
        #[arg(allow_hyphen_values = true)]
        value: Option<String>,
        /// Takes this file's text for it
        #[arg(long, value_name = "FILE", conflicts_with = "value")]
        file: Option<PathBuf>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OrganizationField {
    DisplayName,
    /// What it is, in a line
    Description,
    /// An https address
    Website,
    Email,
    /// Its code in two letters: TR
    Country,
    /// https://github.com/...
    Github,
    /// https://www.linkedin.com/...
    Linkedin,
    /// https://x.com/...
    X,
    /// https://www.youtube.com/...
    Youtube,
    /// Any https address
    OtherLink,
    /// About it, in Markdown
    Readme,
}

macro_rules! typed_by_name {
    ($($what:ident)*) => {$(
        impl $what {
            /// As it is typed
            pub fn typed(self) -> String {
                self.to_possible_value()
                    .map(|v| v.get_name().to_owned())
                    .unwrap_or_default()
            }
        }
    )*};
}

typed_by_name! { HostField WorkspaceField OrganizationField }

#[derive(Subcommand)]
pub enum ActivityAction {
    /// The newest first. Give --host, --workspace or --organization
    #[command(after_help = "Example: activity list --workspace acme/north --kind host")]
    List {
        /// In this workspace, on all its hosts
        #[arg(long)]
        workspace: Option<String>,
        /// In this organization itself
        #[arg(long)]
        organization: Option<String>,
        /// Of the organization's packages
        #[arg(long, requires = "organization")]
        packages: bool,
        /// Of this kind: what is before the dot in an action
        #[arg(long)]
        kind: Option<String>,
        /// Those older than this one: its id
        #[arg(long, value_name = "ID")]
        before: Option<String>,
        /// This many at most
        #[arg(long, default_value_t = 50, value_parser = clap::value_parser!(u32).range(1..=200))]
        lines: u32,
    },
}

#[derive(Subcommand)]
pub enum MaintenanceAction {
    /// Opens no alerts for the host for a while
    Start {
        /// For this long: 30m, 2h, 1d (30d at most)
        #[arg(long = "for", value_name = "TIME")]
        time: String,
        /// Why, for whoever looks at the host
        #[arg(long)]
        note: Option<String>,
    },
    /// Opens alerts again
    End,
}

#[derive(Subcommand)]
pub enum AlertAction {
    /// The alerts, newest first
    List {
        /// Those not resolved
        #[arg(long)]
        open: bool,
    },
    /// Marks an alert as seen, in your name
    MarkSeen { alert: String },
}

#[derive(Subcommand)]
pub enum WorkerAction {
    /// The workers and their states
    List,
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
        /// As `profile show` prints it, or as the web UI exports it
        file: PathBuf,
    },
    /// Deletes a worker with its configuration and logs
    Delete { worker: String },
}

#[derive(Subcommand)]
pub enum LogAction {
    /// The last records, oldest first
    #[command(after_help = "Example: log show hl7-router --level warn --since 10m")]
    Show(LogArgs),
    /// The last records, then what comes (Ctrl-C ends it)
    #[command(after_help = "Example: log follow hl7-router --level warn")]
    Follow(LogArgs),
}

#[derive(Args, Clone)]
pub struct LogArgs {
    /// Its name or id
    pub worker: String,
    #[command(flatten)]
    pub pick: LogPick,
}

#[derive(Subcommand)]
pub enum PackageAction {
    /// The packages installed, and the workers that use them
    List,
    /// Installs a package from the registry, and what it needs
    #[command(after_help = "Example: package install @acme/hl7@^2.0.0 --plan")]
    Install(InstallArgs),
    /// Removes a package, all its versions if none is told
    #[command(after_help = "Example: package remove @acme/hl7 --version 2.0.1")]
    Remove(RemoveArgs),
}

#[derive(Subcommand)]
pub enum VersionCommand {
    #[command(flatten)]
    Shared(VersionAction),
    /// Restarts SyncBridge with another version. Failing, it goes back by itself
    #[command(after_help = "Example: version switch 1.44.0")]
    Switch {
        /// One kept, or `factory`: the one it was installed with
        version: String,
        /// Does not wait for the end
        #[arg(long)]
        no_wait: bool,
    },
}

#[derive(Subcommand)]
pub enum SystemCommand {
    #[command(flatten)]
    Shared(SystemAction),
    /// Restarts the host's machine itself
    Reboot {
        /// Does not wait for the end
        #[arg(long)]
        no_wait: bool,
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
