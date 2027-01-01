use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use ureq::http::Method;

use crate::api::{Api, Does, encode, list_of};
use crate::args::RemoveArgs;
use crate::columns::{Column, Need, Now, table};
use crate::error::{Exit, Failure, Result};
use crate::look::{Look, Row};
use crate::narrow::{PackagesLike, users_of};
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

/// With the updates there are for them, where that is known, in so wide a
/// terminal
pub fn list(
    out: &Out,
    place: &Place,
    like: &PackagesLike,
    updates: Option<&[Value]>,
    width: Option<usize>,
) -> Result<Exit> {
    let packages = place.api.list(&place.list, &[])?;
    let all = packages.len();
    let packages = like.of(out, packages);
    if out.json {
        out.json(&Value::Array(packages));
        return Ok(Exit::Done);
    }
    if packages.is_empty() {
        if all == 0 {
            out.line("No packages");
        }
        return Ok(Exit::Done);
    }
    for row in told(&packages, updates.unwrap_or_default(), width) {
        out.row(&row);
    }
    /* Of some alone it was told how many */
    if packages.len() == all {
        out.note_row(&Row::of(how_many(&packages, updates), Look::Dim));
    }
    Ok(Exit::Done)
}

fn counted(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn update_of(package: &Value, updates: &[Value]) -> String {
    let its = updates.iter().find(|u| u["name"] == package["name"]);
    its.map(|u| text(u, "version")).unwrap_or_default()
}

fn how_many(packages: &[Value], updates: Option<&[Value]>) -> String {
    let all = counted(packages.len(), "package");
    let Some(updates) = updates else {
        return all;
    };
    let newer = packages
        .iter()
        .filter(|p| !update_of(p, updates).is_empty());
    match newer.count() {
        0 => format!("{all}, no updates"),
        1 => format!("{all}, 1 has an update"),
        n => format!("{all}, {n} have an update"),
    }
}

/// An engine tells more of each version than Console, which tells its number
fn version_of(version: &Value) -> String {
    let number = version.as_str().map(str::to_owned);
    number.unwrap_or_else(|| text(version, "version"))
}

/// The newest version, how many are older, who uses it. The versions and the
/// workers by name are its own command's to tell
fn told(packages: &[Value], updates: &[Value], width: Option<usize>) -> Vec<Row> {
    let all = |of: &dyn Fn(&Value) -> String| packages.iter().map(of).collect::<Vec<_>>();
    let versions = |p: &Value| p["versions"].as_array().map_or(0, Vec::len);
    let users = |p: &Value| users_of(p).as_array().map_or(0, Vec::len);
    /* Without `usedBy` those alone are known that run an app of it: another may
    well use it */
    let knows = packages.iter().all(|p| p["usedBy"].is_array());
    let unused: Vec<bool> = packages.iter().map(|p| knows && users(p) == 0).collect();
    let columns = vec![
        Column::new("PACKAGE", Need::Always, all(&|p| text(p, "name")))
            .name()
            .dimmed(&unused),
        /* The newest is the first */
        Column::new(
            "VERSION",
            Need::Always,
            all(&|p| version_of(&p["versions"][0])),
        )
        .dimmed(&unused),
        Column::new(
            "UPDATE",
            Need::More(1),
            all(&|p| match update_of(p, updates) {
                newer if newer.is_empty() => newer,
                newer => format!("↑ {newer}"),
            }),
        )
        .looks(|_| Look::Info),
        Column::new(
            "OLDER",
            Need::Less(2),
            all(&|p| match versions(p) {
                0 | 1 => String::new(),
                n => format!("+{}", n - 1),
            }),
        )
        .number()
        .looks(|_| Look::Dim),
        Column::new(
            "KIND",
            Need::Less(1),
            all(&|p| if p["own"] == true { "own" } else { "" }.to_owned()),
        )
        .looks(|_| Look::Dim),
        Column::new(
            if knows { "USED BY" } else { "RUN BY" },
            Need::More(2),
            all(&|p| match users(p) {
                0 if knows => "-".to_owned(),
                0 => String::new(),
                n => counted(n, "worker"),
            }),
        )
        .dimmed(&unused),
    ];
    table(
        columns,
        "NOTE",
        packages.iter().map(note_of).collect(),
        width,
    )
}

/// What did not load, and the workers that run an older version than the
/// newest there
fn note_of(package: &Value) -> Now {
    let versions = package["versions"].as_array().into_iter().flatten();
    let mut notes = vec![];
    for v in versions {
        let errors = v["errors"].as_array().into_iter().flatten();
        let errors: Vec<_> = errors.filter_map(Value::as_str).collect();
        if !errors.is_empty() {
            notes.push(format!("{}: {}", version_of(v), errors.join("; ")));
        }
    }
    let is_wrong = !notes.is_empty();
    let newest = version_of(&package["versions"][0]);
    let mut older: Vec<(String, usize)> = vec![];
    for worker in package["workers"].as_array().into_iter().flatten() {
        let its = text(worker, "version");
        if its.is_empty() || its == newest {
            continue;
        }
        match older.iter_mut().find(|(version, _)| *version == its) {
            Some((_, n)) => *n += 1,
            None => older.push((its, 1)),
        }
    }
    let older = older.iter();
    notes.extend(older.map(|(version, n)| format!("{} on {version}", counted(*n, "worker"))));
    let notes = notes.join(" · ");
    if is_wrong {
        Now::Wrong(notes)
    } else {
        Now::Warns(notes)
    }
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

    fn plain(rows: &[Row]) -> Vec<String> {
        rows.iter().map(Row::plain).collect()
    }

    fn installed() -> Vec<Value> {
        let router =
            |id: &str, version: &str| json!({ "id": id, "name": "Long name", "version": version });
        vec![
            json!({ "name": "@acme/hl7",
                "versions": [{ "version": "2.3.0" }, { "version": "2.1.1" }, { "version": "2.0.0" }],
                "workers": [router("a1", "2.1.1"), router("b2", "2.3.0")],
                "usedBy": [{ "id": "a1" }, { "id": "b2" }, { "id": "c3" }] }),
            json!({ "name": "@acme/beds", "workers": [], "usedBy": [],
                "versions": [{ "version": "1.0.0", "errors": ["no entry"] }] }),
            json!({ "name": "@syncbridge/builtins", "own": true, "workers": [],
                "usedBy": [{ "id": "a1" }], "versions": [{ "version": "2.6.1", "errors": [] }] }),
        ]
    }

    #[test]
    fn tells_a_package_on_one_row() {
        let updates = [json!({ "name": "@acme/hl7", "version": "2.4.0" })];
        let rows = told(&installed(), &updates, Some(100));
        assert_eq!(
            plain(&rows),
            [
                "PACKAGE               VERSION  UPDATE   OLDER  KIND  USED BY    NOTE",
                "@acme/hl7             2.3.0    ↑ 2.4.0     +2        3 workers  1 worker on 2.1.1",
                "@acme/beds            1.0.0                          -          1.0.0: no entry",
                "@syncbridge/builtins  2.6.1                    own   1 worker",
            ]
        );
        assert_eq!(rows[2].0[0].1, Look::Dim, "no worker uses it");
        assert_eq!(rows[1].0.last().unwrap().1, Look::Warning);
        assert_eq!(rows[2].0.last().unwrap().1, Look::Error);
        assert_eq!(
            how_many(&installed(), Some(&updates)),
            "3 packages, 1 has an update"
        );
        assert_eq!(how_many(&installed(), Some(&[])), "3 packages, no updates");
        assert_eq!(how_many(&installed()[..1], None), "1 package");
    }

    #[test]
    fn leaves_out_columns_in_a_narrow_terminal() {
        /* What is wrong is told all the same, under its row */
        assert_eq!(
            plain(&told(&installed(), &[], Some(48))),
            [
                "PACKAGE               VERSION  KIND  USED BY",
                "@acme/hl7             2.3.0          3 workers",
                "  1 worker on 2.1.1",
                "@acme/beds            1.0.0          -",
                "  1.0.0: no entry",
                "@syncbridge/builtins  2.6.1    own   1 worker",
                "No room for OLDER",
            ]
        );
        for width in [30, 40, 60, 80] {
            for row in plain(&told(&installed(), &[], Some(width))) {
                assert!(row.chars().count() <= width, "{width}: {row}");
            }
        }
    }

    #[test]
    fn tells_what_console_knows() {
        let packages = [
            json!({ "name": "@acme/hl7", "versions": ["2.3.0", "2.1.1"],
                "workers": [{ "id": "a1", "name": "router", "version": "2.1.1" }] }),
            json!({ "name": "@acme/base", "versions": ["1.0.0"], "workers": [] }),
        ];
        let rows = told(&packages, &[], None);
        assert_eq!(
            plain(&rows),
            [
                "PACKAGE     VERSION  OLDER  RUN BY    NOTE",
                "@acme/hl7   2.3.0       +1  1 worker  1 worker on 2.1.1",
                "@acme/base  1.0.0",
            ]
        );
        assert_eq!(rows[2].0[0].1, Look::Plain, "a worker may use it");
    }
}
