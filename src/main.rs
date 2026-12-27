mod api;
mod cli;
mod commands;
mod error;
mod output;
mod pace;
mod time;
mod tokens;

use std::process::ExitCode;

use clap::Parser;

use cli::{Cli, Command};
use commands::{Context, hosts, logs, packages, tokens as token, workers};
use error::{Exit, Failure, Result};
use output::Out;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().collect();
    let json = args.iter().any(|a| a == "--json");
    let out = Out {
        json,
        utc: false,
        yes: false,
    };
    /* Before the arguments are read: a wrong one is quoted back */
    if args
        .iter()
        .skip(1)
        .any(|a| a.to_string_lossy().contains(tokens::PREFIX))
    {
        out.failure(&Failure::usage(
            "An access token is not given as an argument: it stays in the shell's history. \
             Revoke that one in Console, make another, and give it to: sbgate token add",
        ));
        return ExitCode::from(Exit::Usage as u8);
    }
    let cli = Cli::parse_from(args);
    let out = Out {
        json: cli.global.json,
        utc: cli.global.utc,
        yes: cli.global.yes,
    };
    match run(cli, out) {
        Ok(exit) => ExitCode::from(exit as u8),
        Err(failure) => {
            out.failure(&failure);
            ExitCode::from(failure.exit as u8)
        }
    }
}

fn run(cli: Cli, out: Out) -> Result<Exit> {
    let ctx = Context {
        out,
        host: cli.global.host,
        token: cli.global.token,
    };
    match cli.command {
        Command::Token { action } => token::run(&ctx, action),
        Command::Hosts { action, workspace } => hosts::run(&ctx, action, workspace.as_deref()),
        Command::Alerts { action, open } => hosts::alerts(&ctx, action, open),
        Command::Workers { action } => workers::run(&ctx, action),
        Command::Logs(args) => logs::run(&ctx, &args),
        Command::Packages { action } => packages::run(&ctx, action),
    }
}
