//! `sbgate` on a host of Console's: a stand-in for Console and the server one
//! signs in at, on one address, and for its gate on another, before the
//! engine. The browser is the test's
use std::path::Path;
use std::process::{Child, ChildStdin};
use std::time::Instant;

use aws_lc_rs::digest::{SHA256, digest};
use base64::Engine as _;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use jiff::{SignedDuration, Timestamp};
use tempfile::TempDir;

use super::*;

const NORTH: &str = "019b1c2d-0001-7000-8000-3f9a00000001";
const SOUTH: &str = "019b1c2d-0002-7000-8000-beef00000002";
const AWAY: &str = "019b1c2d-0003-7000-8000-c0de00000003";
const OFFLINE: &str = "HTTP/1.1 503 Service Unavailable\r\nContent-Type: text/plain; charset=utf-8\r\n\
     Connection: close\r\nContent-Length: 37\r\n\r\nThe host is not connected to Console\n";

const ALL: &str = "POST /console/me/gate-sign-ins";
const ENDS: &str = "DELETE /console/me/gate-sign-ins/current";
const USED: &str = "POST /console/me/gate-sign-ins/current/used";
const AWAKE: &str = "PUT /console/me/gate-sign-ins/current/awake";
const ASLEEP: &str = "DELETE /console/me/gate-sign-ins/current/awake";

/// What stands before the engine of NORTH
#[derive(Default)]
pub struct Gate {
    /// The link given and not taken yet
    link: Mutex<Option<String>>,
    /// The number of the one cookie taken; none given yet, or ended
    cookie: Mutex<Option<usize>>,
    given: Mutex<usize>,
    /// Restarted: how many requests it is away for
    away: Mutex<usize>,
    /// How long it is away for after a restart
    restarts_in: usize,
    /// What it answers after a restart, or a switch, in place of the engine:
    /// each once
    then: Mutex<Vec<&'static str>>,
    begun: Mutex<bool>,
}

const SIGNED_OUT: &str = "HTTP/1.1 401 Unauthorized\r\nContent-Type: text/plain; charset=utf-8\r\n\
     Connection: close\r\nContent-Length: 13\r\n\r\nOpen the host";
/// Of what stands before Console, not the gate's own
const BUSY: &str = "HTTP/1.1 502 Bad Gateway\r\nContent-Type: text/html\r\n\
     Connection: close\r\nContent-Length: 11\r\n\r\nBad Gateway";

impl Gate {
    fn takes(&self, head: &str) -> bool {
        let cookie = *self.cookie.lock().unwrap();
        cookie.is_some_and(|n| head.contains(&format!("sb_con_ui=made-up-{n}.")))
    }

    /// A socket's, by its first lines
    pub fn refuses(&self, head: &str) -> Option<&'static str> {
        assert!(!head.to_lowercase().contains("authorization"), "{head}");
        if !self.takes(head) {
            return Some("401 Unauthorized");
        }
        let there = head.contains(NORTH) && *self.away.lock().unwrap() == 0;
        (!there).then_some("503 Service Unavailable")
    }

    /// The engine's own line for a request, or what the gate answers itself
    pub fn passes(&self, line: &str, cookie: &str) -> Result<String, String> {
        let plain = |status: &str, said: &str| {
            Err(format!(
                "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\n\
                 Connection: close\r\nContent-Length: {}\r\n\r\n{said}",
                said.len()
            ))
        };
        let own = format!("/console/hosts/{NORTH}/ui/");
        if let Some((_, nonce)) = line.split_once(&format!("{own}?sb_connect=")) {
            if self.link.lock().unwrap().take().as_deref() != Some(nonce) {
                return plain("401 Unauthorized", "This link has ended");
            }
            let mut given = self.given.lock().unwrap();
            *given += 1;
            *self.cookie.lock().unwrap() = Some(*given);
            return Err(format!(
                "HTTP/1.1 302 Found\r\nSet-Cookie: sb_con_ui=made-up-{given}.; Path=/console/hosts/; \
                 HttpOnly\r\nLocation: ./\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
            ));
        }
        assert!(line.contains(&own), "not the host's: {line}");
        if !self.takes(cookie) {
            return plain("401 Unauthorized", "Open the host from SyncBridge Console");
        }
        let mut away = self.away.lock().unwrap();
        if *away > 0 {
            *away -= 1;
            return Err(OFFLINE.into());
        }
        let mut begun = self.begun.lock().unwrap();
        let mut then = self.then.lock().unwrap();
        if *begun && line.starts_with("GET ") && !then.is_empty() {
            return Err(then.remove(0).into());
        }
        if line.starts_with("POST ")
            && (line.contains("/system/restart") || line.contains("/updates/switch"))
        {
            *begun = true;
            *away = self.restarts_in;
        }
        Ok(line.replace(&format!("{own}api"), ""))
    }
}

/// A sign-in, as Console keeps it
#[derive(Clone)]
struct Made {
    token: String,
    ends: Timestamp,
    because: &'static str,
    awake: Option<String>,
}

