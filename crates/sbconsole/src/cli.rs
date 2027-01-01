use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

use sbcommon::args::{
    Answer, InstallArgs, LogPick, LogSpan, One, ProfileAction, RemoveArgs, SecretAction,
    SettingAction, SystemAction, VariableAction, VersionAction, Which,
};
use sbcommon::narrow::{HostsLike, PackagesLike, WorkersLike};

const AFTER: &str = "\
Hosts, workspaces and workers can be given by name or ID. For an ID, the first 3 characters are
enough. If more than one host has the same name, use workspace/name or owner/workspace/name.

--host can be left out if the token has access to only one host, or if SYNCBRIDGE_HOST is set.

Exit codes: 0 done, 1 refused or failed, 2 wrong usage, 3 Console or the host could not be reached,
4 no token or an invalid one, 5 no permission, 6 unknown whether the change was made.";

/// Manage SyncBridge hosts and their workers through Console
///
/// Needs an access token. Create one in Console under Account settings > Access tokens, then save
/// it with `sbconsole token add`.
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
    /// Host to work on: its name, workspace/name or ID
    #[arg(long, global = true, value_name = "HOST")]
    pub host: Option<String>,

    /// Name of the saved token to use
    #[arg(long = "as", global = true, value_name = "NAME")]
    pub token: Option<String>,

    #[command(flatten)]
    pub answer: Answer,
}

/// What a command is about; what is done to it comes after
#[derive(Subcommand)]
pub enum Command {
    /// List and create workers, or act on several at once
    #[command(arg_required_else_help = true)]
    Workers {
        #[command(subcommand)]
        action: WorkersAction,
    },
    /// Manage a single worker
    #[command(arg_required_else_help = true)]
    Worker {
        #[command(subcommand)]
        action: WorkerAction,
    },
    /// Install and remove packages on a host
    #[command(arg_required_else_help = true)]
    Package {
        #[command(subcommand)]
        action: PackageAction,
    },
    /// Manage variables for worker configurations
    ///
    /// A configuration uses a variable as ${{ vars.NAME }}. Workers take a new value when they are
    /// restarted.
    #[command(arg_required_else_help = true)]
    Variable {
        /// Workspace whose shared variables to work on
        #[arg(long, global = true, value_name = "WORKSPACE")]
        workspace: Option<String>,
        #[command(subcommand)]
        action: VariableAction,
    },
    /// Manage secrets for worker configurations
    ///
    /// A configuration uses a secret as ${{ secrets.NAME }}. Workers take a new value when they are
    /// restarted. A secret is encrypted before it is sent, so Console never sees its value.
    #[command(arg_required_else_help = true)]
    Secret {
        /// Workspace whose shared secrets to work on
        #[arg(long, global = true, value_name = "WORKSPACE")]
        workspace: Option<String>,
        #[command(subcommand)]
        action: SecretAction,
    },
    /// View and change the SyncBridge settings of a host
    #[command(arg_required_else_help = true)]
    Setting {
        #[command(subcommand)]
        action: SettingAction,
    },
    /// Restart or update SyncBridge on a host
    #[command(arg_required_else_help = true)]
    System {
        #[command(subcommand)]
        action: SystemCommand,
    },
    /// View a host's alerts
    #[command(arg_required_else_help = true)]
    Alert {
        #[command(subcommand)]
        action: AlertAction,
    },
    /// Manage hosts
    #[command(arg_required_else_help = true)]
    Host {
        #[command(subcommand)]
        action: HostAction,
    },
    /// Pause the alerts of a host during planned work
    #[command(arg_required_else_help = true)]
    Maintenance {
        #[command(subcommand)]
        action: MaintenanceAction,
    },
    /// Manage workspaces and their settings
    #[command(arg_required_else_help = true)]
    Workspace {
        #[command(subcommand)]
        action: WorkspaceAction,
    },
    /// Manage access to private and paid packages
    #[command(arg_required_else_help = true)]
    Access {
        #[command(subcommand)]
        action: AccessAction,
    },
    /// View organizations and edit their pages
    #[command(arg_required_else_help = true)]
    Organization {
        #[command(subcommand)]
        action: OrganizationAction,
    },
    /// View the activity log
    #[command(arg_required_else_help = true)]
    Activity {
        #[command(subcommand)]
        action: ActivityAction,
    },
    /// Manage the access tokens saved on this computer
    #[command(arg_required_else_help = true)]
    Token {
        #[command(subcommand)]
        action: TokenAction,
    },
    /// Update sbconsole to the newest version
    Upgrade {
        /// Asks alone what the newest is, and keeps it: sbconsole starts it itself
        #[arg(long, hide = true)]
        look: bool,
    },
}

