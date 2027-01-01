//! What is typed once connected: its commands, their help, and what Tab and
//! the grey hint tell. All of it is read from one definition of the commands
use std::path::PathBuf;
use std::sync::LazyLock;

use clap::builder::PossibleValue;
use clap::{Arg, Args, Command, CommandFactory, Parser, Subcommand, ValueEnum};

use super::manage::path_of;
use sbcommon::args::{
    How, InstallArgs, LogPick, LogSpan, One, ProfileAction, RemoveArgs, SecretAction,
    SettingAction, SystemAction, VariableAction, VersionAction, Which, as_typed, by_its_new_name,
    of_its_owner, of_the_other, renamed,
};
use sbcommon::ids;
use sbcommon::look::{Look, Row};
use sbcommon::narrow::{ElementsLike, PackagesLike, PluginsLike, UsedBy, UsersLike, WorkersLike};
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
    /// List and create workers, or act on several at once
    #[command(arg_required_else_help = true)]
    Workers {
        #[command(subcommand)]
        action: WorkersDo,
    },
    /// Manage a single worker
    #[command(arg_required_else_help = true)]
    Worker {
        #[command(subcommand)]
        action: WorkerDo,
    },
    /// Install, update and remove packages
    #[command(arg_required_else_help = true)]
    Package {
        #[command(subcommand)]
        action: PackageDo,
    },
    /// Manage variables for worker configurations
    ///
    /// A configuration uses a variable as ${{ vars.NAME }}. Workers take a new value when they are
    /// restarted. Once the host is paired with Console, variables are changed there.
    #[command(arg_required_else_help = true)]
    Variable {
        #[command(subcommand)]
        action: VariableAction,
    },
    /// Manage secrets for worker configurations
    ///
    /// A configuration uses a secret as ${{ secrets.NAME }}. Workers take a new value when they are
    /// restarted. Once the host is paired with Console, secrets are changed there.
    #[command(arg_required_else_help = true)]
    Secret {
        #[command(subcommand)]
        action: SecretAction,
    },
    /// Approve, enable and use SyncBridge plugins
    #[command(arg_required_else_help = true)]
    Plugin {
        #[command(subcommand)]
        action: PluginDo,
    },
    /// View and change the settings of SyncBridge and its plugins
    #[command(arg_required_else_help = true)]
    Setting {
        #[command(subcommand)]
        action: SettingAction,
    },
    /// Monitor, restart and update SyncBridge
    #[command(arg_required_else_help = true)]
    System {
        #[command(subcommand)]
        action: SystemDo,
    },
    /// Manage the local users of this host
    ///
    /// Users of Console are managed in Console. Only admins can manage users.
    #[command(arg_required_else_help = true)]
    User {
        #[command(subcommand)]
        action: UserDo,
    },
    /// Manage the connection to Console
    #[command(arg_required_else_help = true)]
    Console {
        #[command(subcommand)]
        action: ConsoleDo,
    },
    /// Change your own password
    ///
    /// Asks for the current password and the new one, and ends your other sessions. Users of
    /// Console change their password in Console.
    Password,
    /// Show all commands, or the help of one
    #[command(after_help = "Examples: help worker\n          help worker log live")]
    Help {
        /// Command to show the help of
        command: Vec<String>,
    },
    /// Stay signed in to Console while you are away
    ///
    /// Without this, the sign-in ends after a while without use. If the time is longer than a
    /// sign-in can last, you confirm it with your second factor in the browser. Leaving sbgate
    /// cancels it.
    #[command(after_help = "Examples: awake 3d\n          awake off")]
    Awake {
        /// How long, for example 3d, 2h or 30m; `off` to cancel. Leave it out to see when the
        /// sign-in ends
        #[arg(value_name = "TIME|off", value_parser = held)]
        time: Option<Held>,
    },
    /// Show which live log is open, or close it
    ///
    /// Open one with `worker log live <worker>` or `system log live`. Ctrl-C on an empty line
    /// closes it too.
    #[command(after_help = "Example: live off")]
    Live {
        /// Close the live log
        #[arg(value_name = "off", value_parser = ["off"])]
        off: Option<String>,
    },
    /// Sign in to Console again, or as another user
    ///
    /// Opens the sign-in page in your browser. The connection continues with the new user's
    /// permissions.
    Login,
    /// Clear the screen
    Clear,
    /// Manage the commands saved for the Up key and Ctrl-R
    ///
    /// The last 1000 commands are saved on this computer, for all hosts. A command that may contain
    /// a secret is not saved, nor one that starts with a space. To save none, set the environment
    /// variable SBGATE_HISTORY to off.
    #[command(arg_required_else_help = true)]
    History {
        #[command(subcommand)]
        action: HistoryDo,
    },
    /// Disconnect and leave sbgate (Ctrl-D)
    #[command(alias = "quit")]
    Exit,
}

#[derive(Subcommand)]
pub enum HistoryDo {
    /// Clear the saved commands
    Clear,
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
pub enum WorkersDo {
    /// List workers with their state, resource use and problems
    ///
    /// An ↑ after a version means that an update is available. Columns that do not fit the terminal
    /// are left out; `worker show` has all the details.
    #[command(after_help = "Examples:\n\
                      # Find the workers with a problem\n\
                      workers list --state unhealthy --state invalid\n\
                      # Search by name, group, app or ID\n\
                      workers list hl7\n\
                      # See which workers use the most memory\n\
                      workers list --sort memory")]
    List(WorkersLike<UsedBy>),
    /// Follow the worker list live (q to quit)
    #[command(after_help = "Examples:\n\
                      # Follow every worker\n\
                      workers live\n\
                      # Follow one group, the busiest first\n\
                      workers live --group Lab --sort cpu")]
    Live(WorkersLike<UsedBy>),
    /// Generate a configuration for a new worker
    ///
    /// Replace every `null` in it with a value, then create the worker with `workers create
    /// <file>`.
    #[command(after_help = "Example: workers template @acme/hl7:Router --save hl7.json")]
    Template {
        /// App to run, for example @acme/hl7:Router. The name alone is enough if no other app has
        /// it
        app: String,
        /// File to write the configuration to, instead of the screen
        #[arg(long, value_name = "FILE")]
        save: Option<PathBuf>,
    },
    /// Create a worker from a configuration file or an app
    ///
    /// The worker is not started. If the configuration is incomplete, the worker is still created
    /// and the missing settings are listed.
    #[command(after_help = "Examples:\n\
                      # From a configuration file\n\
                      workers create hl7.json\n\
                      # From an app, with its default settings\n\
                      workers create --app @acme/hl7:Router --name \"lab router\"")]
    Create(NewWorker),
    /// Start one or more workers
    ///
    /// With --all or --group, starts the ones that are stopped. Waits up to 60 seconds.
    #[command(after_help = "Examples:\n\
                      # Start two workers\n\
                      workers start hl7-router \"lab sender\"\n\
                      # Start every stopped worker of a group\n\
                      workers start --group Lab")]
    Start(Which),
    /// Stop one or more workers
    ///
    /// With --all or --group, asks for confirmation first. Waits up to 60 seconds.
    #[command(after_help = "Example: workers stop --all")]
    Stop(Which),
    /// Restart one or more workers
    ///
    /// With --all or --group, restarts the ones that are running and asks for confirmation first.
    /// Waits up to 60 seconds.
    #[command(after_help = "Examples:\n\
                      # Restart two workers\n\
                      workers restart hl7-router \"lab sender\"\n\
                      # Restart every running worker of a group\n\
                      workers restart --group Lab")]
    Restart(Which),
    /// Install the missing packages of workers
    ///
    /// For workers in the state `needs-init`. The workers are not started. Waits up to 10 minutes.
    #[command(after_help = "Example: workers install --all")]
    Install(Which),
    /// Delete the packages of workers and install them again
    ///
    /// Installs the newest versions the configuration allows. Running workers are restarted. Waits
    /// up to 10 minutes.
    #[command(after_help = "Example: workers reinstall hl7-router \"lab sender\"")]
    Reinstall(Which),
    /// Update the packages of workers
    ///
    /// Installs the newer versions that `workers list` marks with ↑. Running workers are restarted.
    /// Waits up to 10 minutes.
    #[command(after_help = "Example: workers update --all")]
    Update(Which),
    /// Convert configurations to a newer app version now
    ///
    /// Otherwise this is done the next time each worker starts. If a conversion fails, that worker
    /// stays on its current version. Waits up to 10 minutes.
    #[command(after_help = "Example: workers migrate --all")]
    Migrate(Which),
}

#[derive(Args)]
pub struct NewWorker {
    /// Configuration file from `workers template`, `worker profile show --save` or the web UI
    #[arg(required_unless_present = "app", conflicts_with = "app")]
    pub file: Option<PathBuf>,
    /// App to create the worker from, with default settings. Needs --name
    #[arg(long, requires = "name")]
    pub app: Option<String>,
    /// Name of the new worker. Overrides the name in the file
    #[arg(long, value_parser = not_empty)]
    pub name: Option<String>,
    /// Group of the new worker
    #[arg(long, value_parser = not_empty)]
    pub group: Option<String>,
}

fn not_empty(said: &str) -> Result<String, String> {
    match said.trim() {
        "" => Err("not an empty one".into()),
        said => Ok(said.to_owned()),
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Role {
    /// Full access, including users, settings and packages
    Admin,
    /// Can start, stop and configure workers
    Operator,
    /// Read-only access
    Viewer,
}

#[derive(Subcommand)]
pub enum UserDo {
    /// List users with their role and last sign-in
    #[command(after_help = "Example: user list admin")]
    List(UsersLike),
    /// Add a user
    ///
    /// Asks for a password for the new user.
    #[command(
        override_usage = "user add <NAME> --role <ROLE> [OPTIONS]",
        after_help = "Example: user add ada --role operator"
    )]
    Add {
        /// Username
        #[arg(value_name = "NAME")]
        user: String,
        /// Role of the user
        #[arg(long)]
        role: Role,
        /// File to read the password from, instead of asking
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Change a user's role or password, or disable the user
    ///
    /// The last admin cannot be disabled or given another role, and you cannot disable yourself.
    #[command(
        override_usage = "user set <USER> [OPTIONS]",
        after_help = "Examples:\n\
                      # Make a user an admin\n\
                      user set ada --role admin\n\
                      # Let a user locked out by wrong passwords try again\n\
                      user set ada --unlock\n\
                      # Set a new password; you are asked for it\n\
                      user set ada --password"
    )]
    #[command(group = clap::ArgGroup::new("what").required(true).multiple(true)
        .args(["role", "password", "disable", "enable", "unlock"]))]
    Set {
        /// Username
        user: String,
        /// New role
        #[arg(long)]
        role: Option<Role>,
        /// Set a new password (you are asked for it)
        #[arg(long)]
        password: bool,
        /// File to read the password from, instead of asking
        #[arg(long, requires = "password")]
        file: Option<PathBuf>,
        /// Sign the user out and block further sign-ins
        #[arg(long, conflicts_with = "enable")]
        disable: bool,
        /// Let a disabled user sign in again
        #[arg(long)]
        enable: bool,
        /// Let the user try again now after too many wrong passwords
        #[arg(long)]
        unlock: bool,
    },
    /// Remove a user
    ///
    /// The user is signed out everywhere. You cannot delete yourself or the last admin.
    #[command(after_help = "Example: user remove ada")]
    Remove {
        /// Username
        user: String,
    },
}

