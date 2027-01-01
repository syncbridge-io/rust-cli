//! What is changed on an engine beside its workers' states: their
//! configurations, the packages
use serde_json::{Map, Value, json};
use ureq::http::Method;

use super::Session;
use super::prompt::{InstallHere, Installed, Own, PackageDo, ProfileDo, Turn, UpdateArgs, typed};
use sbcommon::api::{Api, Does, encode};
use sbcommon::args::ProfileAction;
use sbcommon::error::{Exit, Failure, Result};
pub use sbcommon::files::path_of;
use sbcommon::output::text;
use sbcommon::packages::{self, Place, is_name, wanted};
use sbcommon::profiles;
use sbcommon::workers::{RUNNING, Reach, name_of};

const RESTARTS: &str = "Restart the running workers it updates, once it is installed?";
pub const PACKAGES: &str = "/settings/extensions";

/// The packages, as completion needs them
pub fn installed(api: &Api) -> Result<Vec<Installed>> {
    let packages = api.list(PACKAGES, &[])?;
    Ok(packages
        .iter()
        .map(|p| Installed {
            name: text(p, "name"),
            own: p["own"] == true,
        })
        .collect())
}

impl Session {
    /// A worker of a configuration. `begun` from its app alone: it is to be told
    /// the rest
    pub fn made(&self, profile: Map<String, Value>, begun: bool) -> Result<Exit> {
        let answer = self.api.call(
            Does::Change,
            Method::POST,
            "/workers",
            &[],
            Some(&Value::Object(profile)),
        )?;
        let made = &answer["payload"];
        self.live.made(made);
        if self.out.json {
            self.out.json(made);
            return Ok(Exit::Done);
        }
        self.out.line(&format!(
            "Created {} ({}), not started",
            name_of(made),
            text(made, "id")
        ));
        profiles::issues(&self.out, &answer["errors"]);
        let lacks = answer["errors"].as_array().is_some_and(|e| !e.is_empty());
        if begun && lacks {
            let name = typed(&name_of(made));
            self.out.note(&format!(
                "It is told the rest in a file: `worker profile show {name} --save <file>`, then \
                 `worker profile set {name} <file>`"
            ));
        }
        Ok(Exit::Done)
    }

    pub fn delete(&self, said: &str) -> Result<Exit> {
        let w = self.find(said)?;
        let (id, name) = (text(&w, "id"), name_of(&w));
        let runs = if RUNNING.contains(&text(&w, "status").as_str()) {
            "It runs, and is stopped. "
        } else {
            ""
        };
        if !self.confirm(&format!(
            "{runs}Delete {name} ({id}) on {}, with its configuration and logs?",
            self.name
        ))? {
            return Ok(Exit::Failed);
        }
        let these = [w];
        self.live.quiet(&these);
        let path = format!("/worker@{}", encode(&id));
        let deleted = self
            .api
            .call(Does::Change, Method::DELETE, &path, &[], None);
        if deleted.is_ok() {
            self.live.deleted(&id);
        }
        self.live.loud(&[]);
        deleted?;
        if self.out.json {
            self.out.json(&json!({ "id": id, "deleted": true }));
        } else {
            self.out.line(&format!("Deleted {name} ({id})"));
        }
        Ok(Exit::Done)
    }

    pub fn autostart(&self, said: &str, turn: Turn) -> Result<Exit> {
        let w = self.find(said)?;
        let on = turn == Turn::On;
        let mut answer = self.api.call(
            Does::Change,
            Method::PUT,
            &format!("/worker@{}/autostart", encode(&text(&w, "id"))),
            &[],
            Some(&json!({ "autostart": on })),
        )?;
        if self.out.json {
            self.out.json(&answer["payload"].take());
        } else {
            let does = if on { "starts" } else { "does not start" };
            self.out
                .line(&format!("{}: {does} with SyncBridge", name_of(&w)));
        }
        Ok(Exit::Done)
    }

    pub fn set_own(&self, said: &str, what: Own, value: &str) -> Result<Exit> {
        let (key, name) = match what {
            Own::Name => ("displayName", "name"),
            Own::Group => ("group", "group"),
            Own::Description => ("description", "description"),
            Own::Icon => ("iconUrl", "icon"),
            Own::AppVersion => ("appVersion", "app version"),
        };
        if what == Own::Name && value.trim().is_empty() {
            return Err(Failure::usage("A worker has a name"));
        }
        let w = self.find(said)?;
        let id = text(&w, "id");
        let mut change = json!({});
        change[key] = match what {
            Own::Icon if value.is_empty() => Value::Null,
            _ => json!(value),
        };
        let mut answer = self.api.call(
            Does::Change,
            Method::PATCH,
            &format!("/worker@{}/profile", encode(&id)),
            &[],
            Some(&change),
        )?;
        if self.out.json {
            self.out.json(&answer["payload"].take());
            return Ok(Exit::Done);
        }
        let now = if value.is_empty() {
            "none".into()
        } else {
            format!("\"{value}\"")
        };
        self.out
            .line(&format!("{} ({id}): {name}: {now}", name_of(&w)));
        profiles::issues(&self.out, &answer["errors"]);
        Ok(Exit::Done)
    }

