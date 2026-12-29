//! The machine an engine runs on: what it is, what is in use of it, and its
//! restart and the engine's
use std::io::{self, IsTerminal};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers};
use crossterm::terminal::size as screen_size;
use serde_json::{Value, json};
use ureq::http::Method;

use super::Session;
use super::dashboard::{Pressed, Screen, bar, foot, line_chart, paint, pressed};
use super::prompt::SystemDo;
use sbcommon::api::Does;
use sbcommon::args::SystemAction;
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::look::{Look, Row};
use sbcommon::output::{size, table, text};
use sbcommon::pace::paced;
use sbcommon::time::is_same;
use sbcommon::workers::{Reach, name_of};

const GENERAL: &str = "/settings/general";
const RESOURCES: &str = "/settings/resources";
/// The engine reads the machine as often
const EACH: Duration = Duration::from_secs(5);
/// The last hour's
const KEPT: usize = 720;
const CHART: usize = 40;
/// It closes in half a minute at most, and starts again
const RESTARTED: Duration = Duration::from_secs(3 * 60);
/// The live connection comes back soon after
const CONNECTED: Duration = Duration::from_secs(10);
/// In use this much, it is marked
const MUCH: f64 = 0.9;

impl Session {
    pub fn system(&self, action: SystemDo) -> Result<Exit> {
        match action {
            SystemDo::Show => self.machine(),
            SystemDo::Follow => {
                if self.out.json || !io::stdout().is_terminal() || !self.person {
                    return self.machine();
                }
                self.live.hold();
                let shown = self.follow_machine();
                self.live.release();
                shown.map(|()| Exit::Done)
            }
            SystemDo::Shared(SystemAction::Restart {
                stop_workers,
                no_wait,
            }) => self.restart_engine(stop_workers, no_wait),
            SystemDo::Shared(SystemAction::Update {
                version,
                plan,
                no_wait,
            }) => self.versions(|v| v.system_update(&version, plan, no_wait)),
            SystemDo::Reboot => self.reboot(),
        }
    }

    /// What is in use, with the readings after a time alone
    fn resources(&self, since: u64) -> Result<Value> {
        let since = [("since", since.to_string())];
        self.api
            .call(Does::Read, Method::GET, RESOURCES, &since, None)
    }

    fn machine(&self) -> Result<Exit> {
        let out = &self.out;
        let mut general = self.api.get(GENERAL)?;
        /* None of its readings of before: they are many */
        let now = self.resources(u64::from(u32::MAX) * 1000)?;
        if out.json {
            if let Some(general) = general.as_object_mut() {
                general.remove("settings");
            }
            out.json(&json!({ "system": general, "resources": now }));
            return Ok(Exit::Done);
        }
        let g = |field: &str| text(&general, field);
        let addresses = general["addresses"].as_array().into_iter().flatten();
        let addresses: Vec<_> = addresses.filter_map(Value::as_str).collect();
        out.fields(&[
            ("Machine", g("hostname")),
            ("Addresses", addresses.join(", ")),
            (
                "System",
                format!("{}, {} {}", g("os"), g("kernel"), g("arch")),
            ),
            ("Time zone", g("timeZone")),
            ("On since", out.time(&general["bootTime"])),
            (
                "SyncBridge",
                format!("{} ({})", g("version"), g("installedAs").replace('-', " ")),
            ),
            ("Last update", self.versions(|v| v.last_system_update())),
            ("Runs since", out.time(&general["startTime"])),
        ]);
        for row in self.used(&now, &[]) {
            out.row(&row.trimmed());
        }
        Ok(Exit::Done)
    }