#[derive(Subcommand)]
pub enum ConsoleDo {
    /// Show the state of the connection to Console
    Show,
    /// Pair this host with Console
    ///
    /// Asks for a pairing code. Create one in Console by adding a host, or on the host's Settings
    /// tab. A code is valid for 15 minutes. The host connects right away.
    Pair {
        /// File to read the pairing code from, instead of asking
        #[arg(long)]
        file: Option<PathBuf>,
        /// Replace the workers on this host with the ones backed up in Console
        #[arg(long)]
        replace: bool,
    },
    /// Disconnect this host from Console
    ///
    /// The host keeps its own variables and secrets. Those of the workspace are removed, so workers
    /// that use them will not start.
    Unpair {
        /// Unpair even if Console cannot be reached. Console then keeps the host in its list
        #[arg(long)]
        force: bool,
    },
    /// Restore workers from Console after a reinstall
    #[command(arg_required_else_help = true)]
    Restore {
        #[command(subcommand)]
        action: RestoreDo,
    },
    /// Move this host's variables and secrets to Console
    ///
    /// The move starts by itself after pairing. These commands are for when it stops on a conflict
    /// or an error.
    #[command(arg_required_else_help = true)]
    Move {
        #[command(subcommand)]
        action: MoveDo,
    },
}

#[derive(Subcommand)]
pub enum MoveDo {
    /// Choose which values to keep when they differ
    ///
    /// Applies to every variable and secret that has one value here and another in Console.
    #[command(after_help = "Example: console move keep mine")]
    Keep {
        /// `mine` for the values on this host, `console` for the ones in Console
        side: Whose,
    },
    /// Try a failed move again
    Retry,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Whose {
    Mine,
    Console,
}

#[derive(Subcommand)]
pub enum RestoreDo {
    /// Show the progress of the restore
    Show,
    /// Try again to restore the waiting workers
    Retry,
    /// Give up restoring a worker
    ///
    /// The worker's configuration is also deleted from Console.
    #[command(after_help = "Example: console restore forget hl7-router")]
    Forget {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        #[arg(value_name = "WORKER")]
        restored: String,
    },
}

#[derive(Subcommand)]
pub enum WorkerDo {
    /// Show a worker's state, version and components
    #[command(after_help = "Example: worker show hl7-router")]
    Show {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
    },
    /// Start a worker
    ///
    /// Waits up to 60 seconds for it to start.
    #[command(after_help = "Example: worker start hl7-router")]
    Start(One),
    /// Stop a worker
    ///
    /// Waits up to 60 seconds for it to stop.
    #[command(after_help = "Example: worker stop hl7-router")]
    Stop(One),
    /// Restart a worker
    ///
    /// Waits up to 60 seconds for it to start again.
    #[command(after_help = "Example: worker restart hl7-router")]
    Restart(One),
    /// Turn autostart on or off
    ///
    /// With autostart on, the worker starts together with SyncBridge.
    #[command(after_help = "Example: worker autostart hl7-router on")]
    Autostart {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
        /// New autostart setting
        #[arg(value_name = "ON|OFF")]
        turn: Turn,
    },
    /// Change a worker's name, group, icon or app version
    ///
    /// The rest of the configuration stays the same.
    #[command(after_help = "Example: worker set hl7-router group \"Lab\"")]
    Set {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
        /// Field to change
        what: Own,
        /// New value, or "" to clear it
        value: String,
    },
    /// Show a worker's resource use
    ///
    /// Shows CPU, memory, disk and network use, now and over the last hour.
    #[command(after_help = "Example: worker usage hl7-router")]
    Usage {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
    },
    /// Restore a worker's configured resource limits
    ///
    /// Use it when something outside SyncBridge changed the CPU, memory, disk or process limits of
    /// a running worker.
    #[command(after_help = "Example: worker apply-limits hl7-router")]
    ApplyLimits {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
    },
    /// Install a worker's missing packages
    ///
    /// For a worker in the state `needs-init`. The worker is not started. Waits up to 10 minutes.
    #[command(after_help = "Example: worker install hl7-router")]
    Install(One),
    /// Delete a worker's packages and install them again
    ///
    /// Installs the newest versions the configuration allows. A running worker is restarted. Waits
    /// up to 10 minutes.
    #[command(after_help = "Example: worker reinstall hl7-router")]
    Reinstall(One),
    /// Update a worker's packages
    ///
    /// Installs the newer versions if there are any. A running worker is restarted. Waits up to 10
    /// minutes.
    #[command(after_help = "Example: worker update hl7-router")]
    Update(One),
    /// Convert the configuration to a newer app version now
    ///
    /// Otherwise this is done the next time the worker starts. If the conversion fails, the worker
    /// stays on its current version. Waits up to 10 minutes.
    #[command(after_help = "Example: worker migrate hl7-router")]
    Migrate(One),
    /// Delete a worker with its configuration and logs
    ///
    /// A running worker is stopped first. This cannot be undone.
    #[command(after_help = "Example: worker delete hl7-router")]
    Delete {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
    },
    /// Read a worker's log and manage its channels
    #[command(arg_required_else_help = true)]
    Log {
        #[command(subcommand)]
        action: LogDo,
    },
    /// View, change and restore a worker's configuration
    #[command(arg_required_else_help = true)]
    Profile {
        #[command(subcommand)]
        action: ProfileDo,
    },
    /// View a worker's dashboards and run their actions
    #[command(arg_required_else_help = true)]
    Dashboard {
        #[command(subcommand)]
        action: DashboardDo,
    },
    /// Manage network, disk and packet capture permissions
    #[command(arg_required_else_help = true)]
    Permission {
        #[command(subcommand)]
        action: PermissionDo,
    },
}

#[derive(Subcommand)]
pub enum PermissionDo {
    /// List a worker's permissions and pending requests
    #[command(after_help = "Example: worker permission list hl7-router")]
    List {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
    },
    /// Approve a request, or add a permission yourself
    ///
    /// Give the ID of a request to approve it as the worker asked. To allow something the worker
    /// has not asked for, give a kind instead: network, disk or whole-disk.
    ///
    /// A network permission takes effect at once, a disk permission when the worker restarts.
    ///
    /// <address> is an IP address, a subnet, a server name (only for `out`) or `any`. <port> is a
    /// port, a range or `any`.
    ///
    /// For a network permission, add --close-rest to also remove the rule that leaves the same
    /// direction open to everything.
    #[command(
        override_usage = "worker permission allow <WORKER> <ID>\n       worker permission allow <WORKER> network <in|out> <tcp|udp|any> <ADDRESS> <PORT>\n       worker permission allow <WORKER> disk <FOLDER> <read|write>\n       worker permission allow <WORKER> whole-disk",
        after_help = "Examples:\n\
                      # Approve a request, by its ID\n\
                      worker permission allow hl7-router 4f2\n\
                      # Allow connections to a database\n\
                      worker permission allow hl7-router network out tcp 10.0.0.5 5432\n\
                      # Allow reading a folder\n\
                      worker permission allow hl7-router disk /srv/hl7/in read"
    )]
    Allow {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
        /// Request ID from `worker permission list`, or network, disk or whole-disk
        #[arg(value_name = "ID|KIND")]
        waiting: String,
        /// Details of the permission
        #[arg(hide = true, trailing_var_arg = true, allow_hyphen_values = true)]
        unasked: Vec<String>,
    },
    /// Refuse a request, or block a network connection
    ///
    /// The worker cannot ask for it again until you revoke the refusal. To block a connection the
    /// worker has not asked for, give network instead of an ID. If one rule allows a connection and
    /// another blocks it, it is blocked.
    ///
    /// <address> is an IP address, a subnet, a server name (only for `out`) or `any`. <port> is a
    /// port, a range or `any`.
    ///
    /// For a network permission, add --close-rest to also remove the rule that leaves the same
    /// direction open to everything.
    #[command(
        override_usage = "worker permission refuse <WORKER> <ID>\n       worker permission refuse <WORKER> network <in|out> <tcp|udp|any> <ADDRESS> <PORT>",
        after_help = "Examples:\n\
                      # Refuse a request, by its ID\n\
                      worker permission refuse hl7-router 4f2\n\
                      # Block all connections to an address\n\
                      worker permission refuse hl7-router network out any 10.0.0.9 any"
    )]
    Refuse {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
        /// Request ID from `worker permission list`, or network
        #[arg(value_name = "ID|KIND")]
        waiting: String,
        /// Details of the permission
        #[arg(hide = true, trailing_var_arg = true, allow_hyphen_values = true)]
        unasked: Vec<String>,
    },
    /// Remove a permission or a refusal
    ///
    /// The worker can then ask for it again. A network permission ends at once, a disk permission
    /// when the worker restarts. A packet capture that is already running continues until it ends.
    #[command(after_help = "Example: worker permission revoke hl7-router c07")]
    Revoke {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
        /// Permission ID from `worker permission list`
        #[arg(value_name = "ID")]
        answered: String,
    },
}

/// What is given a worker unasked, or refused it: typed with its kind after the
/// worker, where an id may stand too. So it is no command of the tree, but
/// `of_its_kind` tells completion what comes after
#[derive(Parser)]
#[command(
    no_binary_name = true,
    disable_help_flag = true,
    disable_help_subcommand = true
)]
struct OfKind {
    #[command(subcommand)]
    what: Unasked,
}

#[derive(Subcommand)]
pub enum Unasked {
    /// A network connection
    #[command(
        override_usage = "worker permission allow|refuse <WORKER> network <in|out> <tcp|udp|any> <ADDRESS> <PORT>"
    )]
    Network(Rule),
    /// A folder on the host
    #[command(override_usage = "worker permission allow <WORKER> disk <FOLDER> <read|write>")]
    Disk {
        worker: String,
        /// Full path of the folder
        folder: String,
        /// `read` for read-only, `write` for read and write
        access: Access,
    },
    /// The whole disk of the host
    #[command(override_usage = "worker permission allow <WORKER> whole-disk")]
    WholeDisk { worker: String },
}

static KINDS: LazyLock<Command> = LazyLock::new(|| {
    let mut kinds = OfKind::command();
    kinds.build();
    kinds
});

/// The kinds that `allow` takes, or `refuse`: what of the disk was not given is
/// closed already
fn kinds_of(command: &Command) -> impl Iterator<Item = &'static Command> {
    let most = match command.get_name() {
        "allow" => usize::MAX,
        "refuse" => 1,
        _ => 0,
    };
    KINDS.get_subcommands().take(most)
}

/// None where an id stands in the place of a kind
pub fn unasked(worker: &str, kind: &str, rest: &[String]) -> Option<Result<Unasked, String>> {
    KINDS.find_subcommand(kind)?;
    let words = [kind, worker].into_iter().map(ToOwned::to_owned);
    let words: Vec<String> = words.chain(rest.iter().cloned()).collect();
    let all = OfKind::try_parse_from(&words);
    Some(all.map(|a| a.what).map_err(|e| told_of(&e)))
}