/// How Console, and the server one signs in at, answer
struct Ways {
    /// Whether Console knows sbgate
    client: bool,
    /// What the browser comes back with in place of a code
    denies: Option<&'static str>,
    /// Whether Console takes the second factor it is shown
    trades: bool,
    /// The code challenge the browser brought, and how many times it did
    challenge: String,
    back: String,
    visits: usize,
    /// What each visit was to ask for, though one is signed in
    prompts: Vec<String>,
    /// Whether the user may open the host
    enters: bool,
    /// Keycloak's tokens given and not traded or revoked yet
    given: Vec<String>,
    unrevoked: Vec<String>,
    made: Vec<Made>,
    /// What the next use puts the end off to, in seconds, if not an hour
    next_use: Option<i64>,
    /// How long it takes to answer that it was used
    slow: Duration,
    makes: usize,
    /// Of all that was asked: the line, who asked, and what was sent
    asked: Vec<(String, String, String)>,
}

struct Console {
    url: String,
    ways: Arc<Mutex<Ways>>,
    gate: Arc<Gate>,
    engine: Stand,
    dir: TempDir,
}

fn console(engine: impl Engine, restarts_in: usize) -> Console {
    console_then(engine, restarts_in, &[])
}

fn console_then(engine: impl Engine, restarts_in: usize, then: &[&'static str]) -> Console {
    let gate = Arc::new(Gate {
        restarts_in,
        then: Mutex::new(then.to_vec()),
        ..Gate::default()
    });
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let gate_url = format!("http://{}", server.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(vec![]));
    let (log, engine, at) = (asked.clone(), Arc::new(Mutex::new(engine)), gate.clone());
    let sockets = Arc::new(Mutex::new(0));
    std::thread::spawn(move || {
        for stream in server.incoming().flatten() {
            let (engine, log) = (engine.clone(), log.clone());
            let (sockets, gate) = (sockets.clone(), at.clone());
            std::thread::spawn(move || serve(stream, &*engine, &log, &sockets, Some(&gate)));
        }
    });

    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.local_addr().unwrap());
    let ways = Arc::new(Mutex::new(Ways {
        client: true,
        denies: None,
        trades: true,
        challenge: String::new(),
        back: String::new(),
        visits: 0,
        prompts: vec![],
        enters: true,
        given: vec![],
        unrevoked: vec![],
        made: vec![],
        next_use: None,
        slow: Duration::ZERO,
        makes: 0,
        asked: vec![],
    }));
    let (own, to) = (url.clone(), gate_url.clone());
    let (known, at) = (ways.clone(), gate.clone());
    std::thread::spawn(move || {
        for stream in server.incoming().flatten() {
            answer(stream, &own, &to, &known, &at);
        }
    });
    Console {
        url,
        ways,
        gate,
        engine: Stand {
            url: gate_url,
            asked,
        },
        dir: tempfile::tempdir().unwrap(),
    }
}

fn within(seconds: i64) -> Timestamp {
    Timestamp::now() + SignedDuration::from_secs(seconds)
}

/// Three hours before this machine's: what it tells is counted from its own
fn by_its_clock(time: Timestamp) -> String {
    (time - SignedDuration::from_hours(3)).to_string()
}

fn its_time(seconds: i64) -> String {
    by_its_clock(within(seconds))
}

fn told_of(made: &Made) -> Value {
    json!({ "id": "s1", "username": "eve", "now": its_time(0), "endsAt": by_its_clock(made.ends),
            "endsBecause": made.because, "limitAt": its_time(12 * 3600), "awakeUntil": made.awake,
            "idleMinutes": 45, "awakeMinutes": 3 * 24 * 60 })
}

