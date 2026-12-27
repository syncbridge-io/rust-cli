use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use ureq::http::Method;

use super::{Context, Host};
use crate::api::{Does, encode, list_of};
use crate::cli::PackageAction;
use crate::error::{Exit, Failure, Result};
use crate::output::{Out, text};
use crate::pace::{paced, sleep};

/// How long an install may not be asked for before it is given up
const AWAY: Duration = Duration::from_secs(60);

pub fn run(ctx: &Context, action: Option<PackageAction>) -> Result<Exit> {
    match action {
        None => list(ctx),
        Some(PackageAction::Install {
            package,
            plan: true,
            ..
        }) => plan(ctx, &package),
        Some(PackageAction::Install {
            package, no_wait, ..
        }) => install(ctx, &package, no_wait),
        Some(PackageAction::Remove { package, version }) => remove(ctx, &package, &version),
    }
}

fn list(ctx: &Context) -> Result<Exit> {
    let out = &ctx.out;
    let host = ctx.host()?;
    let packages = host.api.list(&host.path("/packages"), &[])?;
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
            vec![
                text(p, "name"),
                texts(&p["versions"], |v| {
                    v.as_str().unwrap_or_default().to_owned()
                }),
                texts(&p["workers"], |w| {
                    let name = text(w, "name");
                    let name = if name.is_empty() { text(w, "id") } else { name };
                    format!("{name} {}", text(w, "version")).trim().to_owned()
                }),
            ]
        })
        .collect();
    out.table(&["PACKAGE", "VERSIONS", "WORKERS"], &rows);
    Ok(Exit::Done)
}

/// `name`, `@org/name`, `@org/name@^2`
fn wanted(spec: &str) -> Value {
    match spec.rfind('@').filter(|at| *at > 0) {
        Some(at) if at + 1 < spec.len() => json!({ "name": spec[..at], "range": spec[at + 1..] }),
        Some(at) => json!({ "name": spec[..at] }),
        None => json!({ "name": spec }),
    }
}

fn plan(ctx: &Context, spec: &str) -> Result<Exit> {
    let out = &ctx.out;
    let host = ctx.host()?;
    /* Installs nothing, though it is a POST */
    let answer = host.api.call(
        Does::Read,
        Method::POST,
        &host.path("/packages/plan"),
        &[],
        Some(&wanted(spec)),
    )?;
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

fn install(ctx: &Context, spec: &str, no_wait: bool) -> Result<Exit> {
    let out = &ctx.out;
    let host = ctx.host()?;
    let job = host.api.call(
        Does::Change,
        Method::POST,
        &host.path("/packages"),
        &[],
        Some(&wanted(spec)),
    )?;
    if no_wait {
        if out.json {
            out.json(&job);
        } else {
            out.line(&format!("Installing: {}", text(&job, "id")));
        }
        return Ok(Exit::Done);
    }
    let job = follow(out, &host, job)?;
    if out.json {
        out.json(&job);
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
    out.tell("Installed. The workers running take it as they are restarted");
    Ok(Exit::Done)
}

/// Its steps, told as they change, until it ends
fn follow(out: &Out, host: &Host, mut job: Value) -> Result<Value> {
    let path = host.path(&format!("/installs/{}", encode(&text(&job, "id"))));
    let mut told: HashMap<String, String> = HashMap::new();
    let mut heard = Instant::now();
    let mut asks = 0;
    loop {
        for item in job["items"].as_array().into_iter().flatten() {
            let name = format!("{}@{}", text(item, "name"), text(item, "version"));
            let state = text(item, "state");
            if told.get(&name) != Some(&state) {
                out.tell(&format!("{name}: {state}"));
                told.insert(name, state);
            }
        }
        if matches!(text(&job, "state").as_str(), "installed" | "failed") {
            return Ok(job);
        }
        sleep(Duration::from_secs(if asks < 10 { 1 } else { 2 }));
        asks += 1;
        match host.api.get(&path) {
            Ok(now) => {
                job = now;
                heard = Instant::now();
            }
            Err(e) if e.is_passing() && heard.elapsed() < paced(AWAY) => {}
            Err(e) => {
                let mut failure = Failure::new(
                    Exit::Unknown,
                    format!(
                        "The install was begun, how it ended is not known: {}. See sbgate packages",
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

fn remove(ctx: &Context, name: &str, versions: &[String]) -> Result<Exit> {
    let out = &ctx.out;
    if name.rfind('@').is_some_and(|at| at > 0) {
        return Err(Failure::usage(
            "The package's name alone; --version tells which of it",
        ));
    }
    let host = ctx.host()?;
    let what = if versions.is_empty() {
        format!("{name}, all its versions")
    } else {
        format!("{name} {}", versions.join(", "))
    };
    if !out.confirm(&format!("Remove {what} from {}?", host.name))? {
        return Ok(Exit::Failed);
    }
    let mut body = json!({ "name": name });
    if !versions.is_empty() {
        body["versions"] = json!(versions);
    }
    host.api.call(
        Does::Change,
        Method::POST,
        &host.path("/packages/remove"),
        &[],
        Some(&body),
    )?;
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