/// The command of the kind that is named after the worker, and the words without
/// it
fn of_its_kind<'a>(command: &'a Command, words: &[Word]) -> Option<(&'a Command, Vec<Word>)> {
    let kind = words.get(1)?;
    let of = kinds_of(command).find(|k| k.get_name() == kind.text)?;
    let mut words = words.to_vec();
    words.remove(1);
    Some((of, words))
}

#[derive(Args)]
pub struct Rule {
    #[command(flatten)]
    pub target: Target,
    /// Also remove the rule that leaves the same direction open to everything
    #[arg(long)]
    pub close_rest: bool,
}

/// None of it is taken for granted: what is left out is not "any"
#[derive(Args)]
pub struct Target {
    /// Worker name or ID (the first 3 characters of the ID are enough)
    pub worker: String,
    /// `out` for connections the worker makes, `in` for ports it listens on
    pub direction: Side,
    pub protocol: Protocol,
    /// IP address, subnet (10.20.0.0/16), server name (only for `out`) or `any`
    pub address: String,
    /// Port, range (5000-5010) or `any`
    pub port: String,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Side {
    In,
    Out,
}

impl Side {
    pub fn word(self) -> &'static str {
        match self {
            Self::In => "in",
            Self::Out => "out",
        }
    }

    pub fn told(self) -> &'static str {
        match self {
            Self::In => "coming in",
            Self::Out => "going out",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Protocol {
    Tcp,
    Udp,
    Any,
}

impl Protocol {
    pub fn word(self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::Udp => "udp",
            Self::Any => "any",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Access {
    Read,
    Write,
}

#[derive(Subcommand)]
pub enum PluginDo {
    /// List plugins with their state and pending approvals
    #[command(after_help = "Example: plugin list --sort state")]
    List(PluginsLike),
    /// Show a plugin's state and permissions
    #[command(after_help = "Example: plugin show audit")]
    Show {
        /// Plugin name from `plugin list`
        plugin: String,
    },
    /// Approve the permissions a plugin asks for
    ///
    /// The approval is for the plugin's current version and takes effect the next time SyncBridge
    /// starts. To start the plugin now, use `plugin enable`.
    #[command(after_help = "Example: plugin approve audit")]
    Approve {
        /// Plugin name from `plugin list`
        plugin: String,
    },
    /// Enable a plugin and start it now
    ///
    /// If the plugin asks for permissions, you are asked to approve them first.
    #[command(after_help = "Example: plugin enable audit")]
    Enable {
        /// Plugin name from `plugin list`
        plugin: String,
    },
    /// Answer a question a plugin is waiting on
    ///
    /// The question is shown before you answer.
    #[command(after_help = "Example: plugin answer oracle-client accept")]
    Answer {
        /// Plugin name from `plugin list`
        plugin: String,
        /// One of the choices of the question. You are asked if you leave it out
        choice: Option<String>,
        /// Question ID, if the plugin has more than one open
        #[arg(long, value_name = "ID")]
        question: Option<String>,
        /// Fill in a form field (repeatable). You are asked for the rest
        #[arg(long, value_name = "NAME=VALUE")]
        set: Vec<String>,
    },
    /// List and run a plugin's actions
    #[command(arg_required_else_help = true)]
    Action {
        #[command(subcommand)]
        action: PluginActionDo,
    },
}

#[derive(Subcommand)]
pub enum PluginActionDo {
    /// List a plugin's actions
    #[command(after_help = "Example: plugin action list oracle-client")]
    List {
        /// Plugin name from `plugin list`
        plugin: String,
    },
    /// Run a plugin action and wait for it to finish
    ///
    /// If the plugin has a question, such as accepting a license, you can answer it here.
    #[command(
        after_help = "Examples: plugin action run oracle-client install\n          \
                      plugin action run oracle-client from-file --set source=/srv/client.zip"
    )]
    Run {
        /// Plugin name from `plugin list`
        plugin: String,
        /// Action name from `plugin action list`
        #[arg(value_name = "ACTION")]
        plugin_action: String,
        /// Fill in a form field (repeatable). You are asked for the rest
        #[arg(long, value_name = "NAME=VALUE")]
        set: Vec<String>,
    },
}

/// What of a worker is changed apart from its configuration
#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Own {
    Name,
    Group,
    Description,
    /// Web address of an image
    Icon,
    AppVersion,
}

#[derive(Subcommand)]
pub enum ProfileDo {
    #[command(flatten)]
    Shared(ProfileAction),
    /// List the backups of a configuration
    ///
    /// A backup is taken before the configuration is converted to a newer app version. The last ten
    /// are kept.
    #[command(after_help = "Example: worker profile backups hl7-router")]
    Backups {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
    },
    /// Restore a configuration from a backup
    ///
    /// Replaces the current configuration. If the installed app needs a newer configuration, the
    /// backup is converted again.
    #[command(after_help = "Example: worker profile restore hl7-router <backup>")]
    Restore {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
        /// Backup name from `worker profile backups`
        backup: String,
    },
}

#[derive(Subcommand)]
pub enum ChannelDo {
    /// List log channels with their settings and record counts
    #[command(after_help = "Example: worker log channel list hl7-router")]
    List {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
    },
    /// Turn a log channel on
    #[command(after_help = "Example: worker log channel on hl7-router tcp/communication --for 10m")]
    On {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
        /// Channel name from `worker log channel list`
        channel: String,
        /// Time after which it turns off again, for example 30s, 10m, 2h or 1d
        #[arg(long = "for", value_name = "TIME")]
        time: Option<String>,
    },
    /// Turn a log channel off
    ///
    /// The records it already has are kept.
    #[command(after_help = "Example: worker log channel off hl7-router tcp/communication")]
    Off {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
        /// Channel name from `worker log channel list`
        channel: String,
    },
    /// Change the settings of a log channel
    ///
    /// Changes take effect at once. Use `default` as the value to go back to the default.
    #[command(after_help = "Examples:\n\
                      # Record more detail, and keep it for 3 days\n\
                      worker log channel set hl7-router console --level debug --keep 3\n\
                      # Limit the size of the worker's log\n\
                      worker log channel set hl7-router console --max-size 512m")]
    Set(ChannelSet),
}

#[derive(Args)]
pub struct ChannelSet {
    /// Worker name or ID (the first 3 characters of the ID are enough)
    pub worker: String,
    /// Channel name from `worker log channel list`
    pub channel: String,
    #[command(flatten)]
    pub how: ChannelHow,
    /// Events to record, separated by commas, for example read,write
    #[arg(long, value_name = "EVENTS")]
    pub events: Option<String>,
    /// Size limit of the worker's whole log, for example 512m or 2g (console channel only)
    #[arg(long, value_name = "SIZE")]
    pub max_size: Option<String>,
}

/// What SyncBridge's own log has too
#[derive(Args)]
pub struct ChannelHow {
    /// Least severe level to record
    #[arg(long, value_parser = ["fatal", "critical", "error", "warn", "info", "verbose", "trace", "debug", "default"])]
    pub level: Option<String>,
    /// Days to keep records
    #[arg(long, value_name = "DAYS")]
    pub keep: Option<String>,
    /// Record stack traces of errors (console channel only)
    #[arg(long, value_name = "ON|OFF", value_parser = ["on", "off", "default"])]
    pub error_stack: Option<String>,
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
    /// Show recent records of a worker's log
    #[command(after_help = "Examples:\n\
                      # Show the last 100 records\n\
                      worker log show hl7-router\n\
                      # Show the warnings and errors of the last 10 minutes\n\
                      worker log show hl7-router --level warn --since 10m\n\
                      # Show one hour of a day\n\
                      worker log show hl7-router --since \"2027-01-01 14:00\" --until \"2027-01-01 15:00\"\n\
                      # Show what was received on a channel\n\
                      worker log show hl7-router --channel tcp/communication --direction in")]
    Show(ShowLog),
    /// Follow a worker's log live
    ///
    /// Shows the recent records, then new ones as they are written. You can keep typing commands
    /// meanwhile. `live off` or Ctrl-C on an empty line closes it.
    #[command(after_help = "Examples:\n\
                      # Follow the log\n\
                      worker log live hl7-router\n\
                      # Follow the messages of a channel\n\
                      worker log live hl7-router --channel tcp/communication")]
    Live(WorkerLog),
    /// Clear a worker's log
    ///
    /// Deletes the records of the console channel, or of the channel given with --channel. This
    /// cannot be undone.
    #[command(after_help = "Example: worker log clear hl7-router --channel tcp/communication")]
    Clear {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
        /// Channel to clear
        #[arg(long)]
        channel: Option<String>,
    },
    /// Manage log channels
    ///
    /// Channels record the data a component sends and receives. The `console` channel has the
    /// worker's messages and is always on.
    #[command(arg_required_else_help = true)]
    Channel {
        #[command(subcommand)]
        action: ChannelDo,
    },
}

#[derive(Args)]
pub struct ShowLog {
    #[command(flatten)]
    pub of: WorkerLog,
    #[command(flatten)]
    pub span: LogSpan,
}

#[derive(Args)]
pub struct ShowOwnLog {
    #[command(flatten)]
    pub pick: LogPick,
    #[command(flatten)]
    pub span: LogSpan,
}

#[derive(Args)]
pub struct WorkerLog {
    /// Worker name or ID (the first 3 characters of the ID are enough)
    pub worker: String,
    /// Channel to read (default: console)
    #[arg(long)]
    pub channel: Option<String>,
    /// Filter by direction: received (in), sent (out) or informational (info). Repeatable, needs
    /// --channel
    #[arg(long, value_name = "WAY", requires = "channel")]
    pub direction: Vec<Way>,
    /// Filter by component, given by its path, for example router/hl7
    #[arg(long, value_name = "PATH")]
    pub component: Option<String>,
    #[command(flatten)]
    pub pick: LogPick,
}

/// Whose log, and which of its records. Without a worker, SyncBridge's own
pub struct LogOf {
    pub worker: Option<String>,
    pub channel: Option<String>,
    pub direction: Vec<Way>,
    pub component: Option<String>,
    pub pick: LogPick,
    pub span: LogSpan,
}

impl From<WorkerLog> for LogOf {
    fn from(of: WorkerLog) -> Self {
        Self {
            worker: Some(of.worker),
            channel: of.channel,
            direction: of.direction,
            component: of.component,
            pick: of.pick,
            span: LogSpan::default(),
        }
    }
}

impl From<ShowLog> for LogOf {
    fn from(show: ShowLog) -> Self {
        Self {
            span: show.span,
            ..show.of.into()
        }
    }
}

impl From<ShowOwnLog> for LogOf {
    fn from(show: ShowOwnLog) -> Self {
        Self {
            span: show.span,
            ..show.pick.into()
        }
    }
}

impl From<LogPick> for LogOf {
    fn from(pick: LogPick) -> Self {
        Self {
            worker: None,
            channel: None,
            direction: vec![],
            component: None,
            pick,
            span: LogSpan::default(),
        }
    }
}

