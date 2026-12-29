//! The variables and the secrets of an engine, which its workers'
//! configurations name. A secret's value goes one way: it is never told
use serde_json::{Value, json};
use ureq::http::Method;

use super::manage::path_of;
use super::prompt::{Of, Other};
use super::{Session, short};
use sbcommon::api::{Api, Does, encode};
use sbcommon::args::{SecretAction, VariableAction};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::output::text;
use sbcommon::secrets::{ask_secret, read_secret};

const VALUES: &str = "/settings/values";

#[derive(Clone, Copy)]
enum Kind {
    Variable,
    Secret,
}

impl Kind {
    /// As the engine names them
    fn many(self) -> &'static str {
        match self {
            Self::Variable => "variables",
            Self::Secret => "secrets",
        }
    }

    fn one(self) -> &'static str {
        match self {
            Self::Variable => "variable",
            Self::Secret => "secret",
        }
    }
}

/// The names, as completion needs them
pub fn names(api: &Api, of: &Of) -> Vec<Other> {
    let values = api.get(VALUES).unwrap_or_default();
    let kind = if *of == Of::Secrets {
        Kind::Secret
    } else {
        Kind::Variable
    };
    each(&values, kind)
        .map(|v| Other::named(text(v, "name")))
        .collect()
}

fn each(values: &Value, kind: Kind) -> impl Iterator<Item = &Value> {
    values[kind.many()].as_array().into_iter().flatten()
}

fn users(value: &Value) -> Vec<String> {
    let users = value["usedBy"].as_array().into_iter().flatten();
    users.map(|w| text(w, "name")).collect()
}

impl Session {
    pub fn variable(&self, action: VariableAction) -> Result<Exit> {
        match action {
            VariableAction::List => self.list_values(Kind::Variable),
            VariableAction::Show { name } => {
                let found = self.value(Kind::Variable, &name)?;
                if self.out.json {
                    self.out.json(&found);
                } else {
                    self.out.line(&text(&found, "value"));
                }
                Ok(Exit::Done)
            }
            VariableAction::Set { name, value } => self.set_value(Kind::Variable, &name, &value),
            VariableAction::Remove { name } => self.remove_value(Kind::Variable, &name),
        }
    }

    pub fn secret(&self, action: SecretAction) -> Result<Exit> {
        match action {
            SecretAction::List => self.list_values(Kind::Secret),
            SecretAction::Set { name, file } => {
                let value = match file {
                    Some(file) => read_secret(&path_of(&file))?,
                    None => ask_secret(&name, self.person)?,
                };
                if value.is_empty() {
                    return Err(Failure::usage("A secret is not empty. Nothing was changed"));
                }
                self.set_value(Kind::Secret, &name, &value)
            }
            SecretAction::Remove { name } => self.remove_value(Kind::Secret, &name),
        }
    }

    fn list_values(&self, kind: Kind) -> Result<Exit> {
        let values = self.api.get(VALUES)?;
        let out = &self.out;
        if out.json {
            out.json(&values[kind.many()]);
            return Ok(Exit::Done);
        }
        let rows: Vec<Vec<String>> = each(&values, kind)
            .map(|v| {
                let mut row = vec![text(v, "name")];
                match kind {
                    Kind::Variable => row.push(short(&text(v, "value"), 60)),
                    /* Another host of the workspace has its key */
                    Kind::Secret if v["locked"] == true => row.push("locked".into()),
                    Kind::Secret => row.push("set".into()),
                }
                row.push(text(v, "scope"));
                row.push(out.time(&v["updatedAt"]));
                row.push(users(v).join(", "));
                row
            })
            .collect();
        if rows.is_empty() {
            out.line(&format!("No {}", kind.many()));
        } else {
            let second = match kind {
                Kind::Variable => "VALUE",
                Kind::Secret => "STATE",
            };
            out.table(&["NAME", second, "KEPT FOR", "CHANGED", "WORKERS"], &rows);
        }
        match text(&values, "state").as_str() {
            "console" => out.note("Console keeps them: they are changed there"),
            "uploading" => out.note("They are moving to Console: they are changed there"),
            _ => {}
        }
        let failed = text(&values, "uploadError");
        if !failed.is_empty() {
            out.note(&format!("They did not move to Console: {failed}"));
        }
        Ok(Exit::Done)
    }

    fn value(&self, kind: Kind, name: &str) -> Result<Value> {
        let values = self.api.get(VALUES)?;
        let found = each(&values, kind).find(|v| text(v, "name") == name);
        found.cloned().ok_or_else(|| {
            let one = kind.one();
            Failure::failed(format!("No {one} \"{name}\" (`{one} list` tells them)"))
        })
    }

    fn set_value(&self, kind: Kind, name: &str, value: &str) -> Result<Exit> {
        let values = self.api.call(
            Does::Change,
            Method::PUT,
            &path(kind, name),
            &[],
            Some(&json!({ "value": value })),
        )?;
        let now = each(&values, kind).find(|v| text(v, "name") == name);
        if self.out.json {
            self.out.json(now.unwrap_or(&Value::Null));
            return Ok(Exit::Done);
        }
        self.out.line(&format!("{name}: set"));
        let users = now.map(users).unwrap_or_default();
        if !users.is_empty() {
            self.out.line(&format!(
                "Workers that name it take it as they are restarted: {}",
                users.join(", ")
            ));
        }
        Ok(Exit::Done)
    }

    /// One that is not there is answered as if it had been removed: looked
    /// for first
    fn remove_value(&self, kind: Kind, name: &str) -> Result<Exit> {
        let found = self.value(kind, name)?;
        if found["scope"] == "workspace" {
            return Err(Failure::failed(format!(
                "{name} is the workspace's: it is changed in Console"
            )));
        }
        let users = users(&found);
        let left = if users.is_empty() {
            String::new()
        } else {
            format!(
                " These name it, and will not start without it: {}.",
                users.join(", ")
            )
        };
        if !self.confirm(&format!(
            "Remove the {} {name} from {}?{left}",
            kind.one(),
            self.name
        ))? {
            return Ok(Exit::Failed);
        }
        self.api
            .call(Does::Change, Method::DELETE, &path(kind, name), &[], None)?;
        if self.out.json {
            self.out.json(&json!({ "name": name, "removed": true }));
        } else {
            self.out.line(&format!("Removed {name}"));
        }
        Ok(Exit::Done)
    }
}

fn path(kind: Kind, name: &str) -> String {
    format!("{VALUES}/{}/{}", kind.many(), encode(name))
}
