//! The apps and components the installed packages bring: what a worker is made
//! of, what each asks for, and a worker made of one
use std::path::Path;

use serde_json::{Map, Value, json};
use ureq::http::Method;

use super::Session;
use super::manage::path_of;
use super::prompt::{ContentsLike, Kind, NewWorker, Other, typed};
use sbcommon::api::{Api, Does};
use sbcommon::columns::{Column, Need, Now, table};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::ids::meant;
use sbcommon::look::Row;
use sbcommon::output::{one_text, short, text};
use sbcommon::profiles;

/// More of a text than this is not shown in a table
const MOST: usize = 60;

fn all_of(api: &Api, kind: Kind) -> Result<Vec<Value>> {
    api.list(&format!("/library/{}s", kind.name()), &[])
}

/// Both, or those of one kind, each with its `kind`: the engine lists them
/// apart, and does not tell it
fn contents(api: &Api, kind: Option<Kind>) -> Result<Vec<Value>> {
    let mut found = vec![];
    for kind in kind.map_or(vec![Kind::App, Kind::Component], |k| vec![k]) {
        for mut one in all_of(api, kind)? {
            one["kind"] = json!(kind.name());
            found.push(one);
        }
    }
    Ok(found)
}

pub fn names(api: &Api, kind: Kind) -> Vec<Other> {
    let all = all_of(api, kind).unwrap_or_default();
    all.iter().map(|e| Other::named(text(e, "uri"))).collect()
}

/// As the engine's paths take one: a `/` in a path may not pass on the way
fn id_of(uri: &str) -> String {
    let id = uri.replacen('@', "", 1).replacen(':', "__", 1);
    let plain = |c: char| {
        if c.is_ascii_alphanumeric() || c == '_' {
            c.to_ascii_lowercase()
        } else {
            '_'
        }
    };
    id.chars().map(plain).collect()
}