#[derive(Subcommand)]
pub enum SystemLogDo {
    /// Show recent records of the SyncBridge log
    #[command(after_help = "Examples:\n\
                      # Show the last 100 records\n\
                      system log show\n\
                      # Show the warnings and errors of the last 2 hours\n\
                      system log show --level warn --since 2h")]
    Show(ShowOwnLog),
    /// Follow the SyncBridge log live
    ///
    /// Shows the recent records, then new ones as they are written. You can keep typing commands
    /// meanwhile. `live off` or Ctrl-C on an empty line closes it.
    #[command(after_help = "Example: system log live --level warn")]
    Live(LogPick),
    /// Clear the SyncBridge log
    ///
    /// Deletes its records. This cannot be undone. Log settings stay as they are.
    #[command(after_help = "Examples:\n\
                      # Clear the SyncBridge log\n\
                      system log clear\n\
                      # Clear the logs of the workers too\n\
                      system log clear --all")]
    Clear {
        /// Also delete the log records of every worker
        #[arg(long)]
        all: bool,
    },
    /// View and change the settings of the SyncBridge log
    #[command(arg_required_else_help = true)]
    Channel {
        #[command(subcommand)]
        action: SystemChannelDo,
    },
}

#[derive(Subcommand)]
pub enum SystemChannelDo {
    /// Show the log settings and how much space the log uses
    List,
    /// Change the settings of the SyncBridge log
    ///
    /// Changes take effect at once. Use `default` as the value to go back to the default.
    #[command(after_help = "Example: system log channel set --level debug --keep 3")]
    Set(ChannelHow),
}

#[derive(Subcommand)]
pub enum SystemDo {
    /// Show version, machine details and resource use
    Show,
    /// Follow resource use live (q to quit)
    Live,
    #[command(flatten)]
    Shared(SystemAction),
    /// Reboot the machine
    ///
    /// Workers are stopped first. Works only if SyncBridge was installed from the Linux package.
    Reboot,
    /// Read and manage the SyncBridge log
    #[command(arg_required_else_help = true)]
    Log {
        #[command(subcommand)]
        action: SystemLogDo,
    },
    /// Update SyncBridge, or go back to an earlier version
    #[command(arg_required_else_help = true)]
    Version {
        #[command(subcommand)]
        action: VersionDo,
    },
}

#[derive(Subcommand)]
pub enum VersionDo {
    #[command(flatten)]
    Shared(VersionAction),
    /// Add a version from a file
    ///
    /// Takes a SyncBridge release package (.tar.gz) and prepares it on the host. To use it, run
    /// `system version switch`.
    #[command(after_help = "Example: system version upload syncbridge-1.44.0-linux-x64.tar.gz")]
    #[command(display_order = 6)]
    Upload {
        /// Release package on this computer
        file: PathBuf,
        /// Don't wait for it to finish
        #[arg(long)]
        no_wait: bool,
    },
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
        /// Switch even if the version failed before
        #[arg(long)]
        force: bool,
        /// Don't wait for it to finish
        #[arg(long)]
        no_wait: bool,
    },
    /// Restart workers still running on the old version
    ///
    /// Where workers keep running during a switch, they use the old version until they are
    /// restarted. They are restarted one after another. Waits up to 10 minutes.
    #[command(after_help = "Example: system version move-workers")]
    #[command(display_order = 8)]
    MoveWorkers {
        /// Don't wait for it to finish
        #[arg(long)]
        no_wait: bool,
    },
}

#[derive(Subcommand)]
pub enum DashboardDo {
    /// Show a worker's dashboards with their current data
    #[command(after_help = "Example: worker dashboard show hl7-router")]
    Show {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
    },
    /// Follow a worker's dashboards live (q to quit)
    #[command(after_help = "Example: worker dashboard live hl7-router")]
    Live {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
    },
    /// List and run dashboard actions
    #[command(arg_required_else_help = true)]
    Action {
        #[command(subcommand)]
        action: ActionDo,
    },
}

#[derive(Subcommand)]
pub enum ActionDo {
    /// List the actions available on a worker's dashboards
    #[command(after_help = "Example: worker dashboard action list hl7-router")]
    List {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
    },
    /// Run a dashboard action
    ///
    /// If the worker asks for something first, you can answer it here. Ctrl-C cancels.
    #[command(after_help = "Example: worker dashboard action run hl7-router ops/beds b1 free")]
    Run {
        /// Worker name or ID (the first 3 characters of the ID are enough)
        worker: String,
        /// Widget from `worker dashboard action list`
        widget: String,
        /// Card from `worker dashboard action list`
        card: String,
        /// Action from `worker dashboard action list`
        action: String,
    },
}

#[derive(Subcommand)]
pub enum PackageDo {
    /// List installed packages with their updates and usage
    #[command(after_help = "Examples:\n\
                      # List every package\n\
                      package list\n\
                      # Find the packages a worker uses\n\
                      package list hl7-router\n\
                      # List the most used packages first\n\
                      package list --sort workers --reverse")]
    List(PackagesLike),
    /// Show details of a package, app or component
    ///
    /// For a package: its versions, contents and available update. For an app or a component: its
    /// settings, the components it takes, and the installed ones that fit.
    #[command(after_help = "Examples:\n\
                      # Show a package\n\
                      package show @acme/hl7\n\
                      # Show the settings of an app or a component\n\
                      package show @acme/hl7:Router")]
    Show {
        /// Package (@acme/hl7), or an app or component in it (@acme/hl7:Router)
        package: String,
    },
    /// List the installed apps and components
    #[command(after_help = "Examples:\n\
                      # List the apps whose name has hl7\n\
                      package contents hl7 --kind app\n\
                      # Find the components to use where an interface is needed\n\
                      package contents --interface @syncbridge/net:NetClient")]
    Contents(ContentsLike),
    /// Install a package from the registry
    ///
    /// The packages it needs are installed too.
    #[command(after_help = "Examples:\n\
                      # Install the newest version\n\
                      package install @acme/hl7\n\
                      # See what a version range would install\n\
                      package install @acme/hl7@^2.0.0 --plan")]
    Install(InstallHere),
    /// Update packages
    ///
    /// Updates come from Console, so the host has to be paired with it. Running workers keep their
    /// version until they are restarted.
    #[command(after_help = "Examples:\n\
                      # Update one package\n\
                      package update @acme/hl7\n\
                      # See what would be updated\n\
                      package update --all --plan\n\
                      # Update everything and restart the workers that use it\n\
                      package update --all --restart-workers")]
    Update(UpdateArgs),
    /// Remove a package, or some of its versions
    ///
    /// Refused while a worker or another package needs it.
    #[command(after_help = "Examples:\n\
                      # Remove a package\n\
                      package remove @acme/hl7\n\
                      # Remove one of its versions\n\
                      package remove @acme/hl7 --version 2.0.1")]
    Remove(RemoveArgs),
    /// Install packages from files built with syncbuild
    #[command(after_help = "Example: package upload acme-hl7-2.0.0.zip")]
    Upload {
        /// Package files on this computer
        #[arg(required = true)]
        file: Vec<PathBuf>,
    },
    /// Search the Marketplace for apps and components
    #[command(after_help = "Examples:\n\
                      # Search by words\n\
                      package search hl7 router\n\
                      # Find free components, the highest rated first\n\
                      package search hl7 --kind component --pricing free --order rating")]
    Search(Find),
    /// Show a package's README, license and versions
    #[command(after_help = "Example: package about @acme/hl7")]
    About {
        /// Package name, for example @acme/hl7
        package: String,
    },
    /// Choose how a package is updated
    #[command(after_help = "Example: package auto-update @acme/hl7 manual")]
    AutoUpdate {
        /// Package name, for example @acme/hl7
        package: String,
        /// Update policy
        policy: Policy,
    },
    /// Show the history of automatic updates
    History,
    /// Try again to install missing SyncBridge modules
    ///
    /// SyncBridge installs its own modules and tries again by itself. Use this to try now.
    Retry,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Policy {
    /// Use the host's setting
    Default,
    /// Only show updates, never install them automatically
    Manual,
    /// Install every new version automatically, including major ones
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
    /// Highest rated first
    Rating,
    /// Most recently updated first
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
    Role { Admin = "admin", Operator = "operator", Viewer = "viewer" }
}

#[derive(Args)]
pub struct ContentsLike {
    #[command(flatten)]
    pub like: ElementsLike,
    /// Filter by kind
    #[arg(long)]
    pub kind: Option<Kind>,
    /// Filter components by interface, for example @syncbridge/net:NetClient
    #[arg(long)]
    pub interface: Option<String>,
}

#[derive(Args)]
pub struct Find {
    /// Words to search for
    pub words: Vec<String>,
    /// Filter by kind
    #[arg(long)]
    pub kind: Option<Kind>,
    /// Filter by category (repeatable)
    #[arg(long)]
    pub category: Vec<String>,
    /// Filter by sector (repeatable)
    #[arg(long)]
    pub sector: Vec<String>,
    /// Filter by organization (repeatable)
    #[arg(long)]
    pub publisher: Vec<String>,
    /// Filter by pricing
    #[arg(long)]
    pub pricing: Vec<Pricing>,
    /// Filter components by interface, for example @syncbridge/net:NetClient
    /// (repeatable)
    #[arg(long)]
    pub interface: Vec<String>,
    /// Lowest rating to show, from 0 to 5
    #[arg(long, value_name = "SCORE")]
    pub min_rating: Option<f64>,
    /// Show only packages of your own organization
    #[arg(long)]
    pub own: bool,
    /// Sort order (default: best match first)
    #[arg(long)]
    pub order: Option<Order>,
    /// Maximum number of results
    #[arg(long, value_name = "COUNT", default_value_t = 20, value_parser = clap::value_parser!(u32).range(1..=200))]
    pub limit: u32,
    /// Number of results to skip
    #[arg(long, value_name = "COUNT", default_value_t = 0)]
    pub skip: u32,
}

#[derive(Args)]
pub struct InstallHere {
    #[command(flatten)]
    pub args: InstallArgs,
    /// Restart running workers that use the package
    #[arg(long, conflicts_with = "plan")]
    pub restart_workers: bool,
}

#[derive(Args)]
pub struct UpdateArgs {
    /// Package name, for example @acme/hl7
    #[arg(required_unless_present = "all", conflicts_with = "all")]
    pub package: Option<String>,
    /// Update every package that has an update
    #[arg(long)]
    pub all: bool,
    /// Include new major versions
    #[arg(long, requires = "all", conflicts_with = "package")]
    pub majors: bool,
    #[command(flatten)]
    pub how: How,
    /// Restart running workers that use the package
    #[arg(long, conflicts_with = "plan")]
    pub restart_workers: bool,
}

/// A word of the line: where it begins, what it says
#[derive(Clone, Debug, PartialEq, Eq)]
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

/// Where a line's answer is to be written
#[derive(Debug, PartialEq, Eq)]
pub struct Goes {
    pub file: String,
    /// `>>`: after what the file has
    pub after: bool,
}

/// Where the `>` is, and where what follows it begins. In quotes it is a
/// character as any other
fn arrow(line: &str) -> Option<(usize, usize)> {
    let mut quote = None;
    for (at, c) in line.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            None if matches!(c, '"' | '\'') => quote = Some(c),
            None if c == '>' => {
                let twice = line[at + 1..].starts_with('>');
                return Some((at, at + 1 + usize::from(twice)));
            }
            _ => {}
        }
    }
    None
}