fn answer(stream: TcpStream, own: &str, gate_url: &str, ways: &Mutex<Ways>, gate: &Gate) {
    let mut reader = BufReader::new(stream);
    let (mut first, mut who, mut length) = (String::new(), String::new(), 0);
    if reader.read_line(&mut first).unwrap_or(0) == 0 {
        return;
    }
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let Some((name, value)) = line.trim().split_once(": ") else {
            break;
        };
        match name.to_lowercase().as_str() {
            "authorization" => who = value.trim_start_matches("Bearer ").to_owned(),
            "content-length" => length = value.parse().unwrap(),
            "cookie" => panic!("a cookie sent to Console: {first}"),
            _ => {}
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let body = String::from_utf8(body).unwrap();
    let line = first.trim_end_matches(" HTTP/1.1\r\n").to_owned();
    /* Tried by hand: a browser's own */
    browse(&line, ways);
    if line == USED {
        let slow = ways.lock().unwrap().slow;
        std::thread::sleep(slow);
    }
    let mut ways = ways.lock().unwrap();
    ways.asked.push((line.clone(), who.clone(), body.clone()));
    let (status, answer) = if line.contains(" /realms/") || line == "GET /console/auth/cli" {
        assert_eq!(who, "", "a token sent where none is asked for: {line}");
        in_the_open(&line, &body, own, &mut ways)
    } else {
        signed_in(&line, &who, &body, gate_url, &mut ways, gate)
    };
    let answer = answer.to_string();
    let _ = write!(
        reader.into_inner(),
        "HTTP/1.1 {status} X\r\nConnection: close\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n\r\n{answer}",
        answer.len()
    );
}

fn in_the_open(line: &str, body: &str, own: &str, ways: &mut Ways) -> (u16, Value) {
    let realm = format!("{own}/realms/made-up");
    let of = |name: &str| {
        let fields = body.split('&').filter_map(|f| f.split_once('='));
        let found = fields.clone().find(|(n, _)| *n == name);
        found.map(|(_, v)| v.to_owned()).unwrap_or_default()
    };
    match line {
        _ if line.contains("/authorize?") => (200, json!("Signed in")),
        "GET /console/auth/cli" if ways.client => {
            (200, json!({ "issuer": realm, "clientId": "for-sbgate" }))
        }
        "GET /realms/made-up/.well-known/openid-configuration" => (
            200,
            json!({ "issuer": realm, "authorization_endpoint": format!("{realm}/authorize"),
                    "token_endpoint": format!("{realm}/token"),
                    "revocation_endpoint": format!("{realm}/revoke") }),
        ),
        "POST /realms/made-up/token" => {
            assert_eq!(of("grant_type"), "authorization_code");
            assert_eq!(of("client_id"), "for-sbgate");
            assert_eq!(of("redirect_uri"), ways.back, "not where it came back to");
            let shown = digest(&SHA256, of("code_verifier").as_bytes());
            let shown = BASE64_URL_SAFE_NO_PAD.encode(shown);
            if of("code") != format!("code-{}", ways.visits) || shown != ways.challenge {
                return (400, json!({ "error": "invalid_grant" }));
            }
            let (access, refresh) = (
                format!("keycloak-{}", ways.visits),
                format!("refresh-{}", ways.visits),
            );
            ways.given.push(access.clone());
            ways.unrevoked.push(refresh.clone());
            (
                200,
                json!({ "access_token": access, "refresh_token": refresh }),
            )
        }
        "POST /realms/made-up/revoke" => {
            ways.unrevoked.retain(|r| *r != of("token"));
            (200, Value::Null)
        }
        _ => (
            404,
            json!({ "errors": [{ "message": format!("not known: {line}") }] }),
        ),
    }
}

fn signed_in(
    line: &str,
    who: &str,
    body: &str,
    gate_url: &str,
    ways: &mut Ways,
    gate: &Gate,
) -> (u16, Value) {
    let refuses = |status: u16, code: &str| {
        (
            status,
            json!({ "errors": [{ "message": format!("Refused: {code}"), "code": code }] }),
        )
    };
    if line == ALL {
        if !serde_json::from_str(body).is_ok_and(|b: Value| b.is_object()) {
            return refuses(400, "BAD_REQUEST");
        }
        let Some(at) = ways.given.iter().position(|g| g == who) else {
            return refuses(401, "UNAUTHORIZED");
        };
        ways.given.remove(at);
        if !ways.trades {
            return refuses(403, "SECOND_FACTOR_REQUIRED");
        }
        ways.makes += 1;
        let made = Made {
            token: format!("sbgs_{}", ways.makes),
            ends: within(3600),
            because: "idle",
            awake: None,
        };
        let mut told = told_of(&made);
        told["token"] = json!(made.token);
        ways.made.push(made);
        return (201, told);
    }
    assert!(!who.starts_with("keycloak-"), "for one trade alone: {line}");
    ways.made.retain(|m| m.ends > Timestamp::now());
    let Some(at) = ways.made.iter().position(|m| m.token == who) else {
        return refuses(401, "SIGN_IN_ENDED");
    };
    let host = |id: &str, workspace: &str, name: &str, online: bool| {
        json!({ "id": id, "name": name, "workspaceOwner": "acme", "workspaceName": workspace,
                "online": online, "state": if online { "online" } else { "offline" },
                "version": "1.44.0", "lastSeenAt": "2026-12-27T10:00:00Z" })
    };
    match line {
        ENDS => {
            ways.made.remove(at);
            return (204, Value::Null);
        }
        USED if ways.made[at].because == "limit" => {}
        USED => ways.made[at].ends = within(ways.next_use.take().unwrap_or(3600)),
        "GET /console/me/gate-sign-ins/current" => {}
        ASLEEP => ways.made[at].awake = None,
        AWAKE => {
            let asked: Value = serde_json::from_str(body).unwrap();
            let minutes = asked["minutes"].as_i64().unwrap();
            let proof = asked["proof"].as_str().map(str::to_owned);
            let shown = proof.and_then(|p| ways.given.iter().position(|g| *g == p));
            if minutes > 12 * 60 && shown.is_none() {
                return refuses(403, "STEP_UP_REQUIRED");
            }
            shown.map(|at| ways.given.remove(at));
            ways.made[at].awake = Some(its_time(minutes * 60));
        }
        "GET /console/me/hosts" => {
            return (
                200,
                json!({ "payload": [host(NORTH, "north", "lab-1", true), host(SOUTH, "south", "lab-1", true),
                                    host(AWAY, "south", "lab-2", false)] }),
            );
        }
        _ if line == links() && !ways.enters => return refuses(403, "NO_PERMISSION"),
        _ if line == links() => {
            *gate.link.lock().unwrap() = Some("made-up-link".into());
            let url = format!("{gate_url}/console/hosts/{NORTH}/ui/?sb_connect=made-up-link");
            return (200, json!({ "url": url }));
        }
        _ => return refuses(403, "SIGN_IN_NOT_TAKEN"),
    }
    (200, told_of(&ways.made[at]))
}

fn links() -> String {
    format!("POST /console/workspace/acme/north/hosts/{NORTH}/connect")
}

/// Goes where sbgate says to, as a browser would, and comes back
fn browse(line: &str, ways: &Mutex<Ways>) {
    let Some((_, query)) = line.split_once("/realms/made-up/authorize?") else {
        return;
    };
    let of = |name: &str| {
        let found = query.split('&').filter_map(|f| f.split_once('='));
        let found = found.clone().find(|(n, _)| *n == name);
        found.map(|(_, v)| v.to_owned()).unwrap_or_default()
    };
    for (name, value) in [
        ("response_type", "code"),
        ("client_id", "for-sbgate"),
        ("scope", "openid"),
        ("code_challenge_method", "S256"),
        ("acr_values", "2"),
    ] {
        assert_eq!(of(name), value, "{name}");
    }
    assert!(of("state").len() >= 43 && of("code_challenge").len() == 43);
    let back = of("redirect_uri").replace("%3A", ":").replace("%2F", "/");
    let to = back.strip_prefix("http://").unwrap();
    let to = to.strip_suffix("/callback").unwrap().to_owned();
    assert!(to.starts_with("127.0.0.1:"), "{to}");
    let answer = {
        let mut ways = ways.lock().unwrap();
        ways.visits += 1;
        ways.prompts.push(of("prompt"));
        (ways.challenge, ways.back) = (of("code_challenge"), of("redirect_uri"));
        match ways.denies {
            Some(why) => format!("error={why}"),
            None => format!("code=code-{}", ways.visits),
        }
    };
    let state = of("state");
    std::thread::spawn(move || {
        /* A browser opens some that say nothing, and asks for its icon.
         * Another's answer is not for this sign-in */
        let silent = TcpStream::connect(&to).unwrap();
        let get = |target: &str| {
            let mut stream = TcpStream::connect(&to).unwrap();
            write!(stream, "GET {target} HTTP/1.1\r\nHost: {to}\r\n\r\n").unwrap();
            let mut told = String::new();
            stream.read_to_string(&mut told).unwrap();
            told
        };
        assert!(get("/favicon.ico").contains("404"));
        get("/callback?state=another&code=code-9");
        let told = get(&format!("/callback?state={state}&{answer}"));
        assert!(told.contains("Go back to the terminal"), "{told}");
        drop(silent);
    });
}

/// One that is typed to as it runs
struct Typed {
    child: Child,
    input: Option<ChildStdin>,
    told: Arc<Mutex<String>>,
}

impl Typed {
    fn say(&mut self, line: &str) {
        writeln!(self.input.as_mut().unwrap(), "{line}").unwrap();
    }

    fn told(&self) -> String {
        self.told.lock().unwrap().clone()
    }

    #[track_caller]
    fn waits_for(&self, what: &str) {
        until(what, || self.told().contains(what), || self.told());
    }

    fn leave(mut self) -> (i32, String) {
        drop(self.input.take());
        let until = Instant::now() + Duration::from_secs(20);
        while Instant::now() < until {
            if let Some(status) = self.child.try_wait().unwrap() {
                return (status.code().unwrap_or(-1), self.told());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        panic!("it does not end: {}", self.told());
    }
}

#[track_caller]
fn until(what: &str, is: impl Fn() -> bool, told: impl Fn() -> String) {
    let end = Instant::now() + Duration::from_secs(15);
    while !is() {
        assert!(Instant::now() < end, "never {what}: {}", told());
        std::thread::sleep(Duration::from_millis(10));
    }
}

impl Console {
    fn command(&self, args: &[&str]) -> Command {
        let mut c = program();
        c.env("SBGATE_CONFIG_DIR", self.kept_in()).args(args);
        c
    }

    fn run(&self, args: &[&str], lines: &[&str]) -> Ran {
        let input = lines.iter().map(|l| format!("{l}\n")).collect::<String>();
        let ways = self.ways.clone();
        ran_seen(&mut self.command(args), &input, move |line| {
            browse(line, &ways);
        })
    }

    fn typed(&self, faster: &str, args: &[&str]) -> Typed {
        let mut child = self
            .command(args)
            .env("SB_TEST_FASTER", faster)
            .env("SB_TEST_PERSON", "1")
            .spawn()
            .unwrap();
        let told = Arc::new(Mutex::new(String::new()));
        let (out, err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
        let (all, ways) = (told.clone(), self.ways.clone());
        std::thread::spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                *all.lock().unwrap() += &format!("{line}\n");
                browse(&line, &ways);
            }
        });
        let all = told.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                *all.lock().unwrap() += &format!("{line}\n");
            }
        });
        Typed {
            input: child.stdin.take(),
            child,
            told,
        }
    }

    fn kept_in(&self) -> std::path::PathBuf {
        self.dir.path().join("sbgate")
    }

    fn login(&self) -> Ran {
        self.run(&["login", "--url", &self.url], &[])
    }

    fn signed_in(self) -> Self {
        let ran = self.login();
        assert_eq!(ran.code, 0, "{ran:?}");
        self
    }

    fn count(&self, line: &str) -> usize {
        let ways = self.ways.lock().unwrap();
        ways.asked.iter().filter(|(l, _, _)| l == line).count()
    }

    #[track_caller]
    fn waits_for(&self, line: &str, times: usize) {
        until(line, || self.count(line) >= times, String::new);
    }

    fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.kept_in().join(name)).unwrap()
    }
}

