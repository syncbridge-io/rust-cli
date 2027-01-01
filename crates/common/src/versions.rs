//! SyncBridge's own versions, on a host or an engine: which are kept, a newer
//! one brought, another one run
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use ureq::http::Method;

use crate::api::{Api, Does, INSTALL_TIME, encode, list_of, wait_for};
use crate::args::VersionAction;
use crate::error::{Exit, Failure, Result};
use crate::output::{Out, size, text};
use crate::pace::paced;

/// The version it was installed with, as the engine names it
pub const FACTORY: &str = "factory";

/// A switch closes the engine in a minute at most, and starts it again; one
/// that does not come up is gone back from
const SWITCHED: Duration = Duration::from_secs(5 * 60);

/// How long a download may not be asked for before it is given up
const AWAY: Duration = Duration::from_secs(60);

const EACH: Duration = Duration::from_secs(1);

pub fn kept(status: &Value) -> impl Iterator<Item = &Value> {
    status["versions"].as_array().into_iter().flatten()
}

/// The factory version's number is told only while it is the one that runs:
/// the engine tells its own as that
fn called(status: &Value, version: &str) -> String {
    let number = text(status, "factoryVersion");
    if version == FACTORY && text(status, "running") == FACTORY && !number.is_empty() {
        format!("{FACTORY} ({number})")
    } else {
        version.to_owned()
    }
}

/// What a switch does to the workers' apps, those it changes
fn impact_told(impact: &Value) -> Vec<String> {
    let workers = impact["workers"].as_array().into_iter().flatten();
    workers
        .filter_map(|w| {
            let name = text(w, "name");
            match text(w, "outcome").as_str() {
                "held" => Some(format!("  {name} will not run: {}", text(w, "reason"))),
                "changes" => Some(format!(
                    "  {name}: its app goes from {} to {}",
                    text(w, "from"),
                    text(w, "to")
                )),
                _ => None,
            }
        })
        .collect()
}

/// Where versions are told and changed: Console's API for a host, or an
/// engine's own
pub struct Versions<'a> {
    pub out: &'a Out,
    pub api: &'a Api,
    /// The host's name
    pub name: &'a str,
    /// Console's: it tells some of it otherwise
    pub remote: bool,
    pub base: String,
    /// A version's, with its number after it
    pub one: String,
    pub system: String,
    pub system_install: String,
    pub confirm: &'a dyn Fn(&str) -> Result<bool>,
    /// Waits a while; false when no one waits any longer
    pub rest: &'a dyn Fn(Duration) -> bool,
    pub stopped: fn() -> bool,
}

/// What Console has newer
struct Offer {
    raw: Value,
    linked: bool,
    release: Value,
    kept: bool,
    needs: String,
}