/// The command alone, without the file its answer goes to
pub fn command_of(line: &str) -> &str {
    arrow(line).map_or(line, |(at, _)| &line[..at])
}

pub fn into_of(line: &str) -> Result<Option<Goes>, String> {
    let Some((at, end)) = arrow(line) else {
        return Ok(None);
    };
    let rest = &line[end..];
    let files = split(rest)?;
    match (&files[..], arrow(rest)) {
        ([file], None) if !file.is_empty() => Ok(Some(Goes {
            file: file.clone(),
            after: end - at == 2,
        })),
        _ => Err(
            "One file is told after \">\", as in: workers list > workers.json. \
                  A \">\" that is a part of a word is typed in quotes"
                .into(),
        ),
    }
}

/// What only reads, and ends or is told live, line by line. The answer of a
/// change is for who asked for it, and tells what is asked before it
const WRITTEN: [&str; 9] = [
    "list", "show", "usage", "search", "about", "history", "backups", "template", "contents",
];

/// Whether an answer is told line by line for as long as one likes; why it
/// is not written to a file, if it is not
pub fn is_written(words: &[String]) -> Result<bool, String> {
    let commands = commands();
    let (mut of, mut path) = (&commands, vec![]);
    while let Some(found) = words.get(path.len()).and_then(|w| of.find_subcommand(w)) {
        of = found;
        path.push(of.get_name());
    }
    if of.has_subcommands() {
        /* What is wrong with it is told as ever */
        return Ok(false);
    }
    match path[..] {
        [.., "log", "live"] => Ok(true),
        [ref of @ .., "live"] => Err(format!(
            "It has the whole screen, and is written to no file: `{} {}` is",
            of.join(" "),
            if of == ["workers"] { "list" } else { "show" }
        )),
        [.., last] if WRITTEN.contains(&last) => Ok(false),
        _ => Err(format!(
            "Only what is read is written to a file, not what `{}` answers. Nothing was done",
            path.join(" ")
        )),
    }
}

/// What a line says; why not, when a quote is left open
pub fn split(line: &str) -> Result<Vec<String>, String> {
    let words = words(line);
    if words.last().is_some_and(|w| w.open) {
        return Err("A quote is not closed".into());
    }
    Ok(words.into_iter().map(|w| w.text).collect())
}

/// As it is typed: in quotes where it needs them
pub fn typed(name: &str) -> String {
    quoted(name).unwrap_or_else(|| name.to_owned())
}

fn quoted(name: &str) -> Option<String> {
    let plain = !name.is_empty()
        && !name.starts_with('-')
        && !name
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '>'));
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
    pub group: String,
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
    /// The addresses its network rules and requests name, with their ports
    Targets(String),
    /// The ids of the permissions it waits for
    Waiting(String),
    /// Those of the ones it was allowed or refused
    Answered(String),
    Plugins,
    /// What the plugin so named offers to be done
    PluginActions(String),
    /// The answers its questions give
    Answers(String),
    /// What the Marketplace is narrowed by: its categories, sectors, publishers
    Facet(&'static str),
    Variables,
    Secrets,
    Versions,
    Settings,
    Apps,
    Components,
    Users,
    /// Workers that wait to be taken back from Console
    Restored,
}

/// One of them, as completion needs it
#[derive(Clone, Debug, Default)]
pub struct Other {
    pub name: String,
    /// A setting's, where they are a few; an address's ports
    pub values: Vec<String>,
    /// What an id is of
    pub about: String,
    /// A worker's
    pub id: String,
}

impl Other {
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }
}

/// The names there are now
pub struct Known<'a> {
    pub workers: &'a [Named],
    /// Asked for where one is to be typed alone
    pub packages: &'a dyn Fn() -> Vec<Installed>,
    pub others: &'a dyn Fn(Of) -> Vec<Other>,
    /// Whether folders are looked into: one may be far, and slow
    pub files: bool,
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
        given.filter(|a| !a.is_hide_set() && !self.is_excluded(a))
    }

    /// Not to be given beside an option that is: a worker, after `--all`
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
    /// What it does, where that is known
    pub about: String,
}

/// Once it is there no more, `all` begin alike this far
pub fn alike(all: &[Next]) -> &str {
    let first = all.first().map_or("", |n| n.text.as_str());
    all.iter().fold(first, |so_far, next| {
        let same = so_far
            .char_indices()
            .zip(next.text.chars())
            .take_while(|((_, a), b)| a == b)
            .last();
        same.map_or("", |((at, c), _)| &so_far[..at + c.len_utf8()])
    })
}

impl Next {
    fn command(command: &Command) -> Self {
        let about = command.get_about().map(ToString::to_string);
        Self {
            about: about.unwrap_or_default(),
            ..Self::plain(command.get_name())
        }
    }

    fn value(value: &PossibleValue) -> Self {
        let about = value.get_help().map(ToString::to_string);
        Self {
            about: about.unwrap_or_default(),
            ..Self::plain(value.get_name())
        }
    }

    fn plain(text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            shown: text.clone(),
            text,
            about: String::new(),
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

/// What a line begins, by its name alone: what is given to it may be long
pub fn called(commands: &Command, line: &str) -> String {
    let (mut of, mut path) = (commands, vec![]);
    for word in words(command_of(line)) {
        let Some(next) = of.find_subcommand(&word.text) else {
            break;
        };
        of = next;
        path.push(of.get_name());
    }
    path.join(" ")
}

fn names(command: &Command) -> impl Iterator<Item = &str> {
    command.get_subcommands().map(Command::get_name)
}

/// Whether the word at the end is a command's, or one `help` is asked for
fn names_a_command(commands: &Command, line: &str) -> bool {
    let mut before = words(line);
    if !line.ends_with(char::is_whitespace) {
        before.pop();
    }
    let before = match &before[..] {
        [help, rest @ ..] if help.text == "help" => rest,
        all => all,
    };
    named(commands, before).is_some_and(|(of, _)| of.has_subcommands())
}

/// Where the word at the cursor begins, and what may stand there
pub fn complete(commands: &Command, line: &str, known: &Known) -> (usize, Vec<Next>) {
    if let Some((_, end)) = arrow(line) {
        let word = match &words(&line[end..])[..] {
            [] => (line.len(), String::new()),
            [w] if w.open || !line.ends_with(char::is_whitespace) => (end + w.at, w.text.clone()),
            _ => return (line.len(), vec![]),
        };
        let found = if known.files { files(&word.1) } else { vec![] };
        return (word.0, found);
    }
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
        let found = command.get_subcommands().filter(|c| begins(c.get_name()));
        return (at, found.map(Next::command).collect());
    }
    let of_kind = of_its_kind(command, &before[count..]);
    let (command, given) = match &of_kind {
        Some((command, words)) => (*command, &words[..]),
        None => (command, &before[count..]),
    };
    let typed = Typed::of(command, given);

    let of_names = |of: Of| {
        let names = (known.others)(of).into_iter().map(|o| o.name);
        let names = names.filter(|n| begins(n));
        names
            .filter(|n| clean(n) == *n)
            .map(Next::plain)
            .collect::<Vec<_>>()
    };
    let installed = |name: &str| {
        let shown = clean(name);
        Some(Next {
            text: quoted(&shown)?,
            shown,
            about: String::new(),
        })
    };
    let looked = |said: &str| if known.files { files(said) } else { vec![] };
    let channels = || match typed.given.first() {
        Some(worker) => of_names(Of::Channels(worker.to_string())),
        None => vec![],
    };
    /* What the worker named first has, or what is of one of these */
    let of_its = |of: &dyn Fn(String) -> Of, one: Option<&String>| {
        let Some(worker) = typed.given.first() else {
            return vec![];
        };
        let all = (known.others)(of(worker.clone()));
        let all: Vec<String> = match one {
            None => all.into_iter().map(|o| o.name).collect(),
            Some(one) => {
                let of = all.into_iter().find(|o| o.name == *one);
                of.map(|o| o.values).unwrap_or_default()
            }
        };
        all.into_iter()
            .filter(|n| begins(n) && clean(n) == *n)
            .filter_map(|n| {
                Some(Next {
                    text: quoted(&n)?,
                    ..Next::plain(n)
                })
            })
            .collect()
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
        if option.get_id() == "app" {
            return (at, of_names(Of::Apps));
        }
        if option.get_id() == "save" || option.get_id() == "file" {
            return (at, looked(&said));
        }
        if option.get_id() == "group" {
            let mut groups: Vec<_> = known.workers.iter().map(|w| clean(&w.group)).collect();
            groups.sort();
            groups.dedup();
            let fit = groups.into_iter().filter(|g| !g.is_empty() && begins(g));
            let next = |shown: String| {
                Some(Next {
                    text: quoted(&shown)?,
                    ..Next::plain(shown)
                })
            };
            return (at, fit.filter_map(next).collect());
        }
        let values = option.get_possible_values();
        let found = values.iter().filter(|v| begins(v.get_name()));
        return (at, found.map(Next::value).collect());
    }
    let options = || {
        let told = |a: &Arg| {
            let about = a.get_help().map(ToString::to_string);
            Some(Next {
                about: about.unwrap_or_default(),
                ..Next::plain(format!("--{}", a.get_long()?))
            })
        };
        let all = typed.unused().filter_map(told);
        all.filter(|n| n.text.starts_with(&said)).collect()
    };
    if said.starts_with('-') {
        return (at, options());
    }
    let next = typed.next();
    let found = match next.map(|a| a.get_id().as_str()) {
        Some("channel") => channels(),
        Some("plugin") => of_names(Of::Plugins),
        Some("plugin_action") => of_its(&Of::PluginActions, None),
        Some("choice") => of_its(&Of::Answers, None),
        Some("app") => of_names(Of::Apps),
        /* A new one's is not among them */
        Some("user") if command.get_name() != "add" => of_names(Of::Users),
        Some("restored") => {
            let all = (known.others)(Of::Restored).into_iter().map(|o| Named {
                id: o.id,
                name: o.name,
                group: String::new(),
                runs: false,
            });
            let all: Vec<_> = all.collect();
            worker_names(all.iter().collect(), &all, &begins)
        }
        /* One to be given is typed: the host's folders are not known here */
        Some(which @ ("waiting" | "answered")) => {
            let worker = typed.given.first().map(ToString::to_string);
            let worker = worker.unwrap_or_default();
            let all = (known.others)(match which {
                "waiting" => Of::Waiting(worker),
                _ => Of::Answered(worker),
            });
            let fit = all.into_iter().filter(|o| begins(&o.name));
            /* An id alone tells nothing: what it is of is told wherever it is listed */
            let ids = fit.map(|o| (o.name, clean(&o.about)));
            let kinds = kinds_of(command).filter(|k| begins(k.get_name()));
            let kinds = kinds.map(Next::command).map(|k| (k.text, k.about));
            let next = |(text, about): (String, String)| Next {
                shown: format!("{text:10}  {about}"),
                ..Next::plain(text)
            };
            ids.chain(kinds).map(next).collect()
        }
        Some("address") => of_its(&Of::Targets, None),
        Some("port") => of_its(&Of::Targets, typed.given.get(3)),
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
                *g == w.id || g.to_lowercase() == w.name.to_lowercase() || ids::begins(&w.id, g)
            });
            let fit = known.workers.iter().filter(fits).collect();
            worker_names(fit, known.workers, &begins)
        }
        Some("file") => looked(&said),
        Some("package") if command.get_name() == "show" => {
            let packages = (known.packages)().into_iter().map(|p| p.name);
            let fit: Vec<String> = packages.filter(|p| begins(p)).collect();
            /* What is in one is told once it is known which: they are many */
            let is_known = |uri: &str| {
                let package = uri.split(':').next().unwrap_or_default();
                said.contains(':')
                    || package.eq_ignore_ascii_case(&said)
                    || fit.len() == 1 && fit[0] == package
            };
            let its = [Of::Apps, Of::Components].map(&of_names);
            let its = its.into_iter().flatten().filter(|n| is_known(&n.shown));
            let its: Vec<Next> = its.collect();
            fit.iter().filter_map(|p| installed(p)).chain(its).collect()
        }
        /* What may be installed is not known here */
        Some("package") if command.get_name() != "install" => (known.packages)()
            .into_iter()
            .filter(|p| !(p.own && command.get_name() == "remove") && begins(&p.name))
            .filter_map(|p| installed(&p.name))
            .collect(),
        Some("command") => match named(commands, &before[count..]) {
            Some((of, _)) => of
                .get_subcommands()
                .filter(|c| begins(c.get_name()))
                .map(Next::command)
                .collect(),
            None => vec![],
        },
        /* All is given but the options */
        None if said.is_empty() => options(),
        /* `on` or `off` */
        Some(_) => {
            let values = next.map(Arg::get_possible_values).unwrap_or_default();
            let fit = values.iter().filter(|v| begins(v.get_name()));
            fit.map(Next::value).collect()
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
            Some(Next {
                text,
                shown,
                about: String::new(),
            })
        })
        .collect();
    found.sort_by(|a, b| a.shown.cmp(&b.shown));
    found
}

