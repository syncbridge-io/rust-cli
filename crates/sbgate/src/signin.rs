//! A person's sign-in to Console: made in the browser, kept by Console, which
//! alone decides when it ends. All the sbgates of a machine share it
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ureq::http::Method;

use crate::browser::{Place, has_a_person};
use sbcommon::api::{Api, Credential, Does, console_address};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::keep::{Keep, Secret, Store};
use sbcommon::output::{Out, clean, text};
use sbcommon::pace::paced;

pub const CONSOLE: &str = "https://api.syncbridge.io";

/// As Console names who signed in
const PROGRAM: &str = "sbgate";
const ALL: &str = "/console/me/gate-sign-ins";
const THIS: &str = "/console/me/gate-sign-ins/current";
const USED: &str = "/console/me/gate-sign-ins/current/used";
const AWAKE: &str = "/console/me/gate-sign-ins/current/awake";

const FILE: &str = "config.json";
const NAME: &str = "console";

/// Its end is told this long before
pub const WARNED: SignedDuration = SignedDuration::from_mins(5);
/// Console is told of use no more often
const TOLD_EACH: Duration = Duration::from_secs(60);
/// While it is about to end, what failed is tried again sooner
const SOONER: Duration = Duration::from_secs(5);
/// An awake one Console hears nothing of is awake no more
const HEARD_EACH: Duration = Duration::from_secs(5 * 60);
const TURN: Duration = Duration::from_secs(1);
/// How long leaving waits for Console
const LEFT_IN: Duration = Duration::from_secs(5);

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    #[serde(skip_serializing_if = "Option::is_none")]
    sign_in: Option<Kept>,
}

/// A sign-in kept: all but its token
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Kept {
    url: String,
    user: String,
    store: Store,
}

impl Kept {
    fn secret(&self) -> Secret<'_> {
        Secret {
            name: NAME,
            url: &self.url,
        }
    }

    fn api(&self, token: &str) -> Api {
        Api::new(self.url.clone(), Credential::Token(token.to_owned()))
    }
}

/// How a sign-in stands, by this machine's clock
#[derive(Clone, Debug, PartialEq)]
struct State {
    ends: Timestamp,
    /// By its longest time, which no use puts off
    by_limit: bool,
    limit: Timestamp,
    awake: Option<Timestamp>,
    /// As Console wrote it: one is told from another by it
    awake_told: String,
    /// As Console is set, in minutes: how long it goes on without use, and may
    /// be held awake
    idle: Option<i64>,
    awake_most: Option<i64>,
}

impl State {
    fn of(told: &Value, here: Timestamp) -> Result<Self> {
        let time = |name: &str| text(told, name).parse::<Timestamp>().ok();
        let wrong = || {
            Failure::new(
                Exit::NotReached,
                "The answer is not Console's: is the address right?",
            )
        };
        let now = time("now").ok_or_else(wrong)?;
        /* Its clock and this one may differ */
        let as_here = |t: Timestamp| here + t.duration_since(now);
        Ok(Self {
            ends: as_here(time("endsAt").ok_or_else(wrong)?),
            by_limit: text(told, "endsBecause") == "limit",
            limit: as_here(time("limitAt").ok_or_else(wrong)?),
            awake: time("awakeUntil").map(as_here),
            awake_told: text(told, "awakeUntil"),
            idle: told["idleMinutes"].as_i64(),
            awake_most: told["awakeMinutes"].as_i64(),
        })
    }
}

/// What a person is to be told of the sign-in
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    /// It ends in so long, for want of use: any key puts it off
    Unused(SignedDuration),
    /// It ends in so long, whatever is done
    Limit(SignedDuration),
    /// Used, but Console could not be told: it may end in so long
    Untold(SignedDuration),
    Ended,
}