fn quiet() -> Plain {
    Plain {
        states: vec!["started"],
    }
}

#[test]
fn signs_in_by_the_browser_and_out() {
    let console = console(quiet(), 0);
    let ran = console.login();
    assert_eq!(ran.code, 0, "{ran:?}");
    for told in [
        "goes on in your browser",
        "Without two-step verification",
        "Signed in as eve, until 20",
        "It ends after 45 minutes without use",
    ] {
        assert!(ran.err.contains(told), "{told}: {ran:?}");
    }
    /* By the computer's name alone, no domain's */
    let body: Value = {
        let ways = console.ways.lock().unwrap();
        let asked = ways.asked.iter().find(|a| a.0 == ALL).unwrap();
        serde_json::from_str(&asked.2).unwrap()
    };
    let name = body["machine"].as_str().unwrap();
    assert!(!name.is_empty() && !name.contains('.'), "{body}");
    assert_eq!(body["program"], "sbgate");
    /* Traded once and revoked: of Keycloak's nothing is left, there or here */
    assert_eq!(console.count(ALL), 1);
    assert!(console.ways.lock().unwrap().unrevoked.is_empty());
    let (config, secrets) = (console.file("config.json"), console.file("secrets.json"));
    assert!(secrets.contains("sbgs_1"));
    for hidden in ["keycloak-", "refresh-", "code-1"] {
        assert!(!(config.clone() + &secrets).contains(hidden));
    }
    assert!(!(config + &ran.out + &ran.err).contains("sbgs_"));
    only_mine(&console.kept_in(), 0o700);
    only_mine(&console.kept_in().join("secrets.json"), 0o600);

    /* Another takes its place, and ends it */
    assert_eq!(console.login().code, 0);
    assert!(console.file("secrets.json").contains("sbgs_2"));
    let left = |console: &Console| console.ways.lock().unwrap().made.len();
    assert_eq!(left(&console), 1);

    let ran = console.run(&["logout"], &[]);
    assert_eq!((ran.code, left(&console)), (0, 0), "{ran:?}");
    assert!(!console.file("secrets.json").contains("sbgs_"));
    let ran = console.run(&["host", "list"], &[]);
    assert_eq!(ran.code, 4, "{ran:?}");
    assert!(ran.err.contains("sbgate login"), "{ran:?}");
}