/// By their names; by their ids where a name does not tell one apart, or an
/// id is what is typed. Both are shown: the beginning of an id is typed sooner
fn worker_names(fit: Vec<&Named>, all: &[Named], begins: &impl Fn(&str) -> bool) -> Vec<Next> {
    let (by_name, by_id): (Vec<_>, Vec<_>) = fit
        .into_iter()
        .filter(|w| begins(&w.name) && !w.name.is_empty() || begins(&w.id))
        .partition(|w| begins(&w.name) && !w.name.is_empty());
    let named = !by_name.is_empty();
    let found = if named { by_name } else { by_id };
    let wide = found.iter().map(|w| w.id.len()).max().unwrap_or(0);
    let next = |w: &Named| {
        let name = clean(&w.name);
        let same = |o: &&Named| o.name.to_lowercase() == w.name.to_lowercase();
        let alone = named && name == w.name && all.iter().filter(same).count() == 1;
        let text = quoted(&name).filter(|_| alone);
        Next {
            text: text.unwrap_or_else(|| w.id.clone()),
            shown: format!("{:wide$}  {name}", w.id).trim_end().to_owned(),
            about: String::new(),
        }
    };
    found.into_iter().map(next).collect()
}

/// What is missing yet: ` <worker>`, and the options there are
pub fn hint(commands: &Command, line: &str) -> Option<String> {
    if let Some((_, end)) = arrow(line) {
        let none = line[end..].trim().is_empty();
        let space = if line.ends_with(' ') { "" } else { " " };
        return none.then(|| format!("{space}<file>"));
    }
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
    let of_kind = of_its_kind(command, &words[count..]);
    let typed = match &of_kind {
        Some((command, words)) => Typed::of(command, words),
        None => Typed::of(command, &words[count..]),
    };
    let mut missing = vec![];
    if let Some(option) = typed.option {
        missing.push(value_of(option));
    } else {
        missing.extend(typed.missing().map(|a| {
            let value = value_of(a);
            /* A list is told without it too */
            if a.get_id() == "search" {
                format!("[{value}]")
            } else {
                value
            }
        }));
        missing.extend(typed.unused().map(|a| {
            let name = a.get_long().unwrap_or_default();
            if a.is_required_set() {
                format!("--{name} {}", value_of(a))
            } else if takes_value(a) {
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

/// Every command, by the words that name it
pub fn each_of(commands: &Command) -> Vec<(Vec<&str>, &Command)> {
    let mut out = vec![];
    for c in commands.get_subcommands() {
        if c.has_subcommands() {
            out.extend(each_of(c).into_iter().map(|(path, of)| {
                let path = std::iter::once(c.get_name()).chain(path).collect();
                (path, of)
            }));
        } else {
            out.push((vec![c.get_name()], c));
        }
    }
    out
}

/// Those that `start x`, or `list workers`, may have meant
fn meant(words: &[String]) -> Vec<String> {
    let commands = commands();
    let Some(action) = words.first().map(|w| w.to_lowercase()) else {
        return vec![];
    };
    let action = if action == "follow" {
        "live".into()
    } else {
        action
    };
    /* `live off` is one, `live router` is not */
    let is_one = commands.find_subcommand(&action).is_some();
    if is_one && !(action == "live" && words.len() > 1) {
        return vec![];
    }
    let of: Vec<_> = each_of(&commands)
        .into_iter()
        .map(|(path, _)| path)
        .filter(|path| path.len() > 1 && path.last() == Some(&action.as_str()))
        .collect();
    let told = words.get(1).map(|w| w.to_lowercase());
    let bare = |w: &str| w.strip_suffix('s').unwrap_or(w).to_owned();
    /* One that is said so, or else the nearest: `list worker` */
    let object = |path: &[&str]| path[path.len() - 2].to_owned();
    let said = |o: &str| told.as_deref() == Some(o);
    let near = |o: &str| told.as_deref().is_some_and(|t| bare(t) == bare(o));
    let one = of.iter().map(|p| object(p)).find(|o| said(o));
    let one = one.or_else(|| of.iter().map(|p| object(p)).find(|o| near(o)));
    of.iter()
        .filter(|p| one.as_ref().is_none_or(|o| object(p) == *o))
        .map(|p| p.join(" "))
        .collect()
}

/// `secret set NAME` with more after it: what may be the secret itself, which
/// is neither kept in the history nor told back
pub fn tells_a_secret(words: &[String]) -> bool {
    let most = match words.first().map(String::as_str) {
        Some("password") => 1,
        Some("console") if words.get(1).is_some_and(|w| w == "pair") => 2,
        Some("secret") if words.get(1).is_some_and(|w| w == "set") => 3,
        Some("user") if words.get(1).is_some_and(|w| w == "add" || w == "set") => 3,
        _ => return false,
    };
    /* `--password` is given nothing: a word after it is taken for the user's name */
    let after = |w: &[String]| w[0] == "--password" && !w[1].starts_with("--");
    if words[0] == "user" && words.windows(2).any(after) {
        return true;
    }
    /* What an option is given may be it, or a word more */
    let more = words
        .iter()
        .skip(most)
        .any(|w| !w.starts_with("--") || w.contains('='));
    more && Line::try_parse_from(words).is_err()
}

/// Whether it can be done as it is typed
pub fn is_a_command(words: &[String]) -> bool {
    Line::try_parse_from(words).is_ok()
}

/// Where what a line has in it is told instead
pub fn not_typed(words: &[String]) -> String {
    let how = match words[0].as_str() {
        "password" => "A password is not typed on the command's line: `password` asks for it",
        "console" => {
            "The code is not typed on the command's line: `console pair` asks for it, \
                 `--file <file>` reads it"
        }
        "user" => {
            "Something in it is not taken. A password is not typed on the command's line: \
                 `user add <name> --role <role>` and `user set <user> --password` ask for it, \
                 `--file <file>` reads it"
        }
        _ => {
            "A secret is not typed on the command's line: `secret set <name>` asks for it, \
                 `--file <file>` reads it"
        }
    };
    how.into()
}

/// Apps and components as objects of their own, which they are not: told what
/// has them
fn of_a_package(words: &[String]) -> Option<String> {
    let words = match words {
        [first, rest @ ..] if first == "package" => rest,
        all => all,
    };
    let (object, rest) = words.split_first()?;
    if !["app", "component"].contains(&object.as_str()) {
        return None;
    }
    let (now, of) = match rest.split_first() {
        Some((does, of)) if does == "show" => ("package show", of),
        Some((does, of)) if does == "template" => ("workers template", of),
        Some((does, of)) if does == "list" => ("package contents", of),
        _ => ("package contents", &[][..]),
    };
    let kind = if now == "package contents" {
        format!(" --kind {object}")
    } else {
        String::new()
    };
    Some(format!("It is `{now}{}{kind}` now", as_typed(of)))
}

/// What is wrong with a line, in the prompt's own words
pub fn wrong(e: &clap::Error, words: &[String]) -> String {
    if tells_a_secret(words) {
        return not_typed(words);
    }
    if words.first().is_some_and(|w| w == "unfollow") {
        return "`unfollow` is `live off` now".into();
    }
    if let Some(at) = words.windows(2).position(|w| w == ["profile", "kept"]) {
        let rest = as_typed(words[at + 2..].iter());
        return format!("`kept` is `backups` now: `worker profile backups{rest}`");
    }
    /* An object of each kind before they were one list */
    let of_kind = words.iter().find(|w| *w != "worker" && *w != "permission");
    if of_kind.is_some_and(|w| ["network", "disk", "capture"].contains(&w.as_str())) {
        return "Permissions are one list: `worker permission list <worker>`. By their ids there \
                `allow`, `refuse` and `revoke` answer them and take them back, and \
                `worker permission allow <worker> network` gives what was not asked for"
            .into();
    }
    if let Some(now) = of_a_package(words) {
        return now;
    }
    if let Some(now) = by_its_new_name(&commands(), words) {
        return now;
    }
    if let Some(moved) = of_its_owner(&commands(), &renamed(words)) {
        return format!("{moved}\n\n\"help\" lists the commands");
    }
    let meant = meant(words);
    if !meant.is_empty() {
        return format!(
            "What it is about comes first: {}\n\n\"help\" lists the commands",
            meant.join(", ")
        );
    }
    if let Some(other) = of_the_other(e, &commands(), words) {
        return format!("{other}\n\n\"help\" lists the commands");
    }
    told_of(e)
}

fn told_of(e: &clap::Error) -> String {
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
    /// Whether to wait for the engine's answer; else what is known by now
    pub packages: Box<dyn Fn(bool) -> Vec<Installed>>,
    pub others: Box<dyn Fn(Of, bool) -> Vec<Other>>,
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
            packages: &|| (self.packages)(true),
            others: &|of| (self.others)(of, true),
            files: true,
        };
        let (from, mut found) = complete(&self.commands, &line[..at], &known);
        /* `worker` is a command, though `workers` begins so: it is gone on
         * from. Of names the longer one is as likely meant */
        if names_a_command(&self.commands, &line[..at]) {
            let whole = alike(&found).to_owned();
            if found.iter().any(|n| n.text == whole) {
                found.retain(|n| n.text == whole);
            }
        }
        if let [one] = found.as_mut_slice()
            && at == line.len()
            && !one.text.ends_with('/')
        {
            one.text.push(' ');
        }
        (from, found)
    }

    /// While one types, with nothing waited for: what is sure to come after
    /// the line, and what may stand where its last word does
    pub fn offer(&self, line: &str) -> (String, Vec<Next>) {
        if line.trim().is_empty() {
            return Default::default();
        }
        let known = Known {
            workers: &(self.workers)(),
            packages: &|| (self.packages)(false),
            others: &|of| (self.others)(of, false),
            files: false,
        };
        let (from, found) = complete(&self.commands, line, &known);
        let said = &line[from..];
        let is_there = matches!(&found[..], [one] if one.text == said);
        /* The options are in the hint already */
        let options = said.is_empty() && found.iter().all(|n| n.text.starts_with("--"));
        if is_there || options {
            return Default::default();
        }
        /* With no color it would read as if it were typed */
        let rest = if said.is_empty() || !self.color {
            ""
        } else {
            alike(&found).strip_prefix(said).unwrap_or_default()
        };
        (rest.to_owned(), found)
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
    for word in words(command_of(line)) {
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
            group: if runs { "Lab 2" } else { "" }.into(),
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
                Of::Targets(w) if w == "router" => vec![Other {
                    name: "10.0.0.5".into(),
                    values: vec!["5432".into()],
                    ..Other::default()
                }],
                Of::Waiting(w) if w == "router" => vec![Other {
                    about: "waiting, capture: eth0".into(),
                    ..Other::named("4f2a01bc")
                }],
                Of::Answered(w) if w == "router" => vec![Other::named("c07d11aa")],
                Of::Channels(_) | Of::Targets(_) | Of::Waiting(_) | Of::Answered(_) => vec![],
                Of::Plugins => vec![Other::named("audit")],
                Of::PluginActions(_) => vec![Other::named("clean-up")],
                Of::Answers(_) => vec![Other::named("accept")],
                Of::Apps => vec![Other::named("@acme/hl7:Router")],
                Of::Components => vec![Other::named("@acme/net:Tcp")],
                Of::Users => vec![Other::named("ada")],
                Of::Restored => vec![Other {
                    id: "f6".into(),
                    ..Other::named("lab router")
                }],
                Of::Variables => ["LAB_ADDRESS", "LAB_PORT"].map(Other::named).to_vec(),
                Of::Secrets => vec![Other::named("LAB_PASSWORD")],
                Of::Versions => ["1.42.0", "factory"].map(Other::named).to_vec(),
                Of::Settings => vec![
                    Other {
                        name: "logs.level".into(),
                        values: vec!["warn".into(), "info".into()],
                        ..Other::default()
                    },
                    Other::named("timeZone"),
                ],
            },
            files: true,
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
        assert_eq!(tab("w"), ["workers", "worker"]);
        assert_eq!(tab("").len(), 18);
        assert_eq!(tab("worker re"), ["worker restart", "worker reinstall"]);
        assert_eq!(tab("worker st"), ["worker start", "worker stop"]);
        assert_eq!(
            tab("worker log "),
            [
                "worker log show",
                "worker log live",
                "worker log clear",
                "worker log channel"
            ]
        );
        assert_eq!(tab("help lo"), ["help login"]);
        assert_eq!(tab("help system lo"), ["help system log"]);
        assert_eq!(tab("help worker log li"), ["help worker log live"]);
        assert!(tab("help worker log live ").is_empty());
        assert!(tab("nonsense ").is_empty() && tab("worker nonsense ").is_empty());
    }

    #[test]
    fn completes_what_a_worker_asks_for() {
        let hint = |line: &str| hint(&commands(), line).unwrap_or_default();
        assert_eq!(hint("worker permission allow router "), "<id|kind>");
        assert_eq!(
            hint("worker permission allow router network out "),
            "<protocol> <address> <port> [--close-rest]"
        );
        assert_eq!(hint("worker permission allow router 4f2 "), "");
        assert_eq!(
            tab("worker permission allow router network o"),
            ["worker permission allow router network out"]
        );
        assert_eq!(
            tab("worker permission allow router network out tcp "),
            ["worker permission allow router network out tcp 10.0.0.5"]
        );
        assert_eq!(
            tab("worker permission allow router network out tcp 10.0.0.5 "),
            ["worker permission allow router network out tcp 10.0.0.5 5432"]
        );
        assert!(tab("worker permission allow router network out tcp 10.0.0.6 ").is_empty());
        for (line, all) in [
            ("allow router 4", "allow router 4f2a01bc"),
            ("refuse router 4", "refuse router 4f2a01bc"),
            ("revoke router ", "revoke router c07d11aa"),
            ("allow router w", "allow router whole-disk"),
            ("allow router disk /srv r", "allow router disk /srv read"),
            ("allow network network i", "allow network network in"),
        ] {
            let of = |line: &str| format!("worker permission {line}");
            assert_eq!(tab(&of(line)), [of(all)]);
        }
        let all = tab("worker permission allow router ");
        let of = ["4f2a01bc", "network", "disk", "whole-disk"];
        assert_eq!(
            all,
            of.map(|w| format!("worker permission allow router {w}"))
        );
        let all = tab("worker permission refuse router ");
        assert_eq!(all.len(), 2, "no folder is refused: {all:?}");
        assert!(tab("worker permission refuse router disk ").is_empty());
        assert!(tab("worker permission revoke router n").is_empty());
        assert!(
            tab("worker permission allow router disk /").is_empty(),
            "the host's"
        );
        assert_eq!(tab("plugin approve "), ["plugin approve audit"]);
        for (line, all) in [
            ("package show @acme/hl7:", "package show @acme/hl7:Router"),
            ("workers template ", "workers template @acme/hl7:Router"),
            (
                "workers create --app ",
                "workers create --app @acme/hl7:Router",
            ),
            ("package show @acme/net:", "package show @acme/net:Tcp"),
            ("user set a", "user set ada"),
            (
                "plugin action run audit ",
                "plugin action run audit clean-up",
            ),
            ("plugin answer audit ", "plugin answer audit accept"),
            ("console move keep m", "console move keep mine"),
            (
                "console restore forget ",
                "console restore forget \"lab router\"",
            ),
        ] {
            assert_eq!(tab(line), [all]);
        }
        /* A new one's name is not known here */
        assert!(tab("user add a").is_empty());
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
            tab("worker log show LAB"),
            [
                "worker log show \"lab sender\"",
                "worker log show lab-archive"
            ]
        );
        assert_eq!(
            tab("worker log show \"lab s"),
            ["worker log show \"lab sender\""]
        );
        assert_eq!(
            tab("worker log show 'lab s"),
            ["worker log show \"lab sender\""]
        );
        assert_eq!(
            tab("workers stop lab-archive h"),
            ["workers stop lab-archive hl7-router"]
        );
        assert!(tab("workers stop hl7-router h").is_empty(), "given already");
        assert_eq!(
            tab("worker show tw"),
            ["worker show d4", "worker show e5"],
            "two of one name, by their ids"
        );
        assert_eq!(tab("worker show a"), ["worker show a1"]);
        /* The id beside each, as long as the longest */
        let shown = |begin: &str| {
            let mut all = some();
            all[0].id = "a1b2".into();
            let fit = all.iter().collect();
            let found = worker_names(fit, &all, &|t| t.to_lowercase().starts_with(begin));
            found.into_iter().map(|n| n.shown).collect::<Vec<_>>()
        };
        assert_eq!(shown("lab"), ["b2  lab sender", "c3  lab-archive"]);
        assert_eq!(shown("a1"), ["a1b2  hl7-router"]);
        assert_eq!(shown("")[..2], ["a1b2  hl7-router", "b2    lab sender"]);
        assert_eq!(
            tab("workers list --state un"),
            ["workers list --state unhealthy"]
        );
        assert_eq!(
            tab("workers list --group l"),
            ["workers list --group \"Lab 2\""]
        );
        assert!(tab("worker show hl7-router l").is_empty(), "it takes one");
    }

    #[test]
    fn completes_options_and_their_values() {
        assert_eq!(
            tab("worker log show hl7-router --le"),
            ["worker log show hl7-router --level"]
        );
        assert_eq!(
            tab("worker log show hl7-router --level w"),
            ["worker log show hl7-router --level warn"]
        );
        assert!(
            !tab("worker log show hl7-router ").is_empty(),
            "the options are left"
        );
        assert!(
            !tab("worker log show hl7-router --level warn --")
                .iter()
                .any(|t| t.ends_with("--level"))
        );
        assert!(tab("worker log show hl7-router --since ").is_empty());
        assert_eq!(
            tab("worker log show --level warn hl"),
            ["worker log show --level warn hl7-router"]
        );
    }

    #[test]
    fn completes_packages() {
        assert_eq!(tab("package update ").len(), 2);
        assert_eq!(
            tab("package update @s"),
            ["package update @syncbridge/builtins"]
        );
        /* A package and what is in it, once it is known which */
        assert_eq!(
            tab("package show "),
            [
                "package show @acme/hl7",
                "package show @syncbridge/builtins"
            ]
        );
        assert_eq!(
            tab("package show @acme/hl7"),
            ["package show @acme/hl7", "package show @acme/hl7:Router"]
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
        assert_eq!(
            tab("system version switch f"),
            ["system version switch factory"]
        );
        assert!(
            tab("system version download ").is_empty(),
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
            tab("worker log channel on router t"),
            ["worker log channel on router tcp/communication"]
        );
        assert_eq!(
            tab("worker log show router --channel c"),
            ["worker log show router --channel console"]
        );
        assert_eq!(tab("setting reset l"), ["setting reset logs.level"]);
        assert_eq!(
            tab("setting set logs.level w"),
            ["setting set logs.level warn"]
        );
        assert!(tab("setting set timeZone ").is_empty());
        assert!(
            !tab("system log live ").iter().any(|t| t.contains("router")),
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
            let line = format!("worker profile set hl7-router \"{dir_told}/{rest}");
            let found = tab(&line);
            found
                .iter()
                .map(|f| f.rsplit_once(&format!("{dir_told}/")).unwrap().1.to_owned())
                .collect::<Vec<_>>()
        };
        let told = (set(""), set("h"), set(".h"), set("in one/"), set("no"));
        let saves = tab(&format!(
            "worker profile show hl7-router --save \"{dir_told}/h"
        ));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(told.0, ["hl7.json\"", "in one/"]);
        assert_eq!(told.1, ["hl7.json\""]);
        assert_eq!(told.2, [".hidden\""]);
        assert_eq!(told.3, ["in one/x.json\""]);
        assert!(told.4.is_empty());
        assert!(saves[0].ends_with("hl7.json\""));
    }

    #[test]
    fn tells_where_an_answer_is_written() {
        let of = |line: &str| (command_of(line).trim().to_owned(), into_of(line));
        let to = |file: &str, after| {
            let file = file.to_owned();
            Ok(Some(Goes { file, after }))
        };
        let list = "workers list".to_owned();
        assert_eq!(of("workers list"), (list.clone(), Ok(None)));
        assert_eq!(
            of("workers list > a.json"),
            (list.clone(), to("a.json", false))
        );
        assert_eq!(
            of("workers list>>'my a.log' "),
            (list, to("my a.log", true))
        );
        assert_eq!(
            of("worker show 'a > b'"),
            ("worker show 'a > b'".into(), Ok(None))
        );
        for line in [
            "workers list >",
            "workers list > a b",
            "workers list > a > b",
            "x >>> a",
            "x > ''",
        ] {
            assert!(into_of(line).is_err(), "{line}");
        }
        assert_eq!(typed("a>b"), "\"a>b\"");

        let written = |line: &str| is_written(&split(line).unwrap());
        assert_eq!(written("worker log live a"), Ok(true));
        assert_eq!(written("worker log show a"), Ok(false));
        for line in ["worker dashboard live a", "system live"] {
            assert!(written(line).unwrap_err().contains("show` is"), "{line}");
        }
        let told = written("workers live --sort cpu").unwrap_err();
        assert!(told.contains("`workers list` is"), "{told}");
        for line in [
            "worker start a",
            "plugin approve a",
            "plugin action run a b",
            "help",
            "exit",
        ] {
            assert!(
                written(line).unwrap_err().contains("Nothing was done"),
                "{line}"
            );
        }

        assert_eq!(tab("workers list > no-such-file"), [""; 0]);
        assert!(tab("workers list > a b").is_empty());
        let hint = |l: &str| hint(&commands(), l).unwrap_or_default();
        assert_eq!(hint("workers list >"), " <file>");
        assert_eq!(hint("workers list > "), "<file>");
        assert_eq!(hint("workers list > a"), "");
    }

    #[test]
    fn hints_what_is_missing() {
        let hint = |l: &str| hint(&commands(), l).unwrap_or_default();
        assert_eq!(
            hint("worker"),
            " show|start|stop|restart|autostart|set|usage|apply-limits|install|reinstall|update|migrate|delete|log|profile|dashboard|permission"
        );
        assert_eq!(hint("worker autostart "), "<worker> <on|off>");
        assert_eq!(hint("worker autostart x "), "<on|off>");
        assert_eq!(hint("secret set"), " <name> [--file <file>]");
        assert_eq!(hint("user add"), " <name> --role <role> [--file <file>]");
        assert_eq!(hint("worker log "), "show|live|clear|channel");
        assert_eq!(hint("worker sh"), "");
        assert_eq!(hint("worker show"), " <worker>");
        assert_eq!(hint("worker show "), "<worker>");
        assert_eq!(hint("worker show x"), "");
        assert_eq!(hint("worker show x "), "");
        assert_eq!(
            hint("workers restart"),
            " <worker> [--all] [--group <group>] [--no-wait]"
        );
        assert_eq!(hint("worker restart"), " <worker> [--no-wait]");
        assert!(hint("worker log show x ").contains("[--level <level>] [--since <time>]"));
        assert!(hint("worker log show ").starts_with("<worker> [--channel"));
        assert!(!hint("system log show ").contains("<worker>"));
        assert_eq!(hint("worker log show x --since "), "<time>");
        assert_eq!(
            hint("workers list"),
            " [<text>] [--group <group>] [--state <state>] [--sort <column>] [--reverse]"
        );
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
        assert!(wrong("worker start").contains("Usage: worker start <WORKER>"));
        assert!(wrong("workerz").contains("'worker'"));
        /* The action before its object, or with none */
        assert!(wrong("start x").contains("first: workers start, worker start\n"));
        assert!(wrong("list workers").contains("first: workers list\n"));
        assert!(wrong("list worker").contains("first: workers list\n"));
        assert!(wrong("stop worker").contains("first: worker stop\n"));
        /* Typed to the one of the two that does not have it */
        for (line, is) in [
            ("worker list", "`workers list`"),
            ("worker create x.json", "`workers create`"),
            ("worker stop --all", "`workers stop`"),
            ("worker stop a b", "`workers stop`"),
            ("workers show a", "`worker show`"),
            ("workers delete a", "`worker delete`"),
        ] {
            assert!(wrong(line).contains(is), "{line}: {}", wrong(line));
        }
        for line in ["worker stop a --nope", "worker nope", "worker show a b"] {
            assert!(!wrong(line).contains("workers "), "{line}: {}", wrong(line));
        }
        for (line, is) in [
            (
                "follow x",
                "workers live, worker log live, worker dashboard live, system live, system log live",
            ),
            (
                "live hl7",
                "workers live, worker log live, worker dashboard live, system live, system log live",
            ),
            ("follow logs x", "worker log live, system log live"),
            ("live workers", "workers live"),
            ("follow dashboard x", "worker dashboard live"),
        ] {
            let told = wrong(line);
            assert!(told.contains(&format!("first: {is}\n")), "{line}: {told}");
        }
        /* Without whose it is, as it was typed before */
        for (line, is) in [
            (
                "log follow hl7",
                "`log` is under `worker`: `worker log live hl7`",
            ),
            (
                "worker log follow \"lab sender\"",
                "now: `worker log live \"lab sender\"`",
            ),
            ("system follow", "`follow` is `live` now: `system live`"),
            ("unfollow", "`live off`"),
            (
                "profile kept \"lab sender\"",
                "now: `worker profile backups \"lab sender\"`",
            ),
            ("worker profile kept x", "now: `worker profile backups x`"),
            (
                "package app template \"a b\" --save x",
                "`workers template \"a b\" --save x` now",
            ),
            ("app template x", "`workers template x`"),
            ("template x", "first: workers template\n"),
            ("worker template x", "workers template"),
            (
                "profile show \"lab sender\" --save x",
                "`worker profile show \"lab sender\" --save x`",
            ),
            (
                "log show --system --level warn",
                "`log` is under `system`: `system log show --level warn`",
            ),
            ("log clear --all", "`system log clear --all`"),
            (
                "channel list",
                "`channel` is under `worker log` or `system log`: `worker log channel list`, `system log channel list`",
            ),
            (
                "dashboard",
                "`dashboard` is under `worker`: `worker dashboard`",
            ),
            (
                "worker channel on \"lab sender\" tcp",
                "under `worker log`: `worker log channel on \"lab sender\" tcp`",
            ),
            (
                "channel set hl7 console --keep 3",
                "under `worker log`: `worker log channel set hl7 console --keep 3`",
            ),
            (
                "worker permission network allow hl7 out tcp 10.0.0.5 80",
                "one list: `worker permission list <worker>`",
            ),
            (
                "disk show hl7",
                "one list: `worker permission list <worker>`",
            ),
            (
                "action run hl7 a b c",
                "`worker dashboard action run hl7 a b c`, `plugin action run hl7 a b c`",
            ),
            ("app list hl7", "`package contents hl7 --kind app` now"),
            ("package component show @a/b:C", "`package show @a/b:C` now"),
            ("package app", "`package contents --kind app` now"),
            ("version switch 1.44.0", "`system version switch 1.44.0`"),
        ] {
            let told = wrong(line);
            assert!(told.contains(is), "{line}: {told}");
        }
        assert!(!wrong("worker log start x").contains("`workers start`"));
        /* Every object is found by its name alone, or beneath its first */
        for (path, _) in each_of(&commands()).iter().filter(|(p, _)| p.len() > 2) {
            let [first, .., object, action] = path[..] else {
                unreachable!()
            };
            let whole = format!("`{}`", path.join(" "));
            let mut typed = vec![format!("{object} {action}")];
            if path.len() > 3 {
                typed.push(format!("{first} {object} {action}"));
            }
            for line in typed {
                assert!(wrong(&line).contains(&whole), "{line}: {}", wrong(&line));
            }
        }
    }

    #[test]
    fn colors_the_command_as_it_is_typed() {
        let look = |line: &str| looks(&commands(), line);
        assert_eq!(
            look(" worker log show hl7"),
            [
                (1, 7, Look::Info),
                (8, 11, Look::Info),
                (12, 16, Look::Info)
            ]
        );
        assert_eq!(look("quit"), [(0, 4, Look::Info)]);
        assert_eq!(look("wo"), [(0, 2, Look::Plain)]);
        assert_eq!(look("wo "), [(0, 2, Look::Error)]);
        assert_eq!(look("worker lx"), [(0, 6, Look::Info), (7, 9, Look::Error)]);
        assert_eq!(look("şu"), [(0, 3, Look::Error)]);
        assert_eq!(look("\"log\" x"), []);
        assert_eq!(look(""), []);
    }

    #[test]
    fn draws_the_line_in_its_colors() {
        let assistant = |color| Assistant {
            commands: commands(),
            workers: Box::new(Vec::new),
            packages: Box::new(|_| vec![]),
            others: Box::new(|_, _| vec![]),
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

    #[test]
    fn offers_as_one_types_and_waits_for_nothing() {
        let assistant = |color| Assistant {
            commands: commands(),
            workers: Box::new(some),
            packages: Box::new(|waits| {
                assert!(!waits);
                vec![]
            }),
            others: Box::new(|_, waits| {
                assert!(!waits);
                vec![Other::named("LAB_ADDRESS"), Other::named("LAB_PORT")]
            }),
            forgets: Box::new(|| {}),
            color,
        };
        let of = |line: &str| {
            let (rest, found) = assistant(true).offer(line);
            let found: Vec<_> = found.into_iter().map(|n| n.shown).collect();
            (rest, found.join(" "))
        };
        let is = |rest: &str, found: &str| (rest.to_owned(), found.to_owned());
        assert_eq!(of("wor"), is("ker", "workers worker"));
        assert_eq!(of("worker"), is("", "workers worker"));
        assert_eq!(of("workers"), is("", ""));
        assert_eq!(of("worker res"), is("tart", "restart"));
        assert_eq!(of("worker show hl"), is("7-router", "a1  hl7-router"));
        assert_eq!(of("variable show LAB"), is("_", "LAB_ADDRESS LAB_PORT"));
        /* It is quoted: not what is typed so far, and Tab writes it anew */
        assert_eq!(of("worker show lab s"), is("", ""));
        assert_eq!(of("worker show \"lab s"), is("ender\"", "b2  lab sender"));
        /* Nothing typed, nothing that fits, folders, and what is hinted */
        for line in [
            "",
            "  ",
            "nope",
            "workers create ./",
            "worker show hl7-router ",
        ] {
            assert_eq!(of(line), is("", ""), "{line}");
        }
        let (_, found) = assistant(true).offer("wor");
        assert_eq!(found[1].about, "Manage a single worker");
        assert_eq!(assistant(false).offer("wor").0, "");
        /* Tab goes on from a command that is whole, though another is longer */
        let tab = |line: &str| {
            let (_, found) = assistant(true).complete(line, line.len());
            found.into_iter().map(|n| n.text).collect::<Vec<_>>()
        };
        for line in ["wor", "worker", "help wor"] {
            assert_eq!(tab(line), ["worker "], "{line}");
        }
        assert_eq!(tab("workers"), ["workers "]);
        assert_eq!(tab("worker st"), ["start", "stop"]);
        assert_eq!(tab("worker show lab"), ["\"lab sender\"", "lab-archive"]);
    }
}
