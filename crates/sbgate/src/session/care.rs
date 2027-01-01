//! What a worker's packages and configuration need now and then: installed,
//! installed anew, brought up to date, carried to a newer version
use std::collections::HashSet;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use ureq::http::Method;

use super::socket::News;
use super::{Session, one_word};
use sbcommon::api::{Does, encode, list_of};
use sbcommon::args::Which;
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::output::text;
use sbcommon::pace::paced;
use sbcommon::time::is_same;
use sbcommon::workers::{RUNNING, Reach, find, name_of, state_told, within};

/// Packages are downloaded: it may take minutes
const WAITED: Duration = Duration::from_secs(10 * 60);
/// It is told as it was for a moment, and as stopped between two steps
const GRACE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Care {
    Install,
    Reinstall,
    Update,
    Migrate,
}

impl Care {
    fn operation(self) -> &'static str {
        match self {
            Self::Install => "init",
            Self::Reinstall => "reinstall",
            Self::Update => "updateDependencies",
            Self::Migrate => "migrate",
        }
    }

    fn doing(self) -> &'static str {
        match self {
            Self::Install | Self::Reinstall => "installing its packages",
            Self::Update => "updating its packages",
            Self::Migrate => "carrying its configuration",
        }
    }

    fn done(self) -> &'static str {
        match self {
            Self::Install | Self::Reinstall => "packages installed",
            Self::Update => "packages updated",
            Self::Migrate => "configuration carried",
        }
    }

    /// Why a worker does not need it
    fn needless(self, w: &Value) -> Option<&'static str> {
        match self {
            Self::Install if text(w, "status") != "needs-init" => {
                Some("its packages are installed (`worker reinstall` installs them anew)")
            }
            Self::Update if w["updateAvailable"] != true => Some("no updates are known"),
            Self::Migrate if !w["migrationPending"].is_object() => {
                Some("its configuration waits for nothing")
            }
            _ => None,
        }
    }
}

struct Watch {
    id: String,
    name: String,
    /// It ran, and is started again
    ran: bool,
    started_before: String,
    /// Its last log record before
    logged: Value,
    /// It was seen on its way
    moved: bool,
    /// Since when it is told as one that rests, or is not well
    still: Option<Instant>,
    last: Value,
}

impl Watch {
    /// None while it is on its way; then whether it has what it was to have
    fn judge(&mut self, care: Care, now: &Value) -> Option<bool> {
        self.last = now.clone();
        let status = text(now, "status");
        let on_its_way = ["initializing", "starting", "stopping"].contains(&status.as_str())
            || now["migrating"] == true;
        if on_its_way {
            (self.moved, self.still) = (true, None);
            return None;
        }
        let well = match care {
            Care::Install => status != "needs-init",
            Care::Reinstall => !["needs-init", "invalid"].contains(&status.as_str()),
            Care::Update => now["updateAvailable"] != true,
            Care::Migrate => !now["migrationPending"].is_object() && !now["heldBack"].is_object(),
        };
        if self.ran && care != Care::Migrate {
            let anew = !is_same(&text(now, "startTime"), &self.started_before);
            if status == "started" && anew {
                return Some(well);
            }
        } else if self.moved && well {
            return Some(true);
        }
        let since = *self.still.get_or_insert_with(Instant::now);
        if since.elapsed() <= paced(GRACE) {
            return None;
        }
        let runs = RUNNING.contains(&status.as_str());
        Some(well && (self.moved || !self.ran) && (runs || !self.ran))
    }
}

impl Session {
    pub fn care(&self, care: Care, which: &Which) -> Result<Exit> {
        let out = &self.out;
        let workers = list_of(self.api.get("/workers")?)?;
        let mut these: Vec<Value> = vec![];
        if which.is_wide() {
            these.extend(
                within(workers, which)?
                    .into_iter()
                    .filter(|w| care.needless(w).is_none()),
            );
        } else {
            /* All found before any is touched */
            for said in &which.names {
                let w = find(&workers, said)?;
                if !these.iter().any(|o| o["id"] == w["id"]) {
                    these.push(w);
                }
            }
            these.retain(|w| match care.needless(w) {
                Some(why) => {
                    out.tell(&format!("{}: {why}", name_of(w)));
                    false
                }
                None => true,
            });
        }
        if these.is_empty() {
            if which.is_wide() {
                out.tell("No worker needs it");
            }
            if out.json {
                out.json(&json!([]));
            }
            return Ok(Exit::Done);
        }
        if !self.may_care(care, which, &these)? {
            return Ok(Exit::Failed);
        }
        self.live.quiet(&these);
        let (exit, last) = self.care_for(care, &these, which.no_wait);
        self.live.loud(&last);
        if out.json {
            out.json(&Value::Array(last));
        }
        Ok(exit)
    }

