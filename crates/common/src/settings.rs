//! SyncBridge's settings, where a host or an engine tells them
use std::path::Path;

use serde_json::{Value, json};
use ureq::http::Method;

use crate::api::{Api, Does};
use crate::args::SettingAction;
use crate::error::{Exit, Failure, Result};
use crate::files::path_of;
use crate::narrow::SettingsLike;
use crate::output::{Out, short, size, text};
use crate::secrets::read_secret;

/// A secret was typed on the line: it is not to be kept in the history
pub const SECRET_TYPED: &str = "SECRET_TYPED";

/// What it may be, where that is a few
pub fn values_of(setting: &Value) -> Vec<String> {
    if setting["type"] == "boolean" {
        return vec!["true".into(), "false".into()];
    }
    let values = setting["values"].as_array().into_iter().flatten();
    values.map(|v| told(v, "")).collect()
}

/// A value for a person. A size is told so that it can be typed again
fn told(value: &Value, kind: &str) -> String {
    match value {
        Value::Null => String::new(),
        /* Masked by the engine already: not relied on */
        _ if kind == "secret" => "********".into(),
        Value::String(s) => s.clone(),
        Value::Number(n) if kind == "size" => n.as_f64().map(size).unwrap_or_default(),
        other => other.to_string(),
    }
}

fn from(setting: &Value) -> String {
    match text(setting, "source").as_str() {
        "env" => match text(setting, "env") {
            name if name.is_empty() => "environment".into(),
            name => format!("environment ({name})"),
        },
        "settings" => "set".into(),
        "config" => "config.yml".into(),
        "builtin" => "built in".into(),
        other => other.to_owned(),
    }
}

/// What was typed, as the setting's type takes it
fn typed(setting: &Value, said: &str) -> Result<Value> {
    let key = text(setting, "key");
    let kind = text(setting, "type");
    let wrong = |what: &str| Failure::usage(format!("{key}: \"{said}\" is not {what}"));
    if setting["isArray"] == true || matches!(kind.as_str(), "list" | "object") {
        return serde_json::from_str(said).map_err(|_| wrong("JSON"));
    }
    match kind.as_str() {
        "boolean" => said
            .parse()
            .map(Value::Bool)
            .map_err(|_| wrong("true or false")),
        "integer" => said
            .parse::<i64>()
            .map(Value::from)
            .map_err(|_| wrong("a whole number")),
        "number" => serde_json::from_str::<Value>(said)
            .ok()
            .filter(Value::is_number)
            .ok_or_else(|| wrong("a number")),
        _ => Ok(json!(said)),
    }
}

/// Where they are told and changed
pub struct Settings<'a> {
    pub out: &'a Out,
    pub api: &'a Api,
    pub path: String,
    pub all: &'a dyn Fn() -> Result<Vec<Value>>,
    pub ask_secret: &'a dyn Fn(&str) -> Result<String>,
}