struct Inner {
    kept: Kept,
    token: String,
    state: State,
    /// When it was learned
    looked: Instant,
    ended: bool,
    /// The end Console was asked about again, before a person is warned:
    /// another sbgate may have put it off
    sure_of: Option<Timestamp>,
    /// Used, and Console not told yet
    used: bool,
    /// Console is being told, and has not answered yet
    telling: bool,
    /// It was tried, and Console was not reached
    untold: bool,
    /// When Console was told, or was tried to be
    told: Option<Instant>,
    /// Made awake here, as Console wrote it: taken back on leaving
    awake_here: Option<String>,
}

pub struct SignedIn {
    keep: Keep,
    inner: Mutex<Inner>,
}

fn over() -> Failure {
    let mut e = Failure::new(
        Exit::NoToken,
        "The sign-in to Console has ended: `login` makes a new one",
    );
    e.code = Some("SIGN_IN_ENDED".into());
    e
}

fn never() -> bool {
    false
}

/// In the browser, then at Console: a sign-in of Console's own, and how it is
/// The name its user knows this computer by: Console lists the sign-ins by it
fn machine() -> Option<String> {
    #[cfg(unix)]
    let name = rustix::system::uname()
        .nodename()
        .to_string_lossy()
        .into_owned();
    #[cfg(windows)]
    let name = std::env::var("COMPUTERNAME").ok()?;
    short_name(&name)
}

/// Without its domain
fn short_name(name: &str) -> Option<String> {
    let name = clean(name.split('.').next().unwrap_or_default().trim());
    (!name.is_empty() && name != "localhost").then_some(name)
}

fn enter(out: &Out, url: &str, asks_who: bool, stop: fn() -> bool) -> Result<(String, Value)> {
    let place = Place::told_by(url)?;
    let given = place.sign_in(out, asks_who, stop)?;
    let console = Api::new(url.to_owned(), Credential::Token(given.access.clone()));
    /* Never without a body: Console takes no such request */
    let body = match machine() {
        Some(name) => json!({ "machine": name, "program": PROGRAM }),
        None => json!({ "program": PROGRAM }),
    };
    let made = console.call(Does::Change, Method::POST, ALL, &[], Some(&body));
    place.revoke(&given);
    let made = made?;
    let token = text(&made, "token");
    if token.is_empty() {
        return Err(Failure::failed("Console gave no sign-in"));
    }
    Ok((token, made))
}

/// Kept in place of the one before, which is ended
fn put(keep: &Keep, url: &str, token: &str, made: &Value) -> Result<Kept> {
    let before = keep.read::<Config>(FILE)?.sign_in;
    let its = before
        .as_ref()
        .and_then(|b| keep.get(&b.secret(), b.store).ok());
    let mut kept = Kept {
        url: url.to_owned(),
        user: text(made, "username"),
        store: Store::File,
    };
    kept.store = keep.put(&kept.secret(), token)?;
    let sign_in = Some(kept.clone());
    keep.write(FILE, &Config { sign_in })?;
    if let Some(before) = before {
        if (&before.url, before.store) != (&kept.url, kept.store) {
            let _ = keep.forget(&before.secret(), before.store);
        }
        if let Some(its) = its {
            let _ = end(&before.api(&its));
        }
    }
    Ok(kept)
}

fn end(api: &Api) -> Result<()> {
    match api.call(Does::Read, Method::DELETE, THIS, &[], None) {
        /* It had ended by then */
        Err(e) if e.status == Some(401) => Ok(()),
        ended => ended.map(|_| ()),
    }
}

fn forget(keep: &Keep, kept: &Kept) -> Result<()> {
    keep.forget(&kept.secret(), kept.store)?;
    keep.write(FILE, &Config::default())
}

pub fn login(out: &Out, url: Option<&str>) -> Result<Arc<SignedIn>> {
    let url = console_address(url.unwrap_or(CONSOLE))?;
    let keep = Keep::open("sbgate")?;
    let (token, made) = enter(out, &url, false, never)?;
    let state = State::of(&made, Timestamp::now())?;
    let kept = put(&keep, &url, &token, &made)?;
    greet(out, &keep, &kept, &state);
    Ok(SignedIn::new(keep, kept, token, state))
}

