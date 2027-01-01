use std::path::Path;

use serde_json::{Value, json};
use ureq::http::Method;

use super::{Context, Host, logs, profiles};
use crate::cli::{WorkerAction, WorkersAction};
use sbcommon::api::{Does, encode};
use sbcommon::args::{Control, Which};
use sbcommon::error::{Exit, Result};
use sbcommon::look;
use sbcommon::narrow::WorkersLike;
use sbcommon::output::text;
use sbcommon::profiles::{configuration, issues};
use sbcommon::workers::{Reach, begin_and_watch, chosen, find, name_of, tell, told};

pub fn run_all(ctx: &Context, action: WorkersAction) -> Result<Exit> {
    match action {
        WorkersAction::List(like) => list(ctx, &like),
        WorkersAction::Create { file } => create(ctx, &file),
        WorkersAction::Start(which) => control(ctx, Control::Start, which),
        WorkersAction::Stop(which) => control(ctx, Control::Stop, which),
        WorkersAction::Restart(which) => control(ctx, Control::Restart, which),
    }
}

pub fn run(ctx: &Context, action: WorkerAction) -> Result<Exit> {
    match action {
        WorkerAction::Show { worker } => show(ctx, &worker),
        WorkerAction::Start(one) => control(ctx, Control::Start, one.into()),
        WorkerAction::Stop(one) => control(ctx, Control::Stop, one.into()),
        WorkerAction::Restart(one) => control(ctx, Control::Restart, one.into()),
        WorkerAction::Delete { worker } => delete(ctx, &worker),
        WorkerAction::Profile { action } => profiles::run(ctx, action),
        WorkerAction::Log { action } => logs::run(ctx, &action),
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

fn list(ctx: &Context, like: &WorkersLike) -> Result<Exit> {
    let out = &ctx.out;
    let workers = all(&ctx.host()?)?;
    let some = !workers.is_empty();
    let workers = like.of(out, workers);
    if out.json {
        out.json(&Value::Array(workers));
        return Ok(Exit::Done);
    }
    if workers.is_empty() {
        if !some {
            out.line("No workers");
        }
        return Ok(Exit::Done);
    }
    for row in told(&workers, &[], look::width()) {
        out.row(&row);
    }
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
    let profile = configuration(file)?.profile;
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
