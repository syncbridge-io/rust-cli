//! What stands above the hosts in Console: the workspaces and the
//! organizations a token reaches, what a workspace may install, and what was
//! done in them
use std::io::{self, IsTerminal};

use serde_json::{Value, json};
use ureq::http::Method;

use super::Context;
use crate::cli::{
    AccessAction, ActivityAction, OrganizationAction, OrganizationField, WorkspaceAction,
    WorkspaceField,
};
use sbcommon::api::{Api, Does, encode};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::files::{listed, path_of};
use sbcommon::ids;
use sbcommon::output::{Out, short, text};
use sbcommon::secrets::{ask_secret, read_secret};

/// A workspace, or an organization, with what asks it
pub struct Place {
    pub api: Api,
    /// owner/workspace, or the organization's name
    pub name: String,
    pub id: String,
    path: String,
}

impl Place {
    pub fn path(&self, sub: &str) -> String {
        format!("{}{sub}", self.path)
    }
}

impl Context {
    pub fn workspace(&self, said: &str) -> Result<Place> {
        self.place("workspace", Some(said))
    }

    /// The only one there is, where none is told
    fn organization(&self, said: Option<&str>) -> Result<Place> {
        self.place("organization", said)
    }

    fn place(&self, kind: &str, said: Option<&str>) -> Result<Place> {
        let api = self.api()?;
        let all = api.list(&format!("/{kind}s"), &[])?;
        let found = match said {
            Some(said) => find(&all, kind, said)?,
            None => match &all[..] {
                [one] => one,
                [] => {
                    return Err(Failure::failed(format!("The token reaches no {kind}")));
                }
                _ => {
                    return Err(Failure::usage(format!(
                        "Which {kind}? The token reaches {}: --{kind} <name> (sbconsole {kind} list)",
                        all.len()
                    )));
                }
            },
        };
        let id = text(found, "id");
        Ok(Place {
            api,
            name: name_of(found),
            path: format!("/{kind}s/{}", encode(&id)),
            id,
        })
    }
}

/// owner/name of a workspace
fn name_of(place: &Value) -> String {
    match text(place, "owner") {
        owner if owner.is_empty() => text(place, "name"),
        owner => format!("{owner}/{}", text(place, "name")),
    }
}

/// By its id, its whole name, or the beginning of its id or of the id's last
/// group, and never one of several. A whole name goes before a part of an id
fn find<'a>(all: &'a [Value], kind: &str, said: &str) -> Result<&'a Value> {
    let same = |a: String| a.to_lowercase() == said.to_lowercase();
    if let Some(one) = all.iter().find(|p| same(text(p, "id"))) {
        return Ok(one);
    }
    let those = |fits: &dyn Fn(&Value) -> bool| -> Vec<&'a Value> {
        all.iter().filter(|p| fits(p)).collect()
    };
    let mut fit = those(&|p| same(text(p, "name")) || same(name_of(p)));
    if fit.is_empty() {
        fit = those(&|p| ids::begins(&text(p, "id"), said));
    }
    match fit[..] {
        [one] => Ok(one),
        [] => Err(Failure::failed(format!(
            "The token reaches no {kind} \"{said}\" (sbconsole {kind} list){}",
            ids::meant(all.iter().map(name_of), said)
        ))),
        _ => Err(Failure::usage(format!(
            "{} {kind}s fit \"{said}\". Give one of:{}",
            fit.len(),
            listed(&fit, |p| format!("{}  {}", name_of(p), text(p, "id")))
        ))),
    }
}

fn may(place: &Value) -> String {
    let words = place["permissions"].as_array().into_iter().flatten();
    let words: Vec<_> = words.filter_map(Value::as_str).collect();
    if words.is_empty() {
        "nothing in itself".into()
    } else {
        words.join(", ")
    }
}

fn list(ctx: &Context, kind: &str) -> Result<Exit> {
    let out = &ctx.out;
    let all = ctx.api()?.list(&format!("/{kind}s"), &[])?;
    if out.json {
        out.json(&Value::Array(all));
        return Ok(Exit::Done);
    }
    if all.is_empty() {
        out.line(&format!("No {kind}s"));
        return Ok(Exit::Done);
    }
    let rows: Vec<Vec<String>> = all
        .iter()
        .map(|p| {
            let id = text(p, "id");
            let short = ids::short(&id).to_owned();
            vec![name_of(p), text(p, "displayName"), may(p), short]
        })
        .collect();
    out.table(
        &[&kind.to_uppercase(), "DISPLAY NAME", "THE TOKEN MAY", "ID"],
        &rows,
    );
    Ok(Exit::Done)
}

