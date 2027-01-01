//! The actions of a dashboard's cards: their worker runs one, and may ask who
//! ran it for something on the way. One is never run again by itself
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Map, Value, json};
use ureq::http::Method;

use super::Session;
use super::prompt::ActionDo;
use sbcommon::api::{Api, Does, encode};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::output::{clean, one_text, text};
use sbcommon::secrets::ask_hidden;
use sbcommon::workers::name_of;

/// Of a list, this many are told before one is chosen
const CHOICES: usize = 30;

/// An action a card has now
struct Offered {
    widget: String,
    card: String,
    action: String,
    label: String,
}

/// Those of the cards that have one now
fn offered(all: &Value) -> Vec<Offered> {
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let mut found = vec![];
    for dashboard in list(&all["dashboards"]) {
        for widget in list(&dashboard["widgets"]) {
            let declared = list(&widget["properties"]["actions"]);
            let path = text(&widget, "path");
            for row in list(&all["data"][&path]["rows"]) {
                for action in list(&row["actions"]) {
                    let Some(of) = declared.iter().find(|a| a["name"] == action) else {
                        continue;
                    };
                    found.push(Offered {
                        widget: path.clone(),
                        card: text(&row, "key"),
                        action: text(of, "name"),
                        label: one_text(&of["label"]),
                    });
                }
            }
        }
    }
    found
}

/// What was typed for a field, as its kind is sent; None: nothing
pub(super) fn read_value(
    kind: &str,
    is_list: bool,
    typed: &str,
) -> std::result::Result<Value, String> {
    if is_list {
        let each = typed.split(',').map(str::trim).filter(|t| !t.is_empty());
        let each: std::result::Result<Vec<_>, _> =
            each.map(|t| read_value(kind, false, t)).collect();
        return each.map(Value::Array);
    }
    match kind {
        "number" => match typed.parse::<f64>() {
            Ok(n) if n.is_finite() => Ok(json!(n)),
            _ => Err("a number".into()),
        },
        "integer" => typed
            .parse::<i64>()
            .map(|n| json!(n))
            .map_err(|_| "a whole number".into()),
        "boolean" => match typed.to_lowercase().as_str() {
            "yes" | "y" | "true" | "on" => Ok(json!(true)),
            "no" | "n" | "false" | "off" => Ok(json!(false)),
            _ => Err("yes or no".into()),
        },
        _ => Ok(json!(typed)),
    }
}

