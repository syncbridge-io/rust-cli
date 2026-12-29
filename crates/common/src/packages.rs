use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use ureq::http::Method;

use crate::api::{Api, Does, encode, list_of};
use crate::args::RemoveArgs;
use crate::error::{Exit, Failure, Result};
use crate::output::{Out, text};
use crate::pace::paced;

/// How long an install may not be asked for before it is given up
const AWAY: Duration = Duration::from_secs(60);

/// Where packages are asked for: Console's API for a host, or an engine's
pub struct Place<'a> {
    pub api: &'a Api,
    /// The host's name
    pub name: &'a str,
    pub list: String,
    pub plan: String,
    pub install: String,
    /// An install's, with its id after it
    pub job: String,
    pub remove: String,
    pub confirm: &'a dyn Fn(&str) -> Result<bool>,
    /// Waits a while; false when no one waits any longer
    pub rest: &'a dyn Fn(Duration) -> bool,
}

/// With the updates there are for them, where that is known
pub fn list(out: &Out, place: &Place, updates: Option<&[Value]>) -> Result<Exit> {
    let packages = place.api.list(&place.list, &[])?;
    if out.json {
        out.json(&Value::Array(packages));
        return Ok(Exit::Done);
    }
    if packages.is_empty() {
        out.line("No packages");
        return Ok(Exit::Done);
    }
    let texts = |v: &Value, tell: fn(&Value) -> String| {
        v.as_array()
            .into_iter()
            .flatten()
            .map(tell)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let rows: Vec<Vec<String>> = packages
        .iter()
        .map(|p| {
            let mut row = vec![
                text(p, "name"),
                /* An engine tells more of each version */
                texts(&p["versions"], |v| {
                    v.as_str().map_or_else(|| text(v, "version"), str::to_owned)
                }),
            ];
            if let Some(updates) = updates {
                let its = updates.iter().find(|u| u["name"] == p["name"]);
                row.push(its.map(|u| text(u, "version")).unwrap_or_default());
            }
            /* Those that take a component of it too, where they are told */
            let users = if p["usedBy"].is_array() {
                "usedBy"
            } else {
                "workers"
            };
            row.push(texts(&p[users], |w| {
                let name = text(w, "name");
                let name = if name.is_empty() { text(w, "id") } else { name };
                format!("{name} {}", text(w, "version")).trim().to_owned()
            }));
            row
        })
        .collect();
    if updates.is_some() {
        out.table(&["PACKAGE", "VERSIONS", "UPDATE", "WORKERS"], &rows);
    } else {
        out.table(&["PACKAGE", "VERSIONS", "WORKERS"], &rows);
    }
    Ok(Exit::Done)
}

/// `name`, `@org/name`, `@org/name@^2`
pub fn wanted(spec: &str) -> Value {
    match spec.rfind('@').filter(|at| *at > 0) {
        Some(at) if at + 1 < spec.len() => json!({ "name": spec[..at], "range": spec[at + 1..] }),
        Some(at) => json!({ "name": spec[..at] }),
        None => json!({ "name": spec }),
    }
}

/// What it would bring, as `{ name, range }` or as the place takes it
pub fn plan(out: &Out, place: &Place, what: &Value) -> Result<Exit> {
    /* Installs nothing, though it is a POST */
    let answer = place
        .api
        .call(Does::Read, Method::POST, &place.plan, &[], Some(what))?;
    let items = list_of(answer)?;
    if out.json {
        out.json(&Value::Array(items));
        return Ok(Exit::Done);
    }
    if items.is_empty() {
        out.line("Nothing to download");
        return Ok(Exit::Done);
    }
    let rows: Vec<Vec<String>> = items
        .iter()
        .map(|p| vec![text(p, "name"), text(p, "version"), size(&p["size"])])
        .collect();
    out.table(&["PACKAGE", "VERSION", "SIZE"], &rows);
    Ok(Exit::Done)
}

fn size(bytes: &Value) -> String {
    match bytes.as_f64() {
        None => String::new(),
        Some(b) if b < 1024.0 * 1024.0 => format!("{:.0} KB", (b / 1024.0).ceil()),
        Some(b) => format!("{:.1} MB", b / 1024.0 / 1024.0),
    }
}

pub fn install(out: &Out, place: &Place, what: &Value, no_wait: bool) -> Result<Exit> {
    let job = place
        .api
        .call(Does::Change, Method::POST, &place.install, &[], Some(what))?;
    if no_wait {
        if out.json {
            out.json(&job);
        } else {
            out.line(&format!("Installing: {}", text(&job, "id")));
        }
        return Ok(Exit::Done);
    }
    let job = follow(out, place, job)?;
    if out.json {
        out.json(&job);
    }
    if !has_ended(&job) {
        out.note("Not waited for any longer, it goes on");
        return Ok(Exit::Done);
    }
    if text(&job, "state") == "failed" {
        let why = text(&job, "error");
        let mut failure = Failure::failed(if why.is_empty() {
            "The install failed: see the host's log".into()
        } else {
            format!("The install failed: {why}")
        });
        failure.code = Some(text(&job, "code")).filter(|c| !c.is_empty());
        return Err(failure);
    }
    if job["items"].as_array().is_some_and(Vec::is_empty) {
        out.tell(
            "Nothing to install: it is there already. A newer one is asked for by its version",
        );
        return Ok(Exit::Done);
    }
    out.tell(if what["restartWorkers"] == true {
        "Installed. The workers it updates restart now, those that run"
    } else {
        "Installed. The workers running take it as they are restarted"
    });
    Ok(Exit::Done)
}

fn has_ended(job: &Value) -> bool {
    matches!(text(job, "state").as_str(), "installed" | "failed")
}

/// Its steps, told as they change, until it ends or is not waited for
fn follow(out: &Out, place: &Place, mut job: Value) -> Result<Value> {
    let path = format!("{}{}", place.job, encode(&text(&job, "id")));
    let mut told: HashMap<String, String> = HashMap::new();
    let mut heard = Instant::now();
    let mut asks = 0;
    loop {
        for item in job["items"].as_array().into_iter().flatten() {
            let name = format!("{}@{}", text(item, "name"), text(item, "version"));
            let state = text(item, "state");
            if told.get(&name) != Some(&state) {
                out.tell_state(&name, &state);
                told.insert(name, state);
            }
        }
        if has_ended(&job) || !(place.rest)(Duration::from_secs(if asks < 10 { 1 } else { 2 })) {
            return Ok(job);
        }
        asks += 1;
        match place.api.get(&path) {
            Ok(now) => {
                job = now;
                heard = Instant::now();
            }
            Err(e) if e.is_passing() && heard.elapsed() < paced(AWAY) => {}
            Err(e) => {
                let mut failure = Failure::new(
                    Exit::Unknown,
                    format!(
                        "The install was begun, how it ended is not known: {}. See `package list`",
                        e.message.trim_end_matches('.')
                    ),
                );
                failure.code = e.code;
                failure.status = e.status;
                return Err(failure);
            }
        }
    }
}

/// A version is told apart, and never taken for a part of the name
pub fn is_name(name: &str) -> Result<()> {
    if name.rfind('@').is_some_and(|at| at > 0) {
        return Err(Failure::usage(
            "The package's name alone; --version tells which of it",
        ));
    }
    Ok(())
}

pub fn remove(out: &Out, place: &Place, args: &RemoveArgs) -> Result<Exit> {
    let (name, versions) = (&args.package, &args.version);
    is_name(name)?;
    let what = if versions.is_empty() {
        format!("{name}, all its versions")
    } else {
        format!("{name} {}", versions.join(", "))
    };
    if !(place.confirm)(&format!("Remove {what} from {}?", place.name))? {
        return Ok(Exit::Failed);
    }
    let mut body = json!({ "name": name });
    if !versions.is_empty() {
        body["versions"] = json!(versions);
    }
    place
        .api
        .call(Does::Change, Method::POST, &place.remove, &[], Some(&body))?;
    if out.json {
        out.json(&json!({ "name": name, "versions": versions, "removed": true }));
    } else {
        out.line(&format!("Removed {what}"));
    }
    Ok(Exit::Done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_a_name_from_its_versions() {
        assert_eq!(wanted("@acme/hl7"), json!({ "name": "@acme/hl7" }));
        assert_eq!(
            wanted("@acme/hl7@^2"),
            json!({ "name": "@acme/hl7", "range": "^2" })
        );
        assert_eq!(
            wanted("hl7@1.0.0"),
            json!({ "name": "hl7", "range": "1.0.0" })
        );
        assert_eq!(wanted("@acme/hl7@"), json!({ "name": "@acme/hl7" }));
    }
}
