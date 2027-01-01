//! The variables and the secrets a host's workers name in their
//! configurations, as Console keeps them
use std::io::{self, IsTerminal};

use serde_json::{Value, json};
use ureq::http::Method;

use super::Context;
use crate::seal::seal;
use sbcommon::api::{Api, Does, encode, list_of};
use sbcommon::args::{SecretAction, VariableAction};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::files::path_of;
use sbcommon::narrow::ValuesLike;
use sbcommon::output::{short, text};
use sbcommon::secrets::{ask_secret, read_secret};

/// Whose they are: a host's own, or a workspace's, for all its hosts
struct Whose {
    api: Api,
    name: String,
    path: String,
    of_workspace: bool,
}

impl Whose {
    fn of(ctx: &Context, workspace: Option<String>) -> Result<Self> {
        let Some(said) = workspace else {
            let host = ctx.host()?;
            return Ok(Self {
                path: host.path(""),
                api: host.api,
                name: host.name,
                of_workspace: false,
            });
        };
        if ctx.host.is_some() {
            return Err(Failure::usage(
                "Only one of --host and --workspace is given",
            ));
        }
        let place = ctx.workspace(&said)?;
        Ok(Self {
            path: place.path(""),
            api: place.api,
            name: place.name,
            of_workspace: true,
        })
    }

    fn path(&self, sub: &str) -> String {
        format!("{}{sub}", self.path)
    }
}

pub fn variables(ctx: &Context, workspace: Option<String>, action: VariableAction) -> Result<Exit> {
    let out = &ctx.out;
    let whose = Whose::of(ctx, workspace)?;
    let all = || whose.api.list(&whose.path("/variables"), &[]);
    match action {
        VariableAction::List(like) => list(ctx, all()?, "variables", &like),
        VariableAction::Show { name } => {
            let found = one(all()?, "variable", &name)?;
            if out.json {
                out.json(&found);
            } else {
                out.line(&text(&found, "value"));
            }
            Ok(Exit::Done)
        }
        VariableAction::Set { name, value } => {
            put(ctx, &whose, "variables", &name, &json!({ "value": value }))
        }
        VariableAction::Remove { name } => {
            remove(ctx, &whose, "variable", &one(all()?, "variable", &name)?)
        }
    }
}

pub fn secrets(ctx: &Context, workspace: Option<String>, action: SecretAction) -> Result<Exit> {
    let whose = Whose::of(ctx, workspace)?;
    let mut told = whose.api.get(&whose.path("/secrets"))?;
    let all = list_of(told["items"].take())?;
    match action {
        SecretAction::List(like) => list(ctx, all, "secrets", &like),
        SecretAction::Set { name, file } => {
            if !whose.of_workspace && text(&told, "publicKey").is_empty() {
                return Err(Failure::failed(format!(
                    "{} has told no key to seal its secrets with: it is not paired yet",
                    whose.name
                )));
            }
            let value = match file {
                Some(file) => read_secret(&path_of(&file))?,
                None => ask_secret(&name, io::stdin().is_terminal())?,
            };
            if value.is_empty() {
                return Err(Failure::usage("A secret is not empty. Nothing was changed"));
            }
            if !whose.of_workspace {
                let sealed = seal(&text(&told, "publicKey"), &value)?;
                return put(ctx, &whose, "secrets", &name, &json!({ "sealed": sealed }));
            }
            let ended = put_for_workspace(ctx, &whose, told, &name, &value);
            match ended {
                /* Refused, as its key was changed meanwhile: once more, for the new one */
                Err(e) if e.code.as_deref() == Some("KEY_NOT_ACTIVE") => {
                    let told = whose.api.get(&whose.path("/secrets"))?;
                    put_for_workspace(ctx, &whose, told, &name, &value)
                }
                ended => ended,
            }
        }
        SecretAction::Remove { name } => remove(ctx, &whose, "secret", &one(all, "secret", &name)?),
    }
}

fn put_for_workspace(
    ctx: &Context,
    whose: &Whose,
    mut told: Value,
    name: &str,
    value: &str,
) -> Result<Exit> {
    let mut key = told["key"].take();
    /* Its first secret: the key is made only now, with a value at hand. Where
     * there is one, that one is told */
    if text(&key, "publicKey").is_empty() {
        let path = whose.path("/secrets/key");
        key = whose
            .api
            .call(Does::Change, Method::POST, &path, &[], None)?;
    }
    let sealed = seal(&text(&key, "publicKey"), value)?;
    let body = json!({ "keyId": key["id"], "sealed": sealed });
    put(ctx, whose, "secrets", name, &body)
}

fn list(ctx: &Context, all: Vec<Value>, many: &str, like: &ValuesLike) -> Result<Exit> {
    let out = &ctx.out;
    let some = !all.is_empty();
    let all = like.of(out, all, many);
    if out.json {
        out.json(&Value::Array(all));
        return Ok(Exit::Done);
    }
    if all.is_empty() {
        if !some {
            out.line(&format!("No {many}"));
        }
        return Ok(Exit::Done);
    }
    let rows: Vec<Vec<String>> = all
        .iter()
        .map(|v| {
            let is_set = v["scope"] != "none";
            vec![
                text(v, "name"),
                match (many, is_set) {
                    ("variables", true) => short(&text(v, "value"), 60),
                    _ if v["stale"] == true => "to be set again".into(),
                    (_, true) => "set".into(),
                    (_, false) => "not set".into(),
                },
                if is_set {
                    text(v, "scope")
                } else {
                    String::new()
                },
                out.time(&v["updatedAt"]),
                text(v, "updatedBy"),
            ]
        })
        .collect();
    let second = if many == "variables" {
        "VALUE"
    } else {
        "STATE"
    };
    out.table(&["NAME", second, "KEPT FOR", "CHANGED", "BY"], &rows);
    Ok(Exit::Done)
}

/// One that is set
fn one(all: Vec<Value>, one: &str, name: &str) -> Result<Value> {
    let found = all.into_iter().find(|v| text(v, "name") == name);
    found.filter(|v| v["scope"] != "none").ok_or_else(|| {
        Failure::failed(format!(
            "No {one} \"{name}\" is set (`{one} list` tells them)"
        ))
    })
}

fn put(ctx: &Context, whose: &Whose, many: &str, name: &str, body: &Value) -> Result<Exit> {
    let path = whose.path(&format!("/{many}/{}", encode(name)));
    whose
        .api
        .call(Does::Change, Method::PUT, &path, &[], Some(body))?;
    if ctx.out.json {
        ctx.out.json(&json!({ "name": name, "set": true }));
    }
    ctx.out.tell(&format!("{name}: set"));
    ctx.out
        .tell("The workers that name it take it as they are restarted");
    Ok(Exit::Done)
}

fn remove(ctx: &Context, whose: &Whose, one: &str, found: &Value) -> Result<Exit> {
    let name = text(found, "name");
    if found["scope"] == "workspace" && !whose.of_workspace {
        return Err(Failure::failed(format!(
            "{name} is the workspace's, for all its hosts: {one} remove {name} --workspace <workspace>"
        )));
    }
    if !ctx.out.confirm(&format!(
        "Remove the {one} {name} from {}? A worker that names it will not start without it",
        whose.name
    ))? {
        return Ok(Exit::Failed);
    }
    let path = whose.path(&format!("/{one}s/{}", encode(&name)));
    whose
        .api
        .call(Does::Change, Method::DELETE, &path, &[], None)?;
    if ctx.out.json {
        ctx.out.json(&json!({ "name": name, "removed": true }));
    }
    ctx.out.tell(&format!("Removed {name}"));
    Ok(Exit::Done)
}
