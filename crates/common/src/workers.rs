use std::collections::{BTreeSet, HashSet};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use serde_json::Value;

use crate::args::{Control, Which};
use crate::columns::{Column, Need, Now, table};
use crate::error::{Exit, Failure, Result};
use crate::files::listed;
use crate::ids;
use crate::look::{Look, Row};
use crate::output::{Out, size, text};
use crate::pace::{paced, sleep};
use crate::time::{is_same, lasted};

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

/// By its id, by a name no other worker has, or by the beginning of its id that
/// no other's has. A whole name goes before a part of an id: it goes on telling
/// its worker, whatever ids others are given
pub fn find(workers: &[Value], said: &str) -> Result<Value> {
    if let Some(w) = workers.iter().find(|w| text(w, "id") == said) {
        return Ok(w.clone());
    }
    let those = |fits: &dyn Fn(&Value) -> bool| -> Vec<&Value> {
        workers.iter().filter(|w| fits(w)).collect()
    };
    let named = those(&|w| text(w, "displayName").to_lowercase() == said.to_lowercase());
    let (fit, told) = if named.is_empty() {
        let begun = those(&|w| ids::begins(&text(w, "id"), said));
        (begun, "workers have an id that begins with")
    } else {
        (named, "workers are named")
    };
    match fit[..] {
        [w] => Ok(w.clone()),
        [] => Err(Failure::failed(format!(
            "No worker \"{said}\" (`workers list` tells them){}",
            ids::meant(workers.iter().map(|w| text(w, "displayName")), said)
        ))),
        _ => Err(Failure::usage(format!(
            "{} {told} \"{said}\". Give more of one's id:{}",
            fit.len(),
            listed(&fit, |w| format!(
                "{}  {}  {}",
                text(w, "id"),
                name_of(w),
                text(w, "appUri")
            ))
        ))),
    }
}

/// How many network connections and packet captures it asks an
/// administrator for, and waits
pub fn asking(w: &Value) -> (u64, u64) {
    let captures = w["captures"]["waiting"].as_array().map_or(0, Vec::len);
    (w["networkRequests"].as_u64().unwrap_or(0), captures as u64)
}

/// The same, in words
pub fn asks_of(w: &Value) -> String {
    let (network, captures) = asking(w);
    [
        (network, "network connection"),
        (captures, "packet capture"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, what)| format!("{n} {what}{}", if n == 1 { "" } else { "s" }))
    .collect::<Vec<_>>()
    .join(", ")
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
        ("Asks for", asks_of(w)),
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

/// The list of them, in so wide a terminal. `uses`: what each uses of the
/// machine, by its `id`, where it is known
pub fn told(workers: &[Value], uses: &[Value], width: Option<usize>) -> Vec<Row> {
    let runs = |w: &Value| RUNNING.contains(&text(w, "status").as_str());
    let all = |of: &dyn Fn(&Value) -> String| workers.iter().map(of).collect::<Vec<_>>();
    let used = |field: &'static str, tell: fn(f64) -> String| {
        all(&|w| {
            let its = uses.iter().find(|u| runs(w) && u["id"] == w["id"]);
            let its = its.and_then(|u| u[field].as_f64());
            its.map(tell).unwrap_or_default()
        })
    };
    let now = Timestamp::now();
    let version = |w: &Value| {
        let newer = if w["updateAvailable"] == true {
            " ↑"
        } else {
            ""
        };
        format!("{}{newer}", text(w, "version"))
    };
    let up = |w: &Value| {
        let from = if runs(w) {
            text(w, "startTime")
        } else {
            String::new()
        };
        lasted(&from, now)
    };
    let columns = vec![
        Column::new("ID", Need::Always, all(&|w| text(w, "id"))),
        Column::new("STATE", Need::Always, all(&|w| text(w, "status"))).looks(Look::of_state),
        Column::new("NAME", Need::Always, all(&|w| text(w, "displayName"))).name(),
        Column::new("GROUP", Need::Less(2), all(&|w| text(w, "group"))),
        Column::new("CPU", Need::More(2), used("cpu", |n| format!("{n:.1}%"))).number(),
        Column::new("MEMORY", Need::More(1), used("memory", size)).number(),
        Column::new("UP", Need::Less(1), all(&up)).number(),
        Column::new("VERSION", Need::Less(3), all(&version)),
        Column::new("APP", Need::Less(4), all(&|w| text(w, "appUri"))),
    ];
    table(columns, "NOW", workers.iter().map(now_of).collect(), width)
}

