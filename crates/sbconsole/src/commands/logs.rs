use std::collections::{HashSet, VecDeque};
use std::time::Duration;

use clap::ValueEnum;
use jiff::Timestamp;
use serde_json::Value;

use super::{Context, Host};
use crate::cli::LogAction;
use sbcommon::args::{LogPick, LogSpan};
use sbcommon::error::{Exit, Result};
use sbcommon::logs::{end_of, line_of, order_of, start_of};
use sbcommon::output::{Out, text};
use sbcommon::pace::sleep;

/// What one request brings at most
const PAGE: usize = 1000;

const REMEMBERED: usize = 5000;

pub fn run(ctx: &Context, action: &LogAction) -> Result<Exit> {
    let (args, span, follow) = match action {
        LogAction::Show(show) => (&show.of, show.span.clone(), false),
        LogAction::Live(args) => (args, LogSpan::default(), true),
    };
    let pick = &args.pick;
    let start = start_of(pick)?;
    let end = end_of(&span)?;
    let host = ctx.host()?;
    let worker = super::workers::find_on(&host, &args.worker)?;
    let path = super::workers::path_of(&host, &worker, "/logs");
    let mut log = Log {
        out: &ctx.out,
        host: &host,
        path,
        pick,
        end,
        shown: Shown::default(),
        last: None,
    };
    let lines = pick.lines as usize;
    if span.first {
        let records = log.ask(start.as_deref(), order_of(&span), lines)?;
        log.show(&records);
    } else {
        log.latest(start.as_deref(), lines)?;
    }
    if follow {
        log.follow(start.as_deref())?;
    }
    Ok(Exit::Done)
}

struct Log<'a> {
    out: &'a Out,
    host: &'a Host,
    path: String,
    pick: &'a LogPick,
    /// `--until`
    end: Option<String>,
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
        if let Some(end) = &self.end {
            query.push(("end", end.clone()));
        }
        if let Some(level) = self.pick.level.and_then(|l| l.to_possible_value()) {
            query.push(("level", level.get_name().to_owned()));
        }
        if let Some(words) = &self.pick.search {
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
                self.out.row(&line_of(self.out, r));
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
