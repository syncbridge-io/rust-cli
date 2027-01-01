//! The engine and Console: how they are linked, pairing, and the workers taken
//! back from there
use serde_json::{Value, json};
use ureq::http::Method;

use super::manage::path_of;
use super::prompt::{ConsoleDo, Other, RestoreDo};
use super::values::VALUES;
use super::{Session, moving};
use sbcommon::api::{Api, Does, encode};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::ids;
use sbcommon::output::{Out, text};
use sbcommon::secrets::{ask_hidden, read_secret};

const RESTORE: &str = "/console/restore";

/// The workers that wait to be taken back
pub fn names(api: &Api) -> Vec<Other> {
    let told = api.get(RESTORE).unwrap_or_default();
    let of = |w| Other {
        id: text(w, "id"),
        ..Other::named(name_of(w))
    };
    waiting(&told).map(of).collect()
}

fn waiting(told: &Value) -> impl Iterator<Item = &Value> {
    let all = told["workers"].as_array().into_iter().flatten();
    all.filter(|w| w["state"] != "restored")
}

fn name_of(w: &Value) -> String {
    let name = text(w, "displayName");
    if name.is_empty() { text(w, "id") } else { name }
}

fn is(e: &Failure, codes: &[&str]) -> bool {
    e.code.as_deref().is_some_and(|c| codes.contains(&c))
}

fn count(n: &Value, one: &str) -> String {
    match n.as_u64().unwrap_or(0) {
        1 => format!("1 {one}"),
        n => format!("{n} {one}s"),
    }
}

/// What is lost here, as Console told it when it refused
fn replaces(why: &Value) -> String {
    let mut lost = vec![count(&why["workers"], "worker")];
    for (field, one) in [("variables", "variable"), ("secrets", "secret")] {
        if why["values"][field].as_u64().is_some_and(|n| n > 0) {
            lost.push(count(&why["values"][field], one));
        }
    }
    let settings = if why["keptSettings"] == true {
        " and settings"
    } else {
        ""
    };
    format!(
        "Console keeps {}{settings} of {}. Put them in place of what is here: {}?",
        count(&why["keptWorkers"], "worker"),
        text(why, "name"),
        lost.join(", ")
    )
}

impl Session {
    pub fn pairing(&self, action: ConsoleDo) -> Result<Exit> {
        match action {
            ConsoleDo::Show => self.tell_link(&self.api.get("/console")?),
            ConsoleDo::Pair { file, replace } => {
                let code = match file {
                    Some(file) => read_secret(&path_of(&file))?,
                    None => {
                        self.a_person("--file <file> reads the code")?;
                        ask_hidden("Pairing code, as Console tells it: ")?
                    }
                };
                return self.pair(code.trim(), replace);
            }
            ConsoleDo::Unpair { force } => return self.unpair(force),
            ConsoleDo::Restore { action } => return self.taken_back(action),
            ConsoleDo::Move { action } => return self.moving(action),
        }
        Ok(Exit::Done)
    }

    fn pair(&self, code: &str, replace: bool) -> Result<Exit> {
        if code.is_empty() {
            return Err(Failure::usage("No code was told. Nothing was changed"));
        }
        let send = |body: Value| {
            self.api.call(
                Does::Change,
                Method::POST,
                "/console/pair",
                &[],
                Some(&body),
            )
        };
        let told = match send(json!({ "code": code })) {
            /* The code is not used up: it is sent again with the answer */
            Err(e) if is(&e, &["HOST_NOT_FRESH"]) => {
                let why = e.details.map(|d| *d).unwrap_or_default();
                if !self.agreed(replace, &replaces(&why), "--replace")? {
                    return Ok(Exit::Failed);
                }
                send(json!({ "code": code, "replace": true }))?
            }
            told => told?,
        };
        if self.out.json {
            self.out.json(&told);
            return Ok(Exit::Done);
        }
        self.out.line(&format!("Paired as {}", text(&told, "name")));
        self.out.line(&format!(
            "Its fingerprint, the same as Console shows: {}",
            text(&told, "fingerprint")
        ));
        self.out
            .line("It connects now: `console show` tells how it goes");
        /* What it has of its own moves as it connects */
        let values = self.api.get(VALUES).unwrap_or_default();
        if values["state"] == "uploading" {
            self.out.line(
                "Its variables and secrets move to Console then, and may wait for you: \
                 `console show`",
            );
        }
        Ok(Exit::Done)
    }

