//! What a plugin offers to be done, and what it asks: a question waits until
//! one with the permission answers it, and may come as an action runs
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use serde_json::{Map, Value, json};
use ureq::http::Method;

use super::actions::{GaveUp, choices_of, choose, read_value, typed_as};
use super::plugins::{PLUGINS, list_of};
use super::prompt::{Other, PluginActionDo, typed};
use super::{Session, interrupted};
use sbcommon::api::{Api, Does, INSTALL_TIME, encode};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::ids::meant;
use sbcommon::output::{Out, one_text, text};
use sbcommon::pace::{paced, sleep};
use sbcommon::settings::SECRET_TYPED;

/// As an action runs, its plugin is looked at this often: what it asks, how
/// far it is
const LOOKS: Duration = Duration::from_millis(500);

/// Not seen this many times one after another: it is given up
const MOST_UNSEEN: usize = 60;

fn of_one(api: &Api, plugin: &str, what: &str, name: &str) -> Vec<Other> {
    let all = api.list(PLUGINS, &[]).unwrap_or_default();
    let one = all.iter().find(|p| text(p, "name") == plugin);
    one.into_iter()
        .flat_map(|p| list_of(&p[what]))
        .flat_map(|x| match what {
            "questions" => list_of(&x["choices"]).to_vec(),
            _ => vec![x.clone()],
        })
        .map(|x| Other::named(text(&x, name)))
        .collect()
}

pub fn names(api: &Api, plugin: &str) -> Vec<Other> {
    of_one(api, plugin, "actions", "name")
}

pub fn choices(api: &Api, plugin: &str) -> Vec<Other> {
    of_one(api, plugin, "questions", "value")
}

/// How it does, as it tells: `Downloading (40%)`
pub fn doing(p: &Value) -> String {
    let of = &p["activity"];
    let message = match text(of, "message") {
        message if message.is_empty() => text(of, "state"),
        message => message,
    };
    match of["progress"].as_f64() {
        /* By tens: a line for each is told as it goes */
        Some(part) => format!("{message} ({:.0}%)", (part * 10.0).floor() * 10.0),
        None => message,
    }
}

/// The values told with `--set name=value`, as their fields take them
fn told(fields: &Map<String, Value>, set: &[String]) -> Result<Map<String, Value>> {
    let mut values = Map::new();
    for said in set {
        let Some((name, value)) = said.split_once('=') else {
            return Err(Failure::usage("--set takes a field's <name>=<value>"));
        };
        let Some(field) = fields.get(name) else {
            return Err(Failure::usage(format!(
                "It has no field \"{name}\"{}",
                meant(fields.keys().cloned(), name)
            )));
        };
        if field["type"] == "secret" {
            let mut e = Failure::usage(format!(
                "{name} is a secret: it is not typed on the command's line, but asked for"
            ));
            /* Nor is the line kept */
            e.code = Some(SECRET_TYPED.into());
            return Err(e);
        }
        let choices = choices_of(field, &Value::Null);
        let is_list = field["isArray"] == true;
        let read = if choices.is_empty() || is_list {
            read_value(&text(field, "type"), is_list, value)
        } else {
            match choose(&choices, value) {
                Some(value) => Ok(value),
                None if field["enumStrict"] == false => Ok(json!(value)),
                None => {
                    let all: Vec<String> = choices.iter().map(|(v, _)| typed_as(v)).collect();
                    Err(format!("one of {}", all.join(", ")))
                }
            }
        };
        let value = read.map_err(|what| Failure::usage(format!("{name} is {what}")))?;
        values.insert(name.to_owned(), value);
    }
    Ok(values)
}

/// A plugin is given a long number as a number, as the web UI sends it
fn as_sent(fields: &Map<String, Value>, values: &mut Map<String, Value>) {
    for (name, value) in values {
        if fields[name]["type"] == "bigint"
            && let Some(number) = value.as_str().and_then(|v| v.trim().parse::<i64>().ok())
        {
            *value = json!(number);
        }
    }
}

