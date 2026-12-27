use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use ureq::http::Method;

use super::{Context, Host, listed};
use crate::api::{Does, encode};
use crate::cli::{Control, Which, WorkerAction};
use crate::error::{Exit, Failure, Result};
use crate::output::{Out, text};
use crate::pace::{paced, sleep};

/// How long a start or a stop is waited for
const WAITED: Duration = Duration::from_secs(60);
/// A worker about to start is told as stopped too, no longer than this
const GRACE: Duration = Duration::from_secs(5);
/// With a process: nothing to start
const RUNNING: [&str; 3] = ["starting", "started", "unhealthy"];
/// Waiting for something, with no process: nothing to stop
const WAITING: [&str; 3] = ["invalid", "needs-config", "needs-init"];

pub fn run(ctx: &Context, action: Option<WorkerAction>) -> Result<Exit> {
    match action {
        None => list(ctx),
        Some(WorkerAction::Show { worker }) => show(ctx, &worker),
        Some(WorkerAction::Start(which)) => control(ctx, Control::Start, which),
        Some(WorkerAction::Stop(which)) => control(ctx, Control::Stop, which),
        Some(WorkerAction::Restart(which)) => control(ctx, Control::Restart, which),
        Some(WorkerAction::Create { profile }) => create(ctx, &profile),
        Some(WorkerAction::Profile { worker, set: None }) => profile(ctx, &worker),
        Some(WorkerAction::Profile {
            worker,
            set: Some(file),
        }) => configure(ctx, &worker, &file),
        Some(WorkerAction::Delete { worker }) => delete(ctx, &worker),
    }
}

fn all(host: &Host) -> Result<Vec<Value>> {
    host.api.list(&host.path("/workers"), &[])
}

pub fn path_of(host: &Host, worker: &Value, sub: &str) -> String {
    host.path(&format!("/workers/{}{sub}", encode(&text(worker, "id"))))
}

/// The name a person knows it by, its id if it has none
pub fn name_of(worker: &Value) -> String {
    let name = text(worker, "displayName");
    if name.is_empty() {
        text(worker, "id")
    } else {
        name
    }
}

/// By its id, or by a name no other worker has
pub fn find(workers: &[Value], said: &str) -> Result<Value> {
    if let Some(w) = workers.iter().find(|w| text(w, "id") == said) {
        return Ok(w.clone());
    }
    let named: Vec<_> = workers
        .iter()
        .filter(|w| text(w, "displayName").to_lowercase() == said.to_lowercase())
        .collect();
    match named[..] {
        [w] => Ok(w.clone()),
        [] => Err(Failure::failed(format!(
            "No worker \"{said}\" (sbgate workers lists them)"
        ))),
        _ => Err(Failure::usage(format!(
            "{} workers are named \"{said}\". Give one's id:{}",
            named.len(),
            listed(&named, |w| format!(
                "{}  {}",
                text(w, "id"),
                text(w, "appUri")
            ))
        ))),
    }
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
    let out = &ctx.out;
    let host = ctx.host()?;
    let found = find_on(&host, said)?;
    let w = host.api.get(&path_of(&host, &found, ""))?;
    if out.json {
        out.json(&w);
        return Ok(Exit::Done);
    }
    let when = |field: &str, words: &str| {
        if w[field] == true {
            words.to_owned()
        } else {
            String::new()
        }
    };
    out.fields(&[
        ("Id", text(&w, "id")),
        ("Name", text(&w, "displayName")),
        (
            "App",
            format!("{} {}", text(&w, "appUri"), text(&w, "version"))
                .trim()
                .to_owned(),
        ),
        ("State", text(&w, "status")),
        ("Problem", problem_of(&w)),
        ("Started", out.time(&w["startTime"])),
        ("About", text(&w, "description")),
        ("Group", text(&w, "group")),
        (
            "Autostart",
            match w["autostart"].as_bool() {
                Some(true) => "yes".into(),
                Some(false) => "no".into(),
                None => String::new(),
            },
        ),
        ("Log level", text(&w, "logLevel")),
        ("Update", when("updateAvailable", "available")),
        (
            "Restart",
            if w["restartPending"] == true {
                "needed for a change".into()
            } else {
                when("updatePending", "needed for newer packages")
            },
        ),
    ]);
    components(out, &w, 1);
    Ok(Exit::Done)
}