    /// What is in use, drawn; with how it went, where that is known
    fn used(&self, now: &Value, history: &[Value]) -> Vec<Row> {
        let n = |field: &str| now[field].as_f64();
        let chart = |fields: &[&str]| line_chart(&hour(history, fields, CHART), CHART);
        let used = |name: &str, part: f64, words: String, chart: String| {
            let look = if part >= MUCH {
                Look::Warning
            } else {
                Look::Info
            };
            let chart = if chart.trim().is_empty() {
                chart
            } else {
                format!("  {chart}")
            };
            begin(name)
                .and(bar(part.clamp(0.0, 1.0), 20), look)
                .and(format!(" {:>3.0}%", part * 100.0), look)
                .and(format!("  {words}"), Look::Plain)
                .and(chart, Look::Dim)
        };
        let rate = |field: &str| n(field).map_or("–".into(), |v| format!("{}/s", size(v)));
        let mut rows = vec![];
        let load: Vec<_> = now["load"].as_array().into_iter().flatten().collect();
        let load: Vec<_> = load.iter().map(|l| l.to_string()).collect();
        let load = format!("load {} of {}", load.join(" "), text(now, "cpuCount"));
        match n("cpuUser") {
            Some(user) => {
                let busy = (user + n("cpuSystem").unwrap_or(0.0)) / 100.0;
                rows.push(used(
                    "Processor",
                    busy,
                    load,
                    chart(&["cpuUser", "cpuSystem"]),
                ));
            }
            None => rows.push(begin("Processor").and(load, Look::Plain)),
        }
        if let (Some(total), Some(free)) = (n("memoryTotal"), n("memoryAvailable"))
            && total > 0.0
        {
            let words = format!("{} of {}", size(total - free), size(total));
            let part = (total - free) / total;
            rows.push(used("Memory", part, words, chart(&["memoryUsed"])));
        }
        if let (Some(total), Some(free)) = (n("diskTotal"), n("diskFree"))
            && total > 0.0
        {
            let words = format!("{} free of {}", size(free), size(total));
            rows.push(used("Disk", (total - free) / total, words, String::new()));
        }
        let mut line = format!("reads {}, writes {}", rate("diskRead"), rate("diskWrite"));
        if let Some(busy) = n("diskBusy") {
            line += &format!(", busy {busy:.0}%");
        }
        rows.push(begin("").and(line, Look::Plain));
        let line = format!("takes in {}, sends {}", rate("netIn"), rate("netOut"));
        rows.push(begin("Network").and(line, Look::Plain));
        if let Some(t) = n("temperature") {
            rows.push(begin("Temperature").and(format!("{t:.0} °C"), Look::Plain));
        }
        if let Some(logs) = n("logsSize") {
            rows.push(begin("Logs").and(size(logs), Look::Plain));
        }
        let workers: Vec<Vec<String>> = now["workers"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|w| {
                let n = |field: &str| w[field].as_f64();
                let bytes = |field: &str| n(field).map(size).unwrap_or_default();
                let rates = |one: &str, other: &str| match (n(one), n(other)) {
                    (None, None) => String::new(),
                    (a, b) => format!("{}/s", size(a.unwrap_or(0.0) + b.unwrap_or(0.0))),
                };
                let id = text(w, "id");
                let name = self.live.worker(&id).map_or(id, |w| name_of(&w));
                vec![
                    name,
                    n("cpu").map(|c| format!("{c:.1}%")).unwrap_or_default(),
                    bytes("memory"),
                    rates("diskRead", "diskWrite"),
                    rates("netIn", "netOut"),
                    text(w, "processes"),
                    text(w, "openFiles"),
                    bytes("dataSize"),
                ]
            })
            .collect();
        if !workers.is_empty() {
            rows.push(Row::default());
            rows.extend(table(
                &[
                    "WORKER",
                    "PROCESSOR",
                    "MEMORY",
                    "DISK",
                    "NETWORK",
                    "PROCESSES",
                    "OPEN FILES",
                    "DATA",
                ],
                &workers,
            ));
        }
        rows
    }

