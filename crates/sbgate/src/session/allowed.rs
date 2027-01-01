//! What a worker is allowed on its machine: its network, folders of the disk,
//! captures of packets. An engine has each apart, in a shape of its own; here
//! they are one list, each with an id by which it is answered or taken back
use serde_json::{Value, json};
use ureq::http::Method;

use super::Session;
use super::prompt::{Access, Other, PermissionDo, Rule, Target, Unasked, typed, unasked};
use sbcommon::api::{Api, Does, encode};
use sbcommon::columns::{Column, Need, Now, table};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::ids;
use sbcommon::look::{Look, Row};
use sbcommon::output::{Out, one_text, short, text};
use sbcommon::workers::name_of;

const ANY: &str = "any";
/// More of a reason than this is not shown in a list
const MOST: usize = 60;

fn path_of(w: &Value, what: &str) -> String {
    format!("/worker@{}/{what}", encode(&text(w, "id")))
}

fn each<'a>(told: &'a Value, list: &str) -> impl Iterator<Item = &'a Value> {
    told[list].as_array().into_iter().flatten()
}

fn is_too_old(e: &Failure) -> bool {
    e.status == Some(404) && e.code.as_deref() == Some("NotFoundException")
}

/// What an operation the engine does not have is answered with, by its
/// framework: a worker or a plugin that is not there has a code of its own
pub fn too_old(e: Failure) -> Failure {
    if is_too_old(&e) {
        let mut told = Failure::failed("The engine is too old for it: update SyncBridge there");
        told.status = e.status;
        return told;
    }
    e
}

/// The addresses its rules and requests name, each with its ports, as
/// completion needs them
pub fn targets(api: &Api, id: &str) -> Vec<Other> {
    let told = api.get(&format!("/worker@{}/network", encode(id)));
    let told = told.unwrap_or_default();
    let told = &told["payload"];
    let all = each(told, "requests").chain(each(told, "rules"));
    grouped(all.map(|t| (text(t, "address"), text(t, "port"))))
}

/// The ids of those that wait, or of those that were answered; and what each is
pub fn ids(api: &Api, id: &str, waits: bool) -> Vec<Other> {
    let read = |what: &str| {
        let told = api.get(&format!("/worker@{}{what}", encode(id)));
        told.unwrap_or_default()["payload"].take()
    };
    let all = all_of(&read("/network"), &read("/disk"), &read(""));
    all.into_iter()
        .filter(|p| (p.state == State::Waiting) == waits)
        .map(|p| Other {
            about: format!("{}, {}: {}", p.state.word(), p.kind.word(), p.what()),
            ..Other::named(p.id)
        })
        .collect()
}

fn grouped(all: impl Iterator<Item = (String, String)>) -> Vec<Other> {
    let mut out: Vec<Other> = vec![];
    for (name, value) in all {
        match out.iter_mut().find(|o| o.name == name) {
            Some(had) if had.values.contains(&value) => {}
            Some(had) => had.values.push(value),
            None => out.push(Other {
                name,
                values: vec![value],
                ..Other::default()
            }),
        }
    }
    out
}

/// `out tcp 10.0.0.5 5432`, as it is typed
fn target_of(t: &Value) -> String {
    ["direction", "protocol", "address", "port"]
        .map(|f| text(t, f))
        .join(" ")
}

fn is_wide_open(t: &Value) -> bool {
    t["allow"] == true && ["protocol", "address", "port"].iter().all(|f| t[*f] == ANY)
}

/// Told before such a one is given, or refused
fn every_address(t: &Value) -> &'static str {
    if t["address"] == ANY {
        " That is every address there is."
    } else {
        ""
    }
}

/// Whether two of one direction may speak of the same: the addresses are the
/// engine's to compare
fn may_meet(a: &Value, b: &Value) -> bool {
    let alike = |field: &str| a[field] == b[field] || a[field] == ANY || b[field] == ANY;
    let ranges = [a, b].iter().any(|t| text(t, "port").contains('-'));
    alike("protocol") && (alike("port") || ranges)
}