fn components(out: &Out, of: &Value, depth: usize) {
    for c in of["components"].as_array().into_iter().flatten() {
        let problem = problem_of(c);
        let problem = if problem.is_empty() {
            problem
        } else {
            format!(" - {problem}")
        };
        out.line(&format!(
            "{}{}: {}{problem}",
            "  ".repeat(depth),
            text(c, "key"),
            text(c, "status"),
        ));
        components(out, c, depth + 1);
    }
}

/// What its status says beside the state's own name
fn problem_of(w: &Value) -> String {
    let message = text(w, "statusMessage");
    if message.eq_ignore_ascii_case(&text(w, "status")) {
        String::new()
    } else {
        message
    }
}

/* ------------------------- start, stop, restart ------------------------- */

/// A worker asked to start, stop or restart, until it has
struct Watch {
    id: String,
    name: String,
    action: Control,
    /// When it had started before a restart
    started_before: String,
    /// It was seen on its way since
    moved: bool,
    /// Since when it is told as one that does not run
    resting: Option<Instant>,
    asked: Instant,
    last: Value,
}

enum Verdict {
    Wait,
    Done,
    Failed(String),
}

impl Watch {
    /// What a worker's state, asked for after the request, tells of it
    fn judge(&mut self, now: &Value) -> Verdict {
        self.last = now.clone();
        let status = text(now, "status");
        let status = status.as_str();
        if self.action == Control::Stop {
            return if status == "stopped" || WAITING.contains(&status) {
                Verdict::Done
            } else {
                Verdict::Wait
            };
        }
        let rests = status == "stopped" || WAITING.contains(&status);
        if !rests {
            self.resting = None;
        }
        match status {
            "started" => {
                let started = text(now, "startTime");
                let anew = self.action == Control::Start
                    || self.started_before.is_empty()
                    || started != self.started_before;
                if anew { Verdict::Done } else { Verdict::Wait }
            }
            /* It may get well by itself: told once the time is over */
            "unhealthy" => Verdict::Wait,
            /* Told so between a stop and a start, and until a start is seen */
            _ if rests => {
                let since = *self.resting.get_or_insert_with(Instant::now);
                let over =
                    self.moved && self.action == Control::Start || since.elapsed() > paced(GRACE);
                if over {
                    Verdict::Failed(state_told(now))
                } else {
                    Verdict::Wait
                }
            }
            _ => {
                self.moved |= status != "stopping";
                Verdict::Wait
            }
        }
    }

    /// The time is over
    fn late(&self) -> Failure {
        let doing = match self.action {
            Control::Start => "started",
            Control::Stop => "stopped",
            Control::Restart => "restarted",
        };
        Failure::failed(format!(
            "{}: not {doing} in {} s, it is {}",
            self.name,
            WAITED.as_secs(),
            state_told(&self.last)
        ))
    }
}

/// `unhealthy: Waiting for permission`
fn state_told(w: &Value) -> String {
    let problem = problem_of(w);
    let status = text(w, "status");
    if problem.is_empty() {
        status
    } else {
        format!("{status}: {problem}")
    }
}

fn control(ctx: &Context, action: Control, which: Which) -> Result<Exit> {
    let out = &ctx.out;
    let host = ctx.host()?;
    let workers = all(&host)?;
    let chosen = if which.all {
        let these: Vec<Value> = workers
            .into_iter()
            .filter(|w| {
                let status = text(w, "status");
                let runs = RUNNING.contains(&status.as_str()) || status == "initializing";
                /* One that waits for its configuration would not start */
                if action == Control::Start {
                    status == "stopped"
                } else {
                    runs
                }
            })
            .collect();
        let ask = match action {
            Control::Start => None,
            Control::Stop => Some("Stop"),
            Control::Restart => Some("Restart"),
        };
        if let Some(ask) = ask.filter(|_| !these.is_empty())
            && !out.confirm(&format!("{ask} {} on {}?", counted(these.len()), host.name))?
        {
            return Ok(Exit::Failed);
        }
        these
    } else {
        /* All found before any is touched */
        let mut seen = HashSet::new();
        let mut these = vec![];
        for said in &which.names {
            let w = find(&workers, said)?;
            if seen.insert(text(&w, "id")) {
                these.push(w);
            }
        }
        these
    };
    if chosen.is_empty() {
        out.tell("No worker to do it for");
    }
    let (exit, last) = begin_and_watch(out, &host, action, &chosen, which.no_wait);
    if out.json {
        out.json(&Value::Array(last));
    }
    Ok(exit)
}