pub fn workspaces(ctx: &Context, action: WorkspaceAction) -> Result<Exit> {
    let out = &ctx.out;
    match action {
        WorkspaceAction::List => list(ctx, "workspace"),
        WorkspaceAction::Show { workspace } => {
            let place = ctx.workspace(&workspace)?;
            let w = place.api.get(&place.path(""))?;
            if out.json {
                out.json(&w);
                return Ok(Exit::Done);
            }
            out.fields(&[
                ("Workspace", name_of(&w)),
                ("Id", text(&w, "id")),
                ("Name", text(&w, "displayName")),
                ("Token may", may(&w)),
            ]);
            let settings = &w["settings"];
            if settings.is_object() {
                let rows: Vec<Vec<String>> = WorkspaceField::SETTINGS
                    .iter()
                    .map(|f| {
                        let value = &settings[f.sent()];
                        vec![
                            f.typed(),
                            match value.as_bool() {
                                Some(true) => "on".into(),
                                Some(false) => "off".into(),
                                None => text(settings, f.sent()),
                            },
                            f.about().into(),
                        ]
                    })
                    .collect();
                out.line("");
                out.table(&["SETTING", "VALUE", "ABOUT"], &rows);
            }
            Ok(Exit::Done)
        }
        WorkspaceAction::Create {
            name,
            organization,
            display_name,
        } => {
            let place = ctx.organization(organization.as_deref())?;
            let shown = display_name.unwrap_or_else(|| name.clone());
            let made = place.api.call(
                Does::Change,
                Method::POST,
                &place.path("/workspaces"),
                &[],
                Some(&json!({ "name": name, "displayName": shown })),
            )?;
            if out.json {
                out.json(&made);
            }
            out.tell(&format!("Created {}/{name}", place.name));
            Ok(Exit::Done)
        }
        WorkspaceAction::Set {
            workspace,
            what,
            value,
        } => {
            let sent = what.read(&value)?;
            let place = ctx.workspace(&workspace)?;
            if let Some(lost) = lost_with(&place, what, &sent)?
                && !out.confirm(&format!(
                    "Set {} of {} to {value}? {lost}",
                    what.typed(),
                    place.name
                ))?
            {
                return Ok(Exit::Failed);
            }
            set(out, &place, &what.typed(), &json!({ what.sent(): sent }))
        }
        WorkspaceAction::Delete { workspace } => {
            let place = ctx.workspace(&workspace)?;
            delete(out, &place, "workspace", WORKSPACE_GOES)
        }
    }
}

const WORKSPACE_GOES: &str = "Its hosts go with it: their workers go on running, no longer reached \
     from Console. Its owners can restore it in Console for 30 days, but the workers' \
     configurations and the hosts' settings kept there are lost at once, and a host connects \
     again only once SyncBridge is restarted on it";

/// What a change takes away at once, if anything
fn lost_with(place: &Place, what: WorkspaceField, value: &Value) -> Result<Option<String>> {
    let now = || Ok(place.api.get(&place.path(""))?["settings"][what.sent()].take());
    match what {
        WorkspaceField::WorkerBackup if *value == false => Ok((now()? != false).then(|| {
            "The configurations of its hosts' workers and the hosts' settings kept in Console \
             are forgotten at once, with no way back"
                .into()
        })),
        WorkspaceField::RetentionDays => {
            let now = now()?.as_u64();
            /* Not told what it is now: it may be more */
            Ok((now.is_none() || value.as_u64() < now).then(|| {
                let now = now.map(|n| format!(" It is {n} now")).unwrap_or_default();
                format!("Resolved alerts and activity older than that are not kept.{now}")
            }))
        }
        _ => Ok(None),
    }
}

fn set(out: &Out, place: &Place, what: &str, change: &Value) -> Result<Exit> {
    let now = place.api.call(
        Does::Change,
        Method::PATCH,
        &place.path(""),
        &[],
        Some(change),
    )?;
    if out.json {
        out.json(&now);
    }
    out.tell(&format!("{}: {what} is set", place.name));
    Ok(Exit::Done)
}

fn delete(out: &Out, place: &Place, kind: &str, goes: &str) -> Result<Exit> {
    if !out.confirm(&format!("Delete the {kind} {}? {goes}", place.name))? {
        return Ok(Exit::Failed);
    }
    place
        .api
        .call(Does::Change, Method::DELETE, &place.path(""), &[], None)?;
    if out.json {
        out.json(&json!({ "id": place.id, "deleted": true }));
    }
    out.tell(&format!("Deleted {}", place.name));
    Ok(Exit::Done)
}

