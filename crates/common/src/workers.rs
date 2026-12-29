use std::collections::HashSet;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::args::{Control, Which};
use crate::error::{Exit, Failure, Result};
use crate::files::listed;
use crate::look::{Look, Row};
use crate::output::{Out, text};
use crate::pace::{paced, sleep};
use crate::time::is_same;

/// How long a start or a stop is waited for
const WAITED: Duration = Duration::from_secs(60);

/// A worker about to start is told as stopped too, no longer than this
const GRACE: Duration = Duration::from_secs(5);

/// With a process: nothing to start
pub const RUNNING: [&str; 3] = ["starting", "started", "unhealthy"];

/// Waiting for something, with no process: nothing to stop
const WAITING: [&str; 3] = ["invalid", "needs-config", "needs-init"];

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
            "No worker \"{said}\" (`worker list` tells them)"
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

/// One worker: its state, its components
pub fn tell(out: &Out, w: &Value) {
    if out.json {
        out.json(w);
        return;
    }
    let when = |field: &str, words: &str| {
        if w[field] == true {
            words.to_owned()
        } else {
            String::new()
        }
    };
    out.fields(&[
        ("Id", text(w, "id")),
        ("Name", text(w, "displayName")),
        (
            "App",
            format!("{} {}", text(w, "appUri"), text(w, "version"))
                .trim()
                .to_owned(),
        ),
        ("State", text(w, "status")),
        ("Problem", problem_of(w)),
        ("Started", out.time(&w["startTime"])),
        ("About", text(w, "description")),
        ("Group", text(w, "group")),
        (
            "Autostart",
            match w["autostart"].as_bool() {
                Some(true) => "yes".into(),
                Some(false) => "no".into(),
                None => String::new(),
            },
        ),
        ("Log level", text(w, "logLevel")),
        ("Limits", limits_of(w)),
        (
            "Update",
            match w["updateCount"].as_u64() {
                Some(n) if n > 0 && w["updateAvailable"] == true => format!("available ({n})"),
                _ => when("updateAvailable", "available"),
            },
        ),
        ("Held back", text(&w["heldBack"], "reason")),
        (
            "Waits",
            match text(&w["migrationPending"], "version") {
                v if v.is_empty() => v,
                v => format!("for its configuration to be carried to {v}"),
            },
        ),
        (
            "Runs with",
            match text(w, "otherEngineVersion") {
                v if v.is_empty() => v,
                v => format!("SyncBridge {v}, until it is restarted"),
            },
        ),
        (
            "Restart",
            if w["restartPending"] == true {
                "needed for a change".into()
            } else {
                when("updatePending", "needed for newer packages")
            },
        ),
    ]);
    components(out, w, 1);
}

/// Its priority and limits, where they were changed outside SyncBridge: an
/// engine alone tells
pub fn limits_of(w: &Value) -> String {
    let now = &w["resources"];
    let changed = now["limitsChanged"].as_array().into_iter().flatten();
    let mut changed: Vec<_> = changed.filter_map(Value::as_str).collect();
    if now["niceNow"].is_number() {
        changed.insert(0, "priority");
    }
    if changed.is_empty() {
        return String::new();
    }
    let when = if now["niceAtRestart"] == true {
        "; its priority is given back at its next start"
    } else {
        ""
    };
    format!("changed outside SyncBridge: {}{when}", changed.join(", "))
}

fn components(out: &Out, of: &Value, depth: usize) {
    /* A list with their keys, or an engine's own, by key */
    let each: Vec<(String, &Value)> = match &of["components"] {
        Value::Array(list) => list.iter().map(|c| (text(c, "key"), c)).collect(),
        Value::Object(map) => map.iter().map(|(key, c)| (key.clone(), c)).collect(),
        _ => vec![],
    };
    for (key, c) in each {
        let problem = problem_of(c);
        let problem = if problem.is_empty() {
            problem
        } else {
            format!(" - {problem}")
        };
        let status = text(c, "status");
        out.row(
            &Row::of(format!("{}{key}: ", "  ".repeat(depth)), Look::Plain)
                .and(&status, Look::of_state(&status))
                .lines(problem, Look::Plain),
        );
        components(out, c, depth + 1);
    }
}

/// What its status says beside the state's own name
pub fn problem_of(w: &Value) -> String {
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
                    || !is_same(&started, &self.started_before);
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
                /* Its packages installed first, it is told as stopped before
                 * it starts */
                self.moved |= status != "stopping" && status != "initializing";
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
pub fn state_told(w: &Value) -> String {
    let problem = problem_of(w);
    let status = text(w, "status");
    if problem.is_empty() {
        status
    } else {
        format!("{status}: {problem}")
    }
}

/// How a host's workers are asked to start and to stop, and looked at
pub trait Reach {
    /// `start`, `stop` or `restart`: the worker as it is then
    fn ask(&self, worker: &Value, word: &str) -> Result<Value>;

    /// One request a time, however many are watched
    fn look(&self, ids: &[&str]) -> Result<Vec<Value>>;

    /// Waits a while; false when no one waits any longer
    fn rest(&self, time: Duration) -> bool {
        sleep(time);
        true
    }
}

/// Those a command is for; none when it was asked, and not wanted
pub fn chosen(
    out: &Out,
    workers: Vec<Value>,
    action: Control,
    which: &Which,
    host: &str,
    confirm: &dyn Fn(&str) -> Result<bool>,
) -> Result<Option<Vec<Value>>> {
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
            && !confirm(&format!("{ask} {} on {}?", counted(these.len()), host))?
        {
            return Ok(None);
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
    Ok(Some(chosen))
}

fn counted(n: usize) -> String {
    if n == 1 {
        "1 worker".into()
    } else {
        format!("{n} workers")
    }
}

/// The exit code, the worst of theirs; and each as it was seen last
pub fn begin_and_watch(
    out: &Out,
    host: &impl Reach,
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
        let now = match host.ask(w, word) {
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
            out.tell_state(&name, doing);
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
                out.tell_state(&watch.name, done);
                ended.push(now);
            }
            /* The very answer to the request tells no failure yet */
            _ => watched.push(watch),
        }
    }
    let mut asks = 0;
    while !watched.is_empty() {
        if !host.rest(Duration::from_secs(if asks < 10 { 1 } else { 2 })) {
            out.note(&format!(
                "{}: not waited for any longer, it goes on",
                names(&watched)
            ));
            ended.extend(watched.drain(..).map(|w| w.last));
            break;
        }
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
                Verdict::Done => out.tell_state(&watch.name, done),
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

fn look(host: &impl Reach, watched: &[Watch]) -> Result<Vec<Value>> {
    host.look(&watched.iter().map(|w| w.id.as_str()).collect::<Vec<_>>())
}