impl Settings<'_> {
    pub fn run(&self, action: SettingAction) -> Result<Exit> {
        match action {
            SettingAction::List(like) => self.settings(&like),
            SettingAction::Show { key } => self.show_setting(&key),
            SettingAction::Set { key, value, file } => {
                self.set_setting(&key, value.as_deref(), file.as_deref())
            }
            SettingAction::Reset { key } => {
                self.one_setting(&key)?;
                self.change_setting(&key, Value::Null)
            }
        }
    }

    fn settings(&self, like: &SettingsLike) -> Result<Exit> {
        let all = like.of(self.out, (self.all)()?);
        if self.out.json {
            self.out.json(&Value::Array(all));
            return Ok(Exit::Done);
        }
        let rows: Vec<Vec<String>> = all
            .iter()
            .map(|s| {
                let kind = text(s, "type");
                let mut value = short(&told(&s["value"], &kind), 40);
                if s["pending"] == true {
                    let next = short(&told(&s["pendingValue"], &kind), 40);
                    let next = if next.is_empty() { "none".into() } else { next };
                    value = format!("{value} ({next} after a restart)")
                        .trim()
                        .to_owned();
                }
                vec![text(s, "key"), value, from(s), text(s, "label")]
            })
            .collect();
        if !rows.is_empty() {
            self.out.table(&["KEY", "VALUE", "FROM", "WHAT"], &rows);
        }
        Ok(Exit::Done)
    }

    fn one_setting(&self, key: &str) -> Result<Value> {
        let found = (self.all)()?.into_iter().find(|s| text(s, "key") == key);
        found.ok_or_else(|| {
            Failure::failed(format!("No setting \"{key}\" (`setting list` tells them)"))
        })
    }

    fn show_setting(&self, key: &str) -> Result<Exit> {
        let s = self.one_setting(key)?;
        if self.out.json {
            self.out.json(&s);
            return Ok(Exit::Done);
        }
        let kind = text(&s, "type");
        let pending = if s["pending"] == true {
            let next = told(&s["pendingValue"], &kind);
            if next.is_empty() { "none".into() } else { next }
        } else {
            String::new()
        };
        self.out.fields(&[
            ("Key", key.to_owned()),
            ("Name", text(&s, "label")),
            ("About", text(&s, "description")),
            ("Value", told(&s["value"], &kind)),
            ("After restart", pending),
            ("From", from(&s)),
            ("Default", told(&s["default"], &kind)),
            ("Type", kind),
            ("May be", values_of(&s).join(", ")),
            (
                "Taken",
                match text(&s, "apply").as_str() {
                    "live" => "at once".into(),
                    "restart" => "when SyncBridge restarts".into(),
                    other => other.to_owned(),
                },
            ),
            (
                "Changed",
                if s["editable"] == false {
                    "not from here".into()
                } else {
                    String::new()
                },
            ),
        ]);
        Ok(Exit::Done)
    }

    fn set_setting(&self, key: &str, said: Option<&str>, file: Option<&Path>) -> Result<Exit> {
        let setting = self.one_setting(key)?;
        let is_secret = setting["type"] == "secret";
        if is_secret && said.is_some() {
            let mut failure = Failure::usage(format!(
                "A secret is not typed on the command's line: `setting set {key}` asks for it, \
                 `--file <file>` reads it"
            ));
            failure.code = Some(SECRET_TYPED.into());
            return Err(failure);
        }
        let value = match (said, file) {
            (Some(said), _) => said.to_owned(),
            (None, Some(file)) => read_secret(&path_of(file))?,
            (None, None) if is_secret => (self.ask_secret)(key)?,
            (None, None) => {
                return Err(Failure::usage(format!(
                    "To what? `setting set {key} <value>`. `setting show {key}` tells what it may be"
                )));
            }
        };
        if is_secret && value.is_empty() {
            return Err(Failure::usage(format!(
                "Nothing was typed, and nothing changed. `setting reset {key}` takes it away"
            )));
        }
        self.change_setting(key, typed(&setting, &value)?)
    }

    /// None takes back what was set
    fn change_setting(&self, key: &str, value: Value) -> Result<Exit> {
        let reset = value.is_null();
        let mut change = json!({});
        change[key] = value;
        let done = self
            .api
            .call(Does::Change, Method::PATCH, &self.path, &[], Some(&change))?;
        if self.out.json {
            self.out.json(&done);
            return Ok(Exit::Done);
        }
        let now = if done["changed"].as_array().is_some_and(Vec::is_empty) {
            "not changed"
        } else if reset {
            "as it was before it was set"
        } else {
            "set"
        };
        self.out.line(&format!("{key}: {now}"));
        if done["restartRequired"] == true {
            self.out
                .line("Taken when SyncBridge restarts: system restart");
        }
        Ok(Exit::Done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_a_value_as_its_type() {
        let take = |kind: &str, said: &str| {
            typed(&json!({ "key": "k", "type": kind }), said).map_err(|e| e.exit)
        };
        assert_eq!(take("integer", "7"), Ok(json!(7)));
        assert_eq!(take("integer", "7.5"), Err(Exit::Usage));
        assert_eq!(take("number", "7.5"), Ok(json!(7.5)));
        assert_eq!(take("number", "\"7\""), Err(Exit::Usage));
        assert_eq!(take("boolean", "true"), Ok(json!(true)));
        assert_eq!(take("boolean", "yes"), Err(Exit::Usage));
        assert_eq!(take("size", "2g"), Ok(json!("2g")));
        assert_eq!(take("string", "7"), Ok(json!("7")));
        assert_eq!(take("list", "[1]"), Ok(json!([1])));
    }
}
