//! A list narrowed to those one looks for. The APIs give all of them: it is
//! done here
use clap::{Args, ValueEnum};
use jiff::Timestamp;
use serde_json::Value;

use crate::ids;
use crate::output::{Out, one_text, text};

/// All the words a worker's status may be
const STATUSES: [&str; 9] = [
    "stopped",
    "starting",
    "started",
    "unhealthy",
    "stopping",
    "initializing",
    "invalid",
    "needs-config",
    "needs-init",
];

/// In what order a list is told. Without it, as the API gives it
#[derive(Args, Clone, Debug)]
pub struct By<K: ValueEnum + Send + Sync + 'static> {
    /// Column to sort by. Rows without a value come last
    #[arg(long, value_enum, value_name = "COLUMN")]
    pub sort: Option<K>,
    /// Reverse the sort order
    #[arg(long, requires = "sort")]
    pub reverse: bool,
}

impl<K: ValueEnum + Send + Sync + 'static> Default for By<K> {
    fn default() -> Self {
        Self {
            sort: None,
            reverse: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, ValueEnum)]
pub enum WorkerBy {
    #[default]
    Name,
    Group,
    State,
    App,
}

/// Where what they use of the machine is known too
#[derive(Clone, Copy, Debug, Default, ValueEnum)]
pub enum UsedBy {
    #[default]
    Name,
    Group,
    State,
    App,
    /// Highest CPU use first
    Cpu,
    /// Highest memory use first
    Memory,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum HostBy {
    Name,
    State,
    Version,
    Location,
    /// Disconnected longest first
    LastSeen,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum PackageBy {
    Name,
    /// Number of workers that use the package
    Workers,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum ValueBy {
    Name,
    /// Oldest change first
    Changed,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum PluginBy {
    Name,
    Version,
    State,
}

#[derive(Args, Clone, Debug, Default)]
pub struct WorkersLike<K: ValueEnum + Clone + Send + Sync + 'static = WorkerBy> {
    /// Search in the name, group, description and app, or the start of the ID. All words must match
    #[arg(value_name = "TEXT")]
    pub search: Vec<String>,
    /// Filter by group (repeatable)
    #[arg(long)]
    pub group: Vec<String>,
    /// Filter by state (repeatable)
    #[arg(long, value_parser = STATUSES)]
    pub state: Vec<String>,
    #[command(flatten)]
    pub by: By<K>,
}

#[derive(Args, Clone, Debug, Default)]
pub struct HostsLike {
    /// Search in the name, workspace, location, tags and description, or the start of the ID. All
    /// words must match
    #[arg(value_name = "TEXT")]
    pub search: Vec<String>,
    /// Filter by tag (repeatable)
    #[arg(long)]
    pub tag: Vec<String>,
    /// Filter by state (repeatable)
    #[arg(long, value_parser = ["online", "problem", "lost", "pending"])]
    pub state: Vec<String>,
    #[command(flatten)]
    pub by: By<HostBy>,
}

#[derive(Args, Clone, Debug, Default)]
pub struct PackagesLike {
    /// Search in the package name and the names of the workers that use it. All words must match
    #[arg(value_name = "TEXT")]
    pub search: Vec<String>,
    #[command(flatten)]
    pub by: By<PackageBy>,
}

#[derive(Args, Clone, Debug, Default)]
pub struct ValuesLike {
    /// Search in the name and, for variables, the value. All words must match
    #[arg(value_name = "TEXT")]
    pub search: Vec<String>,
    #[command(flatten)]
    pub by: By<ValueBy>,
}

#[derive(Args, Clone, Debug, Default)]
pub struct SettingsLike {
    /// Search in the key and description. All words must match
    #[arg(value_name = "TEXT")]
    pub search: Vec<String>,
}

#[derive(Args, Clone, Debug, Default)]
pub struct PluginsLike {
    /// Search in the name and description. All words must match
    #[arg(value_name = "TEXT")]
    pub search: Vec<String>,
    #[command(flatten)]
    pub by: By<PluginBy>,
}

/// As it is matched: in lower case and without marks, so that "incir" finds
/// "İncir"
fn fold(text: &str) -> String {
    let plain = |c: char| match c {
        'ı' | 'í' | 'ì' | 'î' | 'ï' => Some('i'),
        'ç' | 'ć' | 'č' => Some('c'),
        'ğ' => Some('g'),
        'ö' | 'ó' | 'ò' | 'ô' | 'õ' => Some('o'),
        'ş' | 'ś' | 'š' => Some('s'),
        'ü' | 'ú' | 'ù' | 'û' => Some('u'),
        'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => Some('a'),
        'é' | 'è' | 'ê' | 'ë' => Some('e'),
        'ñ' => Some('n'),
        /* A mark on the letter before it */
        '\u{300}'..='\u{36f}' => None,
        c => Some(c),
    };
    text.to_lowercase().chars().filter_map(plain).collect()
}

/// No filter, or one of its values among those it has
fn one_of<'a>(wanted: &[String], mut has: impl Iterator<Item = &'a str>) -> bool {
    wanted.is_empty() || has.any(|h| wanted.iter().any(|w| fold(w) == fold(h)))
}

fn holds(search: &[String], id: &str, texts: &[String]) -> bool {
    let all = fold(&texts.join("\n"));
    let mut words = search.iter().flat_map(|s| s.split_whitespace());
    words.all(|word| all.contains(&fold(word)) || ids::begins(id, word))
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum ElementBy {
    /// Package and name, for example @acme/hl7:Router
    Address,
    Name,
    Version,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum UserBy {
    Name,
    Role,
    /// Oldest sign-in first
    LastSignIn,
}

/// Apps, or components
#[derive(Args, Clone, Debug, Default)]
pub struct ElementsLike {
    /// Search in the address, name, tags and description. All words must match
    #[arg(value_name = "TEXT")]
    pub search: Vec<String>,
    #[command(flatten)]
    pub by: By<ElementBy>,
}

#[derive(Args, Clone, Debug, Default)]
pub struct UsersLike {
    /// Search in the username and role. All words must match
    #[arg(value_name = "TEXT")]
    pub search: Vec<String>,
    #[command(flatten)]
    pub by: By<UserBy>,
}

/// A part of a text as it is put in order: `lab-9` goes before `lab-10`
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Number(u128),
    Text(String),
}

fn parts(text: &str) -> Vec<Part> {
    let text = fold(text);
    let digits = |a: char, b: char| a.is_ascii_digit() == b.is_ascii_digit();
    let runs = text.char_indices().zip(text.chars().skip(1));
    let cuts = runs
        .filter(|((_, a), b)| !digits(*a, *b))
        .map(|((at, a), _)| at + a.len_utf8());
    let mut begin = 0;
    let mut all = vec![];
    for end in cuts.chain([text.len()]) {
        let run = &text[begin..end];
        begin = end;
        if !run.is_empty() {
            let number = run.parse().map(Part::Number);
            all.push(number.unwrap_or_else(|_| Part::Text(run.to_owned())));
        }
    }
    all
}

/// A time as it is put in order, whatever zone it is told in
fn moment(time: &Value) -> String {
    let time = time.as_str().and_then(|t| t.parse::<Timestamp>().ok());
    time.map(|t| t.as_millisecond().to_string())
        .unwrap_or_default()
}

impl<K: ValueEnum + Copy + Send + Sync + 'static> By<K> {
    /// Those alike stay as they came
    fn order(&self, all: Vec<Value>, of: impl Fn(&Value, K) -> String) -> Vec<Value> {
        let Some(key) = self.sort else {
            return all;
        };
        let mut all: Vec<_> = all.into_iter().map(|v| (parts(&of(&v, key)), v)).collect();
        all.sort_by(|(a, _), (b, _)| match (a.is_empty(), b.is_empty()) {
            (false, false) if self.reverse => b.cmp(a),
            (false, false) => a.cmp(b),
            (a, b) => a.cmp(&b),
        });
        all.into_iter().map(|(_, v)| v).collect()
    }
}

/// The workers that use a package: those that take a component of it too,
/// where they are told
pub fn users_of(package: &Value) -> &Value {
    let all = &package["usedBy"];
    if all.is_array() {
        all
    } else {
        &package["workers"]
    }
}

/// Its tags, a comma between them
pub fn tags_of(host: &Value) -> String {
    tags(host).collect::<Vec<_>>().join(", ")
}

fn tags(host: &Value) -> impl Iterator<Item = &str> {
    let tags = host["tags"].as_array().into_iter().flatten();
    tags.filter_map(Value::as_str)
}

impl<K: ValueEnum + Copy + Send + Sync + 'static> WorkersLike<K> {
    fn fits(&self, w: &Value) -> bool {
        let texts = ["displayName", "group", "description", "appUri"].map(|f| text(w, f));
        one_of(&self.group, [text(w, "group").as_str()].into_iter())
            && one_of(&self.state, [text(w, "status").as_str()].into_iter())
            && holds(&self.search, &text(w, "id"), &texts)
    }

    fn chosen(
        &self,
        out: &Out,
        workers: Vec<Value>,
        key: impl Fn(&Value, K) -> String,
    ) -> Vec<Value> {
        let fit = told(out, workers, "workers", |w| self.fits(w));
        self.by.order(fit, key)
    }
}

fn worker_by(w: &Value, by: WorkerBy) -> String {
    let field = match by {
        WorkerBy::Name => "displayName",
        WorkerBy::Group => "group",
        WorkerBy::State => "status",
        WorkerBy::App => "appUri",
    };
    text(w, field)
}

impl WorkersLike {
    pub fn of(&self, out: &Out, workers: Vec<Value>) -> Vec<Value> {
        self.chosen(out, workers, worker_by)
    }
}

impl WorkersLike<UsedBy> {
    /// `uses`: what each uses, by its `id`
    pub fn of(&self, out: &Out, workers: Vec<Value>, uses: &[Value]) -> Vec<Value> {
        let most = |w: &Value, field: &str| {
            let its = uses.iter().find(|u| u["id"] == w["id"]);
            let its = its.and_then(|u| u[field].as_f64());
            /* From the most: put in order by what is left of all */
            its.map_or(String::new(), |n| {
                (u64::MAX - (n * 1000.0) as u64).to_string()
            })
        };
        self.chosen(out, workers, |w, by| match by {
            UsedBy::Name => worker_by(w, WorkerBy::Name),
            UsedBy::Group => worker_by(w, WorkerBy::Group),
            UsedBy::State => worker_by(w, WorkerBy::State),
            UsedBy::App => worker_by(w, WorkerBy::App),
            UsedBy::Cpu => most(w, "cpu"),
            UsedBy::Memory => most(w, "memory"),
        })
    }
}

impl HostsLike {
    /// `name`: its full one
    fn fits(&self, h: &Value, name: String) -> bool {
        /* Named so by the two lists there are of hosts */
        let shown = [
            text(h, "workspaceDisplayName"),
            text(&h["workspace"], "displayName"),
        ];
        let [one, other] = shown;
        let texts = [
            name,
            one,
            other,
            text(h, "location"),
            text(h, "description"),
            tags_of(h),
        ];
        one_of(&self.tag, tags(h))
            && one_of(&self.state, [text(h, "state").as_str()].into_iter())
            && holds(&self.search, &text(h, "id"), &texts)
    }

