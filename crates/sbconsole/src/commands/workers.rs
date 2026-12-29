use std::path::Path;

use serde_json::{Value, json};
use ureq::http::Method;

use super::{Context, Host};
use crate::cli::WorkerAction;
use sbcommon::api::{Does, encode};
use sbcommon::args::{Control, Which};
use sbcommon::error::{Exit, Result};
use sbcommon::output::text;
use sbcommon::profiles::{configuration, issues};
use sbcommon::workers::{Reach, begin_and_watch, chosen, find, name_of, tell};

pub fn run(ctx: &Context, action: WorkerAction) -> Result<Exit> {
    match action {
        WorkerAction::List => list(ctx),
        WorkerAction::Show { worker } => show(ctx, &worker),
        WorkerAction::Start(which) => control(ctx, Control::Start, which),
        WorkerAction::Stop(which) => control(ctx, Control::Stop, which),
        WorkerAction::Restart(which) => control(ctx, Control::Restart, which),
        WorkerAction::Create { file } => create(ctx, &file),
        WorkerAction::Delete { worker } => delete(ctx, &worker),
    }
}

fn all(host: &Host) -> Result<Vec<Value>> {
    host.api.list(&host.path("/workers"), &[])
}

pub fn path_of(host: &Host, worker: &Value, sub: &str) -> String {
    host.path(&format!("/workers/{}{sub}", encode(&text(worker, "id"))))
}

pub fn find_on(host: &Host, said: &str) -> Result<Value> {
    find(&all(host)?, said)
}

fn list(ctx: &Context) -> Result<Exit> {
    let out = &ctx.out;
    let workers = all(&ctx.host()?)?;
    if out.json {
        out.json(&Value::Array(workers));
        return Ok(Exit::Done);
    }
    if workers.is_empty() {
        out.line("No workers");
        return Ok(Exit::Done);
    }
    let rows: Vec<Vec<String>> = workers
        .iter()
        .map(|w| {
            ["id", "displayName", "appUri", "status", "version"]
                .map(|f| text(w, f))
                .to_vec()
        })
        .collect();
    out.table(&["ID", "NAME", "APP", "STATE", "VERSION"], &rows);
    Ok(Exit::Done)
}

fn show(ctx: &Context, said: &str) -> Result<Exit> {
    let host = ctx.host()?;
    let found = find_on(&host, said)?;
    tell(&ctx.out, &host.api.get(&path_of(&host, &found, ""))?);
    Ok(Exit::Done)
}

impl Reach for Host {
    fn ask(&self, worker: &Value, word: &str) -> Result<Value> {
        let path = path_of(self, worker, &format!("/{word}"));
        self.api.call(Does::Change, Method::POST, &path, &[], None)
    }

    fn look(&self, ids: &[&str]) -> Result<Vec<Value>> {
        if let [one] = ids {
            let path = self.path(&format!("/workers/{}", encode(one)));
            return Ok(vec![self.api.get(&path)?]);
        }
        all(self)
    }
}

fn control(ctx: &Context, action: Control, which: Which) -> Result<Exit> {
    let out = &ctx.out;
    let host = ctx.host()?;
    let Some(these) = chosen(out, all(&host)?, action, &which, &host.name, &|q| {
        out.confirm(q)
    })?
    else {
        return Ok(Exit::Failed);
    };
    let (exit, last) = begin_and_watch(out, &host, action, &these, which.no_wait);
    if out.json {
        out.json(&Value::Array(last));
    }
    Ok(exit)
}

fn create(ctx: &Context, file: &Path) -> Result<Exit> {
    let out = &ctx.out;
    let (profile, _) = configuration(file)?;
    let host = ctx.host()?;
    let made = host.api.call(
        Does::Change,
        Method::POST,
        &host.path("/workers"),
        &[],
        Some(&Value::Object(profile)),
    )?;
    if out.json {
        out.json(&made);
        return Ok(Exit::Done);
    }
    out.line(&format!(
        "Created {} on {}, not started",
        text(&made, "id"),
        host.name
    ));
    issues(out, &made["issues"]);
    Ok(Exit::Done)
}

fn delete(ctx: &Context, said: &str) -> Result<Exit> {
    let out = &ctx.out;
    let host = ctx.host()?;
    let w = find_on(&host, said)?;
    let (id, name) = (text(&w, "id"), name_of(&w));
    if !out.confirm(&format!(
        "Delete {name} ({id}) on {}, with its configuration and logs?",
        host.name
    ))? {
        return Ok(Exit::Failed);
    }
    host.api.call(
        Does::Change,
        Method::DELETE,
        &path_of(&host, &w, ""),
        &[],
        None,
    )?;
    if out.json {
        out.json(&json!({ "id": id, "deleted": true }));
    } else {
        out.line(&format!("Deleted {name} ({id})"));
    }
    Ok(Exit::Done)
}
