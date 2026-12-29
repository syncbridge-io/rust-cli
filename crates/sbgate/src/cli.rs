use clap::{Parser, Subcommand};

use sbcommon::args::Answer;

const AFTER: &str = "\
The commands are typed once connected: \"help\" lists them. With --stdin they are
read from standard input, one a line.

Exit codes: 0 done, 1 refused or failed, 2 wrong use, 3 the engine not reached,
4 not signed in, 5 the user has not the permission, 6 not known whether
the change was made. Of many commands, the worst of theirs.";

/// Manages a SyncBridge, live - this machine's, or a host of Console's: its
/// workers, their logs and dashboards, its packages and settings
#[derive(Parser)]
#[command(
    version,
    styles = sbcommon::look::HELP,
    after_help = AFTER,
    max_term_width = 100,
    args_conflicts_with_subcommands = true
)]
pub struct Cli {
    /// The engine's address, on this machine; or a host of Console's, by its
    /// name, workspace/name, or the beginning of its id
    #[arg(long, value_name = "HOST", default_value = "localhost:5001")]
    pub host: String,
    /// Who signs in to this machine's engine (asked for, if not told)
    #[arg(long, value_name = "NAME")]
    pub user: Option<String>,
    /// Reads the commands from standard input; for this machine's engine, the
    /// password from its first line
    #[arg(long)]
    pub stdin: bool,

    #[command(flatten)]
    pub answer: Answer,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand)]
pub enum Command {
    /// Signs in to Console, in the browser. It ends after a time without use, and
    /// after its longest time always: Console tells both
    Login {
        /// Console's API, if it is not SyncBridge's own
        #[arg(long, value_name = "ADDRESS")]
        url: Option<String>,
    },
    /// Ends the sign-in to Console
    Logout,
    /// The hosts Console gives you
    #[command(arg_required_else_help = true)]
    Host {
        #[command(subcommand)]
        action: HostAction,
    },
    /// Installs the newest sbgate in this one's place
    Upgrade {
        /// Asks alone what the newest is, and keeps it: sbgate starts it itself
        #[arg(long, hide = true)]
        look: bool,
    },
}

#[derive(Subcommand)]
pub enum HostAction {
    /// Their ids, names and states
    List,
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory, Parser};

    use super::Cli;

    #[test]
    fn is_well_made() {
        Cli::command().debug_assert();
    }

    #[test]
    fn begins_with_the_engine_of_this_machine() {
        let cli = Cli::try_parse_from(["sbgate"]).unwrap();
        assert_eq!(cli.host, "localhost:5001");
        assert!(cli.user.is_none() && !cli.stdin && !cli.answer.json);
        assert!(cli.command.is_none());
    }
}