    pub fn of(&self, out: &Out, hosts: Vec<Value>, name: impl Fn(&Value) -> String) -> Vec<Value> {
        let fit = told(out, hosts, "hosts", |h| self.fits(h, name(h)));
        self.by.order(fit, |h, by| match by {
            HostBy::Name => name(h),
            HostBy::State => text(h, "state"),
            HostBy::Version => text(h, "version"),
            HostBy::Location => text(h, "location"),
            HostBy::LastSeen if h["online"] == true => String::new(),
            HostBy::LastSeen => moment(&h["lastSeenAt"]),
        })
    }
}

impl PackagesLike {
    pub fn of(&self, out: &Out, packages: Vec<Value>) -> Vec<Value> {
        let users = |p: &Value| users_of(p).as_array().cloned().unwrap_or_default();
        let fit = told(out, packages, "packages", |p| {
            let mut texts = vec![text(p, "name")];
            texts.extend(users(p).iter().map(|w| text(w, "name")));
            holds(&self.search, "", &texts)
        });
        self.by.order(fit, |p, by| match by {
            PackageBy::Name => text(p, "name"),
            PackageBy::Workers => users(p).len().to_string(),
        })
    }
}

impl ValuesLike {
    /// `many`: variables or secrets
    pub fn of(&self, out: &Out, values: Vec<Value>, many: &str) -> Vec<Value> {
        let fit = told(out, values, many, |v| {
            let mut texts = vec![text(v, "name")];
            if many == "variables" {
                texts.push(text(v, "value"));
            }
            holds(&self.search, "", &texts)
        });
        self.by.order(fit, |v, by| match by {
            ValueBy::Name => text(v, "name"),
            ValueBy::Changed => moment(&v["updatedAt"]),
        })
    }
}

impl SettingsLike {
    /// Never by its value, which may be a secret
    pub fn of(&self, out: &Out, settings: Vec<Value>) -> Vec<Value> {
        told(out, settings, "settings", |s| {
            let texts = ["key", "label", "description"].map(|f| text(s, f));
            holds(&self.search, "", &texts)
        })
    }
}

impl PluginsLike {
    /// `state`: as the list tells it
    pub fn of(
        &self,
        out: &Out,
        plugins: Vec<Value>,
        state: impl Fn(&Value) -> String,
    ) -> Vec<Value> {
        let fit = told(out, plugins, "plugins", |p| {
            let texts = ["name", "title", "description"].map(|f| text(p, f));
            holds(&self.search, "", &texts)
        });
        self.by.order(fit, |p, by| match by {
            PluginBy::Name => text(p, "name"),
            PluginBy::Version => text(p, "version"),
            PluginBy::State => state(p),
        })
    }
}

impl ElementsLike {
    pub fn of(&self, out: &Out, all: Vec<Value>, many: &str) -> Vec<Value> {
        let fit = told(out, all, many, |e| {
            let mut texts = vec![text(e, "uri")];
            texts.extend(["displayName", "description"].map(|f| one_text(&e[f])));
            let tags = e["tags"].as_array().into_iter().flatten();
            texts.extend(tags.map(one_text));
            holds(&self.search, "", &texts)
        });
        self.by.order(fit, |e, by| match by {
            ElementBy::Address => text(e, "uri"),
            ElementBy::Name => one_text(&e["displayName"]),
            ElementBy::Version => text(e, "version"),
        })
    }
}

impl UsersLike {
    pub fn of(&self, out: &Out, users: Vec<Value>) -> Vec<Value> {
        let fit = told(out, users, "users", |u| {
            holds(&self.search, "", &["username", "role"].map(|f| text(u, f)))
        });
        self.by.order(fit, |u, by| match by {
            UserBy::Name => text(u, "username"),
            UserBy::Role => text(u, "role"),
            UserBy::LastSignIn => moment(&u["lastLoginAt"]),
        })
    }
}

/// Those that fit. That there are more is told beside the answer
fn told(out: &Out, all: Vec<Value>, what: &str, fits: impl Fn(&Value) -> bool) -> Vec<Value> {
    let of = all.len();
    let fit: Vec<Value> = all.into_iter().filter(fits).collect();
    if fit.len() < of && !out.json {
        match fit.len() {
            0 => out.note(&format!("None of {of} {what} fits")),
            n => out.note(&format!("{n} of {of} {what}")),
        }
    }
    fit
}

/// A column that is there only where one has something in it
pub fn with_column(
    head: &mut Vec<&'static str>,
    rows: &mut [Vec<String>],
    at: usize,
    name: &'static str,
    values: Vec<String>,
) {
    if values.iter().all(String::is_empty) {
        return;
    }
    head.insert(at, name);
    for (row, value) in rows.iter_mut().zip(values) {
        row.insert(at, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn said(words: &[&str]) -> Vec<String> {
        words.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn finds_workers() {
        let w = json!({ "id": "3f9a01bc22de", "displayName": "İncir Çiçek", "group": "Lab",
                        "appUri": "@acme/hl7:Router", "status": "started" });
        let fits = |search: &[&str], group: &[&str], state: &[&str]| {
            let (search, group, state) = (said(search), said(group), said(state));
            WorkersLike::<WorkerBy> {
                search,
                group,
                state,
                ..Default::default()
            }
            .fits(&w)
        };
        for found in [
            &[][..],
            &["incir"],
            &["CICEK", "hl7"],
            &["cicek lab"],
            &["3f9"],
        ] {
            assert!(fits(found, &[], &[]), "{found:?}");
        }
        /* Each of the words; an id by its beginning alone */
        for none in [&["incir", "nope"][..], &["01bc"], &["started"]] {
            assert!(!fits(none, &[], &[]), "{none:?}");
        }
        assert!(fits(&["incir"], &["other", "lab"], &["started"]));
        assert!(!fits(&["incir"], &["la"], &[]) && !fits(&[], &["lab"], &["stopped"]));
        assert!(!fits(&[], &[""], &[]));
    }

    #[test]
    fn puts_those_that_use_the_most_first() {
        let workers: Vec<Value> = ["a", "b", "c", "d"].map(|id| json!({ "id": id })).into();
        let uses = json!([{ "id": "a", "cpu": 9.5, "memory": 1 }, { "id": "b", "cpu": 120, "memory": 0 },
                          { "id": "c", "cpu": 9.25, "memory": 5e9 }]);
        let sorted = |sort, reverse| {
            let out = Out {
                json: true,
                utc: true,
                yes: false,
            };
            let like = WorkersLike::<UsedBy> {
                by: By {
                    sort: Some(sort),
                    reverse,
                },
                ..Default::default()
            };
            let all = like.of(&out, workers.clone(), uses.as_array().unwrap());
            all.iter().map(|w| text(w, "id")).collect::<String>()
        };
        assert_eq!(sorted(UsedBy::Cpu, false), "bacd");
        assert_eq!(sorted(UsedBy::Memory, false), "cabd");
        /* Those not told of stay the last */
        assert_eq!(sorted(UsedBy::Memory, true), "bacd");
    }

    #[test]
    fn finds_hosts() {
        let h = json!({ "id": "019b1c2d-0001-7000-8000-3f9a00000001", "state": "online",
                        "tags": ["wards", "Üretim"], "location": "Şirinköy" });
        let fits = |search: &[&str], tag: &[&str], state: &[&str]| {
            let (search, tag, state) = (said(search), said(tag), said(state));
            let like = HostsLike {
                search,
                tag,
                state,
                ..Default::default()
            };
            like.fits(&h, "acme/north/lab-1".into())
        };
        assert!(fits(&["war"], &[], &[]) && fits(&["sirinkoy", "north"], &["uretim"], &["online"]));
        assert!(fits(&["3f9"], &["nope", "wards"], &[]));
        assert!(!fits(&[], &["war"], &[]) && !fits(&[], &[], &["lost"]));
    }

    #[test]
    fn puts_in_order() {
        let sorted = |by: By<HostBy>, hosts: &[Value]| {
            let out = Out {
                json: true,
                utc: true,
                yes: false,
            };
            let like = HostsLike {
                by,
                ..Default::default()
            };
            let all = like.of(&out, hosts.to_vec(), |h| text(h, "name"));
            all.iter().map(|h| text(h, "name")).collect::<Vec<_>>()
        };
        let by = |sort, reverse| By {
            sort: Some(sort),
            reverse,
        };
        let hosts = [
            json!({ "name": "lab-10", "version": "1.9.0", "online": true, "lastSeenAt": "2026-01-01T00:00:00Z" }),
            json!({ "name": "İncir", "version": "1.44.0", "lastSeenAt": "2026-12-28T10:00:00+03:00" }),
            json!({ "name": "lab-9", "lastSeenAt": "2026-12-28T08:00:00Z" }),
        ];
        assert_eq!(sorted(By::default(), &hosts), ["lab-10", "İncir", "lab-9"]);
        assert_eq!(
            sorted(by(HostBy::Name, false), &hosts),
            ["İncir", "lab-9", "lab-10"]
        );
        /* One that tells none is the last either way */
        assert_eq!(
            sorted(by(HostBy::Version, false), &hosts),
            ["lab-10", "İncir", "lab-9"]
        );
        assert_eq!(
            sorted(by(HostBy::Version, true), &hosts),
            ["İncir", "lab-10", "lab-9"]
        );
        assert_eq!(
            sorted(by(HostBy::LastSeen, false), &hosts),
            ["İncir", "lab-9", "lab-10"]
        );
    }

    #[test]
    fn never_looks_into_a_secret() {
        let out = Out {
            json: true,
            utc: true,
            yes: false,
        };
        let like = ValuesLike {
            search: said(&["hunter"]),
            ..Default::default()
        };
        let all = vec![json!({ "name": "A", "value": "hunter2" })];
        assert_eq!(like.of(&out, all.clone(), "variables").len(), 1);
        assert!(like.of(&out, all, "secrets").is_empty());
    }
}