    /// Asked apart from the command itself: `--yes` was said to that one, not
    /// knowing of this
    fn agreed(&self, told_so: bool, question: &str, option: &str) -> Result<bool> {
        if told_so {
            return Ok(true);
        }
        if !self.person {
            return Err(Failure::usage(format!(
                "{question} Nothing was changed: {option} agrees to it"
            )));
        }
        Out {
            yes: false,
            ..self.out
        }
        .confirm(question)
    }

    fn unpair(&self, force: bool) -> Result<Exit> {
        if self.console.is_some() {
            return Err(Failure::usage(
                "You came in through Console, and unpairing cuts that way: remove the host in \
                 Console, or unpair it from a sbgate on its own machine",
            ));
        }
        let now = self.api.get("/console")?;
        if now["paired"] != true {
            return Err(Failure::failed("It is not paired with Console"));
        }
        if !self.confirm(&format!(
            "Unpair {} from Console, where it is {}? The workspace's variables and secrets ({}) \
             are removed from here, and workers that use them will not start",
            self.name,
            text(&now, "name"),
            count(&now["secrets"], "secret")
        ))? {
            return Ok(Exit::Failed);
        }
        let send = |query: &[(&str, String)]| {
            self.api
                .call(Does::Change, Method::DELETE, "/console/pair", query, None)
        };
        let told = match send(&[]) {
            Err(e) if is(&e, &["CONSOLE_UNREACHABLE", "UNPAIR_NOT_TAKEN"]) => {
                let question = format!(
                    "{}. Unpair it here alone? Console goes on listing it",
                    e.message.trim_end_matches('.')
                );
                if !self.agreed(force, &question, "--force")? {
                    return Ok(Exit::Failed);
                }
                send(&[("force", "true".into())])?
            }
            told => told?,
        };
        if self.out.json {
            self.out.json(&told);
        } else {
            self.out.line("Unpaired from Console");
        }
        Ok(Exit::Done)
    }

    fn tell_link(&self, told: &Value) {
        let out = &self.out;
        let values = self.api.get(VALUES).ok();
        if out.json {
            let mut told = told.clone();
            if let Some(values) = &values {
                told["move"] = moving::told(values);
            }
            out.json(&told);
            return;
        }
        let replaced = &told["replaced"];
        out.fields(&[
            (
                "Paired",
                if told["paired"] == true {
                    format!("as {} {}", text(told, "name"), out.time(&told["pairedAt"]))
                        .trim()
                        .to_owned()
                } else {
                    "no".into()
                },
            ),
            ("State", text(told, "state")),
            ("Why", text(told, "reason")),
            ("Console", text(told, "url")),
            ("Its page", text(told, "pageUrl")),
            ("Fingerprint", text(told, "fingerprint")),
            (
                "Secrets",
                told["secrets"]
                    .as_u64()
                    .map(|n| format!("{n} of the workspace"))
                    .unwrap_or_default(),
            ),
            (
                "Values",
                values.as_ref().map(moving::place_of).unwrap_or_default(),
            ),
        ]);
        if replaced.is_object() {
            out.note(&format!(
                "Another machine has taken its place in Console, as {}, {}: its workers do not \
                 start here. What to do about it is told in the web UI",
                text(replaced, "name"),
                out.time(&replaced["at"])
            ));
        } else if told["paired"] != true {
            out.note("Console gives a code for it, and `console pair` asks for that");
        }
        if let Some(waits) = values.as_ref().and_then(moving::waits) {
            out.note(&waits);
        }
    }