fn counted(n: usize) -> String {
    if n == 1 {
        "1 worker".into()
    } else {
        format!("{n} workers")
    }
}

/// The exit code, the worst of theirs; and each as it was seen last
fn begin_and_watch(
    out: &Out,
    host: &Host,
    action: Control,
    chosen: &[Value],
    no_wait: bool,
) -> (Exit, Vec<Value>) {
    let mut exit = Exit::Done;
    let mut ended: Vec<Value> = vec![];
    let mut watched: Vec<Watch> = vec![];
    let mut fail = |failure: Failure| {
        exit = exit.max(failure.exit);
        out.failure(&failure);
    };
    let (word, doing, done) = match action {
        Control::Start => ("start", "starting", "started"),
        Control::Stop => ("stop", "stopping", "stopped"),
        Control::Restart => ("restart", "restarting", "restarted"),
    };
    for w in chosen {
        let name = name_of(w);
        let was = text(w, "status");
        let path = path_of(host, w, &format!("/{word}"));
        let asked = host.api.call(Does::Change, Method::POST, &path, &[], None);
        let now = match asked {
            Ok(now) => now,
            Err(mut e) => {
                e.message = format!("{name}: {}", e.message);
                fail(e);
                continue;
            }
        };
        /* Left as they are by the server: nothing to wait for */
        if action == Control::Start && was == "unhealthy" && text(&now, "status") == was {
            fail(Failure::failed(format!(
                "{name}: running already, {}. A restart may help",
                state_told(&now)
            )));
            ended.push(now);
            continue;
        }
        if no_wait {
            out.tell(&format!("{name}: {doing}"));
            ended.push(now);
            continue;
        }
        let mut watch = Watch {
            id: text(w, "id"),
            name,
            action,
            started_before: if RUNNING.contains(&was.as_str()) {
                text(w, "startTime")
            } else {
                String::new()
            },
            moved: false,
            resting: None,
            asked: Instant::now(),
            last: now.clone(),
        };
        match watch.judge(&now) {
            Verdict::Done => {
                out.tell(&format!("{}: {done}", watch.name));
                ended.push(now);
            }
            /* The very answer to the request tells no failure yet */
            _ => watched.push(watch),
        }
    }
    let mut asks = 0;
    while !watched.is_empty() {
        sleep(Duration::from_secs(if asks < 10 { 1 } else { 2 }));
        asks += 1;
        let (states, trouble) = match look(host, &watched) {
            Ok(states) => (states, None),
            Err(e) if e.is_passing() => (vec![], Some(e)),
            Err(e) => {
                /* The changes were taken: how they ended is what is not known */
                fail(Failure::new(
                    Exit::Unknown,
                    format!(
                        "{}: asked to {word}, how it ended is not known: {}",
                        names(&watched),
                        e.message
                    ),
                ));
                ended.extend(watched.drain(..).map(|w| w.last));
                break;
            }
        };
        watched.retain_mut(|watch| {
            let now = states.iter().find(|w| text(w, "id") == watch.id);
            let verdict = now.map_or(Verdict::Wait, |now| watch.judge(now));
            match verdict {
                Verdict::Done => out.tell(&format!("{}: {done}", watch.name)),
                Verdict::Failed(state) => fail(Failure::failed(format!(
                    "{}: not {done}, it is {state}",
                    watch.name
                ))),
                Verdict::Wait if watch.asked.elapsed() > paced(WAITED) => match &trouble {
                    Some(e) => fail(Failure::new(
                        Exit::Unknown,
                        format!(
                            "{}: asked to {word}, how it ended is not known: {}",
                            watch.name, e.message
                        ),
                    )),
                    None => fail(watch.late()),
                },
                Verdict::Wait => return true,
            }
            ended.push(watch.last.clone());
            false
        });
    }
    (exit, ended)
}