/// In the largest unit it is whole in
fn so_long(minutes: i64) -> String {
    let (n, unit) = match minutes {
        m if m > 0 && m % (24 * 60) == 0 => (m / (24 * 60), "day"),
        m if m > 0 && m % 60 == 0 => (m / 60, "hour"),
        m => (m, "minute"),
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

fn without_use(state: &State) -> String {
    match state.idle {
        Some(idle) => format!("after {} without use", so_long(idle)),
        None => "after a time without use".into(),
    }
}

fn greet(out: &Out, keep: &Keep, kept: &Kept, state: &State) {
    out.note(&format!(
        "Signed in as {}, until {} at the latest. It ends {}",
        clean(&kept.user),
        shown(out, state.limit),
        without_use(state),
    ));
    if kept.store == Store::File {
        out.note(&format!(
            "Not in a keychain: in {}, which your user alone reads",
            keep.secrets_file().display()
        ));
    }
}

pub fn shown(out: &Out, time: Timestamp) -> String {
    out.time(&json!(time.to_string()))
}

/// The sign-in kept, used now: a command is use. With none, or one that
/// ended, a person is asked for one
pub fn console(out: &Out) -> Result<Arc<SignedIn>> {
    let keep = Keep::open("sbgate")?;
    let kept = keep.read::<Config>(FILE)?.sign_in;
    let url = kept.as_ref().map(|k| k.url.clone());
    let why = match kept {
        None => "Not signed in to Console".to_owned(),
        Some(kept) => match keep.get(&kept.secret(), kept.store) {
            Err(why) => format!("The sign-in to Console could not be read ({why})"),
            Ok(token) => {
                let told = kept
                    .api(&token)
                    .call(Does::Read, Method::POST, USED, &[], None);
                match told {
                    Ok(told) => {
                        let state = State::of(&told, Timestamp::now())?;
                        return Ok(SignedIn::new(keep, kept, token, state));
                    }
                    Err(e) if e.status == Some(401) => {
                        forget(&keep, &kept)?;
                        "The sign-in to Console has ended".to_owned()
                    }
                    Err(e) => return Err(e),
                }
            }
        },
    };
    if !has_a_person() {
        return Err(Failure::new(Exit::NoToken, format!("{why}: sbgate login")));
    }
    out.note(&why);
    login(out, url.as_deref())
}

pub fn logout(out: &Out) -> Result<Exit> {
    let keep = Keep::open("sbgate")?;
    let Some(kept) = keep.read::<Config>(FILE)?.sign_in else {
        out.tell("Not signed in to Console");
        return Ok(Exit::Done);
    };
    let token = keep.get(&kept.secret(), kept.store);
    forget(&keep, &kept)?;
    let ended = token
        .map_err(Failure::failed)
        .and_then(|token| end(&kept.api(&token)));
    if let Err(e) = ended {
        return Err(Failure::new(
            e.exit,
            format!(
                "Forgotten here, but not ended at Console: {}. It ends there by itself, if \
                 no other sbgate uses it",
                e.message
            ),
        ));
    }
    out.tell("Signed out of Console");
    Ok(Exit::Done)
}

impl SignedIn {
    fn new(keep: Keep, kept: Kept, token: String, state: State) -> Arc<Self> {
        let now = Instant::now();
        Arc::new(Self {
            keep,
            inner: Mutex::new(Inner {
                kept,
                token,
                state,
                looked: now,
                ended: false,
                sure_of: None,
                used: false,
                telling: false,
                untold: false,
                told: Some(now),
                awake_here: None,
            }),
        })
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Asks Console with it. Not taken any more, another sbgate may have made
    /// a new one meanwhile: that one is gone on with
    pub fn ask(
        &self,
        does: Does,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value> {
        loop {
            let (api, token) = {
                let inner = self.inner();
                (inner.kept.api(&inner.token), inner.token.clone())
            };
            match api.call(does, method.clone(), path, &[], body) {
                Err(e) if e.status == Some(401) => {
                    if !self.take_another(&token)? {
                        return Err(over());
                    }
                }
                ended => return ended,
            }
        }
    }

    /// The one kept by now, if it is not `known` and of the same user
    fn take_another(&self, known: &str) -> Result<bool> {
        let mut inner = self.inner();
        if inner.token != known {
            return Ok(true);
        }
        let kept = self.keep.read::<Config>(FILE)?.sign_in;
        let token = kept
            .as_ref()
            .and_then(|k| self.keep.get(&k.secret(), k.store).ok());
        match (kept, token) {
            (Some(kept), Some(token))
                if token != known
                    && (&kept.url, &kept.user) == (&inner.kept.url, &inner.kept.user) =>
            {
                (inner.kept, inner.token, inner.ended) = (kept, token, false);
                (inner.awake_here, inner.sure_of) = (None, None);
                Ok(true)
            }
            (kept, token) => {
                inner.ended = true;
                inner.awake_here = None;
                if let (Some(kept), Some(token)) = (kept, token)
                    && token == known
                {
                    let _ = forget(&self.keep, &kept);
                }
                Ok(false)
            }
        }
    }

    fn learn(&self, told: &Value) -> Result<()> {
        let state = State::of(told, Timestamp::now())?;
        let mut inner = self.inner();
        (inner.state, inner.looked, inner.ended) = (state, Instant::now(), false);
        Ok(())
    }

    fn look(&self) -> Result<()> {
        let told = self.ask(Does::Read, Method::GET, THIS, None)?;
        self.learn(&told)
    }

    /// A new one, made from the prompt
    pub fn login(&self, out: &Out, stop: fn() -> bool) -> Result<()> {
        let url = self.inner().kept.url.clone();
        out.note("Your password is asked for there. Another user may sign in: change the name");
        let (token, made) = enter(out, &url, true, stop)?;
        let state = State::of(&made, Timestamp::now())?;
        let kept = put(&self.keep, &url, &token, &made)?;
        greet(out, &self.keep, &kept, &state);
        let mut inner = self.inner();
        (inner.kept, inner.token, inner.state) = (kept, token, state);
        (inner.looked, inner.ended, inner.sure_of) = (Instant::now(), false, None);
        (inner.used, inner.awake_here) = (false, None);
        Ok(())
    }

    /// Somebody did something. Console is told of it from a thread beside
    pub fn used(&self) {
        self.inner().used = true;
    }

    /// Tells Console of use, and looks how the sign-in stands, for as long as
    /// anyone holds it
    pub fn watch(self: &Arc<Self>) {
        let this = Arc::downgrade(self);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(paced(TURN));
                let Some(this) = this.upgrade() else {
                    return;
                };
                this.turn();
            }
        });
    }

    fn turn(&self) {
        let (tell, look, ends) = {
            let mut inner = self.inner();
            if inner.ended {
                return;
            }
            let left = inner.state.ends.duration_since(Timestamp::now());
            let near = left <= WARNED;
            let since = |t: Instant, each: Duration| t.elapsed() >= paced(each);
            /* Only what puts the end off is worth another try that soon */
            let hurry = near && !inner.state.by_limit;
            let each = if hurry { SOONER } else { TOLD_EACH };
            let tell = inner.used && inner.told.is_none_or(|t| since(t, each));
            if tell {
                (inner.used, inner.told) = (false, Some(Instant::now()));
                inner.telling = true;
            }
            let unsure = near && inner.sure_of != Some(inner.state.ends);
            let over = left <= SignedDuration::ZERO && since(inner.looked, SOONER);
            let quiet = inner.state.awake.is_some() && since(inner.looked, HEARD_EACH);
            (tell, unsure || over || quiet, inner.state.ends)
        };
        if tell {
            match self.ask(Does::Read, Method::POST, USED, None) {
                Ok(told) => {
                    let _ = self.learn(&told);
                    let mut inner = self.inner();
                    inner.sure_of = Some(inner.state.ends);
                    inner.untold = false;
                }
                /* Tried again in a while */
                Err(e) if e.exit != Exit::NoToken => {
                    let mut inner = self.inner();
                    (inner.used, inner.untold) = (true, true);
                }
                Err(_) => {}
            }
            self.inner().telling = false;
        } else if look && self.look().is_err() {
            /* Not reached: as it was known last. A person is warned all the
             * same, and Console is asked again at the end */
            let mut inner = self.inner();
            inner.looked = Instant::now();
            inner.sure_of = Some(ends);
        } else if look {
            let mut inner = self.inner();
            inner.sure_of = Some(inner.state.ends);
        }
    }

    pub fn notice(&self) -> Option<Notice> {
        let inner = self.inner();
        if inner.ended {
            return Some(Notice::Ended);
        }
        let left = inner.state.ends.duration_since(Timestamp::now());
        /* Used just now: that puts it off, but for its longest time, and once
         * Console has heard of it */
        let used = (inner.used || inner.telling) && !inner.state.by_limit;
        let put_off = used && !inner.untold;
        if left > WARNED || inner.sure_of != Some(inner.state.ends) || put_off {
            return None;
        }
        let left = left.max(SignedDuration::ZERO);
        Some(if inner.state.by_limit {
            Notice::Limit(left)
        } else if used {
            Notice::Untold(left)
        } else {
            Notice::Unused(left)
        })
    }

    /// Until when it is held awake
    pub fn awake(&self) -> Option<Timestamp> {
        let inner = self.inner();
        inner.state.awake.filter(|_| !inner.ended)
    }

    /// Held awake for so long from now. Past its longest time Console asks for a
    /// second factor given just now
    pub fn hold_awake(&self, out: &Out, minutes: i64, stop: fn() -> bool) -> Result<()> {
        let most = self.inner().state.awake_most;
        if let Some(most) = most.filter(|most| minutes > *most) {
            let most = so_long(most);
            return Err(Failure::usage(format!(
                "Console holds it for {most} at most"
            )));
        }
        let ask = |proof: Option<&str>| {
            let mut body = json!({ "minutes": minutes });
            if let Some(proof) = proof {
                body["proof"] = json!(proof);
            }
            self.ask(Does::Change, Method::PUT, AWAKE, Some(&body))
        };
        let told = match ask(None) {
            Err(e) if e.code.as_deref() == Some("STEP_UP_REQUIRED") => {
                if !has_a_person() {
                    return Err(Failure::new(
                        Exit::NoToken,
                        "Past the sign-in's longest time it takes a second factor, in the browser: \
                         no one is there to give it",
                    ));
                }
                out.note(
                    "That is past the sign-in's longest time: your second factor is asked for",
                );
                let url = self.inner().kept.url.clone();
                let place = Place::told_by(&url)?;
                let given = place.sign_in(out, false, stop)?;
                let told = ask(Some(&given.access));
                place.revoke(&given);
                told?
            }
            told => told?,
        };
        self.learn(&told)?;
        let mut inner = self.inner();
        inner.awake_here = Some(inner.state.awake_told.clone());
        Ok(())
    }

    pub fn without_use(&self) -> String {
        without_use(&self.inner().state)
    }

    pub fn let_sleep(&self) -> Result<()> {
        let told = self.ask(Does::Change, Method::DELETE, AWAKE, None)?;
        self.learn(&told)?;
        self.inner().awake_here = None;
        Ok(())
    }

    /// What was held awake here is not to stay so with no one there. Another
    /// sbgate's is left alone
    pub fn leave(self: &Arc<Self>) -> Result<()> {
        let Some(own) = self.inner().awake_here.take() else {
            return Ok(());
        };
        let (this, (tx, rx)) = (self.clone(), mpsc::channel());
        std::thread::spawn(move || {
            let ended = this.look().and_then(|()| {
                if this.inner().state.awake_told == own {
                    this.let_sleep()
                } else {
                    Ok(())
                }
            });
            let _ = tx.send(ended);
        });
        let late = || Failure::new(Exit::NotReached, "Console did not answer in time");
        match rx.recv_timeout(LEFT_IN).unwrap_or_else(|_| Err(late())) {
            Err(e) if e.exit != Exit::NoToken => Err(Failure::new(
                e.exit,
                format!(
                    "The sign-in may still be held awake at Console: {}",
                    e.message
                ),
            )),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_from_the_servers_own_time() {
        let here: Timestamp = "2026-12-28T10:00:00Z".parse().unwrap();
        /* Three hours behind this machine */
        let told = json!({ "now": "2026-12-28T07:00:00Z", "endsAt": "2026-12-28T07:04:00Z",
            "endsBecause": "idle", "limitAt": "2026-12-28T17:00:00Z",
            "awakeUntil": "2026-12-28T08:00:00Z" });
        let state = State::of(&told, here).unwrap();
        assert_eq!(state.ends.to_string(), "2026-12-28T10:04:00Z");
        assert_eq!(state.limit.to_string(), "2026-12-28T20:00:00Z");
        assert_eq!(state.awake.unwrap().to_string(), "2026-12-28T11:00:00Z");
        assert!(!state.by_limit);
        assert!(State::of(&json!({ "endsAt": "2026-12-28T07:04:00Z" }), here).is_err());
    }
    #[test]
    fn names_a_computer_without_its_domain() {
        assert_eq!(short_name("ofis-mac.local").as_deref(), Some("ofis-mac"));
        assert_eq!(short_name("OFIS").as_deref(), Some("OFIS"));
        assert_eq!(short_name("localhost.localdomain"), None);
        assert_eq!(short_name(""), None);
    }

    #[test]
    fn tells_a_time_in_whole_units() {
        let told = [1, 7, 60, 90, 720, 1440, 10_080].map(so_long);
        let as_told = [
            "1 minute",
            "7 minutes",
            "1 hour",
            "90 minutes",
            "12 hours",
            "1 day",
            "7 days",
        ];
        assert_eq!(told, as_told);
    }

    #[test]
    fn warns_before_the_end_alone() {
        let now = Timestamp::now();
        let within = |minutes| now + SignedDuration::from_mins(minutes);
        let state = |minutes, by_limit| State {
            ends: within(minutes),
            by_limit,
            limit: within(600),
            awake: None,
            awake_told: String::new(),
            idle: Some(45),
            awake_most: None,
        };
        let kept = Kept {
            url: "http://127.0.0.1:9".into(),
            user: "eve".into(),
            store: Store::File,
        };
        let keep = Keep::open("sbgate").unwrap();
        let console = SignedIn::new(keep, kept, "sbgs_made-up".into(), state(6, false));
        let sure = |state: State| {
            let mut inner = console.inner();
            (inner.sure_of, inner.state) = (Some(state.ends), state);
        };
        sure(state(6, false));
        assert_eq!(console.notice(), None);
        sure(state(4, false));
        assert!(matches!(console.notice(), Some(Notice::Unused(_))));
        /* Not before Console was asked again */
        console.inner().sure_of = None;
        assert_eq!(console.notice(), None);
        sure(state(4, false));
        console.used();
        assert_eq!(console.notice(), None);
        /* Nor until Console has answered: the next key would be lost */
        let door = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        console.inner().kept.url = format!("http://{}", door.local_addr().unwrap());
        console.inner().told = None;
        std::thread::scope(|s| {
            let asks = s.spawn(|| console.turn());
            while !console.inner().telling {
                assert!(!asks.is_finished(), "Console is not told");
            }
            let (stream, _) = door.accept().unwrap();
            assert!(!console.inner().used);
            assert_eq!(console.notice(), None);
            drop((stream, door));
            asks.join().unwrap();
        });
        let inner = console.inner();
        assert!(inner.used && !inner.telling);
        drop(inner);
        /* It was not put off, and that is not kept from who is there */
        assert!(matches!(console.notice(), Some(Notice::Untold(_))));
        /* What no use puts off is told on */
        sure(state(4, true));
        assert!(matches!(console.notice(), Some(Notice::Limit(_))));
        console.inner().ended = true;
        assert_eq!(console.notice(), Some(Notice::Ended));
    }
}
