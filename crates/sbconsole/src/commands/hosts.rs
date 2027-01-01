use jiff::Timestamp;
use serde_json::{Value, json};
use ureq::http::Method;

use super::{Context, full_name};
use crate::cli::{AlertAction, HostAction, HostField, MaintenanceAction};
use sbcommon::api::{Does, encode};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::ids;
use sbcommon::narrow::{HostsLike, tags_of, with_column};
use sbcommon::output::text;
use sbcommon::time::span;

pub fn run(ctx: &Context, action: HostAction) -> Result<Exit> {
    match action {
        HostAction::List { like, workspace } => list(ctx, &like, workspace.as_deref()),
        HostAction::Show => show(ctx),
        HostAction::Set { what, value } => set(ctx, what, &value),
        HostAction::Delete => delete(ctx),
    }
}

fn set(ctx: &Context, what: HostField, value: &str) -> Result<Exit> {
    let change = match what {
        HostField::Name if value.is_empty() => {
            return Err(Failure::usage("A host has a name"));
        }
        HostField::Name => json!({ "name": value }),
        HostField::Description => json!({ "description": value }),
        HostField::Location if value.is_empty() => json!({ "location": null }),
        HostField::Location => json!({ "location": value }),
        HostField::Tags => {
            let tags = value.split(',').map(str::trim).filter(|t| !t.is_empty());
            json!({ "tags": tags.collect::<Vec<_>>() })
        }
    };
    let host = ctx.host()?;
    let path = host.path("");
    let now = host
        .api
        .call(Does::Change, Method::PATCH, &path, &[], Some(&change))?;
    if ctx.out.json {
        ctx.out.json(&now);
    }
    ctx.out
        .tell(&format!("{}: {} is set", host.name, what.typed()));
    Ok(Exit::Done)
}

const HOST_GOES: &str = "Its alerts, its own variables and secrets, and its settings and its \
     workers' configurations kept in Console go with it, and it is not taken back. SyncBridge and its \
     workers go on running on the machine, which can be paired again only as a new host";

fn delete(ctx: &Context) -> Result<Exit> {
    /* Never one that is only the default */
    if ctx.host.is_none() {
        return Err(Failure::usage(
            "Which host? One to be deleted is told on the line: host delete --host <host>",
        ));
    }
    let host = ctx.host()?;
    let question = format!("Delete the host {} from Console? {HOST_GOES}", host.name);
    if !ctx.out.confirm(&question)? {
        return Ok(Exit::Failed);
    }
    host.api
        .call(Does::Change, Method::DELETE, &host.path(""), &[], None)?;
    if ctx.out.json {
        ctx.out.json(&json!({ "id": host.id, "deleted": true }));
    }
    ctx.out.tell(&format!("Deleted {}", host.name));
    Ok(Exit::Done)
}

fn list(ctx: &Context, like: &HostsLike, workspace: Option<&str>) -> Result<Exit> {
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
    let some = !hosts.is_empty();
    let hosts = like.of(out, hosts, full_name);
    if out.json {
        out.json(&Value::Array(hosts));
        return Ok(Exit::Done);
    }
    if hosts.is_empty() {
        if !some {
            out.line("No hosts");
        }
        return Ok(Exit::Done);
    }
    let mut rows: Vec<Vec<String>> = hosts
        .iter()
        .map(|h| {
            vec![
                ids::short(&text(h, "id")).to_owned(),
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
    let mut head = vec!["ID", "HOST", "STATE", "VERSION", "WORKERS", "LAST SEEN"];
    let tags = hosts.iter().map(tags_of).collect();
    with_column(&mut head, &mut rows, 2, "TAGS", tags);
    out.table(&head, &rows);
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
        ("Tags", tags_of(&h)),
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

pub fn maintenance(ctx: &Context, action: MaintenanceAction) -> Result<Exit> {
    let path = "/maintenance";
    let MaintenanceAction::Start { time, note } = action else {
        let host = ctx.host()?;
        host.api
            .call(Does::Change, Method::DELETE, &host.path(path), &[], None)?;
        ctx.out.tell(&format!("{}: maintenance ended", host.name));
        return Ok(Exit::Done);
    };
    let until = span(&time)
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

pub fn alerts(ctx: &Context, action: AlertAction) -> Result<Exit> {
    let out = &ctx.out;
    let host = ctx.host()?;
    let (open, resolved, before, lines) = match action {
        AlertAction::List {
            open,
            resolved,
            before,
            lines,
        } => (open, resolved, before, lines),
        AlertAction::MarkSeen { alert } => {
            let path = host.path(&format!("/alerts/{}/seen", encode(&alert)));
            host.api
                .call(Does::Change, Method::POST, &path, &[], None)?;
            out.tell(&format!("Seen: {alert}"));
            return Ok(Exit::Done);
        }
    };
    let mut query = vec![("limit", lines.to_string())];
    if open {
        query.push(("state", "open".into()));
    }
    if resolved {
        query.push(("state", "resolved".into()));
    }
    query.extend(before.map(|b| ("before", b)));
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
    if let Some(last) = alerts.last().filter(|_| rows.len() == lines as usize) {
        out.note(&format!(
            "There may be older ones: --before {}",
            text(last, "id")
        ));
    }
    Ok(Exit::Done)
}
