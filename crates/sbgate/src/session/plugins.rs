//! SyncBridge's plugins: what each asks for, its approval, its start
use serde_json::{Value, json};
use ureq::http::Method;

use super::allowed::too_old;
use super::plugin_actions::doing;
use super::prompt::{Other, PluginDo};
use super::{Session, interrupted};
use sbcommon::api::{Api, Does, encode, wait_for};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::ids::meant;
use sbcommon::output::text;

pub const PLUGINS: &str = "/settings/plugins";

pub fn names(api: &Api) -> Vec<Other> {
    let all = api.list(PLUGINS, &[]).unwrap_or_default();
    all.iter().map(|p| Other::named(text(p, "name"))).collect()
}

/// What waits for a person, as far as it is told: an approval, an answer
pub fn waiting(api: &Api) -> Vec<String> {
    let all = api.list(PLUGINS, &[]).unwrap_or_default();
    let mut waits = vec![];
    for p in &all {
        let name = text(p, "name");
        if p["status"] == "approval" {
            waits.push(format!("plugin {name}: waits for approval"));
        }
        for q in list_of(&p["questions"]) {
            let title = text(q, "title");
            waits.push(format!(
                "plugin {name} asks: {title} (plugin answer {name})"
            ));
        }
    }
    waits
}

pub fn list_of(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// `log:read, network:connect (db.lab, 10.0.0.5)`
fn asked(of: &Value) -> String {
    let list = |field: &str| {
        let list = of[field].as_array().into_iter().flatten();
        list.filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ")
    };
    match (list("permissions"), list("hosts")) {
        (permissions, hosts) if hosts.is_empty() => permissions,
        (permissions, hosts) => format!("{permissions} (hosts: {hosts})").trim().to_owned(),
    }
}

/// `approval` is a word of the engine's, for one that waits
fn status_of(p: &Value) -> String {
    match text(p, "status").as_str() {
        "approval" => "waits for approval".into(),
        _ if !list_of(&p["questions"]).is_empty() => "waits for an answer".into(),
        "active" if p["activity"]["state"] == "error" => "active, with an error".into(),
        other => other.to_owned(),
    }
}

impl Session {
    pub fn plugin(&self, action: PluginDo) -> Result<Exit> {
        match action {
            PluginDo::List(like) => {
                let all = self.api.list(PLUGINS, &[])?;
                let some = !all.is_empty();
                let all = like.of(&self.out, all, status_of);
                if self.out.json {
                    self.out.json(&Value::Array(all));
                    return Ok(Exit::Done);
                }
                if all.is_empty() {
                    if !some {
                        self.out.line("No plugins");
                    }
                    return Ok(Exit::Done);
                }
                let rows: Vec<Vec<String>> = all
                    .iter()
                    .map(|p| {
                        vec![
                            text(p, "name"),
                            text(p, "version"),
                            status_of(p),
                            asked(&p["needsApproval"]),
                            text(p, "title"),
                        ]
                    })
                    .collect();
                self.out
                    .table(&["PLUGIN", "VERSION", "STATE", "ASKS FOR", "WHAT"], &rows);
            }
            PluginDo::Show { plugin } => self.tell_plugin(&self.one_plugin(&plugin)?),
            PluginDo::Approve { plugin } => {
                let p = self.one_plugin(&plugin)?;
                let asks = asked(&p["needsApproval"]);
                if asks.is_empty() {
                    self.out
                        .tell(&format!("{plugin}: nothing of it waits for an approval"));
                    return Ok(Exit::Done);
                }
                if !self.confirm(&format!(
                    "Approve {plugin} {} on {}: {asks}?",
                    text(&p, "version"),
                    self.name
                ))? {
                    return Ok(Exit::Failed);
                }
                let path = format!("{PLUGINS}/{}/approve", encode(&plugin));
                let mut now = self
                    .api
                    .call(Does::Change, Method::POST, &path, &[], Some(&json!({})))
                    .map_err(too_old)?;
                if self.out.json {
                    self.out.json(&now["payload"].take());
                    return Ok(Exit::Done);
                }
                self.out.line(&format!("{plugin}: approved"));
                if p["enabled"] == true {
                    self.out
                        .line("Taken when SyncBridge restarts: system restart");
                } else {
                    self.out
                        .line(&format!("It is disabled: plugin enable {plugin}"));
                }
            }
            PluginDo::Enable { plugin } => return self.enable_plugin(&plugin),
            PluginDo::Action { action } => return self.plugin_action(action),
            PluginDo::Answer {
                plugin,
                choice,
                question,
                set,
            } => return self.answer_plugin(&plugin, choice.as_deref(), question.as_deref(), &set),
        }
        Ok(Exit::Done)
    }

    fn enable_plugin(&self, plugin: &str) -> Result<Exit> {
        let p = self.one_plugin(plugin)?;
        if p["status"] == "active" {
            self.out.tell(&format!("{plugin}: runs already"));
            return Ok(Exit::Done);
        }
        let asks = asked(&p["needsApproval"]);
        if !asks.is_empty()
            && !self.confirm(&format!(
                "Approve {plugin} {} on {}, and start it: {asks}?",
                text(&p, "version"),
                self.name
            ))?
        {
            return Ok(Exit::Failed);
        }
        let path = format!("{PLUGINS}/{}/turn-on", encode(plugin));
        let told = wait_for(&self.api, interrupted, move |api| {
            api.call(Does::Change, Method::POST, &path, &[], Some(&json!({})))
        })
        .map_err(too_old)?;
        let Some(told) = told else {
            self.out.note(&format!(
                "No longer waited for: `plugin show {plugin}` tells how it went"
            ));
            return Ok(Exit::Unknown);
        };
        if self.out.json {
            self.out.json(&told);
        }
        if told["result"] != "active" {
            let why = text(&told["plugin"], "error");
            let why = if why.is_empty() {
                "it did not start".into()
            } else {
                why
            };
            return Err(Failure::failed(format!(
                "{plugin}: enabled, and not running: {why}"
            )));
        }
        self.out.tell(&format!("{plugin}: runs"));
        if let Some(q) = list_of(&told["plugin"]["questions"]).first() {
            self.out.note(&format!(
                "It asks: {} (`plugin answer {plugin}`)",
                text(q, "title")
            ));
        }
        Ok(Exit::Done)
    }

    pub fn one_plugin(&self, said: &str) -> Result<Value> {
        let mut all = self.api.list(PLUGINS, &[])?;
        if let Some(at) = all.iter().position(|p| text(p, "name") == said) {
            return Ok(all.swap_remove(at));
        }
        let names: Vec<String> = all.iter().map(|p| text(p, "name")).collect();
        let near = meant(names.into_iter(), said);
        Err(Failure::failed(if near.is_empty() {
            format!("No plugin \"{said}\" (`plugin list` tells them)")
        } else {
            format!("No plugin \"{said}\"{near}")
        }))
    }

    fn tell_plugin(&self, p: &Value) {
        let out = &self.out;
        if out.json {
            out.json(p);
            return;
        }
        let by = text(&p["approval"], "by");
        out.fields(&[
            ("Plugin", text(p, "name")),
            ("Title", text(p, "title")),
            ("About", text(p, "description")),
            (
                "Package",
                format!("{} {}", text(p, "package"), text(p, "version")),
            ),
            ("State", status_of(p)),
            ("Problem", text(p, "error")),
            ("Doing", doing(p)),
            ("Needs", asked(p)),
            ("Asks for", asked(&p["needsApproval"])),
            (
                "Approved",
                if by.is_empty() {
                    by
                } else {
                    format!("by {by} {}", out.time(&p["approval"]["at"]))
                        .trim()
                        .to_owned()
                },
            ),
        ]);
        for q in list_of(&p["questions"]) {
            out.line(&format!("\nAsks {}: {}", text(q, "id"), text(q, "title")));
            self.tell_question(q, &|line| out.line(line));
        }
        if !list_of(&p["actions"]).is_empty() {
            out.line("");
            self.tell_actions(p);
        }
    }
}