/// An address as the engine writes it: `0.0.0.0/0` is any
fn address_of(said: &str) -> String {
    let said = said.trim().to_lowercase();
    match said.split_once('/') {
        Some((alone, bits)) => match bits.parse::<u32>() {
            Ok(0) => ANY.into(),
            Ok(32) if !alone.contains(':') => alone.into(),
            Ok(128) => alone.into(),
            Ok(bits) => format!("{alone}/{bits}"),
            Err(_) => said,
        },
        None => said,
    }
}

/// A port as the engine writes it: 80-80 is 80. All of them stay a range there
fn port_of(said: &str) -> String {
    let said: String = said.to_lowercase().split_whitespace().collect();
    match said.split_once('-') {
        Some((from, to)) if from == to => from.into(),
        _ => said,
    }
}

/// What is asked for, as the engine writes it: what is asked first, and
/// which rule is meant, is told by this and not by how it was typed
fn asked_for(said: &Target) -> Value {
    json!({
        "direction": said.direction.word(),
        "protocol": said.protocol.word(),
        "address": address_of(&said.address),
        "port": port_of(&said.port),
    })
}

/// A filter as a person reads it: with none, all of it is seen
fn seen(filter: &str) -> String {
    if filter.is_empty() {
        "everything".into()
    } else {
        format!("\"{filter}\"")
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Network,
    Disk,
    Capture,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Self::Network => "network",
            Self::Disk => "disk",
            Self::Capture => "capture",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Waiting,
    Allowed,
    Refused,
}

impl State {
    fn word(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Allowed => "allowed",
            Self::Refused => "refused",
        }
    }
}

/// One of them, whichever kind it is of
struct Permission {
    id: String,
    kind: Kind,
    state: State,
    /// As the engine tells it. Of the whole disk there is nothing more to tell
    its: Value,
}

impl Permission {
    fn is_whole_disk(&self) -> bool {
        self.kind == Kind::Disk && self.its["path"].is_null()
    }

    fn what(&self) -> String {
        let of = |field: &str| text(&self.its, field);
        match self.kind {
            Kind::Network => target_of(&self.its),
            Kind::Disk if self.is_whole_disk() => "the whole disk".into(),
            Kind::Disk => format!("{}, {}", of("path"), of("access")),
            Kind::Capture => match of("filter") {
                all if all.is_empty() => format!("{}, everything", of("interface")),
                filter => format!("{}, {filter}", of("interface")),
            },
        }
    }

    /// Why it asks, or what is wrong with it
    fn note(&self) -> String {
        let its = &self.its;
        if self.kind == Kind::Disk {
            return problem_of(its);
        }
        let set = match (its["inConfiguration"].as_bool(), text(its, "name")) {
            (Some(true), name) if !name.is_empty() => format!("in its settings as {name}"),
            (Some(true), _) => "in its settings".into(),
            (Some(false), _) => "not in its settings".into(),
            (None, _) => String::new(),
        };
        let mut why = vec![short(&one_text(&its["reason"]), MOST), set];
        why.retain(|w| !w.is_empty());
        why.join(", ")
    }
}