/// The one so named: by its whole address, else by a name no other has
fn find<'a>(all: &'a [Value], said: &str, one: &str) -> Result<&'a Value> {
    let low = said.to_lowercase();
    if let Some(e) = all.iter().find(|e| text(e, "uri").to_lowercase() == low) {
        return Ok(e);
    }
    let is = |e: &&Value| {
        [text(e, "className"), one_text(&e["displayName"])]
            .iter()
            .any(|n| n.to_lowercase() == low)
    };
    let fit: Vec<&Value> = all.iter().filter(is).collect();
    match &fit[..] {
        [one] => Ok(one),
        [] => Err(Failure::failed(format!(
            "No {one} \"{said}\" is installed (`package contents` tells them){}",
            meant(all.iter().map(|e| text(e, "uri")), said)
        ))),
        _ => Err(Failure::usage(format!(
            "{} {one}s are named \"{said}\". Tell which: {}",
            fit.len(),
            fit.iter()
                .map(|e| text(e, "uri"))
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

fn each(of: &Value) -> impl Iterator<Item = (&String, &Value)> {
    of.as_object().into_iter().flatten()
}

fn words(list: &Value) -> Vec<String> {
    let list = list.as_array().into_iter().flatten();
    list.filter_map(Value::as_str).map(str::to_owned).collect()
}

/// What a place takes: components of one interface, or of either of some
fn takes(place: &Value) -> Vec<String> {
    let some = words(&place["oneOf"]);
    if !some.is_empty() {
        return some;
    }
    let one = ["interfaceUri", "classUri"].map(|f| text(place, f));
    one.into_iter()
        .find(|u| !u.is_empty())
        .into_iter()
        .collect()
}

/// The components installed that a place takes
fn fits(place: &Value, components: &[Value]) -> Vec<String> {
    let wanted = takes(place);
    let of = |c: &&Value| {
        let (uri, has) = (text(c, "uri"), words(&c["interfaces"]));
        wanted.iter().any(|w| *w == uri || has.contains(w))
    };
    let fit = components.iter().filter(of);
    fit.map(|c| text(c, "uri")).collect()
}

fn kind_of(setting: &Value) -> String {
    let kind = text(setting, "type").to_lowercase();
    let kind = if kind.is_empty() {
        "string".into()
    } else {
        kind
    };
    if setting["isArray"] == true {
        format!("{kind} list")
    } else {
        kind
    }
}

/// One it has no default for, which has to be told. The engine asks for nothing
/// in a group that is not given, unless the group itself is required
fn is_asked(setting: &Value) -> bool {
    setting["required"] == true && setting["default"].is_null() && setting["ignored"] != true
}

/// A group with a switch beside it that is not on: nothing in it is asked for
fn is_off(settings: &Value, name: &str) -> bool {
    let switch = &settings[format!("{name}_enabled").as_str()];
    text(switch, "type").eq_ignore_ascii_case("boolean")
        && switch["isArray"] != true
        && switch["default"] != true
}

fn about(of: &Value) -> String {
    let texts = [one_text(&of["label"]), one_text(&of["description"])];
    let mut told: Vec<String> = texts.into_iter().filter(|t| !t.is_empty()).collect();
    told.dedup();
    told.join(": ")
}

/// Its settings, a group's under its name, in a row each
fn settings_told(settings: &Value, under: &str, rows: &mut Vec<Vec<String>>) {
    for (name, of) in each(settings) {
        if of["ignored"] == true {
            continue;
        }
        let name = format!("{under}{name}");
        let is_secret = text(of, "type").eq_ignore_ascii_case("secret");
        let default = match &of["default"] {
            Value::Null if of["required"] == true => "required".into(),
            Value::Null => String::new(),
            /* A group's may have a secret in it */
            _ if is_secret || of["variables"].is_object() => "set".into(),
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        let mut what = about(of);
        let may = words(&of["enumValues"]);
        if !may.is_empty() {
            what = format!("{what} ({})", may.join(", ")).trim().to_owned();
        }
        rows.push(vec![
            name.clone(),
            kind_of(of),
            short(&default, MOST),
            short(&what, MOST),
        ]);
        settings_told(&of["variables"], &format!("{name}."), rows);
    }
}

/// What a new worker has to be told, each with its place in the configuration
struct Asks(Vec<String>);

impl Asks {
    fn settings(&mut self, settings: &Value, at: &str) -> Map<String, Value> {
        let mut values = Map::new();
        for (name, of) in each(settings) {
            if !is_asked(of) || is_off(settings, name) {
                continue;
            }
            let at = format!("{at}/{name}");
            if of["variables"].is_object() && of["isArray"] != true {
                let its = self.settings(&of["variables"], &at);
                values.insert(name.clone(), Value::Object(its));
                continue;
            }
            let mut line = format!("{at}: {}", kind_of(of));
            let may = words(&of["enumValues"]);
            if !may.is_empty() {
                line = format!("{line}, one of {}", may.join(", "));
            }
            let about = about(of);
            if !about.is_empty() {
                line = format!("{line}. {}", short(&about, MOST));
            }
            self.0.push(line);
            values.insert(name.clone(), Value::Null);
        }
        values
    }

    /// `of`: an app's, or a component's in its place, as the engine tells it.
    /// The components it chose, no other being there, are in their places
    fn element(&mut self, of: &Value, at: &str, installed: &[Value]) -> Map<String, Value> {
        let mut out = Map::new();
        let values = self.settings(&of["variables"], &format!("{at}/values"));
        if !values.is_empty() {
            out.insert("values".into(), Value::Object(values));
        }
        let mut components = Map::new();
        for (name, place) in each(&of["components"]) {
            let at = format!("{at}/components/{name}");
            let uri = text(place, "classUri");
            if !uri.is_empty() {
                let mut its = self.element(place, &at, installed);
                its.insert("uri".into(), json!(uri));
                components.insert(name.clone(), Value::Object(its));
                continue;
            }
            let entry = format!("{name}[");
            let has_one = || each(&of["components"]).any(|(n, _)| n.starts_with(&entry));
            let is_many = place["multiple"] == true;
            if place["required"] != true || is_many && has_one() {
                continue;
            }
            let fit = fits(place, installed);
            let which = if fit.is_empty() {
                format!(
                    "a component of {}, and none is installed",
                    takes(place).join(" or ")
                )
            } else {
                format!("{{ \"uri\": … }}, one of {}", fit.join(", "))
            };
            /* Each of several has a key of its own */
            let key = if is_many { "[one]" } else { "" };
            self.0.push(format!("{at}{key}: {which}"));
            components.insert(format!("{name}{key}"), Value::Null);
        }
        if !components.is_empty() {
            out.insert("components".into(), Value::Object(components));
        }
        out
    }
}

/// Places left empty, as a template has them: taken out, for the engine to
/// tell what is missing
pub fn without_empty_places(of: &mut Map<String, Value>) {
    if let Some(Value::Object(components)) = of.get_mut("components") {
        components.retain(|_, c| !c.is_null());
        for component in components.values_mut() {
            if let Value::Object(component) = component {
                without_empty_places(component);
            }
        }
    }
}

fn listed(all: &[Value], width: Option<usize>) -> Vec<Row> {
    let cells = |of: &dyn Fn(&Value) -> String| all.iter().map(of).collect::<Vec<_>>();
    let what = |e: &Value| Now::Does(short(&one_text(&e["description"]), MOST));
    let columns = vec![
        Column::new("ADDRESS", Need::Always, cells(&|e| text(e, "uri"))).name(),
        Column::new("KIND", Need::More(2), cells(&|e| text(e, "kind"))),
        Column::new("VERSION", Need::Less(1), cells(&|e| text(e, "version"))),
        Column::new(
            "NAME",
            Need::More(1),
            cells(&|e| one_text(&e["displayName"])),
        ),
    ];
    table(columns, "WHAT", all.iter().map(what).collect(), width)
}

impl Session {
    /// The apps and components installed, on one row each
    pub fn contents(&self, of: &ContentsLike) -> Result<Exit> {
        let out = &self.out;
        let kind = match (of.kind, &of.interface) {
            (Some(Kind::App), Some(_)) => {
                return Err(Failure::usage(
                    "A place takes components, no apps: --interface goes without --kind app",
                ));
            }
            (None, Some(_)) => Some(Kind::Component),
            (kind, _) => kind,
        };
        let mut all = contents(&self.api, kind)?;
        if let Some(interface) = &of.interface {
            let place = json!({ "interfaceUri": interface });
            let fit = fits(&place, &all);
            all.retain(|c| fit.contains(&text(c, "uri")));
        }
        let some = !all.is_empty();
        let many = match kind {
            Some(Kind::App) => "apps",
            Some(Kind::Component) => "components",
            None => "apps and components",
        };
        let all = of.like.of(out, all, many);
        if out.json {
            out.json(&Value::Array(all));
            return Ok(Exit::Done);
        }
        if !some {
            out.line(&match &of.interface {
                Some(interface) => format!("No component of {interface} is installed"),
                None => format!("No {many} are installed"),
            });
        } else if !all.is_empty() {
            for row in listed(&all, self.table_width()) {
                out.row(&row);
            }
        }
        Ok(Exit::Done)
    }

    /// An app or a component, by its address
    pub fn element(&self, said: &str) -> Result<Exit> {
        let out = &self.out;
        let all = contents(&self.api, None)?;
        let found = find(&all, said, "app or component")?;
        let (uri, kind) = (text(found, "uri"), text(found, "kind"));
        let is_app = kind == Kind::App.name();
        let path = format!("/library/{kind}@{}", id_of(&uri));
        let e = self.api.get(&path)?["payload"].take();
        if out.json {
            out.json(&e);
            return Ok(Exit::Done);
        }
        let head = if is_app { "App" } else { "Component" };
        out.fields(&[
            (head, uri.clone()),
            ("Name", one_text(&e["displayName"])),
            ("Version", text(&e, "version")),
            ("Installed", words(&e["versions"]).join(", ")),
            ("About", one_text(&e["description"])),
            ("Tags", words(&e["tags"]).join(", ")),
            ("Fits", words(&e["interfaces"]).join(", ")),
            ("Needs", words(&e["permissions"]).join(", ")),
        ]);
        let mut rows = vec![];
        settings_told(&e["variables"], "", &mut rows);
        if !rows.is_empty() {
            out.line("");
            out.table(&["SETTING", "TYPE", "DEFAULT", "WHAT"], &rows);
        }
        if each(&e["components"]).next().is_some() {
            let installed: Vec<Value> = all
                .iter()
                .filter(|e| e["kind"] == Kind::Component.name())
                .cloned()
                .collect();
            let rows: Vec<Vec<String>> = each(&e["components"])
                .map(|(name, place)| {
                    let mut how = vec![];
                    if place["required"] == true {
                        how.push("required");
                    }
                    if place["multiple"] == true {
                        how.push("several");
                    }
                    let fit = fits(place, &installed);
                    let fit = if fit.is_empty() {
                        "none installed".into()
                    } else {
                        fit.join(", ")
                    };
                    vec![name.clone(), how.join(", "), takes(place).join(" or "), fit]
                })
                .collect();
            out.line("");
            out.table(&["PLACE", "HOW", "TAKES", "INSTALLED"], &rows);
        }
        if is_app {
            out.line("");
            out.line(&format!(
                "A worker of it: workers create --app {} --name <name>",
                typed(&uri)
            ));
        }
        Ok(Exit::Done)
    }

    /// What a worker of an app has to be told, and its configuration so far.
    /// Nothing is made: the engine tells what one would be
    fn begun(&self, said: &str) -> Result<(Map<String, Value>, Vec<String>)> {
        let apps = all_of(&self.api, Kind::App)?;
        let uri = text(find(&apps, said, "app")?, "uri");
        let mut told = self.api.call(
            Does::Read,
            Method::POST,
            "/workers/generate-metadata",
            &[("abstract", "true".into())],
            Some(&json!({ "appUri": uri })),
        )?;
        let of = told["payload"].take();
        let mut asks = Asks(vec![]);
        let installed = all_of(&self.api, Kind::Component)?;
        let mut profile = asks.element(&of, "", &installed);
        profile.insert("appUri".into(), json!(uri));
        profile.insert("displayName".into(), json!(one_text(&of["displayName"])));
        Ok((profile, asks.0))
    }

    pub fn template(&self, said: &str, save: Option<&Path>) -> Result<Exit> {
        let out = &self.out;
        let (profile, asks) = self.begun(said)?;
        let profile = Value::Object(profile);
        let uri = text(&profile, "appUri");
        let file = save.map(path_of);
        if let Some(file) = &file {
            if !profiles::write(file, &profile, &|q| self.confirm(q))? {
                return Ok(Exit::Failed);
            }
            out.tell(&format!("Written to {}", file.display()));
        } else {
            out.json(&profile);
        }
        if asks.is_empty() {
            out.note("Nothing in it has to be told");
        } else {
            out.note("To be told in it, null so far:");
            asks.iter().for_each(|a| out.note(&format!("  {a}")));
        }
        let shown = file.map_or("<file>".into(), |f| typed(&f.display().to_string()));
        out.note(&format!(
            "`package show {}` tells its other settings, `workers create {shown}` makes a worker of it",
            typed(&uri)
        ));
        Ok(Exit::Done)
    }

    pub fn create(&self, new: &NewWorker) -> Result<Exit> {
        let mut profile = match (&new.file, &new.app) {
            (Some(file), _) => profiles::configuration(&path_of(file))?.profile,
            (None, Some(app)) => {
                let (mut profile, _) = self.begun(app)?;
                /* What is missing is the engine's to tell */
                without_empty_values(&mut profile);
                profile
            }
            (None, None) => return Err(Failure::usage("A configuration, or --app <app>")),
        };
        /* A new worker is another one than that it was read from */
        profile.remove("id");
        without_empty_places(&mut profile);
        if let Some(name) = &new.name {
            profile.insert("displayName".into(), json!(name));
        }
        if let Some(group) = &new.group {
            profile.insert("group".into(), json!(group));
        }
        self.made(profile, new.app.is_some())
    }
}

/// The nulls a template tells what is missing with
fn without_empty_values(of: &mut Map<String, Value>) {
    fn values(of: &mut Map<String, Value>) {
        of.retain(|_, v| !v.is_null());
        for v in of.values_mut() {
            if let Value::Object(v) = v {
                values(v);
            }
        }
    }
    if let Some(Value::Object(v)) = of.get_mut("values") {
        values(v);
    }
    if let Some(Value::Object(components)) = of.get_mut("components") {
        for c in components.values_mut() {
            if let Value::Object(c) = c {
                without_empty_values(c);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_one_as_the_engine_does() {
        assert_eq!(id_of("@acme/hl7-tools:Router"), "acme_hl7_tools__router");
        assert_eq!(id_of("@a/b:C"), "a_b__c");
    }

    #[test]
    fn finds_one_by_a_name_no_other_has() {
        let all = [
            json!({ "uri": "@acme/hl7:Router", "className": "Router", "displayName": { "en": "HL7 Router", "tr": "Y" } }),
            json!({ "uri": "@beta/net:Router", "className": "Router" }),
        ];
        let found = |said| find(&all, said, "app").map(|e| text(e, "uri"));
        assert_eq!(found("@ACME/hl7:Router").unwrap(), "@acme/hl7:Router");
        assert_eq!(found("hl7 router").unwrap(), "@acme/hl7:Router");
        let several = found("Router").unwrap_err();
        assert!(several.exit == Exit::Usage && several.message.contains("@beta/net:Router"));
        let none = found("hl7").unwrap_err().message;
        assert!(none.contains("Did you mean @acme/hl7:Router?"), "{none}");
    }

    #[test]
    fn asks_for_what_has_no_default_alone() {
        let of = json!({
            "variables": {
                "port": { "type": "integer", "required": true, "label": "Port" },
                "mode": { "type": "enum", "required": true, "enumValues": ["a", "b"] },
                "host": { "type": "string", "required": true, "default": "::" },
                "note": { "type": "string" },
                "gone": { "type": "string", "required": true, "ignored": true },
                "db": { "type": "nested", "required": true, "variables": {
                    "password": { "type": "secret", "required": true } } },
                "proxy": { "type": "nested", "variables": { "host": { "required": true } } },
                "log_enabled": { "type": "boolean", "default": true },
                "log": { "type": "nested", "required": true, "variables": {
                    "folder": { "required": true } } },
                "tls_enabled": { "type": "boolean" },
                "tls": { "type": "nested", "required": true, "variables": {
                    "key": { "type": "secret", "required": true } } },
            },
            "components": {
                "in": { "classUri": "@a/n:Tcp", "variables": { "id": { "required": true } } },
                "out": { "interfaceUri": "@a/n:Client", "required": true },
                "spare": { "interfaceUri": "@a/n:Client" },
                "beds": { "interfaceUri": "@a/n:Bed", "required": true, "multiple": true },
                "links": { "interfaceUri": "@a/n:Client", "required": true, "multiple": true },
                "links[x1]": { "classUri": "@a/n:Tcp" },
            },
        });
        let installed = [json!({ "uri": "@a/n:Tcp", "interfaces": ["@a/n:Client"] })];
        let mut asks = Asks(vec![]);
        let mut made = asks.element(&of, "", &installed);
        assert_eq!(
            Value::Object(made.clone()),
            json!({
                "values": { "port": null, "mode": null, "db": { "password": null },
                            "log": { "folder": null } },
                "components": {
                    "in": { "uri": "@a/n:Tcp", "values": { "id": null } },
                    "out": null, "beds[one]": null,
                    "links[x1]": { "uri": "@a/n:Tcp" },
                },
            })
        );
        let has = |line: &str| assert!(asks.0.iter().any(|a| a == line), "{line}: {:?}", asks.0);
        has("/values/port: integer. Port");
        has("/values/mode: enum, one of a, b");
        has("/values/db/password: secret");
        has("/components/in/values/id: string");
        has("/components/out: { \"uri\": … }, one of @a/n:Tcp");
        has("/components/beds[one]: a component of @a/n:Bed, and none is installed");
        assert_eq!(asks.0.len(), 7);
        without_empty_places(&mut made);
        without_empty_values(&mut made);
        assert_eq!(
            Value::Object(made),
            json!({
                "values": { "db": {}, "log": {} },
                "components": { "in": { "uri": "@a/n:Tcp", "values": {} }, "links[x1]": { "uri": "@a/n:Tcp" } },
            })
        );
    }
}
