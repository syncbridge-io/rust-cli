//! What an engine tells of its packages beyond their list, what the
//! Marketplace has, and packages brought from a file
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use ureq::http::Method;

use super::manage::{PACKAGES, path_of};
use super::prompt::{Find, Policy, typed};
use super::{Session, short};
use sbcommon::api::{Api, Does, INSTALL_TIME, list_of};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::output::text;
use sbcommon::packages::is_name;

const MARKET: &str = "/settings/extensions/marketplace";
/// Its versions, told of one there: the newest
const TOLD: usize = 10;

/// What the Marketplace is narrowed by, as completion needs it
pub fn facets(api: &Api, of: &str) -> Vec<String> {
    let known = api.get(&format!("{MARKET}/facets")).unwrap_or_default();
    let values = known[of].as_array().into_iter().flatten();
    values.map(|v| text(v, "value")).collect()
}

fn strings(value: &Value) -> String {
    let all = value.as_array().into_iter().flatten();
    all.filter_map(Value::as_str).collect::<Vec<_>>().join(", ")
}

/// `{ name: range }`
fn ranges(value: &Value) -> String {
    let all = value.as_object().into_iter().flatten();
    all.map(|(name, range)| format!("{name} {}", range.as_str().unwrap_or_default()))
        .collect::<Vec<_>>()
        .join(", ")
}

impl Session {
    /// One of those installed, whole
    fn installed_one(&self, name: &str) -> Result<Value> {
        is_name(name)?;
        let all = self.api.list(PACKAGES, &[])?;
        all.into_iter()
            .find(|p| text(p, "name") == name)
            .ok_or_else(|| {
                /* As an app or a component is called where it is used */
                let within = if name.contains('/') {
                    String::new()
                } else {
                    format!(
                        ". An app or a component is told by its address: `package contents {}` finds it",
                        typed(name)
                    )
                };
                Failure::failed(format!(
                    "No package \"{name}\" is installed (`package list` tells them){within}"
                ))
            })
    }

    fn update_state(&self) -> Result<Value> {
        self.api.get(&format!("{PACKAGES}/auto-update"))
    }

    pub fn show_package(&self, name: &str) -> Result<Exit> {
        let out = &self.out;
        let package = self.installed_one(name)?;
        /* Not every user may ask */
        let state = self.update_state().unwrap_or_default();
        let of = |list: &str| {
            let all = state[list].as_array().into_iter().flatten();
            all.into_iter().find(|o| text(o, "name") == name).cloned()
        };
        let update = of("available").unwrap_or_default();
        let policy = of("policies").map(|p| text(&p, "policy"));
        if out.json {
            out.json(&json!({ "package": package, "update": update, "autoUpdate": policy }));
            return Ok(Exit::Done);
        }
        let own = if package["own"] == true {
            "SyncBridge's own: installed by it, never removed"
        } else {
            ""
        };
        let users = if package["usedBy"].is_array() {
            &package["usedBy"]
        } else {
            &package["workers"]
        };
        let users = users.as_array().into_iter().flatten();
        let users: Vec<_> = users.map(|w| text(w, "name")).collect();
        let held = &update["held"];
        let held = held.is_object().then(|| {
            format!(
                "{}, it needs {}",
                text(held, "version"),
                ranges(&held["needs"])
            )
        });
        out.fields(&[
            ("Package", name.to_owned()),
            ("About", text(&package, "description")),
            ("Kind", own.to_owned()),
            ("Workers", users.join(", ")),
            ("Update", text(&update, "version")),
            ("Newer still", text(&update, "newerMajor")),
            ("Not here", held.unwrap_or_default()),
            ("Not known", text(&update["problem"], "message")),
            ("Auto-update", policy.unwrap_or_default()),
        ]);
        for v in package["versions"].as_array().into_iter().flatten() {
            let items = |kind: &str| {
                let all = v[kind].as_array().into_iter().flatten();
                all.map(|i| text(i, "name")).collect::<Vec<_>>().join(", ")
            };
            out.line("");
            out.fields(&[
                ("Version", text(v, "version")),
                ("From", text(v, "source")),
                ("Apps", items("apps")),
                ("Components", items("components")),
                ("Plugins", items("plugins")),
                ("Depends on", ranges(&v["dependencies"])),
                ("Not run", {
                    let needs = ranges(&v["needs"]);
                    if needs.is_empty() {
                        needs
                    } else {
                        format!("it needs a newer SyncBridge: {needs}")
                    }
                }),
                ("Errors", strings(&v["errors"])),
                ("Warnings", strings(&v["warnings"])),
            ]);
        }
        Ok(Exit::Done)
    }

    /// Those of SyncBridge's own that are not there, told beside the list
    pub fn tell_missing(&self) {
        let own = self.api.list(&format!("{PACKAGES}/own"), &[]);
        let own = own.unwrap_or_default();
        let missing = own.iter().filter(|m| text(m, "state") != "present");
        let mut any = false;
        for m in missing {
            any = true;
            self.out.note(&own_told(m));
        }
        if any {
            self.out.note("`package retry` tries these now");
        }
    }