/// As a person would type it
pub(super) fn typed_as(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(true) => "yes".into(),
        Value::Bool(false) => "no".into(),
        Value::String(s) => s.clone(),
        Value::Array(all) => all.iter().map(typed_as).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

/// What may be chosen: what is sent, what is shown of it
pub(super) fn choices_of(field: &Value, given: &Value) -> Vec<(Value, String)> {
    if let Some(given) = given.as_array() {
        return given
            .iter()
            .map(|c| (c["value"].clone(), one_text(&c["label"])))
            .collect();
    }
    let own = field["enumValues"].as_array().into_iter().flatten();
    own.map(|v| (v.clone(), String::new())).collect()
}

/// By what is sent, or by what is shown
pub(super) fn choose(choices: &[(Value, String)], typed: &str) -> Option<Value> {
    let same = |a: &str| a.eq_ignore_ascii_case(typed);
    choices
        .iter()
        .find(|(value, _)| typed_as(value) == typed)
        .or_else(|| {
            let shown = |(value, label): &&(Value, String)| same(&typed_as(value)) || same(label);
            choices.iter().find(shown)
        })
        .map(|(value, _)| value.clone())
}

/// The person gave up
pub(super) struct GaveUp;

impl Session {
    pub fn action(&self, action: ActionDo) -> Result<Exit> {
        match action {
            ActionDo::List { worker } => self.list_actions(&self.find(&worker)?),
            ActionDo::Run {
                worker,
                widget,
                card,
                action,
            } => {
                let what = json!({ "widget": widget, "key": card, "action": action });
                self.run_action(&self.find(&worker)?, what)
            }
        }
    }

    fn list_actions(&self, worker: &Value) -> Result<Exit> {
        let out = &self.out;
        let all = self.dashboards(&text(worker, "id"))?;
        let found = offered(&all);
        if out.json {
            let each = found.iter().map(|o| {
                json!({ "widget": o.widget, "card": o.card, "action": o.action, "label": o.label })
            });
            out.json(&each.collect());
            return Ok(Exit::Done);
        }
        if found.is_empty() {
            out.line(&format!("No card of {} has an action now", name_of(worker)));
            return Ok(Exit::Done);
        }
        let rows: Vec<Vec<String>> = found
            .into_iter()
            .map(|o| vec![o.widget, o.card, o.action, o.label])
            .collect();
        out.table(&["WIDGET", "CARD", "ACTION", "DOES"], &rows);
        Ok(Exit::Done)
    }

    fn run_action(&self, worker: &Value, what: Value) -> Result<Exit> {
        let path = format!("/worker@{}/dashboards/actions", encode(&text(worker, "id")));
        let mut step = self.step(&path, what)?;
        while step["status"] == "ask" {
            let run = step["run"].clone();
            let asked = self.answer(&step["ask"]);
            let (answer, why) = match asked {
                Ok(Ok(answer)) => (answer, None),
                Ok(Err(GaveUp)) => (Value::Null, Some(Failure::failed("Given up"))),
                Err(e) => (Value::Null, Some(e)),
            };
            let next = self.step(&path, json!({ "run": run, "answer": answer }));
            if let Some(mut why) = why {
                /* Its worker's last word on it, if it has one */
                if let Ok(end) = next {
                    let last = one_text(&end["message"]);
                    if !last.is_empty() {
                        why.message += &format!(": {last}");
                    }
                }
                return Err(why);
            }
            step = next?;
        }
        self.tell_end(&step)
    }

    fn tell_end(&self, step: &Value) -> Result<Exit> {
        let message = one_text(&step["message"]);
        match step["status"].as_str() {
            Some("done") => {
                if self.out.json {
                    self.out.json(step);
                } else if message.is_empty() {
                    self.out.line("Done");
                } else {
                    self.out.line(&message);
                }
                Ok(Exit::Done)
            }
            Some("failed") => {
                let code = text(step, "code");
                let mut failure = Failure::failed(match code.as_str() {
                    "DASHBOARD_ACTION_NOT_RUNNING" => "The worker does not run".into(),
                    "DASHBOARD_ACTION_NOT_FOUND"
                    | "DASHBOARD_ACTION_ROW_GONE"
                    | "DASHBOARD_ACTION_NOT_OFFERED" => {
                        "The card has no such action now (`worker dashboard action list <worker>` tells them)"
                            .into()
                    }
                    "DASHBOARD_ACTION_RUNNING" if message.is_empty() => {
                        "It runs for that card already".into()
                    }
                    _ if message.is_empty() => "The action failed".to_owned(),
                    _ => message,
                });
                failure.code = Some(code).filter(|c| !c.is_empty());
                Err(failure)
            }
            _ => Err(Failure::new(
                Exit::Unknown,
                "The worker has not told how it ended: the action may have been done, or go on. \
                 Look before running it again",
            )),
        }
    }

    /// One step of a run. Left on the way, what it asks later is given up:
    /// it would wait for minutes, and hold its card
    fn step(&self, path: &str, body: Value) -> Result<Value> {
        let left = Arc::new(AtomicBool::new(false));
        let (is_left, at) = (left.clone(), path.to_owned());
        let send = move |api: &Api, body: &Value| {
            api.call(Does::Change, Method::POST, &at, &[], Some(body))
        };
        let step = self.wait_for(move |api| {
            let step = send(api, &body)?;
            if is_left.load(Ordering::Relaxed) && step["status"] == "ask" {
                let _ = send(api, &json!({ "run": step["run"], "answer": null }));
            }
            Ok(step)
        });
        if let Ok(None) = step {
            left.store(true, Ordering::Relaxed);
        }
        step?.ok_or_else(|| {
            Failure::new(
                Exit::Unknown,
                "Not waited for any longer: the action may still be done",
            )
        })
    }

    /// What its worker asks, typed
    fn answer(&self, ask: &Value) -> Result<std::result::Result<Value, GaveUp>> {
        let title = one_text(&ask["title"]);
        let title = if title.is_empty() {
            "Go on?".to_owned()
        } else {
            title
        };
        let fields = ask["variables"].as_object().filter(|v| !v.is_empty());
        if fields.is_none() && self.out.yes {
            return Ok(Ok(json!(true)));
        }
        if !self.person {
            return Err(Failure::usage(format!(
                "The action asks \"{title}\", and no one is there to answer: given up"
            )));
        }
        for issue in [one_text(&ask["error"])]
            .into_iter()
            .filter(|e| !e.is_empty())
            .chain(
                ask["issues"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|i| format!("{}: {}", text(i, "field"), text(i, "message"))),
            )
        {
            self.out.note(&issue);
        }
        let Some(fields) = fields else {
            let yes = self.confirm(&title)?;
            return Ok(if yes { Ok(json!(true)) } else { Err(GaveUp) });
        };
        self.out.note(&format!(
            "{title}\nCtrl-C gives up, an empty line leaves out"
        ));
        self.fields(fields, &ask["values"], &ask["choices"], "")
    }

    pub(super) fn fields(
        &self,
        fields: &Map<String, Value>,
        values: &Value,
        choices: &Value,
        under: &str,
    ) -> Result<std::result::Result<Value, GaveUp>> {
        let mut answer = json!({});
        for (name, field) in fields {
            let label = match one_text(&field["label"]) {
                label if label.is_empty() => name.clone(),
                label => label,
            };
            let label = format!("{under}{label}");
            if let Some(its) = field["variables"].as_object() {
                let under = format!("{label} / ");
                match self.fields(its, &values[name], &Value::Null, &under)? {
                    Ok(group) => answer[name] = group,
                    Err(GaveUp) => return Ok(Err(GaveUp)),
                }
                continue;
            }
            match self.field(&label, field, &values[name], &choices[name])? {
                Ok(Value::Null) => {}
                Ok(value) => answer[name] = value,
                Err(GaveUp) => return Ok(Err(GaveUp)),
            }
        }
        Ok(Ok(answer))
    }

    fn field(
        &self,
        label: &str,
        field: &Value,
        value: &Value,
        choices: &Value,
    ) -> Result<std::result::Result<Value, GaveUp>> {
        let about = one_text(&field["description"]);
        if !about.is_empty() {
            self.out.note(&format!("  {about}"));
        }
        /* One given as it runs is chosen from; its own may be but suggested */
        let is_strict = choices.is_array() || field["enumStrict"] != false;
        let choices = choices_of(field, choices);
        for (value, label) in choices.iter().take(CHOICES) {
            self.out.note(&format!("  {}  {label}", typed_as(value)));
        }
        if choices.len() > CHOICES {
            self.out
                .note(&format!("  and {} more", choices.len() - CHOICES));
        }
        let (kind, is_list) = (text(field, "type"), field["isArray"] == true);
        let own = if value.is_null() {
            &field["default"]
        } else {
            value
        };
        let begin = typed_as(own);
        let hint = match (kind.as_str(), is_list) {
            ("boolean", _) => " (yes or no)",
            (_, true) => " (commas between)",
            _ => "",
        };
        let is_needed = field["required"] == true;
        /* It is not shown, so what it has is kept but by another typed */
        let is_kept = kind == "secret" && !own.is_null();
        let hint = if is_kept {
            " (an empty line keeps what it has)"
        } else {
            hint
        };
        let mark = if is_needed { "*" } else { "" };
        let ask = format!("{}{mark}{hint}: ", clean(label));
        loop {
            /* A secret is seen by no one, the one it had neither */
            let typed = if kind == "secret" {
                ask_hidden(&ask).ok()
            } else {
                self.out.ask(&ask, &begin)
            };
            let Some(typed) = typed else {
                return Ok(Err(GaveUp));
            };
            let typed = typed.trim().to_owned();
            if typed.is_empty() {
                if is_kept {
                    return Ok(Ok(own.clone()));
                }
                if is_needed {
                    self.out.note("It is needed");
                    continue;
                }
                return Ok(Ok(Value::Null));
            }
            if choices.is_empty() {
                match read_value(&kind, is_list, &typed) {
                    Ok(value) => return Ok(Ok(value)),
                    Err(what) => self.out.note(&format!("It is {what}")),
                }
                continue;
            }
            let parts: Vec<&str> = if is_list {
                let each = typed.split(',').map(str::trim);
                each.filter(|t| !t.is_empty()).collect()
            } else {
                vec![&typed]
            };
            let chosen: Option<Vec<Value>> = parts
                .iter()
                .map(|t| choose(&choices, t).or_else(|| (!is_strict).then(|| json!(t))))
                .collect();
            match chosen {
                Some(all) if is_list => return Ok(Ok(Value::Array(all))),
                Some(mut all) => return Ok(Ok(all.pop().unwrap_or_default())),
                None => self.out.note("It is one of those above"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_is_typed_by_its_kind() {
        let read = |kind, list, typed| read_value(kind, list, typed);
        assert_eq!(read("integer", false, "7"), Ok(json!(7)));
        assert!(read("integer", false, "7.5").is_err());
        assert_eq!(read("number", false, "7.5"), Ok(json!(7.5)));
        assert!(read("number", false, "NaN").is_err());
        assert_eq!(read("boolean", false, "No"), Ok(json!(false)));
        assert!(read("boolean", false, "maybe").is_err());
        /* More digits than a number holds stay as they are */
        assert_eq!(
            read("bigint", false, "9007199254740993"),
            Ok(json!("9007199254740993"))
        );
        assert_eq!(read("integer", true, "1, 2,"), Ok(json!([1, 2])));
        assert_eq!(read("string", false, "a, b"), Ok(json!("a, b")));
    }

    #[test]
    fn chooses_by_value_or_by_what_is_shown() {
        let given = json!([{ "value": 1, "label": { "en": "Two" } }, { "value": "two" }]);
        let choices = choices_of(&Value::Null, &given);
        assert_eq!(choose(&choices, "1"), Some(json!(1)));
        /* What is sent goes before what is shown */
        assert_eq!(choose(&choices, "two"), Some(json!("two")));
        assert_eq!(choose(&choices, "TWO"), Some(json!(1)));
        assert_eq!(choose(&choices, "three"), None);
        let own = choices_of(&json!({ "enumValues": ["a"] }), &Value::Null);
        assert_eq!(choose(&own, "A"), Some(json!("a")));
    }

    #[test]
    fn finds_the_actions_a_card_has() {
        let all = json!({
            "dashboards": [{ "widgets": [{ "path": "ops/beds", "properties": { "actions": [
                { "name": "free", "label": { "en": "Free it" } }, { "name": "define", "label": "Define" }] } }] }],
            "data": { "ops/beds": { "kind": "table", "rows": [
                { "key": "b1", "row": {}, "actions": ["free", "unknown"] },
                { "key": "b2", "row": { "actions": ["define"] } }] } } });
        let found = offered(&all);
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].card.as_str(), found[0].label.as_str()),
            ("b1", "Free it")
        );
    }
}
