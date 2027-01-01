mod browser;
mod cli;
mod hosts;
mod session;
mod signin;

use std::process::ExitCode;
use std::sync::Arc;

use clap::{CommandFactory, Parser};

use cli::{Cli, Command, HostAction};
use sbcommon::api::{SIGN_IN_PREFIX, TOKEN_PREFIX, asks_as};
use sbcommon::error::{Exit, Failure};
use sbcommon::help;
use sbcommon::output::Out;
use sbcommon::update::Updates;

fn main() -> ExitCode {
    asks_as(concat!("sbgate/", env!("CARGO_PKG_VERSION")));
    let args: Vec<_> = std::env::args_os().collect();
    /* Before the arguments are read: a wrong one is quoted back */
    if args
        .iter()
        .skip(1)
        .map(|a| a.to_string_lossy())
        .any(|a| a.contains(TOKEN_PREFIX) || a.contains(SIGN_IN_PREFIX))
    {
        let out = Out {
            json: args.iter().any(|a| a == "--json"),
            utc: false,
            yes: false,
        };
        out.failure(&Failure::usage(
            "An access token is Console's, and is not given as an argument: it stays in the \
             shell's history. Revoke that one in Console",
        ));
        return ExitCode::from(Exit::Usage as u8);
    }
    let words = args.iter().skip(1).map(|a| a.to_string_lossy().into());
    let words: Vec<String> = words.collect();
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(e) => match help::tells(&e, Cli::command(), &words) {
            Some(exit) => return ExitCode::from(exit),
            None => e.exit(),
        },
    };
    let out = Out::from(cli.answer);
    let updates = Arc::new(Updates::new("sbgate", env!("CARGO_PKG_VERSION"), &out));
    let upgrades = matches!(cli.command, Some(Command::Upgrade { .. }));
    if !upgrades {
        updates.look();
        updates.warn(&out);
    }
    let ended = match &cli.command {
        None => session::run(out, &cli, updates.clone()),
        Some(Command::Upgrade { look: true }) => updates.refresh(),
        Some(Command::Upgrade { look: false }) => updates.upgrade(&out),
        Some(Command::Login { url }) => signin::login(&out, url.as_deref()).map(|_| Exit::Done),
        Some(Command::Logout) => signin::logout(&out),
        Some(Command::Host {
            action: HostAction::List(like),
        }) => hosts::list(&out, like),
    };
    if !upgrades {
        updates.tell(&out);
    }
    match ended {
        Ok(exit) => ExitCode::from(exit as u8),
        Err(failure) => {
            out.failure(&failure);
            ExitCode::from(failure.exit as u8)
        }
    }
}