    fn backups(&self, said: &str) -> Result<Exit> {
        let path = format!("/worker@{}/profile/kept", self.id_of(said)?);
        let all = self.api.list(&path, &[])?;
        if self.out.json {
            self.out.json(&Value::Array(all));
            return Ok(Exit::Done);
        }
        if all.is_empty() {
            self.out.line("It has no backup: one is made when its configuration is carried to a newer version");
            return Ok(Exit::Done);
        }
        let rows: Vec<_> = all
            .iter()
            .map(|k| {
                let time = self.out.time(&k["savedAt"]);
                vec![text(k, "name"), time, text(k, "writtenWith")]
            })
            .collect();
        self.out.table(&["BACKUP", "SAVED", "APP VERSION"], &rows);
        Ok(Exit::Done)
    }

    fn restore(&self, said: &str, backup: &str) -> Result<Exit> {
        let id = self.id_of(said)?;
        let path = format!("/worker@{id}/profile/kept");
        let all = self.api.list(&path, &[])?;
        if !all.iter().any(|k| text(k, "name") == backup) {
            return Err(Failure::failed(format!(
                "No backup is \"{backup}\" (`worker profile backups {said}` tells them)"
            )));
        }
        if !self.confirm(&format!(
            "Put the backup {backup} in place of the configuration {said} has? What was changed since is lost"
        ))? {
            return Ok(Exit::Failed);
        }
        let path = format!("{path}/{}/restore", encode(backup));
        let mut answer = self
            .api
            .call(Does::Change, Method::POST, &path, &[], None)?;
        if self.out.json {
            self.out.json(&answer["payload"].take());
            return Ok(Exit::Done);
        }
        self.out.line(&format!(
            "{said}: has the configuration of the backup {backup} again"
        ));
        profiles::issues(&self.out, &answer["errors"]);
        Ok(Exit::Done)
    }

    /// As a path takes it
    fn id_of(&self, said: &str) -> Result<String> {
        Ok(encode(&text(&self.find(said)?, "id")))
    }

    pub fn profile(&self, action: ProfileDo) -> Result<Exit> {
        let action = match action {
            ProfileDo::Shared(action) => action,
            ProfileDo::Backups { worker } => return self.backups(&worker),
            ProfileDo::Restore { worker, backup } => return self.restore(&worker, &backup),
        };
        match action {
            ProfileAction::Show { worker, save } => {
                let w = self.find(&worker)?;
                let told = self.with_revision(&text(&w, "id"))?;
                let mut whole = json!({ "profile": told["profile"] });
                if told["revision"].is_string() {
                    whole["revision"] = told["revision"].clone();
                }
                if told["workerRows"]["seq"].is_u64() {
                    whole["workerRows"] = told["workerRows"]["seq"].clone();
                }
                let save = save.as_deref().map(path_of);
                profiles::show(&self.out, &name_of(&w), &whole, save.as_deref(), &|q| {
                    self.confirm(q)
                })
            }
            ProfileAction::Set { worker, file } => {
                let file = path_of(&file);
                let made = profiles::changed(&file, &worker)?;
                let w = self.find(&worker)?;
                let id = text(&w, "id");
                let mut query = vec![("revision", made.revision)];
                match made.rows {
                    Some(rows) => query.push(("workerRows", rows.to_string())),
                    /* The engine takes it and tells nothing of what was lost */
                    None => {
                        let now = self.with_revision(&id)?;
                        if now["workerRows"]["seq"].as_u64().is_some_and(|n| n > 0) {
                            return Err(profiles::without_rows(&file, &worker));
                        }
                    }
                }
                let sent = Value::Object(made.profile);
                let answer = self
                    .api
                    .call(
                        Does::Change,
                        Method::PUT,
                        &format!("/worker@{}/profile", encode(&id)),
                        &query,
                        Some(&sent),
                    )
                    .map_err(|e| profiles::refused(e, &worker))?;
                let told = json!({ "profile": answer["payload"], "issues": answer["errors"] });
                if self.out.json {
                    self.out.json(&told);
                    return Ok(Exit::Done);
                }
                /* Changed already: not told if it cannot be asked */
                let now = self.one(&id).ok();
                profiles::put(&self.out, &name_of(&w), &sent, &told, now.as_ref());
                Ok(Exit::Done)
            }
        }
    }

    /// The one answer that tells a configuration with what saving it takes
    fn with_revision(&self, id: &str) -> Result<Value> {
        let told = self.asker.ask("worker/listen", vec![json!(id)]);
        self.asker
            .ask_then("worker/unlisten", vec![json!(id)], |_| {});
        told
    }