pub fn organizations(ctx: &Context, action: OrganizationAction) -> Result<Exit> {
    let out = &ctx.out;
    match action {
        OrganizationAction::List => list(ctx, "organization"),
        OrganizationAction::Show { organization } => {
            let place = ctx.organization(Some(&organization))?;
            let o = place.api.get(&place.path(""))?;
            if out.json {
                out.json(&o);
                return Ok(Exit::Done);
            }
            let links = &o["links"];
            out.fields(&[
                ("Organization", text(&o, "name")),
                ("Id", text(&o, "id")),
                ("Name", text(&o, "displayName")),
                ("About", text(&o, "description")),
                ("Website", text(&o, "website")),
                ("Email", text(&o, "email")),
                ("Country", text(&o, "country")),
                ("GitHub", text(links, "github")),
                ("LinkedIn", text(links, "linkedin")),
                ("X", text(links, "x")),
                ("YouTube", text(links, "youtube")),
                ("Elsewhere", text(links, "other")),
                ("Token may", may(&o)),
            ]);
            let readme = text(&o, "readme");
            if !readme.is_empty() {
                out.line("");
                out.line(&readme);
            }
            Ok(Exit::Done)
        }
        OrganizationAction::Set {
            organization,
            what,
            value,
            file,
        } => {
            let value = match (value, file) {
                (Some(value), _) => value,
                (None, Some(file)) => std::fs::read_to_string(path_of(&file))
                    .map_err(|e| Failure::usage(format!("{} is not read: {e}", file.display())))?
                    .trim_end()
                    .to_owned(),
                (None, None) => return Err(Failure::usage("What to? Give its value, or --file")),
            };
            if what == OrganizationField::DisplayName && value.trim().is_empty() {
                return Err(Failure::usage("An organization has a display name"));
            }
            let place = ctx.organization(Some(&organization))?;
            let field = what.sent();
            let change = if what.is_link() {
                /* They are sent all together: the others stay as they are */
                let mut links = place.api.get(&place.path(""))?["links"].take();
                if !links.is_object() {
                    links = json!({});
                }
                links[field] = json!(value);
                json!({ "links": links })
            } else {
                json!({ field: value })
            };
            set(out, &place, &what.typed(), &change)
        }
    }
}

/// The private and the paid packages a workspace may install
pub fn access(ctx: &Context, action: AccessAction) -> Result<Exit> {
    let out = &ctx.out;
    match action {
        AccessAction::List { workspace } => {
            let place = ctx.workspace(&workspace)?;
            let all = place.api.list(&place.path("/packages"), &[])?;
            if out.json {
                out.json(&Value::Array(all));
                return Ok(Exit::Done);
            }
            if all.is_empty() {
                out.line("No private or paid packages");
                return Ok(Exit::Done);
            }
            let rows: Vec<Vec<String>> = all
                .iter()
                .map(|p| {
                    vec![
                        text(p, "name"),
                        text(p, "visibility"),
                        text(p, "publisher"),
                        out.time(&p["validUntil"]),
                        out.time(&p["addedAt"]),
                        text(p, "addedBy"),
                    ]
                })
                .collect();
            out.table(
                &["PACKAGE", "KIND", "PUBLISHER", "ENDS", "ADDED", "BY"],
                &rows,
            );
            Ok(Exit::Done)
        }
        AccessAction::Add { workspace, file } => {
            let place = ctx.workspace(&workspace)?;
            let code = match file {
                Some(file) => read_secret(&path_of(&file))?,
                None => ask_secret("the package's code", io::stdin().is_terminal())?,
            };
            let code = code.trim();
            if code.is_empty() {
                return Err(Failure::usage("No code was given. Nothing was changed"));
            }
            let added = place.api.call(
                Does::Change,
                Method::POST,
                &place.path("/packages"),
                &[],
                Some(&json!({ "code": code })),
            )?;
            if out.json {
                out.json(&added);
            }
            let name = text(&added, "name");
            out.tell(&format!("{} may install {name} now", place.name));
            Ok(Exit::Done)
        }
        AccessAction::Remove { workspace, package } => {
            let place = ctx.workspace(&workspace)?;
            let all = place.api.list(&place.path("/packages"), &[])?;
            let found = all.iter().find(|p| text(p, "name") == package);
            let found = found.ok_or_else(|| {
                Failure::failed(format!(
                    "{} was given no \"{package}\" (sbconsole access list {workspace})",
                    place.name
                ))
            })?;
            if !out.confirm(&format!(
                "Take {package} back from {}? {ACCESS_GOES}",
                place.name
            ))? {
                return Ok(Exit::Failed);
            }
            let path = place.path(&format!("/packages/{}", encode(&text(found, "id"))));
            place
                .api
                .call(Does::Change, Method::DELETE, &path, &[], None)?;
            if out.json {
                out.json(&json!({ "name": package, "removed": true }));
            }
            out.tell(&format!("{} may not install {package} now", place.name));
            Ok(Exit::Done)
        }
    }
}

const ACCESS_GOES: &str = "Hosts that have it go on running it, but cannot download it again, and \
     adding it back needs a new code from its publisher";