impl Session {
    pub fn plugin_action(&self, action: PluginActionDo) -> Result<Exit> {
        match action {
            PluginActionDo::List { plugin } => {
                let p = self.one_plugin(&plugin)?;
                if self.out.json {
                    self.out.json(&json!(list_of(&p["actions"])));
                } else if !self.tell_actions(&p) {
                    self.out.line(&if p["status"] == "active" {
                        format!("{plugin} offers no action")
                    } else {
                        format!("{plugin} does not run, and offers its actions as it runs")
                    });
                }
                Ok(Exit::Done)
            }
            PluginActionDo::Run {
                plugin,
                plugin_action,
                set,
            } => self.run_of_plugin(&plugin, &plugin_action, &set),
        }
    }

    /// Whether it has some
    pub fn tell_actions(&self, p: &Value) -> bool {
        let rows: Vec<Vec<String>> = list_of(&p["actions"])
            .iter()
            .map(|a| {
                let fields: Vec<&String> = a["input"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|(name, _)| name)
                    .collect();
                let fields: Vec<&str> = fields.into_iter().map(String::as_str).collect();
                let does = [one_text(&a["label"]), one_text(&a["description"])];
                let does: Vec<String> = does.into_iter().filter(|t| !t.is_empty()).collect();
                let running = if a["running"] == true { "running" } else { "" };
                vec![
                    text(a, "name"),
                    running.into(),
                    fields.join(", "),
                    does.join(": "),
                ]
            })
            .collect();
        if !rows.is_empty() {
            self.out.table(&["ACTION", "NOW", "ASKS", "DOES"], &rows);
        }
        !rows.is_empty()
    }

    fn run_of_plugin(&self, plugin: &str, said: &str, set: &[String]) -> Result<Exit> {
        let p = self.one_plugin(plugin)?;
        if p["status"] != "active" {
            return Err(Failure::failed(format!(
                "{plugin} does not run: `plugin show {plugin}` tells why"
            )));
        }
        let all = list_of(&p["actions"]);
        let Some(action) = all.iter().find(|a| text(a, "name") == said) else {
            return Err(Failure::failed(format!(
                "{plugin} has no action \"{said}\" (`plugin action list {plugin}` tells them){}",
                meant(all.iter().map(|a| text(a, "name")), said)
            )));
        };
        let label = one_text(&action["label"]);
        let Some(input) = self.form(&label, &action["input"], set)? else {
            return Err(Failure::failed("Given up. Nothing was run"));
        };
        let asks = one_text(&action["confirm"]);
        if !asks.is_empty() || action["danger"] == true {
            let question = if asks.is_empty() {
                format!("{plugin}: {label}? It cannot easily be undone")
            } else {
                format!("{plugin}: {asks}")
            };
            if !self.confirm(&question)? {
                return Ok(Exit::Failed);
            }
        }
        let body = match input {
            Some(input) => json!({ "input": input }),
            None => json!({}),
        };
        let Some(mut told) = self.goes_on(plugin, said, body)? else {
            return Ok(Exit::Unknown);
        };
        let told = told["payload"].take();
        if self.out.json {
            self.out.json(&told);
        } else {
            let message = one_text(&told["message"]);
            let message = if message.is_empty() { "Done" } else { &message };
            self.out.line(&format!("{plugin}: {message}"));
        }
        Ok(Exit::Done)
    }

