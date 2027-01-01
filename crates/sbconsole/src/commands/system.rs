//! SyncBridge on a host restarted, or the host's machine
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use ureq::http::Method;

use super::{Context, Host, versions};
use crate::cli::SystemCommand;
use sbcommon::api::Does;
use sbcommon::args::SystemAction;
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::output::{Out, text};
use sbcommon::pace::{paced, sleep};
use sbcommon::time::is_same;

const EACH: Duration = Duration::from_secs(2);
/// It closes in half a minute at most, starts again, and links to Console
const RESTARTED: Duration = Duration::from_secs(4 * 60);
const REBOOTED: Duration = Duration::from_secs(10 * 60);

pub fn run(ctx: &Context, action: SystemCommand) -> Result<Exit> {
    let out = &ctx.out;
    match action {
        SystemCommand::Version { action } => versions::run(ctx, action),
        SystemCommand::Shared(SystemAction::Update {
            version,
            plan,
            no_wait,
        }) => versions::at_host(ctx, |v| v.system_update(&version, plan, no_wait)),
        SystemCommand::Shared(SystemAction::Restart {
            stop_workers,
            no_wait,
        }) => {
            let host = ctx.host()?;
            let before = host.api.get(&host.path(""))?;
            let workers = if stop_workers {
                "Its workers are stopped, and those set to start by themselves are started again"
            } else {
                "Its workers go on meanwhile where the host can keep them, and are stopped where \
                 it cannot"
            };
            if !out.confirm(&format!("{workers}. Restart SyncBridge on {}?", host.name))? {
                return Ok(Exit::Failed);
            }
            let query = [("stopWorkers", "true".to_owned())];
            let query = if stop_workers { &query[..] } else { &[] };
            let path = host.path("/restart");
            let answer = host
                .api
                .call(Does::Change, Method::POST, &path, query, None)?;
            let alone = answer["startsAgain"] == false;
            if alone {
                out.note("Nothing there starts it again by itself: who runs it has to");
            }
            if no_wait || alone {
                return begun(out, "SyncBridge restarts");
            }
            out.tell("SyncBridge restarts");
            back(out, &host, &before, RESTARTED, "restart")
        }
        SystemCommand::Reboot { no_wait } => {
            let host = ctx.host()?;
            let before = host.api.get(&host.path(""))?;
            if !out.confirm(&format!(
                "Restart the machine of {} itself, with all that runs on it?",
                host.name
            ))? {
                return Ok(Exit::Failed);
            }
            let path = host.path("/reboot");
            host.api
                .call(Does::Change, Method::POST, &path, &[], None)?;
            if no_wait {
                return begun(out, "The machine restarts");
            }
            out.tell("The machine restarts");
            back(out, &host, &before, REBOOTED, "restart of the machine")
        }
    }
}

fn begun(out: &Out, told: &str) -> Result<Exit> {
    if out.json {
        out.json(&json!({ "restarted": false }));
    }
    out.tell(told);
    Ok(Exit::Done)
}

/// Until Console has one linked that began later: the old one is, for a
/// moment yet
fn back(out: &Out, host: &Host, before: &Value, most: Duration, what: &str) -> Result<Exit> {
    let until = Instant::now() + paced(most);
    let start = text(before, "startTime");
    let mut gone = false;
    while Instant::now() < until {
        sleep(EACH);
        match host.api.get(&host.path("")) {
            Ok(now) if now["online"] != true => gone = true,
            Ok(now) => {
                let began = text(&now, "startTime");
                /* One that does not tell its start was seen to be gone */
                if (!began.is_empty() && !start.is_empty() && !is_same(&began, &start))
                    || (gone && (began.is_empty() || start.is_empty()))
                {
                    if out.json {
                        out.json(&json!({ "restarted": true }));
                    }
                    out.tell("Restarted");
                    return Ok(Exit::Done);
                }
            }
            Err(e) if e.is_passing() => {}
            Err(mut e) => {
                e.exit = Exit::Unknown;
                e.message = format!(
                    "The {what} was begun, how it ended is not known: {}",
                    e.message
                );
                return Err(e);
            }
        }
    }
    Err(Failure::new(
        Exit::Unknown,
        format!("The {what} was begun, but the host is not back yet. See `host show`"),
    ))
}