    fn may_care(&self, care: Care, which: &Which, these: &[Value]) -> Result<bool> {
        let names: Vec<_> = these.iter().map(name_of).collect();
        let names = names.join(", ");
        let run = these.iter().any(runs);
        let stops = if run {
            " Those that run are stopped, and started again."
        } else {
            ""
        };
        match care {
            Care::Reinstall => self.confirm(&format!(
                "Install the packages of {names} anew, the newest their ranges allow?{stops}"
            )),
            Care::Update if which.is_wide() && run => {
                self.confirm(&format!("Update the packages of {names}?{stops}"))
            }
            _ => Ok(true),
        }
    }

    fn care_for(&self, care: Care, these: &[Value], no_wait: bool) -> (Exit, Vec<Value>) {
        let out = &self.out;
        let news = self.live.follow();
        let mut exit = Exit::Done;
        let mut ended = vec![];
        let mut fail = |failure: Failure| {
            exit = exit.max(failure.exit);
            out.failure(&failure);
        };
        let mut watched = vec![];
        for w in these {
            let (id, name) = (text(w, "id"), name_of(w));
            let logged = self.logged(&id, &[("limit", "1".into())]);
            let path = format!("/worker@{}/{}", encode(&id), care.operation());
            let answer = self.api.call(Does::Change, Method::POST, &path, &[], None);
            let last = match answer {
                Ok(mut answer) => answer["payload"].take(),
                Err(mut e) => {
                    e.message = format!("{name}: {}", e.message);
                    fail(e);
                    continue;
                }
            };
            out.tell(&format!("{name}: {}", care.doing()));
            watched.push(Watch {
                id,
                name,
                ran: runs(w),
                started_before: text(w, "startTime"),
                logged: logged.into_iter().next().unwrap_or_default(),
                moved: false,
                still: None,
                last,
            });
        }
        if no_wait {
            return (exit, watched.into_iter().map(|w| w.last).collect());
        }
        let until = Instant::now() + paced(WAITED);
        while !watched.is_empty() {
            let names: Vec<_> = watched.iter().map(|w| w.name.clone()).collect();
            let names = names.join(", ");
            if !self.rest(Duration::from_secs(1)) {
                out.note(&format!("{names}: not waited for any longer, it goes on"));
                break;
            }
            /* What came and went between two looks */
            let on_their_way: HashSet<String> = news
                .try_iter()
                .filter_map(|n| match n {
                    News::Event(name, w) if name == "workers/status-change" => Some(w),
                    _ => None,
                })
                .filter(|w| ["initializing", "stopping"].contains(&text(w, "status").as_str()))
                .map(|w| text(&w, "id"))
                .collect();
            for w in &mut watched {
                w.moved |= on_their_way.contains(&w.id);
            }
            let ids: Vec<_> = watched.iter().map(|w| w.id.as_str()).collect();
            let late = Instant::now() >= until;
            let states = match self.look(&ids) {
                Ok(states) => states,
                Err(e) if e.is_passing() && !late => continue,
                Err(e) => {
                    fail(Failure::new(
                        Exit::Unknown,
                        format!("{names}: begun, how it ended is not known: {}", e.message),
                    ));
                    break;
                }
            };
            if late {
                fail(Failure::new(
                    Exit::Unknown,
                    format!("{names}: not over in 10 minutes, it goes on"),
                ));
                break;
            }
            watched.retain_mut(|w| {
                let Some(now) = states.iter().find(|s| text(s, "id") == w.id) else {
                    fail(Failure::failed(format!("{}: removed meanwhile", w.name)));
                    return false;
                };
                let Some(well) = w.judge(care, now) else {
                    return true;
                };
                ended.push(now.clone());
                let trouble = self.trouble(w, now);
                /* One that ran tells by its start that it has them */
                if well && (w.ran || trouble.is_none()) {
                    out.tell(&format!("{}: {}, {}", w.name, care.done(), state_told(now)));
                } else {
                    let why = trouble.unwrap_or_else(|| format!("it is {}", state_told(now)));
                    fail(Failure::failed(format!(
                        "{}: {} failed: {why}",
                        w.name,
                        care.doing()
                    )));
                }
                false
            });
        }
        ended.extend(watched.into_iter().map(|w| w.last));
        (exit, ended)
    }

    /// Its console's records, the newest first; none if they cannot be read
    fn logged(&self, id: &str, more: &[(&str, String)]) -> Vec<Value> {
        let mut query = vec![("order", "desc".to_owned()), ("decolorize", "true".into())];
        query.extend(more.iter().cloned());
        let path = format!("/worker@{}/logs", encode(id));
        self.api.list(&path, &query).unwrap_or_default()
    }

    /// Why it failed, which its state does not tell: its log does
    fn trouble(&self, w: &Watch, now: &Value) -> Option<String> {
        let held = text(&now["heldBack"], "reason");
        if !held.is_empty() {
            return Some(held);
        }
        let mut query = vec![("level", "error".to_owned()), ("limit", "20".into())];
        if w.logged["timestamp"].is_string() {
            query.push(("start", one_word(&w.logged["timestamp"])));
        }
        let errors = self.logged(&w.id, &query);
        let mut new = errors.iter().filter(|r| r["id"] != w.logged["id"]);
        new.next().map(|r| text(r, "message"))
    }
}

fn runs(w: &Value) -> bool {
    RUNNING.contains(&text(w, "status").as_str())
}