/// An id of eight digits for what an engine gives none. It is made of what is
/// allowed alone: the same after an answer, and never another's (FNV-1a, its
/// bits mixed, so that alike ones begin otherwise)
fn id_of(parts: &[&str]) -> String {
    let mut n: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in parts.join("\0").bytes() {
        n = (n ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    for by in [0xff51_afd7_ed55_8ccd, 0xc4ce_b9fe_1a85_ec53] {
        n = (n ^ (n >> 33)).wrapping_mul(by);
    }
    format!("{:08x}", (n ^ (n >> 33)) >> 32)
}

/// What waits first, then what is allowed, then what is refused
fn all_of(network: &Value, disk: &Value, worker: &Value) -> Vec<Permission> {
    let mut all: Vec<Permission> = vec![];
    let mut add = |kind: Kind, state: State, its: Value| {
        let mut one = Permission {
            id: String::new(),
            kind,
            state,
            its,
        };
        /* Not the access: a folder given to read is the same, given to write */
        let what = match kind {
            Kind::Disk => text(&one.its, "path"),
            _ => one.what(),
        };
        one.id = id_of(&[kind.word(), &what]);
        /* The same allowed and refused: both are there, and each is told apart */
        if all.iter().any(|p| p.id == one.id) {
            one.id = id_of(&[kind.word(), &what, state.word()]);
        }
        all.push(one);
    };
    let captures = |list| each(&worker["captures"], list).cloned();
    let rules = |allow: bool| each(network, "rules").filter(move |r| (r["allow"] == true) == allow);
    for its in each(network, "requests") {
        add(Kind::Network, State::Waiting, its.clone());
    }
    for its in captures("waiting") {
        add(Kind::Capture, State::Waiting, its);
    }
    for its in rules(true) {
        add(Kind::Network, State::Allowed, its.clone());
    }
    if disk["whole"] == true {
        add(Kind::Disk, State::Allowed, json!({}));
    }
    for its in each(disk, "folders") {
        add(Kind::Disk, State::Allowed, its.clone());
    }
    for its in captures("approved") {
        add(Kind::Capture, State::Allowed, its);
    }
    for its in rules(false) {
        add(Kind::Network, State::Refused, its.clone());
    }
    for its in captures("refused") {
        add(Kind::Capture, State::Refused, its);
    }
    all
}

/// Those of one worker, as they are now
struct Told {
    worker: Value,
    network: Value,
    disk: Value,
    all: Vec<Permission>,
    /// What the engine is too old to tell
    untold: Vec<&'static str>,
}

fn told(out: &Out, all: &[Permission], width: Option<usize>) -> Vec<Row> {
    let cells = |of: &dyn Fn(&Permission) -> String| all.iter().map(of).collect::<Vec<_>>();
    let look = |state: &str| match state {
        "waiting" => Look::Warning,
        "allowed" => Look::Ok,
        _ => Look::Error,
    };
    let columns = vec![
        Column::new("ID", Need::Always, cells(&|p| p.id.clone())),
        Column::new("STATE", Need::Always, cells(&|p| p.state.word().into())).looks(look),
        Column::new("KIND", Need::More(1), cells(&|p| p.kind.word().into())),
        Column::new("WHAT", Need::Always, cells(&Permission::what)).name(),
        Column::new("BY", Need::Less(1), cells(&|p| text(&p.its, "by"))),
        Column::new(
            "SINCE",
            Need::Less(2),
            cells(&|p| match &p.its["last"] {
                Value::Null => out.time(&p.its["at"]),
                last => out.time(last),
            }),
        ),
    ];
    let note = |p: &Permission| match p.kind {
        Kind::Disk => Now::Warns(p.note()),
        _ => Now::Does(p.note()),
    };
    table(columns, "NOTE", all.iter().map(note).collect(), width)
}

/// None is one that waits, by its id
fn given(worker: &str, waiting: &str, rest: &[String]) -> Result<Option<Unasked>> {
    match unasked(worker, waiting, rest) {
        Some(told) => told.map(Some).map_err(Failure::usage),
        None if rest.is_empty() => Ok(None),
        None => Err(Failure::usage(format!(
            "Nothing comes after an id, and {waiting} is no kind: what it did not ask for begins \
             with network, disk or whole-disk"
        ))),
    }
}

impl Session {
    pub fn permission(&self, action: PermissionDo) -> Result<Exit> {
        match action {
            PermissionDo::List { worker } => self.permissions(&worker),
            PermissionDo::Allow {
                worker,
                waiting,
                unasked: rest,
            } => match given(&worker, &waiting, &rest)? {
                None => self.approve(&worker, &waiting),
                Some(Unasked::Network(rule)) => self.rule(&rule, true),
                Some(Unasked::Disk {
                    worker,
                    folder,
                    access,
                }) => self.give(&worker, folder, access),
                Some(Unasked::WholeDisk { worker }) => {
                    let w = self.find(&worker)?;
                    self.whole_disk(&w, true)
                }
            },
            PermissionDo::Refuse {
                worker,
                waiting,
                unasked: rest,
            } => match given(&worker, &waiting, &rest)? {
                None => self.refuse(&worker, &waiting),
                Some(Unasked::Network(rule)) => self.rule(&rule, false),
                Some(Unasked::Disk { .. } | Unasked::WholeDisk { .. }) => {
                    Err(Failure::usage(format!(
                        "What it was not given of the disk is closed to it already. What it was \
                         given is taken back: worker permission revoke {} <id>",
                        typed(&worker)
                    )))
                }
            },
            PermissionDo::Revoke { worker, answered } => self.revoke(&worker, &answered),
        }
    }

    fn permissions_of(&self, said: &str) -> Result<Told> {
        let worker = self.one(&text(&self.find(said)?, "id"))?;
        let mut untold = vec![];
        let mut read = |what: &'static str| match self.api.get(&path_of(&worker, what)) {
            Ok(mut told) => Ok(told["payload"].take()),
            Err(e) if is_too_old(&e) => {
                untold.push(what);
                Ok(Value::Null)
            }
            Err(e) => Err(e),
        };
        let (network, disk) = (read("network")?, read("disk")?);
        Ok(Told {
            all: all_of(&network, &disk, &worker),
            worker,
            network,
            disk,
            untold,
        })
    }

    fn permissions(&self, said: &str) -> Result<Exit> {
        let out = &self.out;
        let now = self.permissions_of(said)?;
        if out.json {
            let all = now.all.iter().map(|p| {
                json!({ "id": p.id, "state": p.state.word(), "kind": p.kind.word(),
                        "what": p.what(), "asks": p.its })
            });
            let all: Vec<Value> = all.collect();
            /* The lists are in it already */
            let rest = |of: &Value, lists: &[&str]| {
                let mut of = of.clone();
                if let Some(fields) = of.as_object_mut() {
                    fields.retain(|name, _| !lists.contains(&name.as_str()));
                }
                of
            };
            out.json(&json!({
                "permissions": all,
                "network": rest(&now.network, &["rules", "requests"]),
                "disk": rest(&now.disk, &["folders"]),
            }));
            return Ok(Exit::Done);
        }
        let is_of = |kind| now.all.iter().any(|p| p.kind == kind);
        if now.all.is_empty() {
            out.line("Nothing is allowed to it, and it asks for nothing");
        } else {
            for row in told(out, &now.all, self.table_width()) {
                out.row(&row);
            }
            if !is_of(Kind::Network) && !now.network.is_null() {
                out.line("Of the network nothing is allowed to it, in or out");
            }
        }
        if now.disk["whole"] == false {
            out.line("Of the disk it sees its own folder, and those above");
        }
        for p in now.all.iter().filter(|p| p.kind == Kind::Disk) {
            self.opens_with(&p.its);
        }
        let name = typed(&name_of(&now.worker));
        if now.all.iter().any(|p| p.state == State::Waiting) {
            out.note(&format!(
                "What waits is answered by its id: worker permission allow {name} <id>, or refuse"
            ));
        }
        if now.disk["pending"] == true {
            out.note(&format!(
                "A change of the disk is taken when it starts again: worker restart {name}"
            ));
        }
        if now.network["tooMany"] == true {
            out.note("It asked for more of the network than is kept: some are not told here");
        }
        for what in &now.untold {
            out.note(&format!(
                "What it is allowed of the {what} is not told: the engine is too old for it"
            ));
        }
        self.not_held(&now.network);
        if let Some(why) = open_anyway(&now.disk) {
            out.note(&why);
        }
        Ok(Exit::Done)
    }

    /// The one meant, as it is now: what is answered is what was read, never
    /// what is typed
    fn permission_of(&self, worker: &str, said: &str, waits: bool) -> Result<(Told, usize)> {
        let now = self.permissions_of(worker)?;
        let name = name_of(&now.worker);
        let said_so: Vec<usize> = (0..now.all.len())
            .filter(|n| ids::begins(&now.all[*n].id, said))
            .collect();
        let fits = |n: &&usize| (now.all[**n].state == State::Waiting) == waits;
        let fit: Vec<usize> = said_so.iter().filter(fits).copied().collect();
        let tells = format!("`worker permission list {}` tells them", typed(&name));
        match (&fit[..], &said_so[..]) {
            ([one], _) => Ok((now, *one)),
            ([], [other, ..]) if waits => Err(Failure::failed(format!(
                "{}, {}, waits for no answer: it is {} already (`worker permission revoke` takes \
                 that back)",
                now.all[*other].id,
                now.all[*other].what(),
                now.all[*other].state.word()
            ))),
            ([], [other, ..]) => Err(Failure::failed(format!(
                "{}, {}, waits for an answer: `worker permission allow` or `refuse` gives it",
                now.all[*other].id,
                now.all[*other].what()
            ))),
            ([], []) => Err(Failure::failed(format!(
                "{name} has no permission with the id {said} ({tells})"
            ))),
            (several, _) => {
                let each = several.iter().map(|n| &now.all[*n]);
                let told: Vec<_> = each.map(|p| format!("  {}  {}", p.id, p.what())).collect();
                Err(Failure::usage(format!(
                    "The ids of {} begin with {said}. Type more of it:\n{}",
                    several.len(),
                    told.join("\n")
                )))
            }
        }
    }

    /// It is told whole before it is asked: an id alone was typed
    fn approve(&self, worker: &str, said: &str) -> Result<Exit> {
        let (now, at) = self.permission_of(worker, said, true)?;
        let (w, p) = (&now.worker, &now.all[at]);
        let (name, what) = (name_of(w), p.what());
        if p.kind == Kind::Network {
            let why = p.note();
            let why = if why.is_empty() {
                why
            } else {
                format!(" It says: {why}.")
            };
            let wide = every_address(&p.its);
            if !self.confirm(&format!(
                "{name} on {} asks for {what}.{why}{wide} Allow it?",
                self.name
            ))? {
                return Ok(Exit::Failed);
            }
            return self.put_rule(w, &p.its, true, false);
        }
        /* An interface has one approval: a new one takes its place */
        let had = now.all.iter().find(|o| {
            o.kind == Kind::Capture
                && o.state == State::Allowed
                && o.its["interface"] == p.its["interface"]
        });
        let instead = had.map_or(String::new(), |o| {
            format!(
                " It takes the place of what is allowed there now: {}.",
                o.what()
            )
        });
        if !self.confirm(&format!(
            "A capture sees all that passes there, passwords too where they are not \
             encrypted.{instead} Let {name} on {} capture packets on {what}?",
            self.name
        ))? {
            return Ok(Exit::Failed);
        }
        self.change_capture(w, "approve", &p.its, "may be captured")
    }

    fn refuse(&self, worker: &str, said: &str) -> Result<Exit> {
        let (now, at) = self.permission_of(worker, said, true)?;
        let (w, p) = (&now.worker, &now.all[at]);
        if p.kind == Kind::Capture {
            return self.change_capture(w, "refuse", &p.its, "refused");
        }
        let wide = every_address(&p.its);
        if !wide.is_empty()
            && !self.confirm(&format!(
                "{} on {} asks for {}.{wide} Refuse it?",
                name_of(w),
                self.name,
                p.what()
            ))?
        {
            return Ok(Exit::Failed);
        }
        self.put_rule(w, &p.its, false, false)
    }

    fn revoke(&self, worker: &str, said: &str) -> Result<Exit> {
        let (now, at) = self.permission_of(worker, said, false)?;
        let (w, p) = (&now.worker, &now.all[at]);
        if p.is_whole_disk() {
            return self.whole_disk(w, false);
        }
        let (name, what, was) = (name_of(w), p.what(), p.state.word());
        let mut warns = String::new();
        if p.kind == Kind::Network && is_wide_open(&p.its) {
            let way = if p.its["direction"] == "in" {
                "coming in"
            } else {
                "going out"
            };
            warns = format!("Whatever {way} no other rule allows is held back from then on. ");
        }
        let interface = &p.its["interface"];
        let same = |o: &&Permission| {
            o.kind == Kind::Capture && o.state == State::Waiting && o.its["interface"] == *interface
        };
        if p.kind == Kind::Capture && p.state == State::Allowed && now.all.iter().any(|o| same(&o))
        {
            warns = format!("What waits of {} goes too. ", text(&p.its, "interface"));
        }
        if !self.confirm(&format!(
            "{warns}{what} is {was} to {name} on {}. Take that back?",
            self.name
        ))? {
            return Ok(Exit::Failed);
        }
        match (p.kind, p.state) {
            (Kind::Network, _) => {
                let sent = json!({ "id": p.its["id"] });
                let now = self.change_allowed(w, "network/remove", &sent)?;
                if self.out.json {
                    self.out.json(&now);
                    return Ok(Exit::Done);
                }
                self.out
                    .line(&format!("{name}: {what} is no longer {was} by a rule"));
                self.not_held(&now);
                Ok(Exit::Done)
            }
            (Kind::Disk, _) => {
                let folder = text(&p.its, "path");
                let now = self.change_allowed(w, "disk/remove", &json!({ "path": folder }))?;
                self.disk_is(w, &now, &format!("{name}: {folder} is taken back"))?;
                Ok(Exit::Done)
            }
            (Kind::Capture, State::Refused) => {
                let done = "is no longer refused: it may ask again";
                self.change_capture(w, "forget", &p.its, done)
            }
            (Kind::Capture, _) => {
                let done = "may no longer be captured. One that runs goes on until it ends";
                self.change_capture(w, "revoke", &p.its, done)
            }
        }
    }

    /// A rule no one asked for
    fn rule(&self, of: &Rule, allow: bool) -> Result<Exit> {
        let w = self.find(&of.target.worker)?;
        let rule = asked_for(&of.target);
        let mut warns = every_address(&rule).trim_start().to_owned();
        if of.close_rest {
            let way = of.target.direction.told();
            let rest = format!("Whatever {way} no rule allows is held back from then on.");
            warns = format!("{warns} {rest}").trim_start().to_owned();
        }
        let word = if allow { "Allow" } else { "Refuse" };
        if !warns.is_empty()
            && !self.confirm(&format!(
                "{warns} {word} {} for {} on {}?",
                target_of(&rule),
                name_of(&w),
                self.name
            ))?
        {
            return Ok(Exit::Failed);
        }
        self.put_rule(&w, &rule, allow, of.close_rest)
    }

    fn put_rule(&self, w: &Value, of: &Value, allow: bool, close: bool) -> Result<Exit> {
        let (name, target) = (name_of(w), target_of(of));
        let mut rule = json!({ "allow": allow });
        for field in ["direction", "protocol", "address", "port"] {
            rule[field] = of[field].clone();
        }
        let sent = json!({ "rules": [rule], "closeOpen": close });
        let now = self.change_allowed(w, "network/add", &sent)?;
        if self.out.json {
            self.out.json(&now);
            return Ok(Exit::Done);
        }
        let done = if allow { "allowed" } else { "refused" };
        self.out.line(&format!("{name}: {target} {done}"));
        let of_way = || each(&now, "rules").filter(|r| r["direction"] == of["direction"]);
        if allow {
            /* A refusal goes before what is allowed */
            let refused: Vec<_> = of_way()
                .filter(|r| r["allow"] == false && may_meet(r, of))
                .map(target_of)
                .collect();
            if !refused.is_empty() {
                self.out.note(&format!(
                    "What is refused stays so, also where this allows it: {}",
                    refused.join(", ")
                ));
            }
            if of_way().any(is_wide_open) && !is_wide_open(&sent["rules"][0]) {
                let way = if of["direction"] == "in" {
                    "coming in"
                } else {
                    "going out"
                };
                self.out.note(&format!(
                    "Everything {way} is allowed to it already: this holds nothing back until \
                     that is revoked"
                ));
            }
        }
        self.not_held(&now);
        Ok(Exit::Done)
    }

    fn change_allowed(&self, w: &Value, what: &str, body: &Value) -> Result<Value> {
        let path = path_of(w, what);
        self.api
            .call(Does::Change, Method::POST, &path, &[], Some(body))
            .map(|mut answer| answer["payload"].take())
            .map_err(too_old)
    }

    /// Where the rules are kept, and hold nothing
    fn not_held(&self, told: &Value) {
        let why = match text(told, "notHeld").as_str() {
            "" => return,
            "NOT_ISOLATED" => "the workers do not run as users of their own".to_owned(),
            "IN_CONTAINER" => "SyncBridge runs in a container".into(),
            "NO_CGROUPS" => "SyncBridge has no cgroups of its own".into(),
            "NO_NFTABLES" => "nftables cannot be used there".into(),
            other => other.to_owned(),
        };
        self.out.note(&format!(
            "The rules hold nothing back on this machine: {why}"
        ));
    }

    fn give(&self, worker: &str, folder: String, access: Access) -> Result<Exit> {
        let w = self.find(worker)?;
        let access = match access {
            Access::Read => "read",
            Access::Write => "write",
        };
        let sent = json!({ "path": folder, "access": access });
        let now = self.change_allowed(&w, "disk/add", &sent)?;
        /* As the engine wrote it: its last, where it is written otherwise */
        let given = each(&now, "folders")
            .find(|f| f["path"] == folder.as_str())
            .or_else(|| each(&now, "folders").last());
        let folder = given.map_or(folder, |f| text(f, "path"));
        let done = format!("{}: may {access} {folder}", name_of(&w));
        self.disk_is(&w, &now, &done)?;
        /* It was given, and may not be of use yet */
        if let Some(given) = given {
            let problem = problem_of(given);
            if !problem.is_empty() && !self.out.json {
                self.out.note(&format!("{folder}: {problem}"));
                self.opens_with(given);
            }
        }
        Ok(Exit::Done)
    }

    fn whole_disk(&self, w: &Value, open: bool) -> Result<Exit> {
        let name = name_of(w);
        let asks = if open {
            format!(
                "Let {name} on {} see the whole disk, every file its user may read?",
                self.name
            )
        } else {
            format!(
                "Close the disk to {name} on {}, but for its own folder and those it was given?",
                self.name
            )
        };
        if !self.confirm(&asks)? {
            return Ok(Exit::Failed);
        }
        let now = self.change_allowed(w, "disk/whole", &json!({ "open": open }))?;
        let done = if open {
            format!("{name}: sees the whole disk")
        } else {
            format!("{name}: sees its own folder and those it was given")
        };
        self.disk_is(w, &now, &done)?;
        Ok(Exit::Done)
    }

    /// What was changed, and from when on
    fn disk_is(&self, w: &Value, now: &Value, done: &str) -> Result<()> {
        if self.out.json {
            self.out.json(now);
            return Ok(());
        }
        self.out.line(done);
        if now["pending"] == true {
            self.out.line(&format!(
                "Taken when it starts again: worker restart {}",
                typed(&name_of(w))
            ));
        }
        if let Some(why) = open_anyway(now) {
            self.out.note(&why);
        }
        Ok(())
    }

    /// What lets its user reach a folder it may not: run on the host by who
    /// looks after it, never by sbgate
    fn opens_with(&self, folder: &Value) {
        let command = text(folder, "command");
        if !command.is_empty() {
            self.out.note(&format!(
                "To let its user reach {}, run on the host: {command}",
                text(folder, "path")
            ));
        }
    }

    fn change_capture(&self, w: &Value, how: &str, of: &Value, done: &str) -> Result<Exit> {
        let mut sent = json!({ "interface": of["interface"] });
        let mut what = text(of, "interface");
        /* What was approved is one of an interface, whatever its filter */
        if how != "revoke" {
            sent["filter"] = json!(text(of, "filter"));
            what = format!("{what}, {}", seen(&text(of, "filter")));
        }
        let now = self.change_allowed(w, &format!("captures/{how}"), &sent)?;
        if self.out.json {
            self.out.json(&now);
            return Ok(Exit::Done);
        }
        self.out.line(&format!("{}: {what} {done}", name_of(w)));
        Ok(Exit::Done)
    }
}

/// Where what is closed is seen all the same
fn open_anyway(told: &Value) -> Option<String> {
    if told["isolated"] == false {
        return Some(
            "The workers do not run as users of their own on this machine: the folders hold \
             nothing back"
                .into(),
        );
    }
    if told["closable"] == false {
        let why = text(told, "notClosable");
        let why = if why.is_empty() {
            why
        } else {
            format!(": {why}")
        };
        return Some(format!("The disk cannot be closed on this machine{why}"));
    }
    None
}

fn problem_of(folder: &Value) -> String {
    match text(folder, "problem").as_str() {
        "missing" => "not there".into(),
        "silent" => "does not answer".into(),
        "denied" => "its user may not reach it".into(),
        "readonly" => "it can only be read".into(),
        "refused" => "never given to a worker".into(),
        other => other.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::prompt::{Protocol, Side};
    use super::*;

    #[test]
    fn writes_a_rule_as_the_engine_does() {
        let is = |address: &str, port: &str, had: (&str, &str)| {
            let said = Target {
                worker: "w".into(),
                direction: Side::Out,
                protocol: Protocol::Tcp,
                address: address.into(),
                port: port.into(),
            };
            target_of(&asked_for(&said)) == format!("out tcp {} {}", had.0, had.1)
        };
        assert!(is("Lab.Local", "80-80", ("lab.local", "80")));
        assert!(is("10.0.0.5/32", "ANY", ("10.0.0.5", "any")));
        assert!(is("0.0.0.0/0", "1-2", ("any", "1-2")));
        assert!(is("::/00", "1 - 2", ("any", "1-2")));
        assert!(is("fe80::1/128", "1", ("fe80::1", "1")));
        assert!(!is("fe80::/32", "1", ("fe80::", "1")));
        assert!(!is("10.0.0.5", "80", ("10.0.0.5", "81")));
    }

    #[test]
    fn gives_each_an_id_that_stays() {
        let to = |port: &str, allow: Option<bool>| {
            let mut its = json!({ "direction": "out", "protocol": "tcp", "address": "10.0.0.5", "port": port });
            if let Some(allow) = allow {
                its["allow"] = json!(allow);
            }
            its
        };
        let ids = |network: Value, disk: Value| -> Vec<(String, State)> {
            let all = all_of(&network, &disk, &Value::Null);
            all.into_iter().map(|p| (p.id, p.state)).collect()
        };
        let asked = ids(
            json!({ "requests": [to("1", None), to("2", None)] }),
            json!({}),
        );
        let given = ids(
            json!({ "rules": [to("2", Some(false)), to("1", Some(true))] }),
            json!({}),
        );
        assert_eq!(asked[0].0, given[0].0, "the same once it is allowed");
        assert_eq!(asked[1].0, given[1].0, "and once it is refused");
        assert_eq!((given[0].1, given[1].1), (State::Allowed, State::Refused));
        assert_ne!(asked[0].0[..3], asked[1].0[..3]);
        assert!(asked[0].0.len() == 8 && asked[0].0.chars().all(|c| c.is_ascii_hexdigit()));
        /* The same allowed and refused are two */
        let both = ids(
            json!({ "rules": [to("1", Some(false)), to("1", Some(true))] }),
            json!({}),
        );
        assert_eq!(both[0].0, asked[0].0);
        assert_ne!(both[0].0, both[1].0);
        let folder =
            |access| json!({ "whole": true, "folders": [{ "path": "/a", "access": access }] });
        let read = ids(Value::Null, folder("read"));
        assert_eq!(read, ids(Value::Null, folder("write")));
        assert_ne!(read[0].0, read[1].0, "the whole disk is another");
    }

    #[test]
    fn tells_an_old_engine_from_a_refusal() {
        let mut e = Failure::failed("Answered 404");
        e.status = Some(404);
        e.code = Some("NotFoundException".into());
        assert!(too_old(e.clone()).message.contains("too old"));
        e.code = Some("NOT_FOUND".into());
        assert_eq!(too_old(e).message, "Answered 404");
    }
}