    fn taken_back(&self, action: RestoreDo) -> Result<Exit> {
        let out = &self.out;
        match action {
            RestoreDo::Show => self.tell_restore(&self.api.get(RESTORE)?),
            RestoreDo::Retry => {
                let told = self.api.call(
                    Does::Change,
                    Method::POST,
                    &format!("{RESTORE}/retry"),
                    &[],
                    None,
                )?;
                self.tell_restore(&told);
                out.note("Tried again: `console restore show` tells how it goes");
            }
            RestoreDo::Forget { restored } => {
                let told = self.api.get(RESTORE)?;
                let w = one_of(&told, &restored)?;
                let (id, name) = (text(w, "id"), name_of(w));
                if !self.confirm(&format!(
                    "Give up {name} ({id}) on {}? It is removed from Console too, with the \
                     configuration kept there",
                    self.name
                ))? {
                    return Ok(Exit::Failed);
                }
                let path = format!("{RESTORE}/{}", encode(&id));
                self.api
                    .call(Does::Change, Method::DELETE, &path, &[], None)?;
                if out.json {
                    out.json(&json!({ "id": id, "forgotten": true }));
                } else {
                    out.line(&format!("Given up: {name} ({id})"));
                }
            }
        }
        Ok(Exit::Done)
    }

    fn tell_restore(&self, told: &Value) {
        let out = &self.out;
        if out.json {
            out.json(told);
            return;
        }
        let all = told["workers"].as_array().cloned().unwrap_or_default();
        if told["running"] == true {
            out.line("Workers are being taken back from Console");
        } else if all.is_empty() {
            out.line("No worker waits to be taken back from Console");
        }
        if !all.is_empty() {
            let rows: Vec<Vec<String>> = all
                .iter()
                .map(|w| {
                    let why = [text(w, "message"), text(w, "reason")];
                    vec![
                        name_of(w),
                        ids::short(&text(w, "id")).to_owned(),
                        text(w, "state"),
                        format!("{} {}", text(w, "packageName"), text(w, "packageVersion"))
                            .trim()
                            .to_owned(),
                        why.into_iter().find(|t| !t.is_empty()).unwrap_or_default(),
                    ]
                })
                .collect();
            out.table(&["NAME", "ID", "STATE", "PACKAGE", "WHY"], &rows);
        }
        let settings = &told["settings"];
        if settings.is_object() {
            let why = text(settings, "message");
            let why = if why.is_empty() {
                why
            } else {
                format!(": {why}")
            };
            out.line(&format!("Settings: {}{why}", text(settings, "state")));
        }
        let archive = text(told, "archive");
        if !archive.is_empty() {
            out.line(&format!("What was here before is kept in {archive}"));
        }
    }
}

fn one_of<'a>(told: &'a Value, said: &str) -> Result<&'a Value> {
    let all: Vec<&Value> = waiting(told).collect();
    let by = |is: &dyn Fn(&Value) -> bool| -> Vec<&'a Value> {
        all.iter().copied().filter(|w| is(w)).collect()
    };
    let low = said.to_lowercase();
    let mut fit = by(&|w| text(w, "id") == said);
    if fit.is_empty() {
        fit = by(&|w| name_of(w).to_lowercase() == low);
    }
    if fit.is_empty() {
        fit = by(&|w| ids::begins(&text(w, "id"), said));
    }
    match fit[..] {
        [w] => Ok(w),
        [] => Err(Failure::failed(format!(
            "No worker \"{said}\" waits (`console restore show` tells them){}",
            ids::meant(all.iter().map(|w| name_of(w)), said)
        ))),
        _ => Err(Failure::usage(format!(
            "{} that wait are \"{said}\". Give more of one's id: {}",
            fit.len(),
            fit.iter()
                .map(|w| text(w, "id"))
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}
