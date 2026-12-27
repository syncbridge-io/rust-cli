use std::collections::{HashSet, VecDeque};
use std::time::Duration;

use clap::ValueEnum;
use jiff::Timestamp;
use serde_json::Value;

use super::{Context, Host};
use crate::cli::LogArgs;
use crate::error::{Exit, Failure, Result};
use crate::output::{Out, text};
use crate::pace::sleep;
use crate::time::since;

/// What one request brings at most
const PAGE: usize = 1000;
const REMEMBERED: usize = 5000;

pub fn run(ctx: &Context, args: &LogArgs) -> Result<Exit> {
    let start = match &args.since {
        None => None,
        Some(told) => Some(
            since(told, Timestamp::now())
                .ok_or_else(|| {
                    Failure::usage("--since: 30s, 10m, 2h, 1d, or a time (2026-12-02T10:00)")
                })?
                .strftime("%Y-%m-%dT%H:%M:%S%.3fZ")
                .to_string(),
        ),
    };
    let host = ctx.host()?;
    let worker = super::workers::find_on(&host, &args.worker)?;
    let path = super::workers::path_of(&host, &worker, "/logs");
    let mut log = Log {
        out: &ctx.out,
        host: &host,
        path,
        args,
        shown: Shown::default(),
        last: None,
    };
    log.latest(start.as_deref(), args.lines as usize)?;
    if args.follow {
        log.follow(start.as_deref())?;
    }
    Ok(Exit::Done)
}

struct Log<'a> {
    out: &'a Out,
    host: &'a Host,
    path: String,
    args: &'a LogArgs,
    shown: Shown,
    /// The time of the last record shown
    last: Option<String>,
}

impl Log<'_> {
    fn ask(&self, start: Option<&str>, order: &str, limit: usize) -> Result<Vec<Value>> {
        let mut query = vec![("order", order.to_owned()), ("limit", limit.to_string())];
        if let Some(start) = start {
            query.push(("start", start.to_owned()));
        }
        if let Some(level) = self.args.level.and_then(|l| l.to_possible_value()) {
            query.push(("level", level.get_name().to_owned()));
        }
        if let Some(words) = &self.args.search {
            query.push(("search", words.clone()));
        }
        self.host.api.list(&self.path, &query)
    }

    /// The last ones: the newest asked for first, so that the limit keeps
    /// them, and shown oldest first
    fn latest(&mut self, start: Option<&str>, limit: usize) -> Result<()> {
        let mut records = self.ask(start, "desc", limit)?;
        records.reverse();
        self.show(&records);
        Ok(())
    }

    /// Those not shown yet; how many
    fn show(&mut self, records: &[Value]) -> usize {
        let mut new = 0;
        for r in records {
            if !self.shown.add(key_of(r)) {
                continue;
            }
            new += 1;
            if self.out.json {
                self.out.json_line(r);
            } else {
                self.out.line(&line_of(self.out, r));
            }
            if let Some(time) = r["timestamp"].as_str() {
                self.last = Some(time.to_owned());
            }
        }
        new
    }

    fn follow(&mut self, start: Option<&str>) -> Result<()> {
        let mut away = false;
        loop {
            sleep(Duration::from_secs(if away { 5 } else { 2 }));
            match self.newer(start) {
                Ok(()) => {
                    if away {
                        self.out.note("Reading again");
                    }
                    away = false;
                }
                /* A link lost for a while: what is written meanwhile is read after */
                Err(e) if e.is_passing() => {
                    if !away {
                        self.out.note(&format!("{}. Trying again", e.message));
                    }
                    away = true;
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// What came after the last one. Until there is one, the first question
    /// again: this machine's clock and the host's may differ
    fn newer(&mut self, start: Option<&str>) -> Result<()> {
        loop {
            let Some(last) = self.last.clone() else {
                return self.latest(start, PAGE);
            };
            let records = self.ask(Some(&last), "asc", PAGE)?;
            let new = self.show(&records);
            /* Asked at once again for a full page alone: a worker that logs
             * all the time would use up the token's requests */
            if records.len() < PAGE {
                return Ok(());
            }
            /* More of one moment than a page holds: past it, or it stays there */
            if new == 0 {
                let Some(next) = moment_after(&last) else {
                    return Ok(());
                };
                self.last = Some(next);
            }
        }
    }
}

fn moment_after(time: &str) -> Option<String> {
    let time: Timestamp = time.parse().ok()?;
    let next = Timestamp::from_millisecond(time.as_millisecond() + 1).ok()?;
    Some(next.to_string())
}

fn key_of(r: &Value) -> String {
    let id = text(r, "id");
    if id.is_empty() {
        format!(
            "{}|{}|{}",
            text(r, "timestamp"),
            text(r, "level"),
            text(r, "message")
        )
    } else {
        id
    }
}

fn line_of(out: &Out, r: &Value) -> String {
    let component = text(r, "component");
    let place = if component.is_empty() {
        component
    } else {
        format!(" [{component}]")
    };
    let said: Vec<_> = [text(r, "message"), text(r, "details")]
        .into_iter()
        .filter(|t| !t.is_empty())
        .collect();
    /* Indented, so that no part of a record reads as another one */
    let said = said.join(" - ").replace('\n', "\n    ");
    format!(
        "{} {:<5}{place} {said}",
        out.time(&r["timestamp"]),
        text(r, "level").to_uppercase()
    )
}

/// The records shown lately: those of one moment are told again
#[derive(Default)]
struct Shown {
    keys: HashSet<String>,
    order: VecDeque<String>,
}

impl Shown {
    /// Whether it is a new one
    fn add(&mut self, key: String) -> bool {
        if !self.keys.insert(key.clone()) {
            return false;
        }
        self.order.push_back(key);
        if self.order.len() > REMEMBERED
            && let Some(old) = self.order.pop_front()
        {
            self.keys.remove(&old);
        }
        true
    }
}