    /// Answered once each was tried
    pub fn retry_own(&self) -> Result<Exit> {
        let out = &self.out;
        let path = format!("{PACKAGES}/own/retry");
        let Some(own) = self.wait_for(move |api| {
            api.call_within(INSTALL_TIME, Does::Change, Method::POST, &path, &[], None)
        })?
        else {
            out.note("Not waited for any longer, it goes on");
            return Ok(Exit::Done);
        };
        let own = list_of(own)?;
        let missing: Vec<_> = own
            .iter()
            .filter(|m| text(m, "state") != "present")
            .collect();
        if out.json {
            out.json(&json!(own));
        }
        for m in &missing {
            out.note(&own_told(m));
        }
        if missing.is_empty() {
            out.tell("SyncBridge's own packages are all there");
            Ok(Exit::Done)
        } else {
            Ok(Exit::Failed)
        }
    }

    pub fn search(&self, find: &Find) -> Result<Exit> {
        let out = &self.out;
        let mut query = vec![("limit", find.limit.to_string())];
        let words = find.words.join(" ");
        if !words.is_empty() {
            query.push(("search", words));
        }
        let of = |value: Option<&'static str>| value.map(str::to_owned);
        if find.skip > 0 {
            query.push(("offset", find.skip.to_string()));
        }
        let given = [
            ("kind", of(find.kind.map(|k| k.name()))),
            ("minRating", find.min_rating.map(|r| r.to_string())),
            ("own", find.own.then(|| "true".to_owned())),
            ("order", of(find.order.map(|o| o.name()))),
        ];
        query.extend(given.into_iter().filter_map(|(n, v)| Some((n, v?))));
        let pricings: Vec<_> = find.pricing.iter().map(|p| p.name().to_owned()).collect();
        for (name, values) in [
            ("categories", &find.category),
            ("sectors", &find.sector),
            ("publishers", &find.publisher),
            ("pricings", &pricings),
            ("interfaces", &find.interface),
        ] {
            /* A comma would part it in two */
            query.extend(values.iter().map(|v| match v.contains(',') {
                true => (name, format!("\"{v}\"")),
                false => (name, v.clone()),
            }));
        }
        let answer = self
            .api
            .call(Does::Read, Method::GET, MARKET, &query, None)?;
        let total = answer["totalMatches"].as_u64();
        let found = list_of(answer)?;
        if out.json {
            out.json(&json!({ "total": total, "found": found }));
            return Ok(Exit::Done);
        }
        if found.is_empty() {
            out.line("Nothing found");
            return Ok(Exit::Done);
        }
        let rows: Vec<Vec<String>> = found
            .iter()
            .map(|m| {
                let name = text(m, "displayName");
                let about = text(m, "description");
                vec![
                    text(m, "packageName"),
                    text(m, "version"),
                    text(m, "kind"),
                    if name.is_empty() {
                        text(m, "uri")
                    } else {
                        name
                    },
                    text(m, "pricing"),
                    short(&about, 50),
                ]
            })
            .collect();
        out.table(
            &["PACKAGE", "VERSION", "KIND", "NAME", "PRICE", "ABOUT"],
            &rows,
        );
        let skipped = u64::from(find.skip);
        let last = skipped + found.len() as u64;
        match total {
            Some(total) if last < total => out.note(&format!(
                "{} to {last} of {total}: --skip {last} tells the next, more words fewer",
                skipped + 1
            )),
            Some(total) if skipped > 0 => {
                out.note(&format!("{} to {last} of {total}", skipped + 1));
            }
            _ => {}
        }
        Ok(Exit::Done)
    }

    /// As the registry tells it, installed here or not
    pub fn about_package(&self, name: &str) -> Result<Exit> {
        is_name(name)?;
        let out = &self.out;
        let query = [("name", name.to_owned())];
        let path = format!("{MARKET}/package");
        let told = self
            .api
            .call(Does::Read, Method::GET, &path, &query, None)?;
        if out.json {
            out.json(&told);
            return Ok(Exit::Done);
        }
        let versions = told["versions"].as_array().cloned().unwrap_or_default();
        let license = &told["license"];
        out.fields(&[
            ("Package", name.to_owned()),
            (
                "License",
                match text(license, "type") {
                    t if t.is_empty() => {
                        let words = text(license, "text");
                        words.lines().next().unwrap_or_default().to_owned()
                    }
                    t => t,
                },
            ),
        ]);
        let rows: Vec<Vec<String>> = versions
            .iter()
            .take(TOLD)
            .map(|v| vec![text(v, "version"), out.time(&v["publishedAt"])])
            .collect();
        if !rows.is_empty() {
            out.line("");
            out.table(&["VERSION", "PUBLISHED"], &rows);
        }
        if versions.len() > TOLD {
            out.note(&format!("{} older ones", versions.len() - TOLD));
        }
        let readme = text(&told, "readme");
        if !readme.trim().is_empty() {
            out.line("");
            out.line(readme.trim());
        }
        Ok(Exit::Done)
    }