    fn follow_machine(&self) -> Result<()> {
        let mut now = self.resources(0)?;
        let mut history: Vec<Value> = vec![];
        take_history(&mut history, &mut now);
        let failed = |e: io::Error| Failure::failed(format!("The screen could not be used: {e}"));
        let _screen = Screen::take().map_err(failed)?;
        let mut tried = Instant::now();
        let mut trouble: Option<String> = None;
        let mut stale = true;
        let mut top = 0;
        loop {
            if tried.elapsed() >= paced(EACH) {
                tried = Instant::now();
                stale = true;
                let last = history.last().and_then(|s| s["at"].as_u64()).unwrap_or(0);
                match self.resources(last) {
                    Ok(told) => {
                        now = told;
                        take_history(&mut history, &mut now);
                        trouble = None;
                    }
                    Err(e) => trouble = Some(e.message),
                }
            }
            if stale {
                let (width, height) = screen_size().map_err(failed)?;
                let (width, height) = (width as usize, height as usize);
                let room = height.saturating_sub(3).max(1);
                let rows = self.used(&now, &history);
                top = top.min(rows.len().saturating_sub(room));
                let head = Row::of(&self.name, Look::Head);
                let head = match &trouble {
                    Some(why) => {
                        head.and(format!("  not read, as it was last: {why}"), Look::Warning)
                    }
                    None => head.and("  the last hour's use beside each", Look::Dim),
                };
                let mut page = vec![head, Row::default()];
                page.extend(rows.iter().skip(top).take(room).cloned());
                page.resize(height.saturating_sub(1).max(2), Row::default());
                let more = if rows.len() > room {
                    "   ↑↓ scroll"
                } else {
                    ""
                };
                page.push(foot(self, format!("q closes{more}")));
                paint(&page, width, height).map_err(failed)?;
            }
            let warned = self.console.as_ref().is_some_and(|c| c.notice().is_some());
            stale = warned;
            let key = match pressed(self).map_err(failed)? {
                Pressed::Nothing => continue,
                Pressed::Other => {
                    stale = true;
                    continue;
                }
                Pressed::Key(key) => key,
            };
            stale = true;
            match key.code {
                KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
                KeyCode::Char('c' | 'd') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Ok(());
                }
                KeyCode::Down => top += 1,
                KeyCode::Up => top = top.saturating_sub(1),
                _ => {}
            }
        }
    }

    fn restart_engine(&self, stop_workers: bool, no_wait: bool) -> Result<Exit> {
        let out = &self.out;
        let before = self.api.get(GENERAL)?;
        let workers = if stop_workers || before["keepsWorkers"] != true {
            "Its workers are stopped, and those set to start by themselves are started again."
        } else {
            "Its workers go on meanwhile."
        };
        let question = format!("Restart SyncBridge on {}? {workers}", self.name);
        if !self.confirm(&question)? {
            return Ok(Exit::Failed);
        }
        let query = [("stopWorkers", "true".to_owned())];
        let query = if stop_workers { &query[..] } else { &[] };
        let answer = self
            .api
            .call(Does::Change, Method::POST, "/system/restart", query, None)?;
        if answer["supervised"] == false {
            out.note("Nothing here starts it again by itself: who runs it has to");
        }
        if no_wait {
            if out.json {
                out.json(&json!({ "restarted": false }));
            }
            out.tell("SyncBridge restarts");
            return Ok(Exit::Done);
        }
        out.tell("SyncBridge restarts, and the connection is lost meanwhile");
        self.restarted(&text(&before, "startTime"))
    }

    /// Until one that began later answers: the old one does for a moment yet
    fn restarted(&self, before: &str) -> Result<Exit> {
        let out = &self.out;
        let until = Instant::now() + paced(RESTARTED);
        let done = |signed_in: bool| {
            if out.json {
                out.json(&json!({ "restarted": true, "signedIn": signed_in }));
            }
            out.tell("Restarted");
            if !signed_in {
                out.note("The sign-in ended with it: leave with exit, and connect again");
            }
            Ok(Exit::Done)
        };
        while Instant::now() < until {
            if !self.rest(Duration::from_secs(1)) {
                out.note("Not waited for any longer, it goes on");
                return Ok(Exit::Done);
            }
            match self.api.get(GENERAL) {
                Ok(now) => {
                    let start = text(&now, "startTime");
                    if !start.is_empty() && !is_same(&start, before) {
                        /* What is told next is of the new one: its news too */
                        let until = Instant::now() + paced(CONNECTED);
                        while !self.live.connected()
                            && Instant::now() < until
                            && self.rest(Duration::from_millis(200))
                        {}
                        return done(true);
                    }
                }
                /* It took this sign-in a moment ago: a new one does not know it */
                Err(e) if e.status == Some(401) && !self.api.is_through_gate() => {
                    return done(false);
                }
                Err(e) if e.is_passing() => {}
                Err(mut e) => {
                    e.exit = Exit::Unknown;
                    e.message = format!(
                        "The restart was begun, how it ended is not known: {}",
                        e.message
                    );
                    return Err(e);
                }
            }
        }
        Err(Failure::new(
            Exit::Unknown,
            "The restart was begun, but SyncBridge does not answer yet",
        ))
    }

    fn reboot(&self) -> Result<Exit> {
        let before = self.api.get(GENERAL)?;
        if before["canReboot"] != true {
            return Err(Failure::failed(
                "The machine is not restarted from here: only where SyncBridge is installed as \
                 the Linux package",
            ));
        }
        if !self.confirm(&format!(
            "Restart the machine {} itself, with all that runs on it?",
            text(&before, "hostname")
        ))? {
            return Ok(Exit::Failed);
        }
        self.api
            .call(Does::Change, Method::POST, "/system/reboot", &[], None)?;
        if self.out.json {
            self.out.json(&json!({ "rebooting": true }));
        }
        /* Often this very machine: nothing is left to wait here then */
        self.out.tell("The machine restarts");
        Ok(Exit::Done)
    }
}