impl Versions<'_> {
    pub fn run(&self, action: VersionAction) -> Result<Exit> {
        match action {
            VersionAction::List => self.versions(),
            VersionAction::Show { version } => self.show_version(&version),
            VersionAction::History => self.versions_history(),
            VersionAction::Download { version, no_wait } => self.download(&version, no_wait),
            VersionAction::Rollback { no_wait } => {
                let status = self.api.get(&self.base)?;
                let previous = self.marked(&status, "previous");
                /* Console tells it of those kept alone: it may be the factory's */
                let known = !previous.is_empty();
                if !known && (!self.remote || text(&status, "running") == FACTORY) {
                    return Err(Failure::failed("There is no version to go back to"));
                }
                let to = known.then_some(previous.as_str());
                self.switch(&status, to, "rollback", None, no_wait)
            }
            VersionAction::Remove { version } => self.remove_version(&version),
        }
    }

    pub fn switch_to(&self, version: &str, force: bool, no_wait: bool) -> Result<Exit> {
        let status = self.api.get(&self.base)?;
        let body = if force {
            json!({ "version": version, "force": true })
        } else {
            json!({ "version": version })
        };
        self.switch(&status, Some(version), "switch", Some(&body), no_wait)
    }

    /// The one that is `previous`, or on `trial`; empty when none is told
    fn marked(&self, status: &Value, what: &str) -> String {
        if self.remote {
            let one = kept(status).find(|v| v[what] == true);
            return one.map(|v| text(v, "version")).unwrap_or_default();
        }
        let state = &status["state"];
        if what == "trial" {
            text(&state["trial"], "version")
        } else {
            text(state, what)
        }
    }

    fn signed_out(&self, see: &str) -> String {
        if self.remote {
            format!("the token is not taken any longer. See {see}")
        } else {
            format!("the sign-in is over. Leave with exit, connect again, and see {see}")
        }
    }

    fn history<'v>(&self, status: &'v Value) -> &'v Value {
        if self.remote {
            &status["history"]
        } else {
            &status["state"]["history"]
        }
    }

    fn offer(&self) -> Result<Offer> {
        let raw = self.api.get(&format!("{}/available", self.base))?;
        Ok(if self.remote {
            Offer {
                linked: true,
                release: if raw["version"].is_string() {
                    raw.clone()
                } else {
                    Value::Null
                },
                kept: raw["downloaded"] == true,
                needs: text(&raw, "needsSystemUpdate"),
                raw,
            }
        } else {
            Offer {
                linked: raw["linked"] == true,
                release: raw["release"].clone(),
                kept: raw["kept"] == true,
                needs: text(&raw, "needsImage"),
                raw,
            }
        })
    }

    /// What a switch does to each worker
    fn impact(&self, version: &str) -> Result<Value> {
        let told = self
            .api
            .get(&format!("{}{}/impact", self.one, encode(version)))?;
        Ok(if self.remote {
            json!({ "workers": list_of(told)? })
        } else {
            told
        })
    }

    fn versions(&self) -> Result<Exit> {
        let out = self.out;
        let status = self.api.get(&self.base)?;
        /* Console is asked for it, and may not be reached */
        let offer = self.offer();
        if out.json {
            let offer = offer.map(|o| o.raw).unwrap_or_default();
            out.json(&json!({ "status": status, "offer": offer }));
            return Ok(Exit::Done);
        }
        let running = text(&status, "running");
        let (previous, trial) = (
            self.marked(&status, "previous"),
            self.marked(&status, "trial"),
        );
        let told = |version: &str, bad: bool| {
            let mut told = vec![];
            if version == running {
                told.push("running");
            }
            if version == trial {
                told.push("on trial");
            }
            if version == previous {
                told.push("previous");
            }
            if bad {
                told.push("gone back from");
            }
            told.join(", ")
        };
        let mut rows = vec![vec![
            called(&status, FACTORY),
            told(FACTORY, false),
            String::new(),
        ]];
        rows.extend(kept(&status).map(|v| {
            let version = text(v, "version");
            let told = told(&version, v["bad"] == true);
            vec![version, told, out.time(&v["createdAt"])]
        }));
        out.table(&["VERSION", "STATE", "MADE"], &rows);
        match offer {
            Err(e) => out.note(&format!("Not known if there is a newer one: {}", e.message)),
            Ok(offer) if !offer.linked => out.note(
                "Not known if there is a newer one: Console tells it, and this engine is not \
                 paired with it",
            ),
            Ok(offer) => {
                let newer = text(&offer.release, "version");
                if !newer.is_empty() {
                    let how = if offer.kept { "switch" } else { "download" };
                    out.line(&format!(
                        "There is a newer one: system version {how} {newer}"
                    ));
                }
                let needs = offer.needs;
                if !needs.is_empty() {
                    out.note(&format!("{needs} needs a newer image or package"));
                }
                if newer.is_empty() && needs.is_empty() {
                    out.line("There is no newer one");
                }
            }
        }
        Ok(Exit::Done)
    }

    fn download(&self, version: &str, no_wait: bool) -> Result<Exit> {
        let job = self.api.call(
            Does::Change,
            Method::POST,
            &format!("{}/download", self.base),
            &[],
            Some(&json!({ "version": version })),
        )?;
        self.taken(job, version, no_wait)
    }

    /// Its steps, told as they change, until it ends or is not waited for.
    /// A file's version is not known before it is read
    pub fn taken(&self, mut job: Value, called: &str, no_wait: bool) -> Result<Exit> {
        let out = self.out;
        let id = text(&job, "id");
        let mut told = String::new();
        let mut heard = Instant::now();
        loop {
            let stage = text(&job, "stage");
            if stage != told {
                out.tell_state(called, &stage);
                told.clone_from(&stage);
            }
            match stage.as_str() {
                "ready" => {
                    if out.json {
                        out.json(&job);
                    }
                    let version = text(&job, "version");
                    let version = if version.is_empty() { called } else { &version };
                    out.tell(&format!("Runs with: system version switch {version}"));
                    return Ok(Exit::Done);
                }
                "failed" => {
                    let mut failure = Failure::failed(format!("{called}: {}", text(&job, "error")));
                    failure.code = Some(text(&job, "code")).filter(|c| !c.is_empty());
                    return Err(failure);
                }
                _ => {}
            }
            if no_wait || !(self.rest)(EACH) {
                if out.json {
                    out.json(&job);
                } else if !no_wait {
                    out.note("Not waited for any longer, it goes on");
                }
                return Ok(Exit::Done);
            }
            match self.api.get(&self.base) {
                Ok(status) if text(&status["job"], "id") == id => {
                    job = status["job"].clone();
                    heard = Instant::now();
                }
                /* Restarted, or another begun since */
                Ok(_) => {
                    return Err(Failure::new(
                        Exit::Unknown,
                        "How it ended is not known. See `system version list`",
                    ));
                }
                Err(e) if e.is_passing() && heard.elapsed() < paced(AWAY) => {}
                Err(mut e) => {
                    e.exit = Exit::Unknown;
                    e.message = format!(
                        "It was begun, how it ended is not known: {}. See `system version list`",
                        e.message.trim_end_matches('.')
                    );
                    return Err(e);
                }
            }
        }
    }

    /// Which one it goes back to may not be told
    fn switch(
        &self,
        status: &Value,
        to: Option<&str>,
        operation: &str,
        body: Option<&Value>,
        no_wait: bool,
    ) -> Result<Exit> {
        let out = self.out;
        let from = text(status, "running");
        if to == Some(&from) {
            return Err(Failure::failed(format!(
                "{} runs already",
                called(status, &from)
            )));
        }
        let may = if self.remote {
            "switchable"
        } else {
            "supervised"
        };
        if status[may] == false {
            return Err(Failure::failed(format!(
                "The versions of {} are not switched: SyncBridge runs there by itself, with \
                 nothing to start another one",
                self.name
            )));
        }
        let question = match to {
            Some(to) => self.switch_question(status, &from, to)?,
            None => format!(
                "Restart SyncBridge on {} with the version that ran before {from}? Its workers \
                 may be stopped meanwhile",
                self.name
            ),
        };
        if !(self.confirm)(&question)? {
            return Ok(Exit::Failed);
        }
        let path = format!("{}/{operation}", self.base);
        self.api
            .call(Does::Change, Method::POST, &path, &[], body)?;
        let named = to.unwrap_or("the one before");
        if no_wait {
            if out.json {
                out.json(&json!({ "from": from, "to": to, "ended": false }));
            }
            out.tell(&format!("Switching to {named}: SyncBridge restarts"));
            return Ok(Exit::Done);
        }
        out.tell(&if self.remote {
            format!("Switching to {named}: SyncBridge restarts")
        } else {
            format!(
                "Switching to {named}: SyncBridge restarts, and the connection is lost meanwhile"
            )
        });
        self.switched(&from, to)
    }

    /// What it does to the workers, before it is asked
    fn switch_question(&self, status: &Value, from: &str, to: &str) -> Result<String> {
        let impact = self.impact(to)?;
        let mut lines = impact_told(&impact);
        let keeps = if to == FACTORY {
            &status["keepsWorkers"]
        } else {
            let one = kept(status).find(|v| text(v, "version") == to);
            one.map_or(&Value::Null, |v| &v["keepsWorkers"])
        };
        lines.push(if *keeps == true {
            "  The workers go on meanwhile".into()
        } else if self.remote && keeps.is_null() {
            "  The workers may be stopped meanwhile".into()
        } else {
            "  The workers are stopped, and those set to start by themselves are started again"
                .into()
        });
        self.out.note(&lines.join("\n"));
        Ok(format!(
            "Restart SyncBridge on {} with {to}, in place of {}?",
            self.name,
            called(status, from)
        ))
    }

    /// The old one answers for a moment yet: that it still runs tells
    /// something only once it was gone
    fn switched(&self, from: &str, to: Option<&str>) -> Result<Exit> {
        let out = self.out;
        let until = Instant::now() + paced(SWITCHED);
        let mut gone = false;
        let named = to.unwrap_or("the one before");
        let not_known = |why: &str| {
            Failure::new(
                Exit::Unknown,
                format!("The switch to {named} was begun, how it ended is not known: {why}"),
            )
        };
        while Instant::now() < until {
            if !(self.rest)(EACH) {
                out.note("Not waited for any longer, it goes on");
                return Ok(Exit::Done);
            }
            let status = match self.api.get(&self.base) {
                Ok(status) => status,
                Err(e) if e.status == Some(401) => {
                    return Err(not_known(&self.signed_out("`system version list`")));
                }
                Err(e) if e.is_passing() => {
                    /* Console itself, or a host that is busy, may not answer */
                    let direct = !self.remote && !self.api.is_through_gate();
                    gone |= direct || e.code.as_deref() == Some("HOST_NOT_CONNECTED");
                    continue;
                }
                Err(e) => return Err(not_known(&e.message)),
            };
            let running = text(&status, "running");
            if to.map_or(running != from, |to| running == to) {
                if out.json {
                    out.json(&json!({ "from": from, "to": running, "ended": true }));
                    return Ok(Exit::Done);
                }
                out.line(&format!("Running: {}", called(&status, &running)));
                if self.marked(&status, "trial") == running {
                    out.line("On trial: if it does not run well, the version before it comes back");
                }
                return Ok(Exit::Done);
            }
            if gone {
                let last = self
                    .history(&status)
                    .as_array()
                    /* Whichever way they are ordered */
                    .and_then(|h| h.iter().max_by_key(|h| text(h, "at")))
                    .map(|h| text(h, "reason"))
                    .filter(|r| !r.is_empty());
                let why = last.map_or_else(String::new, |r| format!(": {r}"));
                return Err(Failure::failed(format!(
                    "Not switched to {named}, {} runs{why}",
                    called(&status, &running)
                )));
            }
        }
        Err(not_known("it took too long. See `system version list`"))
    }

    /// One kept, the factory's, or the one Console offers
    fn show_version(&self, version: &str) -> Result<Exit> {
        let out = self.out;
        let status = self.api.get(&self.base)?;
        let one = kept(&status).find(|v| text(v, "version") == version);
        let offer = if one.is_none() && version != FACTORY {
            let release = self.offer()?.release;
            if text(&release, "version") != version {
                return Err(Failure::failed(format!(
                    "No version \"{version}\" is kept or offered (`system version list` tells them)"
                )));
            }
            Some(release)
        } else {
            None
        };
        let impact = match offer {
            /* Known once it is here */
            Some(_) => Value::Null,
            None => self.impact(version)?,
        };
        let about = offer.as_ref().or(one).cloned().unwrap_or_default();
        if out.json {
            out.json(&json!({ "version": about, "impact": impact }));
            return Ok(Exit::Done);
        }
        let running = text(&status, "running") == version;
        let size = about["size"].as_f64().map(size).unwrap_or_default();
        let state = if offer.is_some() {
            "not downloaded"
        } else if running {
            "running"
        } else if about["bad"] == true {
            "gone back from"
        } else {
            "kept"
        };
        out.fields(&[
            ("Version", called(&status, version)),
            ("State", state.into()),
            ("Made", out.time(&about["createdAt"])),
            ("Size", size),
        ]);
        let notes = text(&about, "notes");
        if !notes.trim().is_empty() {
            out.line("");
            out.line(notes.trim());
        }
        if offer.is_none() && !running {
            let lines = impact_told(&impact);
            out.line("");
            if lines.is_empty() {
                out.line("Switched to, the workers' apps stay as they are");
            } else {
                out.line("Switched to:");
                out.line(&lines.join("\n"));
            }
        }
        Ok(Exit::Done)
    }

    fn versions_history(&self) -> Result<Exit> {
        let out = self.out;
        let status = self.api.get(&self.base)?;
        let history = self.history(&status);
        if out.json {
            out.json(history);
            return Ok(Exit::Done);
        }
        let history = history.as_array().into_iter().flatten();
        let rows: Vec<Vec<String>> = history
            .map(|h| {
                ["from", "to", "event", "by", "reason"].iter().fold(
                    vec![out.time(&h["at"])],
                    |mut row, field| {
                        row.push(text(h, field));
                        row
                    },
                )
            })
            .collect();
        if rows.is_empty() {
            out.line("The version was never changed here");
        } else {
            out.table(&["TIME", "FROM", "TO", "WHAT", "BY", "WHY"], &rows);
        }
        Ok(Exit::Done)
    }

    /// By apt: not tried first, not gone back from
    pub fn system_update(&self, version: &str, plan: bool, no_wait: bool) -> Result<Exit> {
        let out = self.out;
        let before = self.api.get(&self.system)?;
        if before["possible"] != true {
            return Err(Failure::failed(format!(
                "Not updated by apt: {}. `system version download` brings a version another way",
                text(&before, "reason").trim_end_matches('.')
            )));
        }
        let status = self.api.get(&self.base)?;
        let from = text(&status, "factoryVersion");
        if from == version && !plan {
            return Err(Failure::failed(format!("{version} is installed already")));
        }
        out.note("Trying whether it would install: apt reads its lists again");
        let body = json!({ "version": version });
        let path = format!("{}/check", self.system);
        let sent = body.clone();
        let Some(tried) = wait_for(self.api, self.stopped, move |api| {
            api.call_within(
                INSTALL_TIME,
                Does::Read,
                Method::POST,
                &path,
                &[],
                Some(&sent),
            )
        })?
        else {
            return Err(Failure::failed("Stopped: nothing was changed"));
        };
        if tried["ok"] != true {
            return Err(Failure::failed(format!(
                "{version} would not install:\n{}",
                text(&tried, "output")
            )));
        }
        if plan {
            if out.json {
                out.json(&tried);
            } else {
                out.line(text(&tried, "output").trim());
                out.line(&format!("{version} would install"));
            }
            return Ok(Exit::Done);
        }
        if !(self.confirm)(&format!(
            "Install SyncBridge {version} on {} with apt, in place of {from}? SyncBridge stops \
             meanwhile. It is not on trial after, and does not go back by itself",
            self.name
        ))? {
            return Ok(Exit::Failed);
        }
        let path = self.system_install.clone();
        self.api
            .call(Does::Change, Method::POST, &path, &[], Some(&body))?;
        out.tell_state(version, "installing");
        if no_wait {
            if out.json {
                out.json(&json!({ "from": from, "to": version, "ended": false }));
            }
            return Ok(Exit::Done);
        }
        self.system_updated(&text(&before["last"], "startedAt"), version)
    }

    /// The record of the one before may be there yet: it is told by its start
    fn system_updated(&self, before: &str, version: &str) -> Result<Exit> {
        let out = self.out;
        let until = Instant::now() + paced(INSTALL_TIME);
        let not_known = |why: &str| {
            Failure::new(
                Exit::Unknown,
                format!("The update to {version} was begun, how it ended is not known: {why}"),
            )
        };
        while Instant::now() < until {
            if !(self.rest)(EACH) {
                out.note("Not waited for any longer, it goes on");
                return Ok(Exit::Done);
            }
            let last = match self.api.get(&self.system) {
                Ok(mut state) => state["last"].take(),
                Err(e) if e.status == Some(401) => {
                    return Err(not_known(&self.signed_out("`system show`")));
                }
                Err(e) if e.is_passing() => continue,
                Err(e) => return Err(not_known(&e.message)),
            };
            if text(&last, "startedAt") == before {
                continue;
            }
            match text(&last, "state").as_str() {
                "done" => {
                    if out.json {
                        out.json(&last);
                    }
                    out.tell_state(version, "installed");
                    return Ok(Exit::Done);
                }
                "failed" => {
                    return Err(Failure::failed(format!(
                        "{version} was not installed:\n{}",
                        text(&last, "log")
                    )));
                }
                _ => {}
            }
        }
        Err(not_known("it took too long. See `system show`"))
    }

    /// The last update by apt, in a line; none where there was none
    pub fn last_system_update(&self) -> String {
        /* Not every user may ask */
        let last = self.api.get(&self.system).unwrap_or_default()["last"].take();
        if !last.is_object() {
            return String::new();
        }
        format!(
            "to {}, {} ({})",
            text(&last, "version"),
            text(&last, "state"),
            self.out.time(&last["startedAt"])
        )
    }

    fn remove_version(&self, version: &str) -> Result<Exit> {
        let status = self.api.get(&self.base)?;
        if version == FACTORY {
            return Err(Failure::usage(
                "The version it was installed with is not removed",
            ));
        }
        if !kept(&status).any(|v| text(v, "version") == version) {
            return Err(Failure::failed(format!(
                "No version \"{version}\" is kept (`system version list` tells them)"
            )));
        }
        if !(self.confirm)(&format!("Remove version {version} from {}?", self.name))? {
            return Ok(Exit::Failed);
        }
        let path = format!("{}{}", self.one, encode(version));
        self.api
            .call(Does::Change, Method::DELETE, &path, &[], None)?;
        if self.out.json {
            self.out
                .json(&json!({ "version": version, "removed": true }));
        } else {
            self.out.line(&format!("Removed {version}"));
        }
        Ok(Exit::Done)
    }
}