#[cfg(unix)]
fn only_mine(file: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let about = std::fs::metadata(file).unwrap();
    assert_eq!(about.permissions().mode() & 0o777, mode, "{file:?}");
}

#[cfg(not(unix))]
fn only_mine(_: &Path, _: u32) {}

#[test]
fn keeps_no_sign_in_that_was_not_given() {
    let console = console(quiet(), 0);
    console.ways.lock().unwrap().denies = Some("access_denied");
    let ran = console.login();
    assert_eq!(ran.code, 4, "{ran:?}");
    assert!(ran.err.contains("refused: access_denied"), "{ran:?}");
    assert_eq!(console.count("POST /realms/made-up/token"), 0);

    /* Not taken at Console: what Keycloak gave is revoked all the same */
    (
        console.ways.lock().unwrap().denies,
        console.ways.lock().unwrap().trades,
    ) = (None, false);
    let ran = console.login();
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(console.ways.lock().unwrap().unrevoked.is_empty());
    assert_eq!(console.count("POST /realms/made-up/revoke"), 1);

    /* One from before it */
    console.ways.lock().unwrap().client = false;
    let ran = console.login();
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(
        ran.err.contains("does not take a sign-in of sbgate's"),
        "{ran:?}"
    );
    assert_eq!(console.ways.lock().unwrap().visits, 2);
    assert!(!console.kept_in().exists());
}

#[test]
fn lists_hosts_until_the_sign_in_ends() {
    let console = console(quiet(), 0).signed_in();
    let ran = console.run(&["host", "list"], &[]);
    for told in [
        "3f9a00000001",
        "acme/north/lab-1",
        "offline",
        "2026-12-27 10:00",
    ] {
        assert!(ran.out.contains(told), "{told}: {ran:?}");
    }
    assert_eq!(console.count(USED), 1, "a command is use");
    let ran = console.run(&["host", "list", "--json"], &[]);
    let told: Value = serde_json::from_str(&ran.out).unwrap();
    assert_eq!(told[0]["id"], NORTH);

    /* Ended there: forgotten here */
    console.ways.lock().unwrap().made.clear();
    let ran = console.run(&["--host", "north/lab-1", "--stdin"], &["workers list"]);
    assert_eq!(ran.code, 4, "{ran:?}");
    assert!(ran.err.contains("has ended"), "{ran:?}");
    assert!(!console.file("secrets.json").contains("sbgs_"));
    assert!(console.engine.lines().is_empty());
}

