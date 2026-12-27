use jiff::Timestamp;
use serde_json::{Value, json};
use ureq::http::Method;

use super::{Context, full_name};
use crate::api::{Does, encode};
use crate::cli::{AlertAction, HostAction};
use crate::error::{Exit, Failure, Result};
use crate::output::text;
use crate::time::span;

const ALERTS_MOST: usize = 200;

pub fn run(ctx: &Context, action: Option<HostAction>, workspace: Option<&str>) -> Result<Exit> {
    if action.is_some() && workspace.is_some() {
        return Err(Failure::usage("--workspace is for the list alone"));
    }
    match action {
        None => list(ctx, workspace),
        Some(HostAction::Show) => show(ctx),
        Some(HostAction::Maintenance { time, note, end }) => maintenance(ctx, time, note, end),
    }
}

fn list(ctx: &Context, workspace: Option<&str>) -> Result<Exit> {
    let out = &ctx.out;
    let mut hosts = ctx.api()?.list("/hosts", &[])?;
    if let Some(said) = workspace {
        hosts.retain(|h| {
            let (owner, name) = (
                text(&h["workspace"], "owner"),
                text(&h["workspace"], "name"),
            );
            let said = said.to_lowercase();
            name.to_lowercase() == said || format!("{owner}/{name}").to_lowercase() == said
        });
    }
    if out.json {
        out.json(&Value::Array(hosts));
        return Ok(Exit::Done);
    }
    if hosts.is_empty() {
        out.line("No hosts");
        return Ok(Exit::Done);
    }
    let rows: Vec<Vec<String>> = hosts
        .iter()
        .map(|h| {
            vec![
                full_name(h),
                state_of(h),
                text(h, "version"),
                workers_of(h),
                if h["online"] == true {
                    String::new()
                } else {
                    out.time(&h["lastSeenAt"])
                },
            ]
        })
        .collect();
    out.table(&["HOST", "STATE", "VERSION", "WORKERS", "LAST SEEN"], &rows);
    Ok(Exit::Done)
}

fn state_of(host: &Value) -> String {
    let state = text(host, "state");
    if host["maintenanceUntil"].is_string() {
        format!("{state}, maintenance")
    } else {
        state
    }
}

/// `3 of 4 started, 1 with a problem`
fn workers_of(host: &Value) -> String {
    let counts = &host["workers"];
    let (Some(total), Some(started)) = (counts["total"].as_u64(), counts["started"].as_u64())
    else {
        return String::new();
    };
    match counts["problem"].as_u64() {
        Some(n) if n > 0 => format!("{started} of {total} started, {n} with a problem"),
        _ => format!("{started} of {total} started"),
    }
}

fn show(ctx: &Context) -> Result<Exit> {
    let out = &ctx.out;
    let host = ctx.host()?;
    let h = host.api.get(&host.path(""))?;
    if out.json {
        out.json(&h);
        return Ok(Exit::Done);
    }
    let tags: Vec<_> = h["tags"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    out.fields(&[
        ("Host", full_name(&h)),
        ("Id", text(&h, "id")),
        ("State", text(&h, "state")),
        (
            "Connected",
            if h["online"] == true { "yes" } else { "no" }.into(),
        ),
        ("Version", text(&h, "version")),
        ("Up since", out.time(&h["startTime"])),
        ("Last seen", out.time(&h["lastSeenAt"])),
        ("Workers", workers_of(&h)),
        ("About", text(&h, "description")),
        ("Location", text(&h, "location")),
        ("Tags", tags.join(", ")),
        ("Time zone", text(&h, "timeZone")),
        ("Maintenance", {
            let until = out.time(&h["maintenanceUntil"]);
            let note = text(&h, "maintenanceNote");
            match (until.is_empty(), note.is_empty()) {
                (true, _) => String::new(),
                (_, true) => format!("until {until}"),
                _ => format!("until {until}: {note}"),
            }
        }),
    ]);
    Ok(Exit::Done)
}

fn maintenance(
    ctx: &Context,
    time: Option<String>,
    note: Option<String>,
    end: bool,
) -> Result<Exit> {
    let path = "/maintenance";
    if end {
        let host = ctx.host()?;
        host.api
            .call(Does::Change, Method::DELETE, &host.path(path), &[], None)?;
        ctx.out.tell(&format!("{}: maintenance ended", host.name));
        return Ok(Exit::Done);
    }
    let until = time
        .as_deref()
        .and_then(span)
        .and_then(|s| Timestamp::now().checked_add(s).ok())
        .ok_or_else(|| Failure::usage("--for: 30m, 2h, 1d"))?;
    let host = ctx.host()?;
    let until = until.strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    let mut body = json!({ "until": until });
    if let Some(note) = note {
        body["note"] = json!(note);
    }
    host.api.call(
        Does::Change,
        Method::POST,
        &host.path(path),
        &[],
        Some(&body),
    )?;
    ctx.out.tell(&format!(
        "{}: under maintenance until {}",
        host.name,
        ctx.out.time(&body["until"])
    ));
    Ok(Exit::Done)
}

pub fn alerts(ctx: &Context, action: Option<AlertAction>, open: bool) -> Result<Exit> {
    let out = &ctx.out;
    let host = ctx.host()?;
    if let Some(AlertAction::Seen { alert }) = action {
        let path = host.path(&format!("/alerts/{}/seen", encode(&alert)));
        host.api
            .call(Does::Change, Method::POST, &path, &[], None)?;
        out.tell(&format!("Seen: {alert}"));
        return Ok(Exit::Done);
    }
    let mut query = vec![("limit", ALERTS_MOST.to_string())];
    if open {
        query.push(("state", "open".into()));
    }
    let alerts = host.api.list(&host.path("/alerts"), &query)?;
    if out.json {
        out.json(&Value::Array(alerts));
        return Ok(Exit::Done);
    }
    if alerts.is_empty() {
        out.line("No alerts");
        return Ok(Exit::Done);
    }
    let rows: Vec<Vec<String>> = alerts
        .iter()
        .map(|a| {
            let about = [text(a, "status"), text(a, "reason")];
            let about: Vec<_> = about.iter().filter(|t| !t.is_empty()).cloned().collect();
            vec![
                text(a, "id"),
                out.time(&a["openedAt"]),
                text(a, "kind"),
                text(a, "subject"),
                about.join(", "),
                if a["resolvedAt"].is_string() {
                    out.time(&a["resolvedAt"])
                } else {
                    "open".into()
                },
                if a["seenAt"].is_string() {
                    Some(text(a, "seenBy"))
                        .filter(|s| !s.is_empty())
                        .unwrap_or("yes".into())
                } else {
                    String::new()
                },
            ]
        })
        .collect();
    out.table(
        &["ID", "OPENED", "KIND", "OF", "ABOUT", "RESOLVED", "SEEN BY"],
        &rows,
    );
    if rows.len() == ALERTS_MOST {
        out.note(&format!("The newest {ALERTS_MOST} alone"));
    }
    Ok(Exit::Done)
}