/// The newest first, as Console tells them
pub fn activities(ctx: &Context, action: ActivityAction) -> Result<Exit> {
    let ActivityAction::List {
        workspace,
        organization,
        packages,
        kind,
        before,
        lines,
    } = action;
    let out = &ctx.out;
    let mut query = vec![("limit", lines.to_string())];
    let place = match (&ctx.host, &workspace, &organization) {
        (Some(_), None, None) => {
            let host = ctx.host()?;
            query.push(("hostId", host.id.clone()));
            ctx.workspace(&host.workspace)?
        }
        (None, Some(workspace), None) => ctx.workspace(workspace)?,
        (None, None, Some(organization)) => ctx.organization(Some(organization))?,
        (None, None, None) => {
            return Err(Failure::usage(
                "Of what? Give one of --host, --workspace, --organization",
            ));
        }
        _ => {
            return Err(Failure::usage(
                "Only one of --host, --workspace and --organization is given",
            ));
        }
    };
    query.extend(kind.map(|k| ("kind", k)));
    query.extend(before.map(|b| ("before", b)));
    let path = if packages {
        "/packages/activities"
    } else {
        "/activities"
    };
    let all = place.api.list(&place.path(path), &query)?;
    let last = all.last().map(|a| text(a, "id")).unwrap_or_default();
    let is_cut = all.len() == lines as usize;
    if out.json {
        out.json(&Value::Array(all));
        return Ok(Exit::Done);
    }
    if all.is_empty() {
        out.line("No activity");
        return Ok(Exit::Done);
    }
    let rows: Vec<Vec<String>> = all
        .iter()
        .map(|a| {
            let by = text(a, "username");
            vec![
                out.time(&a["at"]),
                text(a, "action"),
                text(a, "subject"),
                if by.is_empty() { "Console".into() } else { by },
                text(a, "ipAddress"),
                short(&details(&a["details"]), 60),
            ]
        })
        .collect();
    out.table(&["AT", "ACTION", "OF", "BY", "FROM", "DETAILS"], &rows);
    if is_cut {
        out.note(&format!(
            "There may be older ones: --before {last}, or --lines"
        ));
    }
    Ok(Exit::Done)
}

/// `name: lab-1, tags: ["a"]`
fn details(of: &Value) -> String {
    let each = of.as_object().into_iter().flatten();
    let each: Vec<_> = each
        .map(|(name, value)| match value {
            Value::String(s) => format!("{name}: {s}"),
            other => format!("{name}: {other}"),
        })
        .collect();
    each.join(", ")
}

pub fn on_or_off(value: &str) -> Result<Value> {
    match value {
        "on" => Ok(json!(true)),
        "off" => Ok(json!(false)),
        _ => Err(Failure::usage("It is on or off")),
    }
}

impl WorkspaceField {
    const SETTINGS: [Self; 5] = [
        Self::AlertHostLost,
        Self::AlertLostAfter,
        Self::AlertWorkerProblem,
        Self::RetentionDays,
        Self::WorkerBackup,
    ];

    fn sent(self) -> &'static str {
        match self {
            Self::DisplayName => "displayName",
            Self::AlertHostLost => "alertHostLost",
            Self::AlertLostAfter => "alertLostAfter",
            Self::AlertWorkerProblem => "alertWorkerProblem",
            Self::RetentionDays => "retentionDays",
            Self::WorkerBackup => "workerBackup",
        }
    }

    fn about(self) -> &'static str {
        match self {
            Self::DisplayName => "",
            Self::AlertHostLost => "a host's lost link opens an alert",
            Self::AlertLostAfter => "the minutes a link is lost before that",
            Self::AlertWorkerProblem => "a worker's problem opens an alert",
            Self::RetentionDays => "the days resolved alerts and activity are kept",
            Self::WorkerBackup => "its workers' configurations are kept in Console",
        }
    }

    fn read(self, value: &str) -> Result<Value> {
        match self {
            Self::DisplayName => Ok(json!(value)),
            Self::AlertLostAfter | Self::RetentionDays => value
                .parse::<u32>()
                .map(|n| json!(n))
                .map_err(|_| Failure::usage(format!("{} is a whole number", self.typed()))),
            _ => on_or_off(value),
        }
    }
}

impl OrganizationField {
    fn sent(self) -> &'static str {
        match self {
            Self::DisplayName => "displayName",
            Self::Description => "description",
            Self::Website => "website",
            Self::Email => "email",
            Self::Country => "country",
            Self::Github => "github",
            Self::Linkedin => "linkedin",
            Self::X => "x",
            Self::Youtube => "youtube",
            Self::OtherLink => "other",
            Self::Readme => "readme",
        }
    }

    fn is_link(self) -> bool {
        matches!(
            self,
            Self::Github | Self::Linkedin | Self::X | Self::Youtube | Self::OtherLink
        )
    }
}
