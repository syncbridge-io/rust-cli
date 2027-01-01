//! The engine's own users, and one's own password. Console's are managed there
use std::path::Path;

use serde_json::{Map, Value, json};
use ureq::http::Method;

use super::Session;
use super::manage::path_of;
use super::prompt::{Other, UserDo};
use sbcommon::api::{Api, Does};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::ids::meant;
use sbcommon::output::text;
use sbcommon::secrets::{ask_hidden, read_secret};
use sbcommon::time;

/// The engine takes none shorter
const LEAST: usize = 8;

pub fn names(api: &Api) -> Vec<Other> {
    let all = api.list("/users", &[]).unwrap_or_default();
    all.iter()
        .map(|u| Other::named(text(u, "username")))
        .collect()
}

fn path(user: &Value) -> String {
    format!("/user@{}", text(user, "id"))
}

/// Too many wrong passwords: closed for a while
fn is_locked(user: &Value) -> bool {
    let until = user["lockedUntil"].as_str();
    until.is_some_and(time::is_to_come)
}

impl Session {
    pub fn user(&self, action: UserDo) -> Result<Exit> {
        let out = &self.out;
        match action {
            UserDo::List(like) => {
                let all = like.of(out, self.api.list("/users", &[])?);
                if out.json {
                    out.json(&Value::Array(all));
                } else if !all.is_empty() {
                    let rows: Vec<Vec<String>> = all.iter().map(|u| self.row_of(u)).collect();
                    out.table(&["USER", "ROLE", "SIGN-IN", "LAST SIGN-IN", "ADDED"], &rows);
                }
                Ok(Exit::Done)
            }
            UserDo::Add { user, role, file } => {
                let password = self.new_password(&user, file.as_deref())?;
                let sent = json!({ "username": user, "password": password, "role": role.name() });
                let mut made =
                    self.api
                        .call(Does::Change, Method::POST, "/users", &[], Some(&sent))?;
                if out.json {
                    out.json(&made["payload"].take());
                } else {
                    out.line(&format!("Added {user}, {}", role.name()));
                }
                Ok(Exit::Done)
            }
            UserDo::Set {
                user,
                role,
                password,
                file,
                disable,
                enable,
                unlock,
            } => {
                let found = self.one_user(&user)?;
                let mut sent = Map::new();
                let mut told = vec![];
                if let Some(role) = role {
                    sent.insert("role".into(), json!(role.name()));
                    told.push(format!("is {} now", role.name()));
                }
                if disable || enable {
                    sent.insert("disabled".into(), json!(disable));
                    told.push(if disable {
                        "cannot sign in, and is signed out".into()
                    } else {
                        "may sign in again".to_owned()
                    });
                }
                if unlock {
                    sent.insert("unlock".into(), json!(true));
                    told.push("is no longer held for wrong passwords".into());
                }
                if password {
                    let password = self.new_password(&user, file.as_deref())?;
                    sent.insert("password".into(), json!(password));
                    told.push("has the new password, and is signed out elsewhere".into());
                }
                let sent = Value::Object(sent);
                let mut now =
                    self.api
                        .call(Does::Change, Method::PATCH, &path(&found), &[], Some(&sent))?;
                if out.json {
                    out.json(&now["payload"].take());
                } else {
                    let name = text(&found, "username");
                    told.iter().for_each(|t| out.line(&format!("{name} {t}")));
                }
                Ok(Exit::Done)
            }
            UserDo::Remove { user } => {
                let found = self.one_user(&user)?;
                let name = text(&found, "username");
                if !self.confirm(&format!(
                    "Remove the user {name} ({}) from {}?",
                    text(&found, "role"),
                    self.name
                ))? {
                    return Ok(Exit::Failed);
                }
                self.api
                    .call(Does::Change, Method::DELETE, &path(&found), &[], None)?;
                if out.json {
                    out.json(&json!({ "username": name, "removed": true }));
                } else {
                    out.line(&format!("Removed {name}"));
                }
                Ok(Exit::Done)
            }
        }
    }

    fn row_of(&self, u: &Value) -> Vec<String> {
        let sign_in = if u["disabled"] == true {
            "disabled".into()
        } else if is_locked(u) {
            format!("held until {}", self.out.time(&u["lockedUntil"]))
        } else {
            "open".into()
        };
        vec![
            text(u, "username"),
            text(u, "role"),
            sign_in,
            self.out.time(&u["lastLoginAt"]),
            self.out.time(&u["createdAt"]),
        ]
    }

    fn one_user(&self, said: &str) -> Result<Value> {
        let all = self.api.list("/users", &[])?;
        let is = |u: &&Value| text(u, "username").to_lowercase() == said.to_lowercase();
        all.iter().find(is).cloned().ok_or_else(|| {
            let near = meant(all.iter().map(|u| text(u, "username")), said);
            Failure::failed(format!(
                "No user \"{said}\" here (`user list` tells them){near}"
            ))
        })
    }

    /// Typed twice, as it is not seen; or read from a file
    fn new_password(&self, user: &str, file: Option<&Path>) -> Result<String> {
        let password = match file {
            Some(file) => read_secret(&path_of(file))?,
            None => {
                self.a_person("--file <file> reads the password")?;
                ask_hidden(&format!("New password of {user}: "))?
            }
        };
        if password.chars().count() < LEAST {
            return Err(Failure::usage(format!(
                "A password has {LEAST} characters at least. Nothing was changed"
            )));
        }
        if file.is_none() && ask_hidden("The same again: ")? != password {
            return Err(Failure::usage("They differ. Nothing was changed"));
        }
        Ok(password)
    }

    /// Someone is there to type what is asked for
    pub fn a_person(&self, else_: &str) -> Result<()> {
        if self.person {
            return Ok(());
        }
        Err(Failure::usage(format!(
            "No one is there to type it: {else_}"
        )))
    }

    /// One's own
    pub fn password(&self) -> Result<Exit> {
        if self.console.is_some() {
            return Err(Failure::usage(
                "You are signed in with Console: your password is changed there",
            ));
        }
        self.a_person("an admin's `user set <user> --password --file <file>` takes one")?;
        let current = ask_hidden("Password now: ")?;
        if current.is_empty() {
            return Err(Failure::failed("Not typed. Nothing was changed"));
        }
        let new = self.new_password("yours", None)?;
        let sent = json!({ "currentPassword": current, "newPassword": new });
        self.api
            .call(
                Does::Change,
                Method::POST,
                "/auth/password",
                &[],
                Some(&sent),
            )
            .map_err(|e| match e.status {
                /* Anyone may change their own: it is the password that is wrong */
                Some(403) => Failure::failed(format!("{}. Nothing was changed", e.message)),
                _ => e,
            })?;
        if self.out.json {
            self.out.json(&json!({ "changed": true }));
        } else {
            self.out
                .line("Changed. You are signed out elsewhere, and go on here");
        }
        Ok(Exit::Done)
    }
}
