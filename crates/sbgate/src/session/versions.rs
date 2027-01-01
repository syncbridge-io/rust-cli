//! SyncBridge's own versions on an engine
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use ureq::http::Method;

use super::manage::path_of;
use super::prompt::{Other, VersionDo};
use super::{Session, interrupted, packages};
use sbcommon::api::{Api, Does, list_of};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::output::text;
use sbcommon::pace::paced;
use sbcommon::versions::{FACTORY, Versions, kept};
use sbcommon::workers::{Reach, name_of, state_told};

const UPDATES: &str = "/updates";
/// One after another, each stopped and started
const MOVED: Duration = Duration::from_secs(10 * 60);
/// It is told as stopped between its stop and its start
const GRACE: Duration = Duration::from_secs(5);

/// Those that may be switched to, as completion needs them
pub fn names(api: &Api) -> Vec<Other> {
    let Ok(status) = api.get(UPDATES) else {
        return vec![];
    };
    let mut names: Vec<_> = kept(&status)
        .map(|v| Other::named(text(v, "version")))
        .collect();
    names.push(Other::named(FACTORY));
    names
}

/// It went on over a change of version, with the one before
fn on_another(w: &Value) -> bool {
    !text(w, "otherEngineVersion").is_empty()
}

impl Session {
    pub fn versions<T>(&self, what: impl FnOnce(&Versions) -> T) -> T {
        what(&Versions {
            out: &self.out,
            api: &self.api,
            name: &self.name,
            remote: false,
            base: UPDATES.into(),
            one: format!("{UPDATES}/versions/"),
            system: format!("{UPDATES}/system"),
            system_install: format!("{UPDATES}/system/install"),
            confirm: &|question| self.confirm(question),
            rest: &|time: Duration| self.rest(time),
            stopped: interrupted,
        })
    }

    pub fn version(&self, action: VersionDo) -> Result<Exit> {
        match action {
            VersionDo::Shared(action) => self.versions(|v| v.run(action)),
            VersionDo::Switch {
                version,
                force,
                no_wait,
            } => self.versions(|v| v.switch_to(&version, force, no_wait)),
            VersionDo::Upload { file, no_wait } => self.upload_version(&file, no_wait),
            VersionDo::MoveWorkers { no_wait } => self.move_workers(no_wait),
        }
    }

    fn move_workers(&self, no_wait: bool) -> Result<Exit> {
        let out = &self.out;
        let mut these = list_of(self.api.get("/workers")?)?;
        these.retain(on_another);
        if these.is_empty() {
            out.tell("Every worker that runs has SyncBridge's own version");
            if out.json {
                out.json(&json!([]));
            }
            return Ok(Exit::Done);
        }
        let names: Vec<_> = these.iter().map(name_of).collect();
        if !self.confirm(&format!(
            "Restart {} on {}, one after another?",
            names.join(", "),
            self.name
        ))? {
            return Ok(Exit::Failed);
        }
        self.live.quiet(&these);
        let (exit, last) = self.moved(these, no_wait);
        self.live.loud(&last);
        if out.json {
            out.json(&Value::Array(last));
        }
        Ok(exit)
    }

    fn moved(&self, these: Vec<Value>, no_wait: bool) -> (Exit, Vec<Value>) {
        let out = &self.out;
        let mut exit = Exit::Done;
        let mut fail = |failure: Failure| {
            exit = exit.max(failure.exit);
            out.failure(&failure);
        };
        let to = "/workers/moveToThisVersion";
        if let Err(e) = self.api.call(Does::Change, Method::POST, to, &[], None) {
            fail(e);
            return (exit, these);
        }
        for w in &these {
            let from = text(w, "otherEngineVersion");
            out.tell(&format!(
                "{}: runs with SyncBridge {from}, to be restarted",
                name_of(w)
            ));
        }
        if no_wait {
            return (exit, these);
        }
        let until = Instant::now() + paced(MOVED);
        /* Each as it was seen last, and since when it rests */
        let mut left: Vec<(Value, Option<Instant>)> =
            these.into_iter().map(|w| (w, None)).collect();
        let mut ended = vec![];
        while !left.is_empty() {
            let names: Vec<_> = left.iter().map(|(w, _)| name_of(w)).collect();
            let names = names.join(", ");
            if !self.rest(Duration::from_secs(1)) {
                out.note(&format!("{names}: not waited for any longer, it goes on"));
                break;
            }
            let late = Instant::now() >= until;
            let ids: Vec<_> = left.iter().map(|(w, _)| text(w, "id")).collect();
            let ids: Vec<_> = ids.iter().map(String::as_str).collect();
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
            left.retain_mut(|(w, rests)| {
                let Some(now) = states.iter().find(|s| s["id"] == w["id"]) else {
                    fail(Failure::failed(format!(
                        "{}: removed meanwhile",
                        name_of(w)
                    )));
                    return false;
                };
                *w = now.clone();
                let status = text(now, "status");
                if on_another(now) || ["starting", "stopping", "initializing"].contains(&&*status) {
                    *rests = None;
                    return true;
                }
                if ["started", "unhealthy"].contains(&&*status) {
                    out.tell(&format!(
                        "{}: runs with SyncBridge's version, {}",
                        name_of(w),
                        state_told(now)
                    ));
                } else if rests.get_or_insert_with(Instant::now).elapsed() <= paced(GRACE) {
                    return true;
                } else {
                    fail(Failure::failed(format!(
                        "{}: not started again, it is {}",
                        name_of(w),
                        state_told(now)
                    )));
                }
                ended.push(now.clone());
                false
            });
            if late && !left.is_empty() {
                let names: Vec<_> = left.iter().map(|(w, _)| name_of(w)).collect();
                fail(Failure::new(
                    Exit::Unknown,
                    format!("{}: not over in 10 minutes, it goes on", names.join(", ")),
                ));
                break;
            }
        }
        ended.extend(left.into_iter().map(|(w, _)| w));
        (exit, ended)
    }

    fn upload_version(&self, file: &Path, no_wait: bool) -> Result<Exit> {
        /* A sign-in that is over is told before anything is sent */
        let path = path_of(file);
        if !path.is_file() {
            return Err(Failure::usage(format!("No file {}", file.display())));
        }
        self.api.get(UPDATES)?;
        let called = packages::called(file);
        self.out.tell_state(&called, "uploading");
        let to = format!("{UPDATES}/packages");
        let Some(job) =
            self.wait_for(move |api| api.upload(&to, &path, "application/gzip", interrupted))?
        else {
            self.out
                .note("Not waited for any longer, it goes on. See `system version list`");
            return Ok(Exit::Done);
        };
        self.versions(|v| v.taken(job, &called, no_wait))
    }
}