    pub fn package(&self, action: PackageDo) -> Result<Exit> {
        let out = &self.out;
        let confirm = |question: &str| self.confirm(question);
        let rest = |time| self.rest(time);
        let place = Place {
            api: &self.api,
            name: &self.name,
            list: PACKAGES.into(),
            plan: format!("{PACKAGES}/registry/plan"),
            install: format!("{PACKAGES}/registry"),
            job: format!("{PACKAGES}/registry/"),
            remove: format!("{PACKAGES}/remove"),
            confirm: &confirm,
            rest: &rest,
        };
        match action {
            PackageDo::List(like) => {
                /* As last checked: the registry is not asked for a list */
                let known = self.api.get(&format!("{PACKAGES}/auto-update"));
                let known = known.unwrap_or_default();
                let updates = known["available"].as_array().cloned().unwrap_or_default();
                /* Not every user may ask, and one not paired is told of none */
                let known = known["available"].is_array()
                    && (!updates.is_empty() || self.paired() != Some(false));
                let known = known.then_some(updates.as_slice());
                let exit = packages::list(out, &place, &like, known, self.table_width())?;
                self.tell_missing();
                Ok(exit)
            }
            /* No package has a `:` in its name */
            PackageDo::Show { package } if package.contains(':') => self.element(&package),
            PackageDo::Show { package } => self.show_package(&package),
            PackageDo::Contents(like) => self.contents(&like),
            PackageDo::Search(find) => self.search(&find),
            PackageDo::About { package } => self.about_package(&package),
            PackageDo::Upload { file } => self.upload_packages(&file),
            PackageDo::AutoUpdate { package, policy } => self.auto_update(&package, policy),
            PackageDo::History => self.update_history(),
            PackageDo::Retry => self.retry_own(),
            PackageDo::Install(InstallHere {
                args,
                restart_workers,
            }) => {
                let mut what = wanted(&args.package);
                if restart_workers {
                    if !self.confirm(RESTARTS)? {
                        return Ok(Exit::Failed);
                    }
                    what["restartWorkers"] = json!(true);
                }
                if args.how.plan {
                    packages::plan(out, &place, &what)
                } else {
                    packages::install(out, &place, &what, args.how.no_wait)
                }
            }
            PackageDo::Update(args) => self.update(place, &args),
            PackageDo::Remove(args) => packages::remove(out, &place, &args),
        }
    }

    /// Whether Console tells it of updates. None when it is not known: not
    /// every user may ask
    fn paired(&self) -> Option<bool> {
        self.api.get("/console").ok()?["paired"].as_bool()
    }

    /// The registry is asked first: what is offered is what is installed
    fn update(&self, mut place: Place, args: &UpdateArgs) -> Result<Exit> {
        let out = &self.out;
        if let Some(name) = &args.package {
            is_name(name)?;
        }
        let mut offers = self.api.list(&format!("{PACKAGES}/updates"), &[])?;
        if let Some(name) = &args.package {
            let installed = self.api.list(PACKAGES, &[])?;
            if !installed.iter().any(|p| text(p, "name") == *name) {
                return Err(Failure::failed(format!(
                    "No package \"{name}\" is installed (`package list` tells them)"
                )));
            }
            offers.retain(|o| text(o, "name") == *name);
        }
        for offer in &offers {
            let name = text(offer, "name");
            if offer["problem"].is_object() {
                let why = text(&offer["problem"], "message");
                out.note(&format!("{name}: not known if there is an update: {why}"));
            }
            let newer = text(offer, "newerMajor");
            if !newer.is_empty() && !args.majors {
                out.note(&format!(
                    "{name}: {newer} is there too, which no worker looks for: package install {name}@{newer}"
                ));
            }
            let held = text(&offer["held"], "version");
            if !held.is_empty() {
                out.note(&format!("{name}: {held} needs a newer SyncBridge"));
            }
        }
        let troubled = offers.iter().any(|o| o["problem"].is_object());
        offers.retain(|o| {
            let offered = o["version"].is_string() || args.majors && o["newerMajor"].is_string();
            offered && !o["problem"].is_object()
        });
        if offers.is_empty() {
            if troubled {
                return Ok(Exit::Failed);
            }
            if self.paired() == Some(false) {
                let name = args.package.as_deref().unwrap_or("<package>");
                return Err(Failure::failed(format!(
                    "Not known if there are updates: Console tells them, and this engine is not \
                     paired with it. `package install {name}@<version>` brings a newer one"
                )));
            }
            if out.json {
                out.json(&json!([]));
            }
            out.tell("No updates");
            return Ok(Exit::Done);
        }
        let mut what = if args.package.is_some() {
            json!({ "name": offers[0]["name"], "range": offers[0]["version"] })
        } else {
            place.plan = format!("{PACKAGES}/registry/update-all/plan");
            place.install = format!("{PACKAGES}/registry/update-all");
            json!({})
        };
        if args.majors {
            what["majors"] = json!(true);
        }
        if args.restart_workers {
            if !self.confirm(RESTARTS)? {
                return Ok(Exit::Failed);
            }
            what["restartWorkers"] = json!(true);
        }
        if args.how.plan {
            packages::plan(out, &place, &what)
        } else {
            packages::install(out, &place, &what, args.how.no_wait)
        }
    }
}