fn names(watched: &[Watch]) -> String {
    watched
        .iter()
        .map(|w| w.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// One request a time, however many are watched
fn look(host: &Host, watched: &[Watch]) -> Result<Vec<Value>> {
    if let [one] = watched {
        let path = host.path(&format!("/workers/{}", encode(&one.id)));
        return Ok(vec![host.api.get(&path)?]);
    }
    all(host)
}

/* ----------------------------- configuration ---------------------------- */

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
    issues(out, &made);
    Ok(Exit::Done)
}

fn profile(ctx: &Context, said: &str) -> Result<Exit> {
    let out = &ctx.out;
    let host = ctx.host()?;
    let w = find_on(&host, said)?;
    let told = host.api.get(&path_of(&host, &w, "/profile"))?;
    let whole = told["profile"].is_object();
    if whole || out.json {
        out.json(&told);
    }
    if !whole {
        out.note(&format!(
            "The configuration of {} is not told:",
            name_of(&w)
        ));
        issues(out, &told);
        return Ok(Exit::Failed);
    }
    if !told["revision"].is_string() {
        out.note("It has no revision, SyncBridge on the host is too old for it: it cannot be changed from here");
    }
    Ok(Exit::Done)
}

fn configure(ctx: &Context, said: &str, file: &Path) -> Result<Exit> {
    let out = &ctx.out;
    let (profile, revision) = configuration(file)?;
    let Some(revision) = revision else {
        return Err(Failure::usage(format!(
            "{} has no revision, so a change made meanwhile could be lost. Change what \
             `sbgate workers profile {said}` prints: {{ \"revision\", \"profile\" }}",
            file.display()
        )));
    };
    let host = ctx.host()?;
    let w = find_on(&host, said)?;
    let path = path_of(&host, &w, "/profile");
    let query = [("revision", revision)];
    let answer = host.api.call(
        Does::Change,
        Method::PUT,
        &path,
        &query,
        Some(&Value::Object(profile)),
    );
    let told = answer.map_err(|mut e| {
        if e.code.as_deref() == Some("PROFILE_CHANGED") {
            e.message = format!(
                "{}. Nothing was changed: read it again with `sbgate workers profile {said}`",
                e.message.trim_end_matches('.')
            );
        }
        e
    })?;
    if out.json {
        out.json(&told);
        return Ok(Exit::Done);
    }
    out.line(&format!("{}: configuration changed", name_of(&w)));
    issues(out, &told);
    /* Changed already: not told if it cannot be asked */
    if let Ok(now) = host.api.get(&path_of(&host, &w, ""))
        && now["restartPending"] == true
    {
        out.line("Part of it waits for a restart");
    }
    Ok(Exit::Done)
}

fn issues(out: &Out, answer: &Value) {
    for issue in answer["issues"].as_array().into_iter().flatten() {
        let place = text(issue, "location");
        let place = if place.is_empty() {
            place
        } else {
            format!(" (/{place})")
        };
        out.note(&format!("  {}{place}", text(issue, "message")));
    }
}

/// A file's configuration, and its revision if it tells one: as `workers
/// profile` prints it, or the configuration alone
fn configuration(file: &Path) -> Result<(Map<String, Value>, Option<String>)> {
    let shown = file.display();
    let data = fs::read(file).map_err(|e| Failure::failed(format!("{shown}: {e}")))?;
    /* Editors on Windows may begin it with a mark */
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data);
    let value: Value = serde_json::from_slice(data)
        .map_err(|e| Failure::failed(format!("{shown} is not JSON: {e}")))?;
    let Value::Object(mut fields) = value else {
        return Err(Failure::failed(format!("{shown} is no configuration")));
    };
    let (profile, revision) = match fields.remove("profile") {
        Some(Value::Object(profile)) if !fields.contains_key("appUri") => {
            let revision = fields
                .get("revision")
                .and_then(Value::as_str)
                .map(str::to_owned);
            (profile, revision)
        }
        _ => (fields, None),
    };
    if !profile.get("appUri").is_some_and(Value::is_string) {
        return Err(Failure::failed(format!(
            "{shown} is no configuration: it tells no appUri"
        )));
    }
    Ok((profile, revision))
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
