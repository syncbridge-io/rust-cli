mod cli;
mod commands;
mod seal;
mod tokens;

use std::process::ExitCode;

use clap::Parser;

use cli::{Cli, Command};
use commands::{
    Context, hosts, logs, packages, profiles, settings, system, tokens as token, values, versions,
    workers, workspaces,
};
use sbcommon::api::asks_as;
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::output::Out;
use sbcommon::update::Updates;

fn main() -> ExitCode {
    asks_as(concat!("sbconsole/", env!("CARGO_PKG_VERSION")));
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
             Revoke that one in Console, make another, and give it to: sbconsole token add",
        ));
        return ExitCode::from(Exit::Usage as u8);
    }
    /* As a secret's value: what was typed is not told again */
    let is = |of: &str, does: &str| {
        let mut rest = args.iter();
        rest.any(|a| a == of) && rest.any(|a| a == does)
    };
    let (sets_a_secret, adds_a_package) = (is("secret", "set"), is("access", "add"));
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(e) if sets_a_secret && e.use_stderr() => {
            out.failure(&Failure::usage(
                "A secret is not given as an argument: `sbconsole secret set <name>` asks for it, \
                 `--file <file>` reads it",
            ));
            return ExitCode::from(Exit::Usage as u8);
        }
        Err(e) if adds_a_package && e.use_stderr() => {
            out.failure(&Failure::usage(
                "A package's code is not given as an argument: `sbconsole access add <workspace>` \
                 asks for it, `--file <file>` reads it",
            ));
            return ExitCode::from(Exit::Usage as u8);
        }
        Err(e) => e.exit(),
    };
    let out = Out::from(cli.global.answer);
    let updates = Updates::new("sbconsole", env!("CARGO_PKG_VERSION"), &out);
    let ended = match cli.command {
        Command::Upgrade { look: true } => updates.refresh(),
        Command::Upgrade { look: false } => updates.upgrade(&out),
        _ => {
            updates.look();
            updates.warn(&out);
            let ended = run(cli, out);
            updates.tell(&out);
            ended
        }
    };
    match ended {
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
        Command::Worker { action } => workers::run(&ctx, action),
        Command::Profile { action } => profiles::run(&ctx, action),
        Command::Log { action } => logs::run(&ctx, &action),
        Command::Package { action } => packages::run(&ctx, action),
        Command::Variable { workspace, action } => values::variables(&ctx, workspace, action),
        Command::Secret { workspace, action } => values::secrets(&ctx, workspace, action),
        Command::Setting { action } => settings::run(&ctx, action),
        Command::Version { action } => versions::run(&ctx, action),
        Command::System { action } => system::run(&ctx, action),
        Command::Alert { action } => hosts::alerts(&ctx, action),
        Command::Host { action } => hosts::run(&ctx, action),
        Command::Maintenance { action } => hosts::maintenance(&ctx, action),
        Command::Workspace { action } => workspaces::workspaces(&ctx, action),
        Command::Access { action } => workspaces::access(&ctx, action),
        Command::Organization { action } => workspaces::organizations(&ctx, action),
        Command::Activity { action } => workspaces::activities(&ctx, action),
        Command::Token { action } => token::run(&ctx, action),
        /* Asks no host, and needs no token */
        Command::Upgrade { .. } => Ok(Exit::Done),
    }
}