    /// Until the action ends. What its plugin asks meanwhile holds it: it is
    /// answered here. None: no longer waited for
    fn goes_on(&self, plugin: &str, action: &str, body: Value) -> Result<Option<Value>> {
        let path = format!("{PLUGINS}/{}/actions/{}", encode(plugin), encode(action));
        let (api, (tell, ended)) = (self.api.clone(), mpsc::channel());
        std::thread::spawn(move || {
            let run = (Does::Change, Method::POST);
            tell.send(api.call_within(INSTALL_TIME, run.0, run.1, &path, &[], Some(&body)))
        });
        /* `--yes` was said to the action, not to what it asks on the way */
        let asking = Session {
            out: Out {
                yes: false,
                ..self.out
            },
            ..self.clone()
        };
        /* Its answer did not come, and it may still run: it is looked at */
        let mut lost: Option<Failure> = None;
        let (mut last, mut unseen) = (String::new(), 0);
        loop {
            if lost.is_some() {
                sleep(LOOKS);
            } else {
                match ended.recv_timeout(paced(LOOKS)) {
                    Err(RecvTimeoutError::Timeout) => {}
                    Ok(Err(e)) if e.exit == Exit::Unknown => lost = Some(e),
                    Ok(answer) => return answer.map(Some),
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(Failure::new(Exit::Unknown, "How it ended is not known"));
                    }
                }
            }
            if interrupted() {
                self.out.note(&format!(
                    "No longer waited for, and it goes on: `plugin show {plugin}` tells how"
                ));
                return Ok(None);
            }
            let p = match (self.one_plugin(plugin), lost.take()) {
                (Ok(p), was) => {
                    unseen = 0;
                    lost = was;
                    p
                }
                (Err(_), Some(was)) if unseen >= MOST_UNSEEN => return Err(was),
                (Err(_), was) => {
                    unseen += 1;
                    lost = was;
                    continue;
                }
            };
            let of = list_of(&p["actions"]).iter();
            let runs = of.filter(|a| a["running"] == true);
            if lost.is_some() && !runs.map(|a| text(a, "name")).any(|n| n == action) {
                let now = doing(&p);
                return Err(Failure::new(
                    Exit::Unknown,
                    format!("{action} is over, and its answer did not come. {plugin} now: {now}"),
                ));
            }
            let Some(question) = list_of(&p["questions"]).first() else {
                let now = doing(&p);
                if now != last && !now.is_empty() {
                    self.out.note(&format!("  {now}"));
                    last = now;
                }
                continue;
            };
            if !self.person {
                return Err(Failure::new(
                    Exit::Unknown,
                    format!(
                        "It was begun, and may wait: {plugin} asks \"{}\", and no one is there \
                         to answer. `plugin answer {plugin} <choice>` does",
                        text(question, "title")
                    ),
                ));
            }
            let Some(answer) = asking.answer_to(plugin, question, None, &[])? else {
                self.out.note(&format!(
                    "Not answered: it waits until it is, with `plugin answer {plugin}`"
                ));
                return Ok(None);
            };
            if let Err(e) = self.send_answer(plugin, &answer) {
                /* Another answered it, or it is asked again */
                self.out.note(&e.message);
            }
        }
    }

    pub fn answer_plugin(
        &self,
        plugin: &str,
        choice: Option<&str>,
        which: Option<&str>,
        set: &[String],
    ) -> Result<Exit> {
        let p = self.one_plugin(plugin)?;
        let all = list_of(&p["questions"]);
        let ids = || all.iter().map(|q| text(q, "id"));
        let question = match (which, all) {
            (_, []) => return Err(Failure::failed(format!("{plugin} asks nothing now"))),
            (None, [one]) => one,
            (None, _) => {
                let ids: Vec<String> = ids().collect();
                return Err(Failure::usage(format!(
                    "{plugin} asks {} questions. Tell which: --question {}",
                    ids.len(),
                    ids.join(" or ")
                )));
            }
            (Some(id), _) => all.iter().find(|q| text(q, "id") == id).ok_or_else(|| {
                Failure::failed(format!("{plugin} asks no \"{id}\" now{}", meant(ids(), id)))
            })?,
        };
        let Some(answer) = self.answer_to(plugin, question, choice, set)? else {
            return Err(Failure::failed("Not answered"));
        };
        let mut now = self.send_answer(plugin, &answer)?;
        if self.out.json {
            self.out.json(&now["payload"].take());
        } else {
            self.out.line(&format!("{plugin}: answered"));
        }
        Ok(Exit::Done)
    }

    fn send_answer(&self, plugin: &str, answer: &Value) -> Result<Value> {
        let path = format!("{PLUGINS}/{}/answer", encode(plugin));
        self.api
            .call(Does::Change, Method::POST, &path, &[], Some(answer))
    }

    pub fn tell_question(&self, question: &Value, tell: &dyn Fn(&str)) {
        let about = one_text(&question["text"]);
        if !about.is_empty() {
            tell(&format!("  {about}"));
        }
        let link = &question["link"];
        if link.is_object() {
            tell(&format!("  {}: {}", text(link, "label"), text(link, "url")));
        }
        for c in list_of(&question["choices"]) {
            let more = match (c["primary"] == true, c["danger"] == true) {
                (_, true) => " (cannot easily be undone)",
                (true, _) => " (suggested)",
                _ => "",
            };
            tell(&format!(
                "  {}  {}{more}",
                text(c, "value"),
                text(c, "label")
            ));
        }
    }

    /// The question is told whole before it is answered, one's `said` on the
    /// command's line too. None: not answered
    fn answer_to(
        &self,
        plugin: &str,
        question: &Value,
        said: Option<&str>,
        set: &[String],
    ) -> Result<Option<Value>> {
        let title = one_text(&question["title"]);
        self.out.note(&format!("{plugin} asks: {title}"));
        self.tell_question(question, &|line| self.out.note(line));
        let mut answer = json!({ "id": text(question, "id") });
        let all = list_of(&question["choices"]);
        let find = |said: &str| {
            let is = |c: &&Value, f: &str| text(c, f).eq_ignore_ascii_case(said);
            let exact = all.iter().find(|c| text(c, "value") == said);
            exact.or_else(|| all.iter().find(|c| is(c, "value") || is(c, "label")))
        };
        let values = || {
            let all: Vec<String> = all.iter().map(|c| text(c, "value")).collect();
            all.join(", ")
        };
        let mut chosen = None;
        if all.is_empty() {
            if let Some(said) = said {
                return Err(Failure::usage(format!(
                    "It has no answers to choose from: \"{said}\" is not one"
                )));
            }
        } else if let Some(said) = said {
            chosen = Some(find(said).ok_or_else(|| {
                Failure::usage(format!(
                    "\"{said}\" is not one of its answers: {}",
                    values()
                ))
            })?);
        } else {
            if !self.person {
                return Err(Failure::usage(format!(
                    "Tell the answer, one of: {}",
                    values()
                )));
            }
            while chosen.is_none() {
                let ask = format!("Answer ({}): ", values());
                let typed = self.out.ask(&ask, "").unwrap_or_default();
                if typed.trim().is_empty() {
                    return Ok(None);
                }
                chosen = find(typed.trim());
            }
        }
        if let Some(c) = chosen {
            answer["choice"] = json!(text(c, "value"));
        }
        /* Another than the suggested one leaves the form as it is, as a
         * "Decline" beside an "Accept" */
        let suggested = all.iter().any(|c| c["primary"] == true);
        let is_filled = chosen.is_none_or(|c| c["primary"] == true || !suggested);
        if is_filled {
            let Some(form) = self.form(&title, &question["input"], set)? else {
                return Ok(None);
            };
            if let Some(form) = form {
                answer["values"] = form;
            }
        } else if !set.is_empty() {
            return Err(Failure::usage("That answer takes no --set"));
        }
        let danger = chosen.is_some_and(|c| c["danger"] == true);
        let is_typed =
            self.person && said.is_none() && (chosen.is_some() || !question["input"].is_null());
        if !is_typed || danger {
            let what = chosen.map_or("it".into(), |c| format!("\"{}\"", text(c, "label")));
            if !self.confirm(&format!("Answer {plugin} with {what} on {}?", self.name))? {
                return Ok(None);
            }
        }
        Ok(Some(answer))
    }

    /// A form's values: those told, the rest typed. None: given up. Inside,
    /// None: it has no form
    fn form(&self, title: &str, fields: &Value, set: &[String]) -> Result<Option<Option<Value>>> {
        let empty = Map::new();
        let all = fields.as_object().unwrap_or(&empty);
        let mut values = told(all, set)?;
        if all.is_empty() {
            return Ok(Some(None));
        }
        let mut rest = all.clone();
        rest.retain(|name, f| !values.contains_key(name) && f["ignored"] != true);
        let needed =
            |f: &Value| f["required"] == true && f["default"].is_null() && f["type"] != "boolean";
        let lacks: Vec<&String> = rest
            .iter()
            .filter(|(_, f)| needed(f))
            .map(|(n, _)| n)
            .collect();
        let is_asked = !rest.is_empty() && self.person && !(self.out.yes && lacks.is_empty());
        if is_asked {
            self.out.note(&format!(
                "{title}\nCtrl-C gives up, an empty line leaves out"
            ));
            match self.fields(&rest, &Value::Null, &Value::Null, "")? {
                Ok(typed) => values.extend(typed.as_object().cloned().unwrap_or_default()),
                Err(GaveUp) => return Ok(None),
            }
        } else if let [first, ..] = &lacks[..] {
            let how = if rest[*first]["type"] == "secret" {
                "a secret is typed alone, and no one is there"
            } else {
                "--set <name>=<value> tells it"
            };
            let lacks: Vec<String> = lacks.iter().map(|n| typed(n)).collect();
            return Err(Failure::usage(format!(
                "It needs {}: {how}",
                lacks.join(", ")
            )));
        }
        for (name, f) in &rest {
            /* One emptied is left out */
            if values.contains_key(name) || is_asked {
                continue;
            }
            if !f["default"].is_null() {
                values.insert(name.clone(), f["default"].clone());
            } else if f["type"] == "boolean" {
                values.insert(name.clone(), json!(false));
            }
        }
        as_sent(all, &mut values);
        Ok(Some(Some(Value::Object(values))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_what_is_told_as_its_field_does() {
        let fields = json!({
            "port": { "type": "integer" }, "long": { "type": "bigint" },
            "mode": { "enumValues": ["Fast", "slow"] }, "on": { "type": "boolean" },
            "key": { "type": "secret" }, "source": {},
        });
        let fields = fields.as_object().unwrap();
        let of = |set: &[&str]| {
            let set: Vec<String> = set.iter().map(|s| s.to_string()).collect();
            told(fields, &set).map(|mut v| {
                as_sent(fields, &mut v);
                Value::Object(v)
            })
        };
        assert_eq!(
            of(&["port=7", "long=8", "mode=fast", "on=yes", "source=/a=b"]).unwrap(),
            json!({ "port": 7, "long": 8, "mode": "Fast", "on": true, "source": "/a=b" })
        );
        for (set, why) in [
            ("port=x", "a whole number"),
            ("mode=x", "one of Fast, slow"),
            ("sour=1", "Did you mean source?"),
            ("port", "<name>=<value>"),
        ] {
            let e = of(&[set]).unwrap_err().message;
            assert!(e.contains(why), "{e}");
        }
        let e = of(&["key=hunter2"]).unwrap_err().message;
        assert!(!e.contains("hunter2"), "{e}");
        assert!(!of(&["hunter2"]).unwrap_err().message.contains("hunter2"));
    }

    #[test]
    fn tells_how_far_it_is_by_tens() {
        let of = |progress: Value| {
            doing(
                &json!({ "activity": { "state": "busy", "message": "Downloading", "progress": progress } }),
            )
        };
        assert_eq!(of(json!(0.47)), "Downloading (40%)");
        assert_eq!(of(Value::Null), "Downloading");
        assert_eq!(doing(&json!({ "activity": { "state": "ready" } })), "ready");
    }
}
