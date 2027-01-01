//! An engine's own variables and secrets, moving to Console once it is paired:
//! the move waits for a person where Console has other values for some
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use ureq::http::Method;

use super::Session;
use super::prompt::{MoveDo, Whose};
use super::values::VALUES;
use sbcommon::api::{Api, Does};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::output::text;
use sbcommon::pace::paced;
use sbcommon::workers::Reach;

/// The move goes on by itself: its end is waited for this long
const MOVED: Duration = Duration::from_secs(10);

/// `vars.SITE`, `secrets.KEY`: as they are told, `SITE, KEY (secret)`
fn differing(values: &Value) -> Vec<String> {
    if values["state"] != "uploading" {
        return vec![];
    }
    let all = values["clash"].as_array().into_iter().flatten();
    all.filter_map(Value::as_str)
        .map(|name| match name.split_once('.') {
            Some(("secrets", name)) => format!("{name} (secret)"),
            Some((_, name)) => name.to_owned(),
            None => name.to_owned(),
        })
        .collect()
}

fn refused(values: &Value) -> Option<String> {
    let why = text(values, "uploadError");
    /* Unpaired, they are its own again: nothing is left of the move */
    (values["paired"] == true && !why.is_empty()).then_some(why)
}

/// What the move waits for a person for
pub fn waits(values: &Value) -> Option<String> {
    let names = differing(values);
    if !names.is_empty() {
        return Some(format!(
            "The variables and secrets move to Console, and it has other values for {}. \
             `console move keep mine` or `console move keep console` tells which stay",
            names.join(", ")
        ));
    }
    refused(values).map(|why| {
        format!(
            "The variables and secrets did not move to Console, and are changed here still: {}. \
             `console move retry` tries again",
            why.trim_end_matches('.')
        )
    })
}

/// Where they are kept. What the move waits for is told by `waits`
pub fn place_of(values: &Value) -> String {
    let place = match text(values, "state").as_str() {
        "console" => "kept in Console, and changed there (`variable list` lists them)",
        "uploading" if differing(values).is_empty() => "moving to Console",
        "uploading" => "moving to Console, which waits for your choice",
        _ if refused(values).is_some() => "kept on this host: Console refused them",
        _ => "kept on this host",
    };
    format!("variables and secrets are {place}")
}

/// The move alone: none of the values
pub fn told(values: &Value) -> Value {
    let fields = ["paired", "state", "clash", "uploadError", "uploadErrorCode"];
    let told = fields.iter().filter(|f| !values[**f].is_null());
    told.map(|f| (f.to_string(), values[*f].clone())).collect()
}

/// As far as it is told
pub fn waiting(api: &Api) -> Option<String> {
    waits(&api.get(VALUES).ok()?)
}

impl Session {
    pub fn moving(&self, action: MoveDo) -> Result<Exit> {
        let values = self.api.get(VALUES)?;
        let sent = match action {
            MoveDo::Keep { side } => {
                let names = differing(&values);
                if names.is_empty() {
                    return Err(Failure::failed(
                        "Nothing waits for a choice (`console show` tells how it is)",
                    ));
                }
                let (names, name) = (names.join(", "), &self.name);
                let (question, keep) = match side {
                    Whose::Mine => (
                        format!("Put the values {name} has in place of Console's: {names}?"),
                        "mine",
                    ),
                    Whose::Console => (
                        format!("Take Console's values, and lose those {name} has: {names}?"),
                        "console",
                    ),
                };
                if !self.confirm(&question)? {
                    return Ok(Exit::Failed);
                }
                json!({ "keep": keep })
            }
            MoveDo::Retry => {
                let names = differing(&values);
                if !names.is_empty() {
                    return Err(Failure::usage(waits(&values).unwrap_or_default()));
                }
                if refused(&values).is_none() && values["state"] != "uploading" {
                    return Err(Failure::failed(
                        "Nothing is left to move (`console show` tells how it is)",
                    ));
                }
                json!({})
            }
        };
        let path = format!("{VALUES}/upload");
        let mut now = self
            .api
            .call(Does::Change, Method::POST, &path, &[], Some(&sent))?;
        let until = Instant::now() + paced(MOVED);
        while now["state"] == "uploading"
            && Instant::now() < until
            && self.rest(Duration::from_millis(500))
        {
            match self.api.get(VALUES) {
                Ok(values) => now = values,
                Err(e) if e.is_passing() => {}
                Err(_) => break,
            }
        }
        if let Some(why) = refused(&now) {
            return Err(Failure::failed(format!("Console refused them: {why}")));
        }
        if self.out.json {
            self.out.json(&told(&now));
        } else if now["state"] == "uploading" {
            /* The names are told until the move ends, chosen or not */
            self.out.line(
                "Taken, and not over yet: it goes on by itself. Until it is over, \
                 `console show` tells the same as before",
            );
        } else {
            self.out.line("Console keeps the variables and secrets now");
        }
        Ok(Exit::Done)
    }
}