#[test]
fn reaches_a_host_by_its_name_or_a_part_of_its_id() {
    let console = console(quiet(), 0).signed_in();
    for said in ["north/lab-1", "ACME/north/lab-1", "3f9a", NORTH] {
        let ran = console.run(&["--host", said, "--stdin"], &["workers list"]);
        assert_eq!(ran.code, 0, "{said}: {ran:?}");
        assert!(ran.out.contains("router"), "{ran:?}");
        assert!(
            ran.err.contains("Connected to acme/north/lab-1 as eve"),
            "{ran:?}"
        );
    }
    let asked = console.engine.asked.lock().unwrap().clone();
    /* The gate's cookie alone, over HTTP and the socket; no session to end */
    assert!(asked.iter().any(|(line, _)| line == "SOCKET"));
    for (line, cookie) in &asked {
        /* What is asked over the socket has none of its own */
        let on_the_socket = cookie.is_empty() && !line.contains(' ');
        let gates = cookie.starts_with("sb_con_ui=");
        assert!(gates || on_the_socket, "{line}: {cookie}");
        assert!(!line.contains("/auth/log"), "{line}");
    }

    let links = links();
    let before = console.count(&links);
    for (said, code, told) in [
        ("lab-1", 2, "acme/south/lab-1"),
        ("019b1c2d", 2, "3 hosts fit"),
        ("lab-9", 1, "sbgate host list"),
        ("lab-2", 3, "not connected to Console"),
        ("lab-1:5001", 2, "own machine alone"),
        ("https://lab-1.example", 2, "own machine alone"),
        ("localhost@lab-1", 2, "Not an address"),
    ] {
        let args = ["--host", said, "--stdin", "--user", "admin"];
        /* An address is of an engine, with a user of its own */
        let args = &args[..if said.contains([':', '@']) { 5 } else { 3 }];
        let ran = console.run(args, &["workers list"]);
        assert_eq!(ran.code, code, "{said}: {ran:?}");
        assert!(ran.err.contains(told), "{said}: {ran:?}");
    }
    assert_eq!(console.count(&links), before);
}

/// A password piped as for an engine here is not read, and not told
#[test]
fn takes_no_password_for_a_host_of_console() {
    let console = console(quiet(), 0).signed_in();
    let args = ["--host", "north/lab-1", "--user", "admin", "--stdin"];
    let ran = console.run(&args, &[PASSWORD, "workers list"]);
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(ran.err.contains("--user is for"), "{ran:?}");
    assert!(!(ran.out + &ran.err).contains(PASSWORD));
    assert!(console.engine.lines().is_empty());
    let ran = console.run(&["--stdin"], &[PASSWORD, "workers list"]);
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(ran.err.contains("--stdin needs --user"), "{ran:?}");
}