fn begin(name: &str) -> Row {
    let name = if name.is_empty() {
        String::new()
    } else {
        format!("{name}:")
    };
    Row::of(format!("{name:<13}"), Look::Dim)
}

/// The last hour in as many parts, the average of each: those with a reading.
/// The fields are added up
fn hour(history: &[Value], fields: &[&str], parts: usize) -> Vec<f64> {
    const HOUR: u64 = 60 * 60 * 1000;
    let at = |s: &Value| s["at"].as_u64().unwrap_or(0);
    let begin = history.last().map_or(0, at).saturating_sub(HOUR);
    let mut sums = vec![(0.0, 0_u32); parts];
    for s in history.iter().filter(|s| at(s) > begin) {
        let values: Vec<f64> = fields.iter().filter_map(|f| s[*f].as_f64()).collect();
        if values.is_empty() {
            continue;
        }
        let part = ((at(s) - begin - 1) * parts as u64 / HOUR) as usize;
        let (sum, count) = &mut sums[part.min(parts - 1)];
        *sum += values.iter().sum::<f64>();
        *count += 1;
    }
    let read = sums.into_iter().filter(|(_, count)| *count > 0);
    read.map(|(sum, count)| sum / f64::from(count)).collect()
}

/// The readings told with it go beside those before
fn take_history(history: &mut Vec<Value>, now: &mut Value) {
    if let Value::Array(new) = now["history"].take() {
        history.extend(new);
        let over = history.len().saturating_sub(KEPT);
        history.drain(..over);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_the_whole_hour() {
        let begin = 1_798_000_000_000_u64;
        let read = |n: u64, user: u64| json!({ "at": begin + n * 5000, "user": user, "system": 1 });
        let all: Vec<Value> = (1..=720).map(|n| read(n, u64::from(n > 360))).collect();
        assert_eq!(hour(&all, &["user", "system"], 4), [1.0, 1.0, 2.0, 2.0]);
        /* One that began lately has the end alone */
        assert_eq!(hour(&all[700..], &["user"], 4), [1.0]);
        assert!(hour(&[], &["user"], 4).is_empty());
        assert!(hour(&all, &["none"], 4).is_empty());
    }
}