#[derive(Subcommand)]
pub enum TokenAction {
    /// Save an access token
    ///
    /// Asks for the token and does not show it as you type. The token is checked before it is
    /// saved.
    Add {
        /// Name to save it under (default: the token's name in Console)
        name: Option<String>,
        /// API address, for a Console other than SyncBridge's own
        #[arg(long)]
        url: Option<String>,
        /// Read the token from standard input
        #[arg(long)]
        stdin: bool,
    },
    /// List saved tokens by name
    List,
    /// Show a token's permissions and expiry date
    Show {
        /// Name of a saved token (default: the current one)
        name: Option<String>,
    },
    /// Switch to another saved token
    Use {
        /// Name of a saved token
        name: String,
    },
    /// Remove a saved token from this computer
    ///
    /// The token itself stays valid. To revoke it, use Console.
    Remove {
        /// Name of a saved token
        name: String,
    },
}

#[derive(Subcommand)]
pub enum HostAction {
    /// List hosts with their state and version
    #[command(after_help = "Examples:\n\
                      # Find the hosts with a problem\n\
                      host list --state problem --state lost\n\
                      # Search the hosts that have a tag\n\
                      host list lab --tag north")]
    List {
        #[command(flatten)]
        like: HostsLike,
        /// Filter by workspace (name or owner/name)
        #[arg(long)]
        workspace: Option<String>,
    },
    /// Show the state and details of a host
    Show,
    /// Change a host's name, description, location or tags
    #[command(after_help = "Example: host set tags \"lab, north\" --host lab-1")]
    Set {
        /// Field to change
        what: HostField,
        /// New value, or "" to clear it
        #[arg(allow_hyphen_values = true)]
        value: String,
    },
    /// Delete a host from Console
    ///
    /// The host has to be given with --host, so that none is deleted by mistake.
    #[command(after_help = "Example: host delete --host acme/north/lab-1")]
    Delete,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HostField {
    /// Letters, digits, `.`, `_` and `-`
    Name,
    /// Short description
    Description,
    /// One of the workspace's existing locations
    Location,
    /// List separated by commas. Replaces the current tags
    Tags,
}

#[derive(Subcommand)]
pub enum WorkspaceAction {
    /// List workspaces and your permissions in them
    List,
    /// Show a workspace and its settings
    ///
    /// The settings are shown only if the token has permission to change them.
    #[command(after_help = "Example: workspace show acme/north")]
    Show {
        /// Workspace name, owner/name or ID
        workspace: String,
    },
    /// Create a workspace
    #[command(after_help = "Example: workspace create north --display-name \"North site\"")]
    Create {
        /// Name of the workspace: lowercase letters, digits and `-`
        name: String,
        /// Organization of the workspace. Needed only if the token has access to more than one
        #[arg(long)]
        organization: Option<String>,
        /// Name shown in Console (default: the workspace name)
        #[arg(long, value_name = "NAME")]
        display_name: Option<String>,
    },
    /// Change a workspace setting
    #[command(after_help = "Example: workspace set north alert-lost-after 10")]
    Set {
        /// Workspace name, owner/name or ID
        workspace: String,
        /// Field to change
        what: WorkspaceField,
        /// New value
        value: String,
    },
    /// Delete a workspace and its hosts
    ///
    /// An owner can restore it in Console within 30 days.
    #[command(after_help = "Example: workspace delete acme/north")]
    Delete {
        /// Workspace name, owner/name or ID
        workspace: String,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum WorkspaceField {
    DisplayName,
    /// Alert when a host loses its connection (on or off)
    AlertHostLost,
    /// Minutes without a connection before the alert
    AlertLostAfter,
    /// Alert when a worker has a problem or waits for a permission (on or off)
    AlertWorkerProblem,
    /// Days to keep resolved alerts and activity
    RetentionDays,
    /// Back up worker configurations in Console (on or off)
    WorkerBackup,
}

#[derive(Subcommand)]
pub enum AccessAction {
    /// List the private and paid packages of a workspace
    #[command(after_help = "Example: access list acme/north")]
    List {
        /// Workspace name, owner/name or ID
        workspace: String,
    },
    /// Add a package with an access code
    ///
    /// Asks for the access code you got from the publisher of the package. A code can be used once.
    #[command(after_help = "Example: access add acme/north")]
    Add {
        /// Workspace name, owner/name or ID
        workspace: String,
        /// File to read the access code from, instead of asking
        #[arg(long, value_name = "FILE")]
        file: Option<PathBuf>,
    },
    /// Remove a workspace's access to a package
    #[command(after_help = "Example: access remove acme/north @acme/hl7")]
    Remove {
        /// Workspace name, owner/name or ID
        workspace: String,
        /// Package name, for example @acme/hl7
        package: String,
    },
}

#[derive(Subcommand)]
pub enum OrganizationAction {
    /// List organizations and your permissions in them
    List,
    /// Show an organization's page
    #[command(after_help = "Example: organization show acme")]
    Show {
        /// Organization name or ID
        organization: String,
    },
    /// Edit an organization's page
    #[command(after_help = "Example: organization set acme readme --file README.md")]
    Set {
        /// Organization name or ID
        organization: String,
        /// Field to change
        what: OrganizationField,
        /// New value, or "" to clear it
        #[arg(allow_hyphen_values = true)]
        value: Option<String>,
        /// File to read the value from
        #[arg(long, value_name = "FILE", conflicts_with = "value")]
        file: Option<PathBuf>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OrganizationField {
    DisplayName,
    /// Short description
    Description,
    /// An https address
    Website,
    Email,
    /// Two-letter country code, for example TR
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
    /// Text of the page, in Markdown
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
    /// List activity, newest first
    ///
    /// Choose what to look at with --host, --workspace or --organization.
    #[command(after_help = "Examples:\n\
                      # Show what was done in a workspace and on its hosts\n\
                      activity list --workspace acme/north\n\
                      # Show only the changes to hosts\n\
                      activity list --workspace acme/north --kind host")]
    List {
        /// Workspace to show the activity of, with its hosts
        #[arg(long)]
        workspace: Option<String>,
        /// Organization to show the activity of, without its workspaces
        #[arg(long)]
        organization: Option<String>,
        /// Activity on the organization's packages
        #[arg(long, requires = "organization")]
        packages: bool,
        /// Filter by kind, for example host or token
        #[arg(long)]
        kind: Option<String>,
        /// Show only entries older than the entry with the ID <id>
        #[arg(long, value_name = "ID")]
        before: Option<String>,
        /// Maximum number of entries
        #[arg(long, default_value_t = 50, value_parser = clap::value_parser!(u32).range(1..=200))]
        lines: u32,
    },
}

#[derive(Subcommand)]
pub enum MaintenanceAction {
    /// Pause alerts for a while
    ///
    /// No new alerts are opened for the host during maintenance. It ends by itself when the time is
    /// over.
    Start {
        /// How long, for example 30m, 2h or 1d (at most 30d)
        #[arg(long = "for", value_name = "TIME")]
        time: String,
        /// Note shown on the host in Console
        #[arg(long)]
        note: Option<String>,
    },
    /// End maintenance early and turn alerts back on
    End,
}

#[derive(Subcommand)]
pub enum AlertAction {
    /// List a host's alerts, newest first
    List {
        /// Show only open alerts
        #[arg(long, conflicts_with = "resolved")]
        open: bool,
        /// Show only resolved alerts
        #[arg(long)]
        resolved: bool,
        /// Show only alerts older than the alert with the ID <id>
        #[arg(long, value_name = "ID")]
        before: Option<String>,
        /// Maximum number of alerts
        #[arg(long, default_value_t = 200, value_parser = clap::value_parser!(u32).range(1..=200))]
        lines: u32,
    },
    /// Mark an alert as seen
    ///
    /// Console shows that you have seen it.
    MarkSeen {
        /// Alert ID from `alert list`
        alert: String,
    },
}

#[derive(Subcommand)]
pub enum WorkersAction {
    /// List workers with their state and problems
    ///
    /// An ↑ after a version means that an update is available. Columns that do not fit the terminal
    /// are left out.
    #[command(after_help = "Examples:\n\
                      # Find the workers with a problem\n\
                      workers list --state unhealthy --state invalid\n\
                      # Search by name, group, app or ID\n\
                      workers list hl7")]
    List(WorkersLike),
    /// Create a worker from a configuration file
    ///
    /// The worker is not started.
    Create {
        /// Configuration file from `worker profile show --save` or the web UI
        file: PathBuf,
    },
    /// Start one or more workers
    ///
    /// With --all or --group, starts the ones that are stopped. Waits up to 60 seconds.
    Start(Which),
    /// Stop one or more workers
    ///
    /// With --all or --group, asks for confirmation first. Waits up to 60 seconds.
    Stop(Which),
    /// Restart one or more workers
    ///
    /// With --all or --group, restarts the ones that are running and asks for confirmation first.
    /// Waits up to 60 seconds.
    Restart(Which),
}

#[derive(Subcommand)]
pub enum WorkerAction {
    /// Show a worker's state, version and components
    Show {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
    },
    /// Start a worker
    ///
    /// Waits up to 60 seconds for it to start.
    Start(One),
    /// Stop a worker
    ///
    /// Waits up to 60 seconds for it to stop.
    Stop(One),
    /// Restart a worker
    ///
    /// Waits up to 60 seconds for it to start again.
    Restart(One),
    /// Delete a worker with its configuration and logs
    ///
    /// A running worker is stopped first. This cannot be undone.
    Delete {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
    },
    /// View and change a worker's configuration
    #[command(arg_required_else_help = true)]
    Profile {
        #[command(subcommand)]
        action: ProfileAction,
    },
    /// Read a worker's log
    #[command(arg_required_else_help = true)]
    Log {
        #[command(subcommand)]
        action: LogAction,
    },
}

#[derive(Subcommand)]
pub enum LogAction {
    /// Show recent records of a worker's log
    #[command(after_help = "Examples:\n\
                      # Show the last 100 records\n\
                      worker log show hl7-router\n\
                      # Show the warnings and errors of the last 10 minutes\n\
                      worker log show hl7-router --level warn --since 10m\n\
                      # Show one hour of a day\n\
                      worker log show hl7-router --since \"2027-01-01 14:00\" --until \"2027-01-01 15:00\"")]
    Show(LogShow),
    /// Follow a worker's log live (Ctrl-C to stop)
    #[command(after_help = "Examples:\n\
                      # Follow the log\n\
                      worker log live hl7-router\n\
                      # Follow only warnings and errors\n\
                      worker log live hl7-router --level warn")]
    Live(LogArgs),
}

#[derive(Args, Clone)]
pub struct LogShow {
    #[command(flatten)]
    pub of: LogArgs,
    #[command(flatten)]
    pub span: LogSpan,
}

#[derive(Args, Clone)]
pub struct LogArgs {
    /// Worker name or ID (the first 3 characters of the ID are enough)
    pub worker: String,
    #[command(flatten)]
    pub pick: LogPick,
}

#[derive(Subcommand)]
pub enum PackageAction {
    /// List installed packages and their usage
    #[command(after_help = "Example: package list hl7")]
    List(PackagesLike),
    /// Install a package from the registry
    ///
    /// The packages it needs are installed too.
    #[command(after_help = "Examples:\n\
                      # Install the newest version\n\
                      package install @acme/hl7\n\
                      # See what a version range would install\n\
                      package install @acme/hl7@^2.0.0 --plan")]
    Install(InstallArgs),
    /// Remove a package, or some of its versions
    ///
    /// Refused while a worker or another package needs it.
    #[command(after_help = "Examples:\n\
                      # Remove a package\n\
                      package remove @acme/hl7\n\
                      # Remove one of its versions\n\
                      package remove @acme/hl7 --version 2.0.1")]
    Remove(RemoveArgs),
}

#[derive(Subcommand)]
pub enum VersionCommand {
    #[command(flatten)]
    Shared(VersionAction),
    /// Switch to another version and restart SyncBridge
    ///
    /// The new version starts on trial. If it fails, SyncBridge goes back to the old one by itself.
    /// `system version show` tells how the switch would affect the workers.
    #[command(after_help = "Examples:\n\
                      # Switch to a version\n\
                      system version switch 1.44.0\n\
                      # Return to the version SyncBridge was installed with\n\
                      system version switch factory")]
    #[command(display_order = 3)]
    Switch {
        /// Version from `system version list`, or `factory` for the one SyncBridge was installed
        /// with
        version: String,
        /// Don't wait for it to finish
        #[arg(long)]
        no_wait: bool,
    },
}

#[derive(Subcommand)]
pub enum SystemCommand {
    #[command(flatten)]
    Shared(SystemAction),
    /// Reboot the host's machine
    ///
    /// Works only if SyncBridge was installed from the Linux package.
    Reboot {
        /// Don't wait for it to finish
        #[arg(long)]
        no_wait: bool,
    },
    /// Update SyncBridge, or go back to an earlier version
    #[command(arg_required_else_help = true)]
    Version {
        #[command(subcommand)]
        action: VersionCommand,
    },
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    #[test]
    fn is_well_made() {
        super::Cli::command().debug_assert();
    }

    /// Each is read alone, in a list or on a page of its own
    #[test]
    fn tells_what_each_is_about() {
        let unclear = sbcommon::help::unclear(&super::Cli::command());
        assert!(unclear.is_empty(), "{}", unclear.join("\n"));
        let wrong = sbcommon::help::wrong_examples(&super::Cli::command());
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