#[test]
fn refuses_an_engine_too_new_through_the_gate_as_well() {
    let console = console(
        Later {
            keeps: [9, 9],
            looks: 0,
        },
        0,
    )
    .signed_in();
    let ran = console.run(&["--host", "3f9a", "--stdin"], &["workers list"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(
        ran.err.contains("`sbgate upgrade` installs a newer one"),
        "{ran:?}"
    );
}

const LAB: [&str; 3] = ["--host", "3f9a", "--stdin"];

/// The gate's cookie ends before the sign-in: a change goes on with another
/// one, and is made once
#[test]
fn asks_for_the_way_again_when_the_gate_forgot_it() {
    let (engine, _) = a_machine(&[]);
    let console = console(engine, 0).signed_in();
    let mut sbgate = console.typed("20", &["--host", "3f9a", "--stdin", "--yes"]);
    sbgate.waits_for("Connected to");
    *console.gate.cookie.lock().unwrap() = None;
    sbgate.say("system restart --no-wait");
    let (code, told) = sbgate.leave();
    assert_eq!(code, 0, "{told}");
    assert_eq!(console.count(&links()), 2);
    let sent = console.engine.lines();
    let sent = sent.iter().filter(|l| *l == "POST /system/restart").count();
    assert_eq!(sent, 1);
}

#[test]
fn goes_on_with_a_sign_in_made_meanwhile_by_another() {
    let console = console(quiet(), 0).signed_in();
    let mut sbgate = console.typed("20", &LAB);
    sbgate.waits_for("Connected to");
    assert_eq!(console.login().code, 0);
    *console.gate.cookie.lock().unwrap() = None;
    sbgate.say("worker show router");
    let (code, told) = sbgate.leave();
    assert_eq!(code, 0, "{told}");
    assert!(console.file("secrets.json").contains("sbgs_2"));

    /* Of another user: not gone on with, and not forgotten */
    let mut sbgate = console.typed("20", &LAB);
    sbgate.waits_for("Connected to");
    let config = console.file("config.json").replace("eve", "adam");
    std::fs::write(console.kept_in().join("config.json"), config).unwrap();
    let secrets = console.file("secrets.json").replace("sbgs_2", "sbgs_9");
    std::fs::write(console.kept_in().join("secrets.json"), secrets).unwrap();
    console.ways.lock().unwrap().made[0].token = "sbgs_9".into();
    *console.gate.cookie.lock().unwrap() = None;
    sbgate.say("worker show router");
    let (code, told) = sbgate.leave();
    assert_eq!(code, 4, "{told}");
    assert!(console.file("secrets.json").contains("sbgs_9"));
}

#[test]
fn signs_in_anew_from_the_prompt() {
    let console = console(quiet(), 0).signed_in();
    let mut sbgate = console.typed("20", &LAB);
    sbgate.waits_for("Connected to");
    console.ways.lock().unwrap().made.clear();
    *console.gate.cookie.lock().unwrap() = None;
    sbgate.say("worker show router");
    sbgate.waits_for("has ended: `login`");
    sbgate.say("login");
    sbgate.waits_for("Goes on with acme/north/lab-1 as eve");
    sbgate.say("worker show router");
    let (_, told) = sbgate.leave();
    assert!(told.contains("State:"), "{told}");
    assert!(console.file("secrets.json").contains("sbgs_2"));
}

fn sockets(console: &Console) -> Vec<String> {
    let asked = console.engine.asked.lock().unwrap();
    let opened = asked.iter().filter(|(line, _)| line == "SOCKET");
    opened.map(|(_, cookie)| cookie.clone()).collect()
}

/// The live connection is of who opened it: another one is opened, though it
/// is well
#[test]
fn goes_on_as_another_user_on_the_live_connection_too() {
    let console = console(quiet(), 0).signed_in();
    let mut sbgate = console.typed("20", &LAB);
    sbgate.waits_for("Connected to");
    sbgate.say("login");
    sbgate.waits_for("Goes on with acme/north/lab-1 as eve");
    sbgate.waits_for("Connected again");
    let (code, told) = sbgate.leave();
    assert_eq!(code, 0, "{told}");
    assert!(!told.contains("Connection lost"), "{told}");
    let opened = sockets(&console);
    assert_eq!(opened.len(), 2, "{opened:?}");
    assert!(opened[0].contains("made-up-1.") && opened[1].contains("made-up-2."));
    /* The browser may be signed in as the one before */
    assert_eq!(console.ways.lock().unwrap().prompts, ["", "login"]);
}

/// Who may not open the host does nothing there by the way of the one before
#[test]
fn does_nothing_for_who_may_not_open_the_host() {
    let console = console(quiet(), 0).signed_in();
    let mut sbgate = console.typed("20", &LAB);
    sbgate.waits_for("Connected to");
    console.ways.lock().unwrap().enters = false;
    let before = console.engine.lines().len();
    sbgate.say("login");
    sbgate.waits_for("Connection lost");
    sbgate.say("worker start router --no-wait");
    let (code, told) = sbgate.leave();
    assert_eq!(code, 5, "{told}");
    assert!(!told.contains("Goes on with"), "{told}");
    assert_eq!(console.engine.lines().len(), before, "{told}");
    assert_eq!(sockets(&console).len(), 1);
}

/// A command is told, once in a while. What it does by itself is not
#[test]
fn tells_console_of_use_alone() {
    let console = console(quiet(), 0).signed_in();
    let mut sbgate = console.typed("60", &LAB);
    sbgate.waits_for("Connected to");
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(console.count(USED), 1, "as it began, no more");
    for _ in 0..5 {
        sbgate.say("workers list");
    }
    console.waits_for(USED, 2);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(console.count(USED), 2);
    assert_eq!(sbgate.leave().0, 0);
}

#[test]
fn holds_the_sign_in_awake_until_it_is_left() {
    let console = console(quiet(), 0).signed_in();
    let mut sbgate = console.typed("20", &LAB);
    sbgate.say("awake 2h");
    sbgate.waits_for("is held until");
    assert_eq!(console.ways.lock().unwrap().visits, 1, "no second factor");
    sbgate.say("awake off");
    sbgate.waits_for("ends after 45 minutes");
    /* Past its longest time: shown at Console, and revoked */
    sbgate.say("awake 3d");
    console.waits_for(AWAKE, 3);
    sbgate.say("awake 8d");
    sbgate.waits_for("for 3 days at most");
    assert_eq!(console.count(ASLEEP), 1);
    let (_, told) = sbgate.leave();
    assert_eq!(console.count(ASLEEP), 2, "{told}");
    let ways = console.ways.lock().unwrap();
    assert!(ways.given.is_empty() && ways.unrevoked.is_empty() && ways.visits == 2);
    assert!(!told.contains("keycloak-"));
    drop(ways);

    /* Another held it longer since: that one's to take back */
    let mut sbgate = console.typed("20", &LAB);
    sbgate.say("awake 1h");
    sbgate.waits_for("is held until");
    console.ways.lock().unwrap().made[0].awake = Some(its_time(36_000));
    assert_eq!(sbgate.leave().0, 0);
    assert_eq!(console.count(ASLEEP), 2);

    /* No one there to give a second factor */
    let ran = console.run(&LAB, &["awake 3d"]);
    assert_eq!(ran.code, 4, "{ran:?}");
}

#[cfg(unix)]
#[test]
fn takes_it_back_when_it_is_ended_from_outside() {
    let console = console(quiet(), 0).signed_in();
    let mut sbgate = console.typed("20", &LAB);
    sbgate.say("awake 1h");
    sbgate.waits_for("is held until");
    let id = sbgate.child.id().to_string();
    assert!(Command::new("kill").arg(&id).status().unwrap().success());
    console.waits_for(ASLEEP, 1);
    assert_eq!(sbgate.child.wait().unwrap().code(), Some(143));
}

/// An engine here is signed in to with its own user
#[test]
fn has_nothing_to_hold_on_an_engine_here() {
    let ran = Stand::new(quiet()).run(&[], &["awake 1h", "login"]);
    assert_eq!(ran.code, 2, "{ran:?}");
    assert_eq!(ran.err.matches("For a host of Console's").count(), 2);
    assert!(ran.err.contains("connect with `--user <name>`"), "{ran:?}");
}

/// While SyncBridge restarts the gate answers for it, that it is not there
#[test]
fn waits_for_a_restart_through_the_gate() {
    let after = [Some("2026-12-28T08:00:00Z"), Some("2026-12-28T09:00:00Z")];
    let (engine, _) = a_machine(&after);
    let console = console(engine, 3).signed_in();
    let ran = console.run(
        &["--host", "north/lab-1", "--stdin", "--yes"],
        &["system restart"],
    );
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(ran.out.contains("Restarted"), "{ran:?}");
    let sent = console.engine.lines();
    let sent = sent.iter().filter(|l| *l == "POST /system/restart").count();
    assert_eq!(sent, 1);
}

/// The gate's own refusal tells nothing of the restart
#[test]
fn does_not_take_an_ended_sign_in_for_a_restart() {
    let (engine, _) = a_machine(&[]);
    let console = console_then(engine, 0, &[SIGNED_OUT; 9]).signed_in();
    let ran = console.run(&["--host", "3f9a", "--stdin", "--yes"], &["system restart"]);
    assert_eq!(ran.code, 6, "{ran:?}");
    assert!(!ran.out.contains("Restarted"), "{ran:?}");
}

#[test]
fn waits_for_a_switch_through_the_gate() {
    let switch = |away, then: &[&'static str], after: &[Option<&'static str>]| {
        let (mut engine, _) = a_kept();
        engine.after = after.to_vec();
        let console = console_then(engine, away, then).signed_in();
        console.run(
            &["--host", "3f9a", "--stdin", "--yes"],
            &["system version switch 1.44.0"],
        )
    };
    let ran = switch(2, &[], &[Some("1.44.0")]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(ran.out.contains("Running: 1.44.0"), "{ran:?}");
    /* It was away, and came back as it was */
    let ran = switch(2, &[], &[Some("factory")]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(ran.err.contains("Not switched"), "{ran:?}");
    /* What stands between failed for a moment: the old one had not gone yet */
    let ran = switch(0, &[BUSY], &[Some("factory"), Some("1.44.0")]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(ran.out.contains("Running: 1.44.0"), "{ran:?}");
}

/// Not passed on to the host: nothing was done, and it is not "not known"
#[test]
fn tells_a_change_that_never_reached_the_host() {
    let (engine, _) = a_machine(&[]);
    let console = console(engine, 1000).signed_in();
    let ran = console.run(
        &["--host", "north/lab-1", "--stdin", "--yes"],
        &["system restart --no-wait", "setting set logs.level warn"],
    );
    assert_eq!(ran.code, 3, "{ran:?}");
    assert!(ran.err.contains("not connected to Console"), "{ran:?}");
}

/// Whose log tells much as soon as it is listened to
struct Speaks;

impl Engine for Speaks {
    fn http(&mut self, line: &str) -> Value {
        quiet().http(line)
    }

    fn asked(&mut self, event: &str, args: &[Value]) -> (Value, Vec<Then>) {
        let said = |n: u32| Then::Event("worker/log", record(n, "info", &format!("message {n}")));
        match event {
            "worker/query-logs" => (json!([]), vec![]),
            "worker/listen-logs" => (json!([]), (1..30).map(said).collect()),
            _ => quiet().asked(event, args),
        }
    }
}

/// All there is to look at by hand: what waits for an approval too
#[derive(Default)]
struct Tried(Allowing);

impl Engine for Tried {
    fn http(&mut self, line: &str) -> Value {
        Speaks.http(line)
    }

    fn sent(&mut self, line: &str, body: &Value) -> Option<(&'static str, Value)> {
        if line.starts_with("GET /settings/resources?worker=") {
            let history: Vec<Value> = (0..720_u64)
                .map(|n| {
                    json!({ "at": 1_798_000_000_000 + n * 5000, "cpu": n % 90, "memory": n,
                    "netIn": n, "diskRead": 720 - n })
                })
                .collect();
            let its = json!({ "id": "a1", "running": true, "cpu": 12.5, "memory": 1_234_567_890,
                "diskRead": 126_464, "diskWrite": 126_464, "netIn": 126_464, "netOut": 126_464,
                "processes": 12, "threads": 140, "openFiles": 91, "history": history });
            return Some(("200 OK", json!({ "workers": [its] })));
        }
        self.0.sent(line, body)
    }

    fn asked(&mut self, event: &str, args: &[Value]) -> (Value, Vec<Then>) {
        match event {
            "workers/listen" => self.0.asked(event, args),
            _ => Speaks.asked(event, args),
        }
    }
}

/// To try the screen by hand: `cargo test -p sbgate --test connect -- --ignored
/// --nocapture stays`, then sbgate with the variables it tells. Its sign-in
/// ends in the seconds told by SB_TRY_ENDS: for want of use, or with
/// SB_TRY_LIMIT whatever is done
#[test]
#[ignore = "stays for minutes, to be tried by hand"]
fn stays() {
    let tried = Tried::default();
    let bodies = tried.0.bodies.clone();
    let console = console(tried, 0).signed_in();
    let ends = std::env::var("SB_TRY_ENDS").ok();
    if let Some(ends) = ends.and_then(|e| e.parse().ok()) {
        let mut ways = console.ways.lock().unwrap();
        if std::env::var("SB_TRY_LIMIT").is_ok() {
            ways.made[0].ends = within(ends);
            ways.made[0].because = "limit";
        }
        ways.next_use = Some(ends);
        ways.slow = Duration::from_millis(900);
    }
    println!(
        "SBGATE_STORE=file SBGATE_CONFIG_DIR={}",
        console.kept_in().display()
    );
    std::thread::sleep(Duration::from_secs(120));
    println!("Changes sent: {:?}", bodies.lock().unwrap());
}