/// What is wrong with it; else what it does, in its own words
fn now_of(w: &Value) -> Now {
    let problem = problem_of(w);
    let goes_well = matches!(
        text(w, "status").as_str(),
        "starting" | "started" | "stopping" | "initializing"
    );
    if !goes_well && !problem.is_empty() {
        return Now::Wrong(problem);
    }
    let does = [&w["glance"], &w["activity"]].map(|of| text(of, "text"));
    let does: Vec<_> = does.into_iter().filter(|t| !t.is_empty()).collect();
    if goes_well && !does.is_empty() {
        Now::Does(does.join(" · "))
    } else {
        Now::Does(problem)
    }
}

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

/// Those of the groups told, or all of them. A group is said whole: one that
/// is not there is refused, before any worker is touched
pub fn within(workers: Vec<Value>, which: &Which) -> Result<Vec<Value>> {
    if which.all {
        return Ok(workers);
    }
    let there: BTreeSet<String> = workers.iter().map(|w| text(w, "group")).collect();
    let mut groups = vec![];
    for said in &which.group {
        let low = said.to_lowercase();
        let alike: Vec<_> = there
            .iter()
            .filter(|g| !g.is_empty() && g.to_lowercase() == low)
            .collect();
        let group = match alike[..] {
            _ if !said.is_empty() && there.contains(said) => said,
            [one] => one,
            [] => {
                return Err(Failure::failed(format!(
                    "No group \"{said}\" (`workers list` tells them){}",
                    ids::meant(there.iter().cloned(), said)
                )));
            }
            _ => {
                return Err(Failure::usage(format!(
                    "{} groups are named \"{said}\": write it as it is",
                    alike.len()
                )));
            }
        };
        groups.push(group.clone());
    }
    let mut workers = workers;
    workers.retain(|w| groups.contains(&text(w, "group")));
    Ok(workers)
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
    let chosen = if which.is_wide() {
        let these: Vec<Value> = within(workers, which)?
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
        let of = if which.all {
            String::new()
        } else {
            let of: BTreeSet<String> = these.iter().map(|w| text(w, "group")).collect();
            let of: Vec<_> = of.into_iter().collect();
            format!(" of {}", of.join(", "))
        };
        if let Some(ask) = ask.filter(|_| !these.is_empty())
            && !confirm(&format!("{ask} {}{of} on {host}?", counted(these.len())))?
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn finds_one_and_never_one_of_several() {
        let worker = |id: &str, name: &str| json!({ "id": id, "displayName": name });
        let all = [
            worker("3f9a01bc22de", "router"),
            worker("3f9b77aa0011", "Lab sender"),
            worker("c0de00112233", "3f9b"),
            worker("beef00112233", "twin"),
            worker("beaa00112233", "Twin"),
            worker("ab", "short"),
        ];
        let at = |said: &str| {
            let found = find(&all, said).map_err(|e| (e.exit, e.message));
            found.map(|w| text(&w, "id"))
        };
        let is = |id: &str| Ok(id.to_owned());
        assert_eq!(at("3f9a01bc22de"), is("3f9a01bc22de"));
        assert_eq!(at("3f9a"), is("3f9a01bc22de"));
        assert_eq!(at("C0D"), is("c0de00112233"));
        assert_eq!(at("bee"), is("beef00112233"));
        assert_eq!(at("lab SENDER"), is("3f9b77aa0011"));
        assert_eq!(at("ab"), is("ab"));
        /* A whole name, though another's id begins so */
        assert_eq!(at("3f9b"), is("c0de00112233"));
        assert_eq!(at("3f9b7"), is("3f9b77aa0011"));
        /* Too short, from the middle, a part of a name, and nothing */
        for none in ["c0", "9a0", "rout", "", "3f9a01bc22de0"] {
            assert_eq!(at(none).unwrap_err().0, Exit::Failed, "{none}");
        }
        /* A part of a name is told, and not taken */
        let (_, told) = at("rout").unwrap_err();
        assert!(told.ends_with("Did you mean router?"), "{told}");
        let (exit, told) = at("3f9").unwrap_err();
        assert_eq!(exit, Exit::Usage);
        assert!(
            told.starts_with("2 workers have an id that begins with \"3f9\""),
            "{told}"
        );
        assert!(
            told.contains("3f9a01bc22de  router") && told.contains("Lab sender"),
            "{told}"
        );
        let (exit, told) = at("twin").unwrap_err();
        assert_eq!(exit, Exit::Usage);
        assert!(told.starts_with("2 workers are named"), "{told}");
    }
}
