use clap::{Parser, Subcommand};

use sbcommon::args::Answer;
use sbcommon::narrow::HostsLike;

const AFTER: &str = "\
Exit codes: 0 done, 1 refused or failed, 2 wrong usage, 3 SyncBridge or Console could not be
reached, 4 not signed in, 5 no permission, 6 unknown whether the change was made. When several
commands were run, the highest code is returned.";

/// Manage a SyncBridge host live from the terminal
///
/// Connects to SyncBridge on this machine, or with --host to a host in Console, and opens a prompt.
/// Type `help` there to see the commands.
#[derive(Parser)]
#[command(
    version,
    styles = sbcommon::look::HELP,
    after_help = AFTER,
    max_term_width = 100,
    args_conflicts_with_subcommands = true
)]
pub struct Cli {
    /// Host in Console (name, workspace/name or ID), or the local address of SyncBridge
    #[arg(long, value_name = "HOST", default_value = "localhost:5001")]
    pub host: String,
    /// Username for SyncBridge on this machine. You are asked if you leave it out
    #[arg(long, value_name = "NAME")]
    pub user: Option<String>,
    /// Read commands from standard input, one per line. For SyncBridge on this machine, the first
    /// line is the password
    #[arg(long)]
    pub stdin: bool,

    #[command(flatten)]
    pub answer: Answer,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand)]
pub enum Command {
    /// Sign in to Console in your browser
    ///
    /// Afterwards you can connect to a host with `sbgate --host <host>`.
    Login {
        /// API address, for a Console other than SyncBridge's own
        #[arg(long, value_name = "ADDRESS")]
        url: Option<String>,
    },
    /// Sign out of Console
    Logout,
    /// List the hosts you can connect to through Console
    #[command(arg_required_else_help = true)]
    Host {
        #[command(subcommand)]
        action: HostAction,
    },
    /// Update sbgate to the newest version
    Upgrade {
        /// Asks alone what the newest is, and keeps it: sbgate starts it itself
        #[arg(long, hide = true)]
        look: bool,
    },
}

#[derive(Subcommand)]
pub enum HostAction {
    /// List hosts with their state and version
    #[command(after_help = "Examples:\n\
                      # Find the hosts with a problem\n\
                      sbgate host list --state problem --state lost\n\
                      # Search the hosts that have a tag\n\
                      sbgate host list lab --tag north")]
    List(HostsLike),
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

    /// Each is read alone, in a list or on a page of its own
    #[test]
    fn tells_what_each_is_about() {
        let unclear = sbcommon::help::unclear(&Cli::command());
        assert!(unclear.is_empty(), "{}", unclear.join("\n"));
        let wrong = sbcommon::help::wrong_examples(&Cli::command());
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