    /// The updates made without asking, and when the next may be
    pub fn update_history(&self) -> Result<Exit> {
        let out = &self.out;
        let state = self.update_state()?;
        if out.json {
            out.json(&state);
            return Ok(Exit::Done);
        }
        let policies = state["policies"].as_array().into_iter().flatten();
        let policies: Vec<_> = policies
            .map(|p| format!("{} {}", text(p, "name"), text(p, "policy")))
            .collect();
        let opens = out.time(&state["windowOpensAt"]);
        let next = if state["inWindow"] == true {
            "now".to_owned()
        } else {
            opens
        };
        out.fields(&[
            ("Last check", out.time(&state["checkedAt"])),
            ("Next ones", next),
            ("Not default", policies.join(", ")),
        ]);
        let history = state["history"].as_array().into_iter().flatten();
        let rows: Vec<Vec<String>> = history
            .map(|h| {
                let error = text(h, "error");
                vec![
                    out.time(&h["at"]),
                    text(h, "name"),
                    text(h, "from"),
                    text(h, "version"),
                    if error.is_empty() {
                        "installed".into()
                    } else {
                        format!("not installed: {error}")
                    },
                ]
            })
            .collect();
        if rows.is_empty() {
            out.line("No update was made without asking");
        } else {
            out.table(&["TIME", "PACKAGE", "FROM", "TO", "RESULT"], &rows);
        }
        Ok(Exit::Done)
    }

    /// The engine takes any name: one not there is refused here
    pub fn auto_update(&self, name: &str, policy: Policy) -> Result<Exit> {
        self.installed_one(name)?;
        let body = json!({ "name": name, "policy": policy.name() });
        let path = format!("{PACKAGES}/auto-update");
        self.api
            .call(Does::Change, Method::PUT, &path, &[], Some(&body))?;
        if self.out.json {
            self.out.json(&body);
        } else {
            self.out.line(&format!(
                "{name}: {}",
                match policy {
                    Policy::Default =>
                        "updated as the settings tell of all packages (`setting list`)",
                    Policy::Manual => "its updates are told, and not installed by themselves",
                    Policy::Major => "every new version is installed by itself",
                }
            ));
        }
        Ok(Exit::Done)
    }

    /// Each by itself: one refused does not keep the others
    pub fn upload_packages(&self, files: &[PathBuf]) -> Result<Exit> {
        let out = &self.out;
        /* A name mistyped, a sign-in that is over: told before any is sent */
        for file in files {
            if !path_of(file).is_file() {
                return Err(Failure::usage(format!("No file {}", file.display())));
            }
        }
        self.api.list(PACKAGES, &[])?;
        let mut results = vec![];
        let mut exit = Exit::Done;
        for file in files {
            let path = path_of(file);
            let called = called(file);
            out.tell_state(&called, "installing");
            let kind = match path.extension().and_then(|e| e.to_str()) {
                Some("gz" | "tgz") => "application/gzip",
                _ => "application/zip",
            };
            let answer = self
                .wait_for(move |api| api.upload(PACKAGES, &path, kind, super::interrupted))
                .and_then(|told| told.map(list_of).transpose());
            match answer {
                Ok(None) => {
                    out.note(&format!(
                        "{called}: not waited for any longer, it goes on. See `package list`"
                    ));
                    break;
                }
                Ok(Some(told)) if told.is_empty() => {
                    exit = exit.max(Exit::Failed);
                    out.failure(&Failure::failed(format!("{called}: nothing was installed")));
                }
                Ok(Some(told)) => {
                    for one in &told {
                        if text(one, "status") == "fulfilled" {
                            out.tell_state(&text(one, "name"), "installed");
                            continue;
                        }
                        exit = exit.max(Exit::Failed);
                        let why = text(one, "error");
                        out.failure(&Failure::failed(format!("{called}: not installed: {why}")));
                    }
                    results.extend(told);
                }
                Err(mut e) => {
                    exit = exit.max(e.exit);
                    e.message = format!("{called}: {}", e.message);
                    out.failure(&e);
                    if super::interrupted() || e.exit != Exit::Failed {
                        break;
                    }
                }
            }
        }
        if out.json {
            out.json(&json!(results));
        }
        Ok(exit)
    }
}

/// A file by its name alone
pub fn called(file: &Path) -> String {
    let name = file.file_name().unwrap_or(file.as_os_str());
    name.to_string_lossy().into_owned()
}

fn own_told(module: &Value) -> String {
    let why = text(module, "error");
    let mut told = format!("{}: {}", text(module, "name"), text(module, "state"));
    if !why.is_empty() {
        told += &format!(": {why}");
    }
    told
}
