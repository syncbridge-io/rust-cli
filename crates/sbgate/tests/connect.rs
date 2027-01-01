//! `sbgate` against a stand-in for an engine: its sign-in, its
//! operations and its live socket on one address, all made up
mod owned;
mod through_console;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use through_console::Gate;
use tungstenite::{Message, WebSocket};

const PASSWORD: &str = "made-up-password";
const COOKIE: &str = "sb_session=made-up";

/// How the engine answers: what is asked over HTTP, and over the socket
trait Engine: Send + 'static {
    /// What it tells anyone: one from before the contract, no number
    fn contract(&mut self) -> Value {
        json!({ "initialized": true })
    }

    /// A whole answer of its own, with its status, for what is told in a body
    fn sent(&mut self, _line: &str, _body: &Value) -> Option<(&'static str, Value)> {
        None
    }

    /// Whether its answer waits still
    fn holds(&self, _line: &str) -> bool {
        false
    }

    fn http(&mut self, _line: &str) -> Value {
        json!({})
    }

    /// The answer's payload, and what is sent after it
    fn asked(&mut self, _event: &str, _args: &[Value]) -> (Value, Vec<Then>) {
        (Value::Null, vec![])
    }

    /// Whether the socket's nth connection is taken
    fn takes(&mut self, _nth: usize) -> bool {
        true
    }
}

enum Then {
    Event(&'static str, Value),
    Cut,
}

/// The program, with nothing of who runs the tests: not their keychain, not
/// their sign-in, not their proxy
fn program() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_sbgate"));
    let system: Vec<_> = ["SYSTEMROOT", "PATH", "COMPUTERNAME", "LLVM_PROFILE_FILE"]
        .into_iter()
        .filter_map(|n| Some((n, std::env::var_os(n)?)))
        .collect();
    c.env_clear()
        .envs(system)
        .env("SBGATE_STORE", "file")
        .env("SBGATE_CONFIG_DIR", "/nowhere/sbgate")
        .env("SB_TEST_FASTER", "20")
        /* What is for this machine goes to it alone: this one leads nowhere */
        .env("HTTP_PROXY", "http://127.0.0.1:9")
        .env("ALL_PROXY", "http://127.0.0.1:9")
        .env("TZ", "UTC")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

struct Stand {
    url: String,
    /// Each request's line and its cookie
    asked: Arc<Mutex<Vec<(String, String)>>>,
}

impl Stand {
    fn new(engine: impl Engine) -> Self {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(vec![]));
        let engine = Arc::new(Mutex::new(engine));
        let log = asked.clone();
        let sockets = Arc::new(Mutex::new(0));
        std::thread::spawn(move || {
            for stream in server.incoming().flatten() {
                let (engine, log, sockets) = (engine.clone(), log.clone(), sockets.clone());
                std::thread::spawn(move || serve(stream, &*engine, &log, &sockets, None));
            }
        });
        Self { url, asked }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = program();
        c.args(["--host", &self.url])
            .args(["--user", "admin", "--stdin"])
            .args(args);
        c
    }

    fn run(&self, args: &[&str], lines: &[&str]) -> Ran {
        self.run_faster("20", args, lines)
    }

    /// Its waits this many times shorter
    fn run_faster(&self, faster: &str, args: &[&str], lines: &[&str]) -> Ran {
        let mut command = self.command(args);
        self.ran(command.env("SB_TEST_FASTER", faster), PASSWORD, lines)
    }

    fn run_as(&self, password: &str, args: &[&str], lines: &[&str]) -> Ran {
        self.ran(&mut self.command(args), password, lines)
    }

    fn ran(&self, command: &mut Command, password: &str, lines: &[&str]) -> Ran {
        ran(command, &format!("{password}\n{}\n", lines.join("\n")))
    }

    fn lines(&self) -> Vec<String> {
        let asked = self.asked.lock().unwrap();
        asked.iter().map(|(line, _)| line.clone()).collect()
    }
}

fn ran(command: &mut Command, input: &str) -> Ran {
    ran_seen(command, input, |_| {})
}

/// `sees` each line it tells beside its answer, as it comes
fn ran_seen(
    command: &mut Command,
    input: &str,
    mut sees: impl FnMut(&str) + Send + 'static,
) -> Ran {
    let mut child = command.spawn().unwrap();
    let told = BufReader::new(child.stderr.take().unwrap());
    let told = std::thread::spawn(move || {
        let mut all = String::new();
        for line in told.lines() {
            let line = line.unwrap();
            sees(&line);
            all += &line;
            all.push('\n');
        }
        all
    });
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    /* One that never ends is ended, and told by its code */
    let id = child.id();
    let (done, waits) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        if waits.recv_timeout(Duration::from_secs(20)) == Err(RecvTimeoutError::Timeout) {
            end(id);
        }
    });
    let o = child.wait_with_output().unwrap();
    drop(done);
    Ran {
        code: o.status.code().unwrap_or(-1),
        out: String::from_utf8(o.stdout).unwrap(),
        err: told.join().unwrap(),
    }
}

#[test]
fn updates_no_build_that_is_not_released() {
    let ran = ran(program().arg("upgrade"), "");
    assert_eq!(ran.code, 1, "{}", ran.err);
    assert!(ran.err.contains("is not a released one"), "{}", ran.err);
}

/// What was asked, held to the contract with the engine: its file, told by
/// SBGATE_CONTRACT. Left out where there is none
impl Drop for Stand {
    fn drop(&mut self) {
        let Ok(file) = std::env::var("SBGATE_CONTRACT") else {
            return;
        };
        if std::thread::panicking() {
            return;
        }
        let file = std::fs::read_to_string(file).unwrap();
        let known: Vec<(&str, &str)> = file
            .lines()
            .filter_map(|l| l.strip_prefix("- `")?.split_once('`')?.0.split_once(' '))
            .collect();
        assert!(known.len() > 70, "not the contract: {}", known.len());
        let fits = |own: &str, asked: &str| {
            let (own, asked): (Vec<_>, Vec<_>) =
                (own.split('/').collect(), asked.split('/').collect());
            own.len() == asked.len()
                && own
                    .iter()
                    .zip(&asked)
                    .all(|(o, a)| match o.split_once('{') {
                        Some((begin, _)) => a.starts_with(begin),
                        None => o == a,
                    })
        };
        /* The rest is as at the engine itself */
        for line in self.lines().iter().filter(|l| *l != "SOCKET") {
            let (method, path) = line.split_once(' ').unwrap_or(("SOCKET", line));
            let path = path.split('?').next().unwrap();
            /* What the numbers are read of */
            assert!(
                path == "/auth/status" || known.iter().any(|(m, p)| *m == method && fits(p, path)),
                "not in the contract: {method} {path}"
            );
        }
    }
}

fn end(id: u32) {
    let id = id.to_string();
    let (program, args) = if cfg!(windows) {
        ("taskkill", vec!["/F", "/PID", &id])
    } else {
        ("kill", vec!["-9", &id])
    };
    let _ = Command::new(program).args(args).status();
}

#[derive(Debug)]
struct Ran {
    code: i32,
    out: String,
    err: String,
}

fn serve(
    stream: TcpStream,
    engine: &Mutex<impl Engine>,
    log: &Mutex<Vec<(String, String)>>,
    sockets: &Mutex<usize>,
    gate: Option<&Gate>,
) {
    let mut head = [0; 2048];
    let read = stream.peek(&mut head).unwrap_or(0);
    let head = String::from_utf8_lossy(&head[..read]);
    if head
        .lines()
        .next()
        .is_some_and(|l| l.contains("/api/socket.io/"))
    {
        if let Some(status) = gate.and_then(|g| g.refuses(&head)) {
            let _ = write!(&stream, "HTTP/1.1 {status}\r\nConnection: close\r\n\r\n");
            return;
        }
        return live(stream, engine, log, sockets);
    }
    let mut reader = BufReader::new(stream);
    let (mut first, mut cookie, mut length) = (String::new(), String::new(), 0);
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
            "cookie" => cookie = value.to_owned(),
            "user-agent" => assert_eq!(value, concat!("sbgate/", env!("CARGO_PKG_VERSION"))),
            "content-length" => length = value.parse().unwrap(),
            /* What is left unread of one may cost the answer */
            "transfer-encoding" => panic!("sent in chunks: {first}"),
            "authorization" => panic!("a token sent to an engine, or the gate: {first}"),
            _ => {}
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    /* A form's is told as it came */
    let body: Value = serde_json::from_slice(&body).unwrap_or_else(|_| match body.len() {
        0 => Value::Null,
        _ => String::from_utf8_lossy(&body).into(),
    });
    let line = first.trim_end_matches(" HTTP/1.1\r\n");
    let line = match gate.map(|g| g.passes(line, &cookie)) {
        None => line.replace("/api", ""),
        Some(Ok(line)) => line,
        Some(Err(answer)) => {
            let _ = reader.into_inner().write_all(answer.as_bytes());
            return;
        }
    };
    log.lock().unwrap().push((line.clone(), cookie.clone()));
    let (status, more, answer) = match line.as_str() {
        "GET /auth/status" => ("200 OK", String::new(), {
            let mut told = engine.lock().unwrap().contract();
            if gate.is_some() {
                told["user"] = json!({ "username": "eve" });
            }
            json!({ "payload": told })
        }),
        "POST /auth/login" if body["password"] == PASSWORD => (
            "200 OK",
            format!("Set-Cookie: {COOKIE}; Path=/api; HttpOnly\r\n"),
            json!({ "payload": { "username": body["username"] } }),
        ),
        "POST /auth/login" => (
            "401 Unauthorized",
            String::new(),
            json!({ "errors": [{ "message": "Wrong user or password" }] }),
        ),
        _ => {
            let (status, answer) = {
                let mut engine = engine.lock().unwrap();
                engine
                    .sent(&line, &body)
                    .unwrap_or_else(|| ("200 OK", json!({ "payload": engine.http(&line) })))
            };
            while engine.lock().unwrap().holds(&line) {
                std::thread::sleep(Duration::from_millis(5));
            }
            (status, String::new(), answer)
        }
    };
    let answer = answer.to_string();
    let _ = write!(
        reader.into_inner(),
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n{more}\r\n{answer}",
        answer.len()
    );
}

fn live(
    stream: TcpStream,
    engine: &Mutex<impl Engine>,
    log: &Mutex<Vec<(String, String)>>,
    sockets: &Mutex<usize>,
) {
    let mut cookie = String::new();
    #[allow(clippy::result_large_err)]
    let heard = |r: &tungstenite::handshake::server::Request, answer| {
        cookie = r.headers()["cookie"].to_str().unwrap().to_owned();
        Ok(answer)
    };
    let mut ws = tungstenite::accept_hdr(stream, heard).unwrap();
    log.lock().unwrap().push(("SOCKET".into(), cookie));
    let nth = {
        let mut n = sockets.lock().unwrap();
        *n += 1;
        *n
    };
    say(
        &mut ws,
        r#"0{"sid":"x","pingInterval":25000,"pingTimeout":20000}"#,
    );
    while let Ok(message) = ws.read() {
        let Ok(text) = message.to_text() else { return };
        if text == "40" {
            if !engine.lock().unwrap().takes(nth) {
                say(&mut ws, r#"44{"message":"Sign in first"}"#);
                return;
            }
            say(&mut ws, "2");
            say(&mut ws, r#"40{"sid":"y"}"#);
        } else if let Some(call) = text.strip_prefix("42") {
            let at = call.find('[').unwrap();
            let args: Vec<Value> = serde_json::from_str(&call[at..]).unwrap();
            let event = args[0].as_str().unwrap();
            log.lock().unwrap().push((event.to_owned(), String::new()));
            let (answer, then) = engine.lock().unwrap().asked(event, &args[1..]);
            let answer = json!([{ "payload": answer }]);
            say(&mut ws, &format!("43{}{answer}", &call[..at]));
            for next in then {
                match next {
                    Then::Event(name, body) => {
                        say(&mut ws, &format!("42{}", json!([name, body])));
                    }
                    /* What was sent is read first */
                    Then::Cut => return std::thread::sleep(Duration::from_millis(50)),
                }
            }
        }
    }
}

fn say(ws: &mut WebSocket<TcpStream>, text: &str) {
    let _ = ws.send(Message::text(text.to_owned()));
}

fn worker(id: &str, name: &str, status: &str) -> Value {
    json!({ "id": id, "displayName": name, "status": status, "startTime": "2026-12-27T10:00:00Z" })
}

fn some() -> Value {
    json!([
        worker("a1", "router", "started"),
        worker("b2", "lab sender", "needs-init"),
    ])
}

/// Two workers, and one asked about told in each of these states in turn
struct Plain {
    states: Vec<&'static str>,
}

impl Engine for Plain {
    fn http(&mut self, line: &str) -> Value {
        match line {
            "GET /workers" => some(),
            "GET /worker@a1" | "GET /worker@b2" => {
                let state = if self.states.len() > 1 {
                    self.states.remove(0)
                } else {
                    self.states[0]
                };
                let id = line.split('@').nth(1).unwrap();
                let mut w = worker(id, "router", state);
                w["components"] = json!({ "in": { "status": "started" } });
                w
            }
            /* As it was before: its packages are not installed yet */
            _ => json!({ "id": "a1", "status": "needs-init" }),
        }
    }

    fn asked(&mut self, event: &str, _: &[Value]) -> (Value, Vec<Then>) {
        match event {
            "workers/listen" => (some(), vec![]),
            "worker/listen-dashboards" => (
                json!({ "live": true, "dashboards": [{ "title": "Bridge", "widgets": [{ "path": "x", "title": "Link" }] }],
                        "data": { "x": { "kind": "value", "value": { "status": "ok", "text": "Up" } } } }),
                vec![],
            ),
            _ => (Value::Null, vec![]),
        }
    }
}

fn plain(states: &[&'static str]) -> Stand {
    Stand::new(Plain {
        states: states.to_vec(),
    })
}

#[test]
fn signs_in_and_out() {
    let stand = plain(&["started"]);
    let ran = stand.run(&[], &["workers list", "exit", "worker show router"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(
        ran.err.contains("as admin. Workers: 2, running: 1"),
        "{ran:?}"
    );
    assert!(ran.out.contains("b2  needs-init  lab sender"), "{ran:?}");
    assert!(!format!("{ran:?}").contains(PASSWORD));
    let asked = stand.asked.lock().unwrap().clone();
    assert_eq!(asked[0], ("GET /auth/status".into(), String::new()));
    assert_eq!(asked[1], ("POST /auth/login".into(), String::new()));
    assert_eq!(asked[2], ("SOCKET".into(), COOKIE.into()));
    let last = asked.last().unwrap();
    assert_eq!(*last, ("POST /auth/logout".into(), COOKIE.into()));
}

#[test]
fn goes_no_further_with_a_wrong_password() {
    let stand = plain(&["started"]);
    let ran = stand.run_as("another", &[], &["workers list"]);
    assert_eq!(ran.code, 4, "{ran:?}");
    assert!(ran.err.contains("Wrong user or password"));
    assert_eq!(stand.lines(), ["GET /auth/status", "POST /auth/login"]);
}

/// Tells the oldest contract it keeps, another one after its connection was cut
struct Later {
    keeps: [u64; 2],
    looks: usize,
}

impl Engine for Later {
    fn contract(&mut self) -> Value {
        let keeps = self.keeps[self.looks.min(1)];
        self.looks += 1;
        json!({ "initialized": true, "contract": 9, "contractOldest": keeps })
    }

    fn takes(&mut self, nth: usize) -> bool {
        nth < 3
    }

    fn asked(&mut self, event: &str, _: &[Value]) -> (Value, Vec<Then>) {
        match event {
            "workers/listen" => (some(), vec![]),
            "worker/listen-logs" => (json!([]), vec![Then::Cut]),
            _ => (json!([]), vec![]),
        }
    }
}

#[test]
fn asks_no_password_for_an_engine_it_does_not_know() {
    let stand = Stand::new(Later {
        keeps: [3, 3],
        looks: 0,
    });
    let ran = stand.run(&[], &["workers list"]);
    assert!(
        ran.code == 1 && ran.err.contains("`sbgate upgrade` installs a newer one"),
        "{ran:?}"
    );
    assert_eq!(stand.lines(), ["GET /auth/status"]);
    /* A newer one that keeps what sbgate knows */
    let stand = Stand::new(Later {
        keeps: [2, 2],
        looks: 0,
    });
    assert_eq!(stand.run(&[], &["workers list"]).code, 0);
}

/// As after a switch of its version: looked at before the next command
#[test]
fn leaves_an_engine_that_came_back_too_new() {
    let stand = Stand::new(Later {
        keeps: [2, 3],
        looks: 0,
    });
    let ran = stand.run(&[], &["worker log live router", "workers list"]);
    assert!(
        ran.code == 1 && ran.err.contains("`sbgate upgrade` installs a newer one"),
        "{ran:?}"
    );
    assert!(!ran.out.contains("router"), "{ran:?}");
    assert_eq!(stand.lines().last().unwrap(), "POST /auth/logout");
}

/// A token is Console's: it is not told again where it was typed
#[test]
fn takes_no_access_token() {
    let token = "sbpat_MadeUpForTests000000000000000000000000000000";
    let o = program().arg(token).output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(2));
    assert!(
        err.contains("Revoke that one") && !err.contains(token),
        "{err}"
    );
}

#[test]
fn connects_to_this_machine_alone() {
    let o = program()
        .args(["--host", "lab-1.example:5001"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("own machine alone"));
}

#[test]
fn shows_and_helps() {
    let stand = plain(&["started"]);
    let lines = [
        "help",
        "help worker log show",
        "help worker restart",
        "worker show router",
        "worker dashboard show router",
    ];
    let ran = stand.run(&[], &lines);
    assert_eq!(ran.code, 0, "{ran:?}");
    for told in [
        "workers       list | live | template | create | start | stop | ",
        "--since <time>",
        "  in: started",
        "  worker restart <worker> [options]\n",
        "● Up",
    ] {
        assert!(ran.out.contains(told), "{told}: {ran:?}");
    }
}

#[test]
fn goes_on_after_a_wrong_line() {
    let stand = plain(&["started"]);
    let token = "sbpat_MadeUpForTests000000000000000000000000000000";
    let lines = [
        "worker restrat x",
        "worker show nope",
        "worker show \"rou",
        &format!("worker show {token}"),
        "workers list",
    ];
    let ran = stand.run(&[], &lines);
    assert_eq!(ran.code, 2, "the worst of them: {ran:?}");
    assert!(ran.err.contains("'restart'"), "{ran:?}");
    assert!(ran.err.contains("No worker \"nope\""), "{ran:?}");
    assert!(ran.err.contains("quote is not closed"), "{ran:?}");
    assert!(ran.err.contains("No access token is typed here"), "{ran:?}");
    assert!(!format!("{ran:?}").contains(token));
    assert!(ran.out.contains("router"), "{ran:?}");
}

#[test]
fn waits_for_one_whose_packages_are_installed_first() {
    let stand = plain(&["initializing", "stopped", "starting", "started"]);
    let ran = stand.run(&[], &["worker start \"lab sender\""]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert_eq!(ran.out, "lab sender: started\n");
    let starts = stand
        .lines()
        .iter()
        .filter(|l| l.contains("/start"))
        .count();
    assert_eq!(starts, 1);
}

#[test]
fn restarts_by_a_stop_and_then_a_start() {
    let stand = plain(&["stopping", "stopped", "starting", "started"]);
    let ran = stand.run(&["--json"], &["worker restart router"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    let asked = stand.lines();
    let changes: Vec<_> = asked
        .iter()
        .filter(|l| l.ends_with("/stop") || l.ends_with("/start"))
        .collect();
    assert_eq!(changes, ["GET /worker@a1/stop", "GET /worker@a1/start"]);
}

/// Its log, cut in the middle; then not taken any more
struct Logs {
    listened: usize,
}

fn record(seq: u32, level: &str, message: &str) -> Value {
    json!({ "workerId": "a1", "seq": seq, "level": level, "message": message,
            "timestamp": format!("2026-12-27T10:00:{seq:02}.000Z") })
}

/// As the store gives it: an id, and no number
fn stored(seq: u32, level: &str, message: &str) -> Value {
    let mut r = record(seq, level, message);
    r.as_object_mut().unwrap().remove("seq");
    r["id"] = json!(format!("id-{seq}"));
    r
}

impl Engine for Logs {
    fn takes(&mut self, nth: usize) -> bool {
        nth < 3
    }

    fn asked(&mut self, event: &str, args: &[Value]) -> (Value, Vec<Then>) {
        let other = json!({ "workerId": "z9", "level": "error", "message": "another's" });
        match (event, self.listened) {
            ("workers/listen", _) => (some(), vec![]),
            /* The newest first, as it was asked */
            ("worker/query-logs", 0) => {
                assert_eq!(args[1]["order"], "desc");
                assert_eq!(args[1]["level"], "warn");
                (
                    json!([stored(2, "error", "two"), stored(1, "warn", "one")]),
                    vec![],
                )
            }
            ("worker/query-logs", _) => {
                let five = stored(5, "warn", "five");
                /* A page at a time, from the last one shown */
                let page = match args[1]["start"].as_str().unwrap() {
                    "2026-12-27T10:00:04.000Z" => json!([stored(4, "warn", "four"), five]),
                    "2026-12-27T10:00:05.000Z" => json!([five]),
                    other => panic!("{other}"),
                };
                (page, vec![])
            }
            ("worker/listen-logs", 0) => {
                self.listened = 1;
                let had = json!([record(3, "warn", "three"), record(2, "error", "two")]);
                let then = vec![
                    Then::Event("worker/log", record(3, "warn", "three")),
                    Then::Event("worker/log", record(4, "info", "too mild")),
                    Then::Event("worker/log", other),
                    Then::Event("worker/log", record(4, "warn", "four")),
                    Then::Event("worker/log", record(4, "warn", "four")),
                    Then::Cut,
                ];
                (had, then)
            }
            ("worker/listen-logs", _) => {
                let had = json!([record(6, "warn", "six"), record(5, "warn", "five")]);
                let then = vec![
                    Then::Event("worker/log", record(7, "fatal", "seven")),
                    Then::Cut,
                ];
                (had, then)
            }
            _ => (Value::Null, vec![]),
        }
    }
}

#[test]
fn follows_a_log_over_a_lost_connection() {
    let stand = Stand::new(Logs { listened: 0 });
    let ran = stand.run(&[], &["worker log live router --level warn"]);
    let said: Vec<_> = ran
        .out
        .lines()
        .map(|l| l.split_whitespace().last().unwrap())
        .collect();
    /* Two alike of one moment are two; those told twice are one */
    assert_eq!(
        said,
        [
            "one", "two", "three", "four", "four", "five", "six", "seven"
        ],
        "{ran:?}"
    );
    assert!(
        ran.err
            .contains("Connection lost (the other side closed it), trying again"),
        "{ran:?}"
    );
    assert!(ran.err.contains("Connected again"), "{ran:?}");
    assert!(
        ran.err.contains("The sign-in is over: Sign in first"),
        "{ran:?}"
    );
}

/// Nothing in the store since then; what the socket has at once is older
struct Quiet;

impl Engine for Quiet {
    fn takes(&mut self, nth: usize) -> bool {
        nth == 1
    }

    fn asked(&mut self, event: &str, _: &[Value]) -> (Value, Vec<Then>) {
        let mut later = record(9, "info", "new");
        later["timestamp"] = json!("2999-01-01T03:00:00.000+03:00");
        match event {
            "workers/listen" => (some(), vec![]),
            "worker/listen-logs" => (
                json!([record(2, "info", "old"), record(1, "info", "older")]),
                vec![Then::Event("worker/log", later), Then::Cut],
            ),
            "worker/query-logs" => (json!([]), vec![]),
            _ => (Value::Null, vec![]),
        }
    }
}

#[test]
fn follows_from_the_time_told_alone() {
    let stand = Stand::new(Quiet);
    let ran = stand.run(&[], &["worker log live router --since 1s"]);
    assert_eq!(ran.out, "2999-01-01 00:00:00 INFO  new\n", "{ran:?}");
    /* Beside a command line alone is there one to end */
    let ran = Stand::new(Quiet).run(&[], &["live off"]);
    assert!(
        ran.code == 0 && ran.err.contains("No log is live"),
        "{ran:?}"
    );
}

#[test]
fn writes_an_answer_to_a_file() {
    let (json, log) = (File::new("a.JSON", "old"), File::new("a b.log", "old\n"));
    let read = |f: &File| std::fs::read_to_string(&f.0).unwrap();
    let to = |line: &str, f: &File| format!("{line} \"{}\"", f.0.display());
    let run = |options: &[&str], line: &str| Stand::new(Quiet).run(options, &[line]);

    /* What is there is not lost unasked, nor for what fails or changes something */
    let ran = run(&[], &to("workers list >", &json));
    assert!(
        ran.code == 2 && ran.err.contains("is there already"),
        "{ran:?}"
    );
    for (line, why) in [
        ("worker show nope >", "nope"),
        ("worker stop router >", "Nothing was done"),
        ("workers list a b --nope >", "--nope"),
        ("system live >", "`system show` is"),
    ] {
        let ran = run(&["--yes"], &to(line, &json));
        assert!(ran.code != 0 && ran.err.contains(why), "{line}: {ran:?}");
    }
    assert_eq!(read(&json), "old");

    let ran = run(&["--yes"], &to("workers list >", &json));
    assert!(ran.code == 0 && ran.out.is_empty(), "{ran:?}");
    assert!(ran.err.contains("lines written"), "{ran:?}");
    let told: Value = serde_json::from_str(&read(&json)).unwrap();
    assert_eq!(told[0]["displayName"], "router");

    let ran = run(&[], &to("workers list >>", &log));
    assert!(ran.code == 0 && ran.out.is_empty(), "{ran:?}");
    let told = read(&log);
    assert!(
        told.starts_with("old\nID ") && told.contains("router"),
        "{told}"
    );
    /* As it comes */
    let ran = run(&["--yes"], &to("worker log live router --since 1s >", &log));
    assert!(
        ran.out.is_empty() && ran.err.contains("1 line written"),
        "{ran:?}"
    );
    assert_eq!(read(&log), "2999-01-01 00:00:00 INFO  new\n");
}

/// The store in UTC and with no colours, the socket in a zone and with them
struct TwoForms;

impl Engine for TwoForms {
    fn takes(&mut self, nth: usize) -> bool {
        nth == 1
    }

    fn asked(&mut self, event: &str, _: &[Value]) -> (Value, Vec<Then>) {
        let mut same = record(1, "info", "\u{1b}[32mone\u{1b}[0m");
        same["timestamp"] = json!("2026-12-27T13:00:01.000+03:00");
        match event {
            "workers/listen" => (some(), vec![]),
            "worker/query-logs" => (json!([stored(1, "info", "one")]), vec![]),
            "worker/listen-logs" => (json!([same]), vec![Then::Cut]),
            _ => (Value::Null, vec![]),
        }
    }
}

#[test]
fn knows_a_record_in_either_form() {
    let stand = Stand::new(TwoForms);
    let ran = stand.run(&[], &["worker log live router"]);
    assert_eq!(ran.out, "2026-12-27 10:00:01 INFO  one\n", "{ran:?}");
}

/// Nothing it writes to a program has a color
#[test]
fn colors_no_answer_to_a_program() {
    let stand = Stand::new(Quiet);
    let ran = stand.run(
        &[],
        &[
            "workers list",
            "help",
            "help worker log show",
            "log -h",
            "nothing",
        ],
    );
    assert!(ran.out.contains("started") && ran.err.contains("'nothing'"));
    assert!(
        !format!("{}{}", ran.out, ran.err).contains('\u{1b}'),
        "{ran:?}"
    );
}

/// States told as they change, before a command is typed
struct Changing;

impl Engine for Changing {
    fn asked(&mut self, event: &str, _: &[Value]) -> (Value, Vec<Then>) {
        let change = |path: &str, status: &str| {
            let body = json!({ "id": "a1", "path": path, "status": status, "statusMessage": "" });
            Then::Event("workers/status-change", body)
        };
        let asks = |n: u64| {
            let body = json!({ "id": "a1", "status": "stopped", "networkRequests": n });
            Then::Event("workers/update", body)
        };
        match event {
            "workers/listen" => (
                some(),
                vec![
                    change("/in", "stopped"),
                    change("/", "stopping"),
                    change("/", "unhealthy"),
                    change("/", "stopping"),
                    change("/", "stopped"),
                    asks(1),
                    asks(1),
                    asks(0),
                    Then::Event("workers/remove", json!("b2")),
                    Then::Event(
                        "workers/create",
                        worker("c3", "new\u{1b}[2J one", "stopped"),
                    ),
                ],
            ),
            /* Long enough for all of it to come */
            "worker/query-logs" => {
                std::thread::sleep(Duration::from_millis(300));
                (json!([]), vec![])
            }
            _ => (Value::Null, vec![]),
        }
    }
}

#[test]
fn tells_what_changes() {
    let stand = Stand::new(Changing);
    let ran = stand.run(&[], &["worker log show router", "workers list"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    let told: Vec<_> = ran
        .err
        .lines()
        .filter(|l| l.starts_with(|c: char| c.is_ascii_digit()))
        .filter_map(|l| l.split_once(' ').map(|(_, said)| said))
        .collect();
    assert_eq!(
        told,
        [
            "router: stopping",
            "router: stopped",
            "router: waits for approval of 1 network connection",
            "lab sender: removed",
            "new one: a new worker"
        ],
        "{ran:?}"
    );
    assert!(
        !ran.out.contains("lab sender") && ran.out.contains("new one"),
        "{ran:?}"
    );
    assert!(!format!("{}{}", ran.out, ran.err).contains('\u{1b}'));
}

/// Ids as an engine gives them
struct Alike;

impl Alike {
    fn all() -> Value {
        json!([
            worker("3f9a01bc22de", "router", "stopped"),
            worker("3f9b77aa0011", "archive", "stopped"),
            worker("c0de00112233", "sender", "stopped"),
        ])
    }
}

impl Engine for Alike {
    fn http(&mut self, line: &str) -> Value {
        match line {
            "GET /workers" => Self::all(),
            _ => worker("c0de00112233", "sender", "started"),
        }
    }

    fn asked(&mut self, event: &str, _: &[Value]) -> (Value, Vec<Then>) {
        match event {
            "workers/listen" => (Self::all(), vec![]),
            _ => (Value::Null, vec![]),
        }
    }
}

/// Workers that do all sorts, and what each uses
fn crowd() -> Value {
    let mut all = json!([
        worker("3f9a01bc22de", "hl7-router", "started"),
        worker(
            "9b08aae2b2f6",
            "A listener of the monitors of all wards",
            "started"
        ),
        worker("c41d77aa0912", "lab sender", "unhealthy"),
        worker("d5e0f1a2b3c4", "archive", "stopped"),
    ]);
    all[0]["glance"] = json!({ "text": "12 beds" });
    all[0]["updateAvailable"] = json!(true);
    all[2]["statusMessage"] = json!("Port 2575 is in use by another program");
    all[2]["glance"] = json!({ "text": "0 sent" });
    for w in all.as_array_mut().unwrap() {
        w["version"] = json!("1.4.0");
        w["appUri"] = json!("@acme/hl7:Router");
    }
    all
}

fn used_by_crowd() -> Value {
    json!({ "workers": [
        { "id": "3f9a01bc22de", "cpu": 2.14, "memory": 155_189_248 },
        { "id": "9b08aae2b2f6", "cpu": 12.5, "memory": 52_428_800 },
        { "id": "d5e0f1a2b3c4", "cpu": 0, "memory": 0 }] })
}

/// None: this user may not see what is used
struct Crowd(Option<Value>);

impl Engine for Crowd {
    fn sent(&mut self, line: &str, _: &Value) -> Option<(&'static str, Value)> {
        if line == "GET /workers" {
            /* It does another thing by now */
            let mut now = crowd();
            now[0]["glance"] = json!({ "text": "13 beds" });
            return Some(("200 OK", json!({ "payload": now })));
        }
        let asked = line.starts_with("GET /settings/resources?since=");
        let refused = (
            "403 Forbidden",
            json!({ "errors": [{ "message": "No permission" }] }),
        );
        asked.then(|| self.0.clone().map_or(refused, |used| ("200 OK", used)))
    }

    fn asked(&mut self, event: &str, _: &[Value]) -> (Value, Vec<Then>) {
        match event {
            "workers/listen" => (crowd(), vec![]),
            _ => (Value::Null, vec![]),
        }
    }
}

#[test]
fn lists_the_workers_with_what_they_use() {
    let stand = Stand::new(Crowd(Some(used_by_crowd())));
    let ran = stand.run(&[], &["workers list --sort memory"]);
    let rows: Vec<Vec<&str>> = ran
        .out
        .lines()
        .map(|l| {
            l.split("  ")
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .collect()
        })
        .collect();
    let head = [
        "ID", "STATE", "NAME", "CPU", "MEMORY", "UP", "VERSION", "APP", "NOW",
    ];
    assert_eq!(rows[0], head, "{ran:?}");
    let but_up = |row: &[&str]| [&row[..5], &row[6..]].concat().join("|");
    assert_eq!(
        but_up(&rows[1]),
        "3f9a01bc22de|started|hl7-router|2.1%|148 MB|1.4.0 ↑|@acme/hl7:Router|13 beds"
    );
    assert_eq!(rows[2][3], "12.5%", "{ran:?}");
    /* What is wrong goes before what it does, and a stopped one uses nothing */
    assert_eq!(rows[3][0], "d5e0f1a2b3c4", "{ran:?}");
    assert_eq!(rows[3][3..], ["1.4.0", "@acme/hl7:Router"], "{ran:?}");
    assert_eq!(
        rows[4].last(),
        Some(&"Port 2575 is in use by another program")
    );

    /* The engine's own answer, for which nothing more is asked */
    let ran = stand.run(&["--json"], &["workers list"]);
    let told: Value = serde_json::from_str(&ran.out).unwrap();
    assert_eq!(told[0]["glance"]["text"], "13 beds");
    assert_eq!(told[1]["displayName"], crowd()[1]["displayName"]);
    assert_eq!(told.as_array().unwrap().len(), 4);
    let asked = stand.lines();
    let asked = asked.iter().filter(|l| l.contains("/resources"));
    assert_eq!(asked.count(), 1);
}

#[test]
fn lists_the_workers_though_what_they_use_is_not_told() {
    let stand = Stand::new(Crowd(None));
    let ran = stand.run(&[], &["workers list"]);
    assert!(ran.code == 0 && ran.out.contains("hl7-router"), "{ran:?}");
    assert!(
        !ran.out.contains("CPU") && !ran.err.contains("use is"),
        "{ran:?}"
    );
    let ran = stand.run(&[], &["workers list --sort cpu"]);
    assert!(ran.code == 0 && ran.out.contains("hl7-router"), "{ran:?}");
    assert!(ran.err.contains("What they use is not told"), "{ran:?}");
}

#[test]
fn lists_those_one_looks_for() {
    let stand = Stand::new(Alike);
    let ran = stand.run(&[], &["workers list rout", "workers list --state started"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(
        ran.out.contains("router") && !ran.out.contains("archive"),
        "{ran:?}"
    );
    assert!(ran.err.contains("1 of 3 workers"), "{ran:?}");
    assert!(ran.err.contains("None of 3 workers fits"), "{ran:?}");
}

#[test]
fn takes_the_beginning_of_an_id_and_never_one_of_several() {
    let stand = Stand::new(Alike);
    let ran = stand.run(
        &[],
        &[
            "worker start c0d",
            "worker start 3f9",
            "worker start c0",
            "worker start arch",
        ],
    );
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(ran.out.contains("sender: started"), "{ran:?}");
    assert!(ran.err.contains("2 workers have an id"), "{ran:?}");
    assert!(ran.err.contains("3f9b77aa0011  archive"), "{ran:?}");
    assert!(ran.err.contains("No worker \"c0\""), "{ran:?}");
    assert!(ran.err.contains("Did you mean archive?"), "{ran:?}");
    let started = stand.lines();
    let started: Vec<_> = started.iter().filter(|l| l.contains("/start")).collect();
    assert_eq!(started, ["GET /worker@c0de00112233/start"]);
}

type Bodies = Arc<Mutex<Vec<(String, Value)>>>;

/// Its configurations and packages; each body sent to it
#[derive(Default)]
struct Managed {
    bodies: Bodies,
    jobs: usize,
    /// What it tells of the rows its worker added
    rows: Value,
}

fn job(state: &str) -> Value {
    json!({ "id": "j1", "name": "@acme/hl7", "state": state, "items": [
        { "name": "@acme/hl7", "version": "2.1.0", "state": state }] })
}

impl Engine for Managed {
    fn http(&mut self, line: &str) -> Value {
        match line {
            "GET /workers" => some(),
            "GET /settings/extensions" => json!([
                { "name": "@acme/hl7", "versions": [{ "version": "2.0.0" }], "workers": [],
                  "usedBy": [{ "id": "a1", "name": "router" }] },
                { "name": "@syncbridge/builtins", "own": true, "versions": [{ "version": "2.6.1" }], "workers": [],
                  "usedBy": [] }
            ]),
            "GET /settings/extensions/updates" => json!([
                { "name": "@acme/hl7", "installed": "2.0.0", "version": "2.1.0", "newerMajor": "3.0.0" }
            ]),
            l if l.starts_with("GET /worker@a1") => {
                let mut w = worker("a1", "router", "started");
                w["restartPending"] = json!(true);
                w
            }
            _ => Value::Null,
        }
    }

    fn sent(&mut self, line: &str, body: &Value) -> Option<(&'static str, Value)> {
        if !line.starts_with("GET") && !line.starts_with("POST /auth") {
            self.bodies
                .lock()
                .unwrap()
                .push((line.to_owned(), body.clone()));
        }
        let plan = json!([{ "name": "@acme/hl7", "version": "2.1.0", "size": 2048 }]);
        Some(match line {
            "PUT /worker@a1/profile?revision=r.1&workerRows=5"
            | "PUT /worker@a1/profile?revision=r.1" => {
                let mut saved = body.clone();
                saved["settings"]["autostart"] = json!(false);
                let errors =
                    json!([{ "message": "port: is required", "location": "components/in" }]);
                ("200 OK", json!({ "payload": saved, "errors": errors }))
            }
            l if l.starts_with("PUT /worker@a1/profile") => (
                "409 Conflict",
                json!({ "errors": [{ "message": "Changed by another", "code": "PROFILE_CHANGED" }] }),
            ),
            "GET /settings/extensions/auto-update" => (
                "200 OK",
                json!({ "available": [{ "name": "@acme/hl7", "version": "2.1.0" }] }),
            ),
            l if l.ends_with("/plan") => ("200 OK", json!({ "payload": plan })),
            "POST /settings/extensions/registry"
            | "POST /settings/extensions/registry/update-all" => {
                ("202 Accepted", job("downloading"))
            }
            "GET /settings/extensions/registry/j1" => {
                self.jobs += 1;
                ("200 OK", job("installed"))
            }
            _ => return None,
        })
    }

    fn asked(&mut self, event: &str, _: &[Value]) -> (Value, Vec<Then>) {
        let answer = match event {
            "workers/listen" => some(),
            "worker/listen" => json!({
                "id": "a1", "status": "started", "revision": "r.1",
                "workerRows": self.rows,
                "profile": { "id": "a1", "appUri": "@acme/hl7:Router",
                             "settings": { "autostart": false }, "components": {} },
            }),
            _ => Value::Null,
        };
        (answer, vec![])
    }
}

fn managed() -> (Stand, Bodies) {
    managed_with(json!({ "seq": 5, "rows": [] }))
}

fn managed_with(rows: Value) -> (Stand, Bodies) {
    let engine = Managed {
        rows,
        ..Managed::default()
    };
    let bodies = engine.bodies.clone();
    (Stand::new(engine), bodies)
}

#[test]
fn reads_a_configuration_and_puts_it_back_changed() {
    let (stand, bodies) = managed();
    let dir = std::env::temp_dir().join(format!("sbgate profile {}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("hl7.json");
    let told = format!("\"{}\"", file.display());
    let show = format!("worker profile show router --save {told}");
    let set = format!("worker profile set router {told}");

    let ran = stand.run(&[], &["worker profile show router", &show]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(ran.out.contains("\"revision\": \"r.1\""), "{ran:?}");
    assert!(
        ran.out.contains("router: configuration written to"),
        "{ran:?}"
    );
    let listened = |event: &str| stand.lines().iter().filter(|l| *l == event).count();
    assert_eq!(
        (listened("worker/listen"), listened("worker/unlisten")),
        (2, 2)
    );

    /* There already: not written over with no one to ask */
    let ran = stand.run(&[], &[&show]);
    assert!(
        ran.code == 2 && ran.err.contains("Write over it?"),
        "{ran:?}"
    );

    let mut whole: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    whole["profile"]["displayName"] = json!("router 2");
    whole["profile"]["settings"]["autostart"] = json!(true);
    std::fs::write(&file, whole.to_string()).unwrap();
    let ran = stand.run(&[], &[&set]);
    assert_eq!(ran.code, 0, "{ran:?}");
    let sent = bodies.lock().unwrap().last().cloned().unwrap();
    assert!(sent.0.ends_with("&workerRows=5"), "{}", sent.0);
    assert_eq!(sent.1, whole["profile"]);
    assert!(ran.out.contains("router: configuration changed"), "{ran:?}");
    assert!(ran.out.contains("waits for a restart"), "{ran:?}");
    assert!(
        ran.err.contains("port: is required (/components/in)"),
        "{ran:?}"
    );
    assert!(
        ran.err.contains("with a configuration: settings.autostart"),
        "{ran:?}"
    );

    /* Of before it was told: what the worker added since would be lost */
    let before = bodies.lock().unwrap().len();
    let rows = whole.as_object_mut().unwrap().remove("workerRows").unwrap();
    assert_eq!(rows, 5);
    std::fs::write(&file, whole.to_string()).unwrap();
    let ran = stand.run(&[], &[&set]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(ran.err.contains("rows its worker added"), "{ran:?}");
    assert_eq!(bodies.lock().unwrap().len(), before);

    whole["workerRows"] = rows;
    whole["revision"] = json!("r.0");
    std::fs::write(&file, whole.to_string()).unwrap();
    let ran = stand.run(&[], &[&set]);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(
        ran.err
            .contains("read it again with `worker profile show router`"),
        "{ran:?}"
    );
}

/// To an engine that tells no rows, and to one whose worker added none
#[test]
fn puts_back_a_configuration_with_no_rows_told() {
    let file = std::env::temp_dir().join(format!("sbgate rows {}", std::process::id()));
    let whole = json!({ "revision": "r.1", "profile": { "appUri": "@acme/hl7:Router" } });
    std::fs::write(&file, whole.to_string()).unwrap();
    let set = format!("worker profile set router \"{}\"", file.display());
    for rows in [Value::Null, json!({ "seq": 0, "rows": [] })] {
        let (stand, bodies) = managed_with(rows);
        let ran = stand.run(&[], &[&set]);
        assert!(ran.out.contains("configuration changed"), "{ran:?}");
        let sent = bodies.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "PUT /worker@a1/profile?revision=r.1");
    }
    std::fs::remove_file(&file).unwrap();
}

/// It knows of no updates, and does not say why
struct Unpaired;

impl Engine for Unpaired {
    fn sent(&mut self, line: &str, _: &Value) -> Option<(&'static str, Value)> {
        let answer = match line {
            "GET /console" => json!({ "state": "stopped", "paired": false }),
            "GET /settings/extensions" => json!({ "payload": [
                { "name": "@acme/hl7", "versions": [{ "version": "2.0.0" }], "workers": [] }
            ] }),
            "GET /settings/extensions/updates" => json!({ "payload": [] }),
            "GET /settings/extensions/auto-update" => json!({ "available": [] }),
            "POST /settings/extensions/registry" => {
                json!({ "id": "j1", "state": "installed", "items": [] })
            }
            _ => return None,
        };
        Some(("200 OK", answer))
    }
}

#[test]
fn says_when_updates_are_not_known() {
    let stand = Stand::new(Unpaired);
    let ran = stand.run(&[], &["package list", "package update @acme/hl7"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(
        !ran.out.contains("UPDATE") && !ran.out.contains("No updates"),
        "{ran:?}"
    );
    assert!(ran.err.contains("not paired with it"), "{ran:?}");
    /* There already: nothing was brought */
    let ran = stand.run(&[], &["package install @acme/hl7"]);
    assert!(
        ran.code == 0 && ran.out.contains("there already"),
        "{ran:?}"
    );
}

#[test]
fn lists_and_changes_packages() {
    let (stand, bodies) = managed();
    let ran = stand.run(&[], &["package list"]);
    let rows: Vec<Vec<&str>> = ran
        .out
        .lines()
        .map(|l| l.split_whitespace().collect())
        .collect();
    assert_eq!(
        rows[0],
        ["PACKAGE", "VERSION", "UPDATE", "KIND", "USED", "BY"]
    );
    assert_eq!(rows[1], ["@acme/hl7", "2.0.0", "↑", "2.1.0", "1", "worker"]);
    assert!(ran.err.contains("2 packages, 1 has an update"), "{ran:?}");
    assert_eq!(rows[2][..3], ["@syncbridge/builtins", "2.6.1", "own"]);

    let last = || bodies.lock().unwrap().last().cloned().unwrap();
    let ran = stand.run(&[], &["package install @acme/hl7@^2"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(ran.out.contains("@acme/hl7@2.1.0: installed"), "{ran:?}");
    let install = "POST /settings/extensions/registry";
    let body = json!({ "name": "@acme/hl7", "range": "^2" });
    assert_eq!(last(), (install.into(), body));

    let ran = stand.run(&[], &["package update @acme/hl7"]);
    assert!(
        ran.err.contains("package install @acme/hl7@3.0.0"),
        "{ran:?}"
    );
    let body = json!({ "name": "@acme/hl7", "range": "2.1.0" });
    assert_eq!(last(), (install.into(), body));

    let ran = stand.run(&[], &["package update --all --plan"]);
    assert!(ran.out.contains("2 KB"), "{ran:?}");
    assert_eq!(last().0, format!("{install}/update-all/plan"));
    stand.run(&[], &["package update --all"]);
    assert_eq!(last(), (format!("{install}/update-all"), json!({})));

    let ran = stand.run(&[], &["package update --all --majors"]);
    assert!(!ran.err.contains("3.0.0"), "{ran:?}");
    let all = format!("{install}/update-all");
    assert_eq!(last(), (all, json!({ "majors": true })));
    let ran = stand.run(&[], &["package update @acme/hl7 --majors"]);
    assert_eq!(ran.code, 2, "{ran:?}");
    let ran = stand.run(&[], &["package show Router"]);
    assert!(
        ran.code == 1 && ran.err.contains("`package contents Router` finds it"),
        "{ran:?}"
    );
    let ran = stand.run(&[], &["package list ROUTER"]);
    assert!(ran.out.contains("@acme/hl7"), "{ran:?}");
    assert!(
        !ran.out.contains("builtins") && ran.err.contains("1 of 2 packages"),
        "{ran:?}"
    );

    let ran = stand.run(&[], &["package update @syncbridge/builtins"]);
    assert_eq!((ran.code, ran.out.as_str()), (0, "No updates\n"), "{ran:?}");
    let ran = stand.run(&[], &["package update @acme/no", "package update"]);
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(
        ran.err.contains("No package \"@acme/no\" is installed"),
        "{ran:?}"
    );

    let remove = "package remove @acme/hl7 --version 2.0.0";
    let ran = stand.run(&[], &[remove, "package remove @acme/hl7@2.0.0"]);
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(
        !last().0.ends_with("/remove"),
        "asked first, and no one is there"
    );
    let ran = stand.run(&["--yes"], &[remove]);
    assert_eq!(ran.code, 0, "{ran:?}");
    let body = json!({ "name": "@acme/hl7", "versions": ["2.0.0"] });
    assert_eq!(last(), ("POST /settings/extensions/remove".into(), body));
}

/// Its workers, its values and its versions, changed as they are told to be
struct Kept {
    bodies: Bodies,
    state: &'static str,
    linked: bool,
    /// The switch's end: what each look at it finds
    after: Vec<Option<&'static str>>,
    switching: bool,
    stages: Vec<&'static str>,
}

impl Kept {
    fn status(&self, running: &str) -> Value {
        let mut state = json!({ "current": running, "previous": "1.42.0", "bad": [], "history": [
            { "to": running, "event": "auto-rollback", "reason": "it did not start" }] });
        if running == "1.44.0" {
            state["trial"] = json!({ "version": "1.44.0" });
        }
        json!({
            "running": running, "factoryVersion": "1.43.0", "state": state, "keepsWorkers": false,
            "versions": [
                { "version": "1.44.0", "createdAt": "2026-12-20T10:00:00Z", "keepsWorkers": true },
                { "version": "1.42.0", "createdAt": "2026-12-01T10:00:00Z", "keepsWorkers": false },
            ],
        })
    }
}

impl Engine for Kept {
    fn sent(&mut self, line: &str, body: &Value) -> Option<(&'static str, Value)> {
        if !line.starts_with("GET") && !line.starts_with("POST /auth") {
            let sent = (line.to_owned(), body.clone());
            self.bodies.lock().unwrap().push(sent);
        }
        let users = json!([{ "id": "a1", "name": "router" }]);
        let values = json!({
            "state": self.state,
            "variables": [
                { "name": "LAB_ADDRESS", "value": "10.0.0.4", "scope": "host", "usedBy": users,
                  "updatedAt": "2026-12-20T10:00:00Z" },
                { "name": "SITE", "value": "north", "scope": "workspace", "usedBy": [] },
            ],
            "secrets": [{ "name": "LAB_PASSWORD", "scope": "host", "usedBy": users }],
        });
        let ok = |answer| Some(("200 OK", answer));
        match line {
            "POST /workers" => ok(json!({
                "payload": worker("n9", "copy", "needs-config"),
                "errors": [{ "message": "port: is required", "location": "components/in" }],
            })),
            "DELETE /worker@b2" => ok(Value::Null),
            "DELETE /worker@a1" => Some((
                "403 Forbidden",
                json!({ "errors": [{ "message": "Not permitted", "code": "ForbiddenError" }] }),
            )),
            "PUT /worker@a1/autostart" => {
                ok(json!({ "payload": worker("a1", "router", "started") }))
            }
            l if l.contains("/settings/values") => ok(values),
            "GET /updates/available" if self.linked => ok(json!({
                "linked": true, "release": { "version": "1.45.0" }, "kept": false })),
            "GET /updates/available" => ok(json!({ "linked": false })),
            "GET /updates/versions/1.44.0/impact" | "GET /updates/versions/1.42.0/impact" => {
                ok(json!({ "workers": [
                    { "name": "router", "outcome": "held", "reason": "no app for it" },
                    { "name": "lab sender", "outcome": "same" }] }))
            }
            "GET /updates/versions/9.9.9/impact" => Some((
                "404 Not Found",
                json!({ "errors": [{ "message": "There is no version 9.9.9", "code": "NO_VERSION" }] }),
            )),
            "POST /updates/switch" | "POST /updates/rollback" => {
                self.switching = true;
                Some(("202 Accepted", Value::Null))
            }
            "POST /updates/download" => Some((
                "202 Accepted",
                json!({ "id": "d1", "stage": "downloading" }),
            )),
            "GET /updates" if !self.stages.is_empty() => {
                let mut status = self.status("factory");
                let stage = self.stages.remove(0);
                status["job"] = json!({ "id": "d1", "stage": stage, "error": "its signature is wrong",
                                        "code": "BAD_SIGNATURE" });
                ok(status)
            }
            "GET /updates" if self.switching && !self.after.is_empty() => {
                match self.after.remove(0) {
                    Some("signed out") => Some((
                        "401 Unauthorized",
                        json!({ "errors": [{ "message": "Sign in first" }] }),
                    )),
                    Some(running) => ok(self.status(running)),
                    None => Some(("503 Service Unavailable", Value::Null)),
                }
            }
            "GET /updates" => ok(self.status("factory")),
            l if l.starts_with("DELETE /updates/versions/") => ok(Value::Null),
            _ => None,
        }
    }

    fn asked(&mut self, event: &str, _: &[Value]) -> (Value, Vec<Then>) {
        match event {
            "workers/listen" => (some(), vec![]),
            _ => (Value::Null, vec![]),
        }
    }
}

fn kept(change: impl FnOnce(&mut Kept)) -> (Stand, Bodies) {
    let (mut engine, bodies) = a_kept();
    change(&mut engine);
    (Stand::new(engine), bodies)
}

fn a_kept() -> (Kept, Bodies) {
    let bodies = Bodies::default();
    let engine = Kept {
        bodies: bodies.clone(),
        state: "local",
        linked: false,
        after: vec![],
        switching: false,
        stages: vec![],
    };
    (engine, bodies)
}

/// A file of this test alone, gone at its end
struct File(std::path::PathBuf);

impl File {
    fn new(name: &str, text: &str) -> Self {
        let path = std::env::temp_dir().join(format!("sbgate-{}-{name}", std::process::id()));
        std::fs::write(&path, text).unwrap();
        Self(path)
    }

    fn told(&self) -> String {
        format!("\"{}\"", self.0.display())
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn makes_and_deletes_workers() {
    let (stand, bodies) = kept(|_| {});
    let profile = json!({ "id": "a1", "appUri": "@acme/hl7:Router", "displayName": "copy" });
    let whole = json!({ "revision": "r.1", "profile": profile });
    let file = File::new("new.json", &whole.to_string());
    let create = format!("workers create {}", file.told());
    let ran = stand.run(&["--yes"], &[&create, "worker delete b2", "workers list"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(
        ran.out.contains("Created copy (n9), not started"),
        "{ran:?}"
    );
    assert!(
        ran.err.contains("port: is required (/components/in)"),
        "{ran:?}"
    );
    assert!(ran.out.contains("Deleted lab sender (b2)"), "{ran:?}");
    /* Known at once, with no event of it come */
    let listed = &ran.out[ran.out.find("ID ").unwrap()..];
    assert!(
        listed.contains("copy") && !listed.contains("lab sender"),
        "{ran:?}"
    );
    let sent = bodies.lock().unwrap().clone();
    assert_eq!(
        sent[0].1,
        json!({ "appUri": "@acme/hl7:Router", "displayName": "copy" }),
        "with no id of the one it was read from"
    );

    /* Asked first; one refused is still there */
    let ran = stand.run(&[], &["worker delete router"]);
    assert!(
        ran.code == 2 && ran.err.contains("It runs, and is stopped"),
        "{ran:?}"
    );
    assert_eq!(bodies.lock().unwrap().len(), 2);
    let ran = stand.run(&["--yes"], &["worker delete router", "workers list"]);
    assert_eq!(ran.code, 5, "{ran:?}");
    assert!(ran.out.contains("router"), "{ran:?}");
}

#[test]
fn turns_autostart_on_and_off() {
    let (stand, bodies) = kept(|_| {});
    let lines = ["worker autostart router on", "worker autostart router off"];
    let ran = stand.run(&[], &lines);
    assert_eq!(
        ran.out, "router: starts with SyncBridge\nrouter: does not start with SyncBridge\n",
        "{ran:?}"
    );
    let sent = bodies.lock().unwrap().clone();
    assert_eq!(sent[0].1, json!({ "autostart": true }));
    assert_eq!(sent[1].1, json!({ "autostart": false }));
    assert_eq!(stand.run(&[], &["worker autostart router"]).code, 2);
}

#[test]
fn lists_and_changes_variables() {
    let (stand, bodies) = kept(|_| {});
    let ran = stand.run(&[], &["variable list", "variable show LAB_ADDRESS"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(ran.out.contains("LAB_ADDRESS  10.0.0.4  host"), "{ran:?}");
    assert!(ran.out.ends_with("\n10.0.0.4\n"), "{ran:?}");

    let ran = stand.run(
        &[],
        &["variable set LAB_ADDRESS -5", "variable set NEW \"\""],
    );
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(ran.out.contains("restarted: router"), "{ran:?}");
    let path = "PUT /settings/values/variables";
    let sent = std::mem::take(&mut *bodies.lock().unwrap());
    assert_eq!(
        sent[0],
        (format!("{path}/LAB_ADDRESS"), json!({ "value": "-5" }))
    );
    assert_eq!(sent[1], (format!("{path}/NEW"), json!({ "value": "" })));

    let ran = stand.run(&[], &["variable remove LAB_ADDRESS"]);
    assert!(
        ran.code == 2 && ran.err.contains("without it: router"),
        "{ran:?}"
    );
    let ran = stand.run(
        &["--yes"],
        &["variable remove NOPE", "variable remove SITE"],
    );
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(ran.err.contains("No variable \"NOPE\""), "{ran:?}");
    assert!(ran.err.contains("SITE is the workspace's"), "{ran:?}");
    assert!(bodies.lock().unwrap().is_empty(), "nothing was sent");
    let ran = stand.run(&["--yes"], &["variable remove LAB_ADDRESS"]);
    assert_eq!(ran.out, "Removed LAB_ADDRESS\n", "{ran:?}");
}

#[test]
fn sets_a_secret_and_never_tells_it() {
    let (stand, bodies) = kept(|k| k.state = "console");
    let file = File::new("secret", "made up\nin two lines\r\n");
    let set = format!("secret set LAB_PASSWORD --file {}", file.told());
    let ran = stand.run(&[], &["secret list", &set]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(ran.err.contains("Console keeps them"), "{ran:?}");
    assert!(!format!("{ran:?}").contains("made up"), "{ran:?}");
    let sent = bodies.lock().unwrap().last().cloned().unwrap();
    assert_eq!(sent.0, "PUT /settings/values/secrets/LAB_PASSWORD");
    assert_eq!(sent.1, json!({ "value": "made up\nin two lines" }));

    /* No line of a script is taken for one */
    let lines = ["secret set LAB_PASSWORD", "secret set LAB_PASSWORD hunter2"];
    let ran = stand.run(&[], &lines);
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(ran.err.contains("--file <file> reads it"), "{ran:?}");
    assert!(!format!("{ran:?}").contains("hunter2"), "{ran:?}");
    assert_eq!(bodies.lock().unwrap().len(), 1);
}

#[test]
fn lists_and_removes_versions() {
    let (stand, bodies) = kept(|k| k.linked = true);
    let ran = stand.run(
        &["--yes"],
        &["system version list", "system version remove 1.42.0"],
    );
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(ran.out.contains("factory (1.43.0)  running\n"), "{ran:?}");
    assert!(ran.out.contains("1.42.0            previous"), "{ran:?}");
    assert!(
        ran.out.contains("system version download 1.45.0"),
        "{ran:?}"
    );
    assert_eq!(
        bodies.lock().unwrap()[0].0,
        "DELETE /updates/versions/1.42.0"
    );
    let ran = stand.run(
        &["--yes"],
        &[
            "system version remove 9.9.9",
            "system version remove factory",
        ],
    );
    assert_eq!(ran.code, 2, "{ran:?}");
    assert_eq!(bodies.lock().unwrap().len(), 1);
    let ran = kept(|_| {}).0.run(&[], &["system version list"]);
    assert!(ran.err.contains("not paired with it"), "{ran:?}");
}

#[test]
fn follows_a_download_to_its_end() {
    let (stand, _) = kept(|k| k.stages = vec!["downloading", "checking", "ready"]);
    let ran = stand.run(&[], &["system version download 1.44.0"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert_eq!(
        ran.out,
        "1.44.0: downloading\n1.44.0: checking\n1.44.0: ready\nRuns with: system version switch 1.44.0\n"
    );
    let (stand, _) = kept(|k| k.stages = vec!["failed"]);
    let ran = stand.run(&[], &["system version download 1.44.0"]);
    assert!(
        ran.code == 1 && ran.err.contains("signature is wrong"),
        "{ran:?}"
    );
    /* Restarted meanwhile: no job is told of */
    let ran = kept(|_| {}).0.run(&[], &["system version download 1.44.0"]);
    assert!(ran.code == 6 && ran.err.contains("not known"), "{ran:?}");
}

#[test]
fn waits_for_a_switch_over_the_restart() {
    let switch = |line: &str, after: &[Option<&'static str>]| {
        let (stand, bodies) = kept(|k| k.after = after.to_vec());
        let ran = stand.run(&["--yes"], &[line]);
        let sent = bodies.lock().unwrap().clone();
        (ran, sent)
    };
    /* The old one answers for a moment yet */
    let (ran, sent) = switch(
        "system version switch 1.44.0",
        &[Some("factory"), None, Some("1.44.0")],
    );
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(
        ran.err.contains("router will not run: no app for it"),
        "{ran:?}"
    );
    assert!(ran.err.contains("The workers go on"), "{ran:?}");
    assert!(ran.out.contains("Running: 1.44.0\nOn trial"), "{ran:?}");
    let one = (
        "POST /updates/switch".to_owned(),
        json!({ "version": "1.44.0" }),
    );
    assert_eq!(sent, [one]);

    let (ran, sent) = switch("system version rollback", &[None, Some("factory")]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(
        ran.err
            .contains("Not switched to 1.42.0, factory (1.43.0) runs: it did not start"),
        "{ran:?}"
    );
    assert_eq!(sent[0].0, "POST /updates/rollback");

    let (ran, _) = switch("system version switch 1.44.0", &[None, Some("signed out")]);
    assert!(
        ran.code == 6 && ran.err.contains("connect again"),
        "{ran:?}"
    );
    let (ran, sent) = switch("system version switch 9.9.9", &[]);
    assert!(
        ran.code == 1 && ran.err.contains("no version 9.9.9"),
        "{ran:?}"
    );
    assert!(sent.is_empty());

    let (ran, sent) = switch("system version switch factory", &[]);
    assert!(ran.code == 1 && ran.err.contains("runs already"), "{ran:?}");
    assert!(
        sent.is_empty() && !ran.err.contains("The workers"),
        "{ran:?}"
    );

    /* Asked first */
    let (stand, bodies) = kept(|_| {});
    let ran = stand.run(&[], &["system version switch 1.44.0"]);
    assert!(
        ran.code == 2 && ran.err.contains("in place of factory (1.43.0)?"),
        "{ran:?}"
    );
    assert!(bodies.lock().unwrap().is_empty());
}

/// The changes told, in turn
type Told = Arc<Mutex<Vec<Value>>>;

/// A machine: its settings, what is in use of it, its own log and restart
struct Machine {
    settings: Vec<Value>,
    bodies: Told,
    /// What is told of it after a restart, in turn; none: it does not answer
    after: Vec<Option<&'static str>>,
    restarted: bool,
    /// Its log was followed: the connection is cut, and not taken again
    cut: bool,
}

impl Engine for Machine {
    fn sent(&mut self, line: &str, body: &Value) -> Option<(&'static str, Value)> {
        let general = |start: &str| {
            json!({ "version": "1.43.0", "installedAs": "linux-package", "hostname": "lab\u{1b}[2J",
                    "addresses": ["10.0.0.5"], "os": "Debian 12", "kernel": "6.1", "arch": "amd64",
                    "startTime": start, "keepsWorkers": true, "canReboot": false,
                    "settings": self.settings })
        };
        let answer = match line {
            "GET /settings/general" if self.restarted && !self.after.is_empty() => {
                match self.after.remove(0) {
                    None => return Some(("503 Service Unavailable", json!({}))),
                    Some("signed out") => return Some(("401 Unauthorized", json!({}))),
                    Some(start) => general(start),
                }
            }
            "GET /settings/general" => general("2026-12-28T08:00:00Z"),
            "GET /settings/logging" => json!({ "settings": [
                { "key": "logs.level", "label": "Level", "type": "enum", "values": ["warn", "info"],
                  "value": "info", "default": "info", "source": "default", "editable": true, "apply": "live" },
            ] }),
            "GET /settings/plugins" => json!({ "payload": [{ "name": "audit", "settings": [
                { "key": "plugins.audit.password", "label": "Password", "type": "secret",
                  "value": "told-by-mistake", "source": "settings", "editable": true, "apply": "live" },
            ] }] }),
            "PATCH /settings" => {
                self.bodies.lock().unwrap().push(body.clone());
                if body["timeZone"] == "Nowhere" {
                    return Some((
                        "422 Unprocessable Entity",
                        json!({ "errors": [{ "message": "The settings are not changed: no such zone" }] }),
                    ));
                }
                let keys: Vec<_> = body.as_object().unwrap().keys().collect();
                json!({ "changed": keys, "restartRequired": body["timeZone"].is_string() })
            }
            "POST /system/restart" | "POST /system/restart?stopWorkers=true" => {
                self.restarted = true;
                json!({ "supervised": true })
            }
            _ if line.starts_with("GET /logs?") => {
                if line.contains("order=asc") {
                    assert!(line.contains("end="), "{line}");
                    return Some((
                        "200 OK",
                        json!({ "payload": [stored(1, "info", "first"), stored(2, "info", "second")] }),
                    ));
                }
                json!({ "payload": [stored(1, "warn", "Secret X removed by admin")] })
            }
            "GET /settings/resources?worker=b2" => json!({ "workers": null }),
            "GET /settings/resources?worker=a1" => json!({ "workers": [
                { "id": "a1", "running": true, "cpu": 1.25, "memory": 52_428_800, "netIn": 1024,
                  "netOut": 0, "processes": 2, "threads": 14, "history": [
                    { "at": 1_798_000_000_000_u64, "cpu": 0, "memory": 1 },
                    { "at": 1_798_000_600_000_u64, "cpu": 50, "memory": 2 }] }] }),
            _ if line.starts_with("GET /settings/resources?since=") => json!({
                "load": [0.5, 0.4, 0.3], "cpuCount": 4, "cpuUser": 10, "cpuSystem": 2.5,
                "memoryTotal": 8_589_934_592_u64, "memoryAvailable": 6_442_450_944_u64,
                "diskTotal": 107_374_182_400_u64, "diskFree": 5_368_709_120_u64,
                "netIn": 2048, "netOut": 0, "logsSize": 1_572_864, "history": [],
                "workers": [{ "id": "a1", "running": true, "cpu": 1.25, "memory": 52_428_800,
                              "processes": 1, "openFiles": 20 }],
            }),
            _ => return None,
        };
        Some(("200 OK", answer))
    }

    fn takes(&mut self, _: usize) -> bool {
        !self.cut
    }

    fn asked(&mut self, event: &str, _: &[Value]) -> (Value, Vec<Then>) {
        match event {
            "workers/listen" => (some(), vec![]),
            "system/listen-logs" => {
                self.cut = true;
                (
                    json!([]),
                    vec![
                        Then::Event("system/log", record(2, "warn", "Restart requested")),
                        Then::Event("worker/log", record(3, "warn", "A worker's own")),
                        Then::Cut,
                    ],
                )
            }
            _ => (Value::Null, vec![]),
        }
    }
}

fn machine(after: &[Option<&'static str>]) -> (Stand, Told) {
    let (machine, bodies) = a_machine(after);
    (Stand::new(machine), bodies)
}

fn a_machine(after: &[Option<&'static str>]) -> (Machine, Told) {
    let bodies = Told::default();
    let machine = Machine {
        settings: vec![
            json!({ "key": "timeZone", "label": "Time zone", "type": "string", "value": "UTC",
                    "default": "UTC", "source": "env", "env": "TZ", "editable": false, "apply": "restart",
                    "pending": true, "pendingValue": "Europe/Istanbul" }),
            json!({ "key": "resources.engineMemory", "label": "Memory", "type": "size",
                    "value": 268_435_456, "source": "settings", "editable": true, "apply": "live" }),
        ],
        bodies: bodies.clone(),
        after: after.to_vec(),
        restarted: false,
        cut: false,
    };
    (machine, bodies)
}

#[test]
fn shows_the_machine_and_what_is_in_use() {
    let (stand, _) = machine(&[]);
    let ran = stand.run(&[], &["system show"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    for told in [
        "1.43.0 (linux package)",
        "load 0.5 0.4 0.3 of 4",
        "2 GB of 8 GB",
        "5 GB free of 100 GB",
        "takes in 2 KB/s, sends 0 B/s",
        "1.5 MB",
        "router",
        "50 MB",
    ] {
        assert!(ran.out.contains(told), "{told}: {ran:?}");
    }
    assert!(!ran.out.contains('\u{1b}'), "{ran:?}");
    let ran = stand.run(&["--json"], &["system show"]);
    let told: Value = serde_json::from_str(&ran.out).unwrap();
    assert_eq!(told["resources"]["cpuCount"], 4);
    assert!(told["system"]["settings"].is_null());
}

#[test]
fn restarts_syncbridge_and_waits_for_the_new_one() {
    let old = Some("2026-12-28T08:00:00Z");
    let new = Some("2026-12-28T09:00:00Z");
    /* What is told before the question is the first reading */
    let (stand, _) = machine(&[old, None, new]);
    let ran = stand.run(&["--yes"], &["system restart"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(ran.out.contains("Restarted"), "{ran:?}");
    let count = |stand: &Stand, line: &str| stand.lines().iter().filter(|l| *l == line).count();
    assert_eq!(count(&stand, "POST /system/restart"), 1);
    assert_eq!(count(&stand, "GET /settings/general"), 4);

    let (stand, _) = machine(&[None, Some("signed out")]);
    let ran = stand.run(&["--yes"], &["system restart --stop-workers"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(ran.err.contains("connect again"), "{ran:?}");
    assert_eq!(count(&stand, "POST /system/restart?stopWorkers=true"), 1);

    let (stand, _) = machine(&[]);
    let ran = stand.run(&[], &["system restart"]);
    assert_ne!(ran.code, 0, "asks first: {ran:?}");
    let ran = stand.run(&["--yes"], &["system reboot"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(ran.err.contains("Linux package"), "{ran:?}");
    assert!(!stand.lines().iter().any(|l| l.starts_with("POST /system")));
}

#[test]
fn lists_and_changes_settings() {
    let (stand, bodies) = machine(&[]);
    let ran = stand.run(
        &[],
        &[
            "setting list",
            "setting show logs.level",
            "setting set logs.level warn",
            "setting set timeZone Europe/Berlin",
            "setting reset logs.level",
        ],
    );
    assert_eq!(ran.code, 0, "{ran:?}");
    for told in [
        "UTC (Europe/Istanbul after a restart)",
        "environment (TZ)",
        "256 MB",
        "warn, info",
        "logs.level: set",
        "system restart",
    ] {
        assert!(ran.out.contains(told), "{told}: {ran:?}");
    }
    assert!(!ran.out.contains("told-by-mistake"), "{ran:?}");
    assert_eq!(
        *bodies.lock().unwrap(),
        [
            json!({ "logs.level": "warn" }),
            json!({ "timeZone": "Europe/Berlin" }),
            json!({ "logs.level": null }),
        ]
    );
    let ran = stand.run(&[], &["setting set timeZone Nowhere"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(ran.err.contains("no such zone"), "{ran:?}");
    let ran = stand.run(&[], &["setting reset none.such"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert_eq!(bodies.lock().unwrap().len(), 4);
}

#[test]
fn takes_no_secret_setting_on_the_line() {
    let (stand, bodies) = machine(&[]);
    let ran = stand.run(&[], &["setting set plugins.audit.password made-up-secret"]);
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(!format!("{ran:?}").contains("made-up-secret"), "{ran:?}");
    assert!(bodies.lock().unwrap().is_empty());
    let file = File::new("setting-secret", "made-up-secret\n");
    let line = format!("setting set plugins.audit.password --file {}", file.told());
    let ran = stand.run(&[], &[&line]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(!format!("{ran:?}").contains("made-up-secret"), "{ran:?}");
    assert_eq!(
        *bodies.lock().unwrap(),
        [json!({ "plugins.audit.password": "made-up-secret" })]
    );
}

#[test]
fn tells_what_a_worker_uses() {
    let (stand, _) = machine(&[]);
    let ran = stand.run(&[], &["worker usage router"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    for told in [
        "1.2%",
        "50 MB",
        "takes in 1 KB/s, sends 0 B/s",
        "Threads:     14",
        "█",
    ] {
        assert!(ran.out.contains(told), "{told}: {ran:?}");
    }
    assert!(!ran.out.contains("Disk"), "not told: {ran:?}");
    /* This one the engine tells nothing of */
    let ran = stand.run(&[], &["worker usage \"lab sender\""]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(
        ran.err.contains("What lab sender uses is not told"),
        "{ran:?}"
    );
}

#[test]
fn tells_its_own_log() {
    let (stand, _) = machine(&[]);
    let ran = stand.run(&[], &["system log show --level warn --lines 7"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(ran.out.contains("Secret X removed by admin"), "{ran:?}");
    let asked = stand.lines();
    let asked = asked.iter().find(|l| l.starts_with("GET /logs?")).unwrap();
    assert!(
        asked.contains("level=warn") && asked.contains("limit=7"),
        "{asked}"
    );
    let ran = stand.run(&[], &["system log show --since 2h --until 1h --first"]);
    let at = |said: &str| ran.out.find(said).unwrap_or_else(|| panic!("{ran:?}"));
    assert!(at("first") < at("second"));
    let ran = stand.run(
        &[],
        &[
            "system log show --until later",
            "system log live --until 1h",
        ],
    );
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(ran.err.contains("--until: 30s"), "{ran:?}");
    let ran = stand.run(&[], &["worker log show router --system"]);
    assert_eq!(ran.code, 2, "one or the other: {ran:?}");
    let ran = stand.run(&[], &["system log live"]);
    assert!(ran.out.contains("Restart requested"), "{ran:?}");
    assert!(!ran.out.contains("A worker's own"), "{ran:?}");
}

/// A worker looked after: each look at it finds the next of its states
struct Cared {
    was: Value,
    then: Vec<Value>,
    begun: bool,
    /// What its log tells once it was begun
    error: Option<&'static str>,
}

impl Engine for Cared {
    fn sent(&mut self, line: &str, _: &Value) -> Option<(&'static str, Value)> {
        let answer = match line {
            "GET /workers" => json!([self.was, worker("b2", "lab sender", "stopped")]),
            "GET /worker@a1" => {
                if self.then.len() > 1 {
                    self.then.remove(0)
                } else {
                    self.then[0].clone()
                }
            }
            l if l.starts_with("POST /worker@a1/") => {
                self.begun = true;
                self.was.clone()
            }
            l if l.starts_with("GET /worker@a1/logs?") => {
                let mut told = vec![stored(1, "error", "an old one")];
                if let Some(error) = self.error.filter(|_| self.begun) {
                    told.insert(0, stored(2, "error", error));
                }
                json!(told)
            }
            _ => return None,
        };
        Some(("200 OK", json!({ "payload": answer })))
    }

    fn asked(&mut self, event: &str, _: &[Value]) -> (Value, Vec<Then>) {
        match event {
            "workers/listen" => (some(), vec![]),
            _ => (Value::Null, vec![]),
        }
    }
}

fn state(status: &str, more: Value) -> Value {
    let mut w = worker("a1", "router", status);
    let more = more.as_object().unwrap().clone();
    w.as_object_mut().unwrap().extend(more);
    w
}

fn cared(was: Value, then: Vec<Value>, error: Option<&'static str>, line: &str) -> (Stand, Ran) {
    let stand = Stand::new(Cared {
        was,
        then,
        begun: false,
        error,
    });
    let ran = stand.run(&["--yes"], &[line]);
    (stand, ran)
}

#[test]
fn installs_what_waits_for_it() {
    let none = || json!({});
    let waits = || state("needs-init", none());
    let on_its_way = || state("initializing", none());
    let (stand, ran) = cared(
        waits(),
        vec![waits(), on_its_way(), state("stopped", none())],
        None,
        "workers install --all",
    );
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(
        ran.out.contains("router: packages installed, stopped"),
        "{ran:?}"
    );
    let posts = |s: &Stand| {
        s.lines()
            .into_iter()
            .filter(|l| l.starts_with("POST /worker"))
            .collect::<Vec<_>>()
    };
    assert_eq!(posts(&stand), ["POST /worker@a1/init"]);

    let (stand, ran) = cared(
        state("needs-init", json!({ "group": "Lab" })),
        vec![waits(), on_its_way(), state("stopped", none())],
        None,
        "workers install --group lab",
    );
    assert_eq!((ran.code, posts(&stand).len()), (0, 1), "{ran:?}");
    let (stand, ran) = cared(waits(), vec![waits()], None, "workers install --group lab");
    assert_eq!((ran.code, posts(&stand).len()), (1, 0), "{ran:?}");

    /* Its log tells why; what it told before is no news */
    let (_, ran) = cared(
        waits(),
        vec![on_its_way(), waits()],
        Some("Initialization failed: no network"),
        "worker install router",
    );
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(
        ran.err.contains("Initialization failed: no network"),
        "{ran:?}"
    );
    let (_, ran) = cared(
        waits(),
        vec![on_its_way(), waits()],
        None,
        "worker install router",
    );
    assert!(
        ran.code == 1 && ran.err.contains("it is needs-init"),
        "{ran:?}"
    );
    assert!(!ran.err.contains("an old one"), "{ran:?}");

    /* One that needs nothing is not asked for it */
    let (stand, ran) = cared(
        state("stopped", none()),
        vec![waits()],
        None,
        "worker install router",
    );
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(posts(&stand).is_empty());
}

#[test]
fn updates_one_that_runs() {
    let old = json!({ "updateAvailable": true });
    let anew = |more: Value| {
        let mut w = state("started", more);
        w["startTime"] = json!("2026-12-28T10:00:00Z");
        w
    };
    let way = || {
        vec![
            state("started", old.clone()),
            state("stopping", old.clone()),
            state("stopped", old.clone()),
        ]
    };
    let run = |last: Value, error| {
        let mut then = way();
        then.push(last);
        cared(
            state("started", old.clone()),
            then,
            error,
            "worker update router",
        )
        .1
    };
    let ran = run(anew(json!({})), None);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(
        ran.out.contains("router: packages updated, started"),
        "{ran:?}"
    );
    /* It started again, with what it had */
    let ran = run(
        anew(old.clone()),
        Some("Its dependencies not updated: no network"),
    );
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(ran.err.contains("no network"), "{ran:?}");
}

#[test]
fn tells_why_a_configuration_is_held_back() {
    let waits = json!({ "migrationPending": { "version": "3.0.0" } });
    let held =
        json!({ "heldBack": { "version": "2.0.0", "reason": "Not moved to 3.0.0: port is gone" } });
    let ways = |last: Value| {
        let way = state(
            "stopped",
            json!({ "migrating": true, "migrationPending": { "version": "3.0.0" } }),
        );
        cared(
            state("stopped", waits.clone()),
            vec![way, last],
            None,
            "worker migrate router",
        )
        .1
    };
    let ran = ways(state("stopped", held));
    assert!(ran.code == 1 && ran.err.contains("port is gone"), "{ran:?}");
    let ran = ways(state("stopped", json!({})));
    assert!(
        ran.code == 0 && ran.out.contains("configuration carried"),
        "{ran:?}"
    );
}

/// Workers that went on over a switch: the states of each, told in turn
/// once they are asked to be moved
struct Moves {
    steps: [Vec<(&'static str, &'static str)>; 2],
    asked: bool,
}

impl Engine for Moves {
    fn sent(&mut self, line: &str, _: &Value) -> Option<(&'static str, Value)> {
        let ids = ["a1", "b2"];
        match line {
            "POST /workers/moveToThisVersion" => {
                self.asked = true;
                Some(("200 OK", json!({ "payload": ids })))
            }
            _ if line == "GET /workers" || line.starts_with("GET /worker@") => {
                let asked = self.asked;
                let mut told: Vec<Value> = vec![];
                for (id, steps) in ids.iter().zip(&mut self.steps) {
                    let (status, with) = if asked && steps.len() > 1 {
                        steps.remove(0)
                    } else {
                        steps[0]
                    };
                    let name = if *id == "a1" { "router" } else { "sender" };
                    let mut w = worker(id, name, status);
                    w["otherEngineVersion"] = json!(with);
                    told.push(w);
                }
                let one = ids.iter().position(|id| line.ends_with(&format!("@{id}")));
                Some((
                    "200 OK",
                    json!({ "payload": one.map_or(json!(told), |i| told[i].clone()) }),
                ))
            }
            _ => None,
        }
    }
}

#[test]
fn moves_workers_to_the_version_that_runs() {
    let old = ("started", "1.43.0");
    let run = |second: Vec<(&'static str, &'static str)>, options: &[&str], line: &str| {
        let first = vec![
            old,
            ("stopping", "1.43.0"),
            ("stopped", ""),
            ("starting", ""),
            ("started", ""),
        ];
        let stand = Stand::new(Moves {
            steps: [first, second],
            asked: false,
        });
        let ran = stand.run(options, &[line]);
        let sent = stand
            .lines()
            .iter()
            .filter(|l| l.contains("moveTo"))
            .count();
        (ran, sent)
    };
    let well = || vec![old, old, old, ("stopped", ""), ("started", "")];
    let (ran, sent) = run(well(), &["--yes"], "system version move-workers");
    assert_eq!((ran.code, sent), (0, 1), "{ran:?}");
    for name in ["router", "sender"] {
        let told = format!("{name}: runs with SyncBridge's version, started");
        assert!(ran.out.contains(&told), "{ran:?}");
    }
    /* Not without a yes, and not where there is none to move */
    let (ran, sent) = run(well(), &[], "system version move-workers");
    assert!(ran.code == 2 && sent == 0, "{ran:?}");
    let (ran, _) = run(
        vec![old, ("stopped", "")],
        &["--yes"],
        "system version move-workers",
    );
    assert!(
        ran.code == 1 && ran.err.contains("sender: not started again, it is stopped"),
        "{ran:?}"
    );
    let (ran, sent) = run(well(), &["--yes"], "system version move-workers --no-wait");
    assert!(
        ran.code == 0 && sent == 1 && !ran.out.contains("version, started"),
        "{ran:?}"
    );
    /* It hangs as it stops: not over, and not called done */
    let stand = Stand::new(Moves {
        steps: [vec![old, ("started", "")], vec![old]],
        asked: false,
    });
    let ran = stand.run_faster("300", &["--yes"], &["system version move-workers"]);
    assert!(
        ran.code == 6 && ran.err.contains("sender: not over in"),
        "{ran:?}"
    );

    let stand = Stand::new(Moves {
        steps: [vec![("started", "")], vec![("stopped", "")]],
        asked: false,
    });
    let ran = stand.run(&[], &["system version move-workers"]);
    assert!(
        ran.code == 0 && ran.out.contains("Every worker that runs"),
        "{ran:?}"
    );
    assert!(!stand.lines().iter().any(|l| l.starts_with("POST /workers")));
}

/// A worker with a channel beside its console
struct Channels {
    bodies: Bodies,
    listened: bool,
}

fn sent_record(second: u32, way: &str, data: &str) -> Value {
    json!({ "workerId": "a1", "channel": "tcp/communication", "level": "info", "message": "",
            "timestamp": format!("2026-12-27T10:00:{second:02}.000Z"), "direction": way,
            "event": "read", "details": "10.0.0.9:2575", "data": data, "dataEncoding": "base64" })
}

impl Engine for Channels {
    fn takes(&mut self, _: usize) -> bool {
        !self.listened
    }

    fn sent(&mut self, line: &str, body: &Value) -> Option<(&'static str, Value)> {
        if !line.starts_with("GET") && !line.starts_with("POST /auth") {
            let sent = (line.to_owned(), body.clone());
            self.bodies.lock().unwrap().push(sent);
        }
        if line.ends_with("channel=none") {
            return Some((
                "422 Unprocessable Entity",
                json!({ "errors": [{ "message": "The settings of \"none\" cannot be changed",
                    "details": [{ "message": "\"none\" is not a log channel of the worker" }] }] }),
            ));
        }
        let profile = json!({ "payload": { "id": "a1" }, "errors": [] });
        let answer = match line {
            "GET /worker@a1/profile/kept" => json!({ "payload": [
                { "name": "k1", "savedAt": "2026-12-20T10:00:00Z", "writtenWith": "2.0.0" }] }),
            "PATCH /worker@a1/profile" | "POST /worker@a1/profile/kept/k1/restore" => profile,
            _ if line.starts_with("DELETE ") => Value::Null,
            _ if line.contains("log") && line.contains("channels") => json!({ "payload": {
                "size": 2048, "maxSize": 1_073_741_824, "full": true, "channels": [
                    { "name": "console", "enabled": true, "level": "info", "retentionDays": 7, "count": 12 },
                    { "name": "tcp/communication", "title": "Communication", "enabled": true,
                      "enabledUntil": "2026-12-27T10:10:00Z", "eventsWritten": ["read"] },
                    { "name": "old/one", "enabled": false, "orphan": true, "closed": { "reason": "flood" } },
                ] } }),
            _ => return None,
        };
        Some(("200 OK", answer))
    }

    fn asked(&mut self, event: &str, args: &[Value]) -> (Value, Vec<Then>) {
        /* MSH| and PID|, framed as on the line */
        let first = sent_record(1, "in", "C01TSHwNUElEfA0cDQ==");
        match event {
            "workers/listen" => (some(), vec![]),
            "worker/query-logs" => {
                assert_eq!(args[1]["channel"], "tcp/communication");
                if args[1]["order"] == "asc" {
                    assert_eq!(args[1]["direction"], json!(["in", "info"]));
                    assert!(args[1]["end"].is_string());
                    return (json!([first, sent_record(2, "in", "AP8Q")]), vec![]);
                }
                assert_eq!(args[1]["direction"], json!(["in"]));
                (json!([first]), vec![])
            }
            "worker/listen-channel-logs" => {
                self.listened = true;
                assert_eq!(args, [json!("a1"), json!("tcp/communication")]);
                let mut second = sent_record(2, "in", "AP8Q");
                second["skipped"] = json!(40);
                let mut other = sent_record(3, "in", "QQ==");
                other["channel"] = json!("other");
                let then = vec![
                    Then::Event("worker/channel-log", sent_record(2, "out", "QUNL")),
                    Then::Event("worker/channel-log", second),
                    Then::Event("worker/channel-log", other),
                    Then::Cut,
                ];
                (json!([first]), then)
            }
            _ => (Value::Null, vec![]),
        }
    }
}

fn channels() -> (Stand, Bodies) {
    let bodies = Bodies::default();
    let stand = Stand::new(Channels {
        bodies: bodies.clone(),
        listened: false,
    });
    (stand, bodies)
}

#[test]
fn follows_what_a_channel_transmits() {
    let (stand, _) = channels();
    let ran = stand.run(
        &[],
        &["worker log live router --channel tcp/communication --direction in"],
    );
    assert_eq!(
        ran.out,
        "2026-12-27 10:00:01 IN    read 10.0.0.9:2575 (13 B)\n    MSH|\n    PID|\n\
         2026-12-27 10:00:02 IN    read 10.0.0.9:2575 (3 B)\n    00 ff 10\n",
        "{ran:?}"
    );
    assert!(ran.err.contains("40 before this one"), "{ran:?}");
    let (stand, _) = channels();
    let ran = stand.run(
        &[],
        &["worker log show router --channel tcp/communication --direction in --direction info --until 1h --first"],
    );
    let at = |said: &str| ran.out.find(said).unwrap_or_else(|| panic!("{ran:?}"));
    assert!(at("MSH|") < at("00 ff 10"));
}

#[test]
fn turns_channels_on_and_off() {
    let (stand, bodies) = channels();
    let ran = stand.run(
        &["--yes"],
        &[
            "worker log channel list router",
            "system log channel list",
            "worker log channel on router tcp/communication --for 10m",
            "worker log channel on router tcp/communication",
            "worker log channel off router tcp/communication",
            "worker log channel set router console --level debug --keep default --max-size 2g --error-stack on",
            "worker log channel set router tcp/communication --events read,write",
            "system log channel set --level debug --keep 3 --error-stack default",
            "worker log clear router",
            "system log clear",
        ],
    );
    assert_eq!(ran.code, 0, "{ran:?}");
    for told in [
        "on until 2026-12-27 10:10:00",
        "off: it wrote too much",
        "2 KB of 1 GB",
        "events read",
    ] {
        assert!(ran.out.contains(told), "{told}: {ran:?}");
    }
    assert!(ran.err.contains("It is full"), "{ran:?}");
    let one = |line: &str, body: Value| (line.to_owned(), body);
    let tcp = "PATCH /worker@a1/log-channels?channel=tcp%2Fcommunication";
    assert_eq!(
        *bodies.lock().unwrap(),
        [
            one(tcp, json!({ "enabledFor": 600 })),
            one(tcp, json!({ "enabled": true, "enabledFor": null })),
            one(tcp, json!({ "enabled": false })),
            one(
                "PATCH /worker@a1/log-channels?channel=console",
                json!({ "level": "debug", "retentionDays": null, "maxSize": 2_147_483_648_u64, "errorStack": true })
            ),
            one(tcp, json!({ "events": ["read", "write"] })),
            one(
                "PATCH /logs/channels?channel=console",
                json!({ "level": "debug", "retentionDays": 3, "errorStack": null })
            ),
            one(
                "DELETE /worker@a1/log-channels?channel=console",
                Value::Null
            ),
            one("DELETE /logs/channels?channel=console", Value::Null),
        ]
    );
    let ran = stand.run(&[], &["worker log channel off router none"]);
    assert!(
        ran.code == 1 && ran.err.contains("is not a log channel of the worker"),
        "{ran:?}"
    );
    let count = bodies.lock().unwrap().len();
    for (line, code) in [
        ("worker log channel set router console", 2),
        ("worker log channel set router --level debug", 2),
        ("system log channel set", 2),
        (
            "worker log channel set router console --system --level debug",
            2,
        ),
        ("system log channel set --max-size 2g", 2),
        ("system log channel set --events read", 2),
        ("worker log channel set router console --keep 0", 2),
        ("worker log channel on router console --for soon", 2),
        ("worker log show router --direction in", 2),
        ("worker log clear router", 2),
    ] {
        assert_eq!(stand.run(&[], &[line]).code, code, "{line}");
    }
    assert_eq!(bodies.lock().unwrap().len(), count);
}

#[test]
fn changes_a_workers_own_and_takes_a_backup_back() {
    let (stand, bodies) = channels();
    let ran = stand.run(
        &["--yes"],
        &[
            "worker set router group \"Lab 2\"",
            "worker set router app-version \"\"",
            "worker set router icon https://a.example/i.svg",
            "worker set router icon \"\"",
            "worker profile backups router",
            "worker profile restore router k1",
        ],
    );
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(
        ran.out.contains("k1      2026-12-20 10:00:00  2.0.0"),
        "{ran:?}"
    );
    let sent = bodies.lock().unwrap().clone();
    assert_eq!(sent[0].1, json!({ "group": "Lab 2" }));
    assert_eq!(sent[1].1, json!({ "appVersion": "" }));
    assert_eq!(sent[2].1, json!({ "iconUrl": "https://a.example/i.svg" }));
    assert_eq!(sent[3].1, json!({ "iconUrl": null }));
    assert_eq!(sent[4].0, "POST /worker@a1/profile/kept/k1/restore");
    let ran = stand.run(&["--yes"], &["worker profile restore router k9"]);
    assert_eq!(ran.code, 1, "{ran:?}");
    let ran = stand.run(&[], &["worker set router name \"\""]);
    assert_eq!(ran.code, 2, "{ran:?}");
    assert_eq!(bodies.lock().unwrap().len(), 5);
}

/// Its packages, the Marketplace's, and versions brought to it otherwise
struct Store {
    bodies: Bodies,
    /// How the update by apt stands at each look, `None` not answering
    apt: Vec<Option<&'static str>>,
    possible: bool,
    job: &'static str,
}

impl Engine for Store {
    fn sent(&mut self, line: &str, body: &Value) -> Option<(&'static str, Value)> {
        if !line.starts_with("GET") && !line.starts_with("POST /auth") {
            let sent = (line.to_owned(), body.clone());
            self.bodies.lock().unwrap().push(sent);
        }
        let list = |items: Value| Some(("200 OK", json!({ "payload": items })));
        let ok = |answer: Value| Some(("200 OK", answer));
        let status = json!({
            "running": "factory", "factoryVersion": "1.43.0", "keepsWorkers": true,
            "versions": [{ "version": "1.42.0", "bad": true, "notes": "Faster" }],
            "state": { "history": [{ "at": "2026-12-20T10:00:00Z", "from": "1.42.0", "to": "factory",
                "event": "auto-rollback", "reason": "it did not start", "by": "admin" }] },
        });
        match line {
            "GET /settings/extensions" => list(json!([
                { "name": "@acme/hl7", "description": "HL7\u{1b}[2J",
                  "usedBy": [{ "id": "a1", "name": "router" }], "workers": [],
                  "versions": [{ "version": "2.0.0", "source": "registry", "apps": [{ "name": "Router" }],
                      "components": [], "plugins": [], "dependencies": { "@acme/base": "^1.0.0" },
                      "errors": ["no entry"], "warnings": [] }] }])),
            "GET /settings/extensions/own" => list(json!([
                { "name": "@syncbridge/builtins", "state": "present" },
                { "name": "@syncbridge/redis", "state": "failed", "error": "no network" }])),
            "POST /settings/extensions/own/retry" => list(json!([
                { "name": "@syncbridge/redis", "state": "present" }])),
            "PUT /settings/extensions/auto-update" => ok(json!({})),
            "GET /settings/extensions/auto-update" => ok(json!({
                "checkedAt": "2026-12-28T10:00:00Z", "inWindow": false,
                "windowOpensAt": "2026-12-29T02:00:00Z",
                "available": [{ "name": "@acme/hl7", "version": "2.1.0", "newerMajor": "3.0.0",
                    "held": { "version": "4.0.0", "needs": { "@syncbridge/common": "^9.0.0" } } }],
                "policies": [{ "name": "@acme/hl7", "policy": "manual" }],
                "history": [{ "at": "2026-12-27T02:00:00Z", "name": "@acme/hl7", "from": "1.9.0",
                    "version": "2.0.0", "error": "no space" }] })),
            l if l.starts_with("GET /settings/extensions/marketplace/package?") => ok(json!({
                "license": { "type": "MIT" }, "readme": "# HL7\u{1b}[2J\nReads it",
                "versions": [{ "version": "2.1.0", "publishedAt": "2026-12-20T10:00:00Z" }] })),
            l if l.starts_with("GET /settings/extensions/marketplace?") => ok(json!({
                "totalMatches": 7, "payload": [{ "packageName": "@acme/hl7", "version": "2.1.0",
                    "kind": "app", "displayName": "HL7 Router", "pricing": "free" }] })),
            "POST /settings/extensions/registry" => Some((
                "202 Accepted",
                json!({ "id": "j1", "state": "installed",
                    "items": [{ "name": "@acme/hl7", "version": "2.1.0", "state": "installed" }] }),
            )),
            "POST /settings/extensions" if body.as_str().unwrap().contains("slow") => {
                std::thread::sleep(Duration::from_secs(8));
                list(json!([]))
            }
            "POST /settings/extensions" if body.as_str().unwrap().contains("good") => list(json!([
                { "name": "@acme/hl7", "status": "fulfilled" }])),
            "POST /settings/extensions" => list(json!([
                { "name": "x", "status": "failed", "error": "not a package" }])),
            "GET /updates" if !self.job.is_empty() => {
                let mut status = status;
                status["job"] = json!({ "id": "u1", "stage": self.job, "version": "1.44.0" });
                ok(status)
            }
            "GET /updates" => ok(status),
            "GET /updates/available" => ok(json!({ "linked": true,
                "release": { "version": "1.45.0", "notes": "Newer", "size": 1_048_576 } })),
            "GET /updates/versions/1.42.0/impact" => ok(json!({ "workers": [
                { "name": "router", "outcome": "changes", "from": "2.0.0", "to": "1.9.0" }] })),
            "POST /updates/packages" => {
                self.job = "ready";
                Some(("202 Accepted", json!({ "id": "u1", "stage": "extracting" })))
            }
            "GET /updates/system" => {
                if !self.possible {
                    return ok(json!({ "possible": false, "reason": "Only the Linux package" }));
                }
                let begun = self
                    .bodies
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|(l, _)| l.ends_with("/install"));
                let old = json!({ "startedAt": "2026-12-01T10:00:00Z", "version": "1.43.0", "state": "done" });
                if !begun {
                    return ok(json!({ "possible": true, "last": old }));
                }
                match self.apt.remove(0) {
                    None => Some(("503 Service Unavailable", Value::Null)),
                    Some(state) => ok(json!({ "possible": true, "last": {
                        "startedAt": "2026-12-28T10:00:00Z", "version": "1.44.0", "state": state,
                        "log": "E: held packages" } })),
                }
            }
            "POST /updates/system/check" => ok(json!({
                "ok": body["version"] == "1.44.0", "output": "Inst syncbridge" })),
            "POST /updates/system/install" => Some(("202 Accepted", Value::Null)),
            _ => None,
        }
    }
}

fn store(change: impl FnOnce(&mut Store)) -> (Stand, Bodies) {
    let mut engine = Store {
        bodies: Bodies::default(),
        apt: vec![],
        possible: true,
        job: "",
    };
    change(&mut engine);
    let bodies = engine.bodies.clone();
    (Stand::new(engine), bodies)
}

#[test]
fn tells_all_of_a_package() {
    let (stand, bodies) = store(|_| {});
    let ran = stand.run(
        &[],
        &[
            "package show @acme/hl7",
            "package history",
            "package about @acme/hl7",
        ],
    );
    assert_eq!(ran.code, 0, "{ran:?}");
    for told in [
        "2.1.0",
        "3.0.0",
        "4.0.0, it needs @syncbridge/common ^9.0.0",
        "manual",
        "router",
        "@acme/base ^1.0.0",
        "no entry",
        "2026-12-29 02:00:00",
        "not installed: no space",
        "MIT",
        "Reads it",
    ] {
        assert!(ran.out.contains(told), "{told}: {ran:?}");
    }
    assert!(!ran.out.contains('\u{1b}'), "{ran:?}");

    let ran = stand.run(&[], &["package list", "package retry"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(
        ran.err.contains("@syncbridge/redis: failed: no network"),
        "{ran:?}"
    );
    assert!(ran.out.contains("are all there"), "{ran:?}");

    /* The engine would take a name that is not there */
    let ran = stand.run(
        &[],
        &[
            "package auto-update @acme/hl7 major",
            "package auto-update @acme/no manual",
        ],
    );
    assert!(ran.code == 1 && ran.err.contains("@acme/no"), "{ran:?}");
    let sent = bodies.lock().unwrap().clone();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].1, json!({ "name": "@acme/hl7", "policy": "major" }));
}

#[test]
fn searches_the_marketplace() {
    let (stand, _) = store(|_| {});
    let ran = stand.run(
        &[],
        &["package search lab router --kind app --category a&b --category c,d --pricing free --pricing commercial --interface @acme/hl7:Link --own --min-rating 4 --limit 1 --skip 2"],
    );
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(ran.out.contains("HL7 Router"), "{ran:?}");
    assert!(ran.err.contains("3 to 3 of 7: --skip 3"), "{ran:?}");
    let asked = stand.lines();
    let asked = asked.iter().find(|l| l.contains("marketplace?")).unwrap();
    for part in [
        "search=lab%20router",
        "kind=app",
        "categories=a%26b&categories=%22c%2Cd%22",
        "pricings=free&pricings=commercial",
        "interfaces=%40acme%2Fhl7%3ALink",
        "offset=2",
        "own=true",
        "minRating=4",
        "limit=1",
    ] {
        assert!(asked.contains(part), "{part}: {asked}");
    }
}

#[test]
fn restarts_the_workers_of_what_it_installs() {
    let (stand, bodies) = store(|_| {});
    let line = "package install @acme/hl7 --restart-workers";
    assert_eq!(stand.run(&[], &[line]).code, 2, "asked first");
    let ran = stand.run(&["--yes"], &[line]);
    assert!(ran.code == 0 && ran.out.contains("restart now"), "{ran:?}");
    assert_eq!(
        bodies.lock().unwrap()[0].1,
        json!({ "name": "@acme/hl7", "restartWorkers": true })
    );
    let ran = stand.run(&[], &[&format!("{line} --plan")]);
    assert_eq!(ran.code, 2, "{ran:?}");
}

#[test]
fn uploads_files() {
    let (stand, bodies) = store(|_| {});
    let dir = std::env::temp_dir().join(format!("sbgate upload {}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = |name: &str, text: &str| {
        std::fs::write(dir.join(name), text).unwrap();
        format!("\"{}\"", dir.join(name).display())
    };
    let (good, bad) = (file("good.zip", "good"), file("bad.zip", "junk"));
    let (version, empty) = (file("sb.tar.gz", "sb"), file("empty.zip", ""));
    let missing = format!("\"{}\"", dir.join("no.zip").display());
    let both = stand.run(&[], &[&format!("package upload {bad} {good}")]);
    let sent = bodies.lock().unwrap().len();
    let none = stand.run(&[], &[&format!("package upload {good} {missing}")]);
    let hollow = stand.run(&[], &[&format!("package upload {empty}")]);
    let after = bodies.lock().unwrap().len();
    let taken = stand.run(&[], &[&format!("system version upload {version}")]);
    std::fs::remove_dir_all(&dir).unwrap();

    assert_eq!(both.code, 1, "{both:?}");
    assert!(
        both.err.contains("bad.zip: not installed: not a package"),
        "{both:?}"
    );
    assert!(both.out.contains("@acme/hl7: installed"), "{both:?}");
    assert_eq!((none.code, hollow.code), (2, 2), "{none:?} {hollow:?}");
    assert_eq!(
        (sent, after),
        (2, 2),
        "nothing is sent of what is not there"
    );
    let form = bodies.lock().unwrap()[1].1.clone();
    let form = form.as_str().unwrap();
    let edge = form.lines().next().unwrap();
    assert!(
        form.contains("name=\"file\"; filename=\"good.zip\""),
        "{form}"
    );
    assert!(
        form.contains("Content-Type: application/zip\r\n\r\ngood\r\n"),
        "{form}"
    );
    assert!(form.ends_with(&format!("\r\n{edge}--\r\n")), "{form}");
    assert_eq!(taken.code, 0, "{taken:?}");
    assert!(
        taken
            .out
            .contains("Runs with: system version switch 1.44.0"),
        "{taken:?}"
    );
}

#[test]
fn tells_of_versions() {
    let (stand, _) = store(|_| {});
    let ran = stand.run(
        &[],
        &[
            "system version show 1.42.0",
            "system version show 1.45.0",
            "system version history",
        ],
    );
    assert_eq!(ran.code, 0, "{ran:?}");
    for told in [
        "Faster",
        "gone back from",
        "router: its app goes from 2.0.0 to 1.9.0",
        "not downloaded",
        "1 MB",
        "auto-rollback",
        "it did not start",
    ] {
        assert!(ran.out.contains(told), "{told}: {ran:?}");
    }
    assert_eq!(stand.run(&[], &["system version show 9.9.9"]).code, 1);
}

#[test]
fn updates_by_apt() {
    let line = "system update 1.44.0";
    let run = |change: fn(&mut Store), args: &[&str], line: &str| {
        let (stand, bodies) = store(change);
        let ran = stand.run(args, &[line]);
        let sent = bodies.lock().unwrap().clone();
        (ran, sent.into_iter().map(|(l, _)| l).collect::<Vec<_>>())
    };
    let (check, install) = ("POST /updates/system/check", "POST /updates/system/install");

    let (ran, sent) = run(|s| s.possible = false, &["--yes"], line);
    assert!(
        ran.code == 1 && ran.err.contains("Only the Linux package"),
        "{ran:?}"
    );
    assert!(sent.is_empty());
    let (ran, sent) = run(|_| {}, &[], &format!("{line} --plan"));
    assert!(
        ran.code == 0 && ran.out.contains("would install"),
        "{ran:?}"
    );
    assert_eq!(sent, [check]);
    let (ran, sent) = run(|_| {}, &["--yes"], "system update 1.45.0");
    assert!(
        ran.code == 1 && ran.err.contains("would not install"),
        "{ran:?}"
    );
    assert_eq!(sent, [check]);
    let (ran, sent) = run(|_| {}, &[], line);
    assert!(
        ran.code == 2 && ran.err.contains("does not go back by itself"),
        "{ran:?}"
    );
    assert_eq!(sent, [check]);

    let gone = |s: &mut Store| s.apt = vec![Some("running"), None, None, Some("done")];
    let (ran, sent) = run(gone, &["--yes"], line);
    assert!(
        ran.code == 0 && ran.out.contains("1.44.0: installed"),
        "{ran:?}"
    );
    assert_eq!(sent, [check, install]);
    let failed = |s: &mut Store| s.apt = vec![None, Some("failed")];
    let (ran, _) = run(failed, &["--yes"], line);
    assert!(
        ran.code == 1 && ran.err.contains("held packages"),
        "{ran:?}"
    );
}

/// Sent whole, its answer is not waited for once Ctrl-C is typed
#[cfg(unix)]
#[test]
fn stops_waiting_for_an_install() {
    let (stand, bodies) = store(|_| {});
    let file = std::env::temp_dir().join(format!("sbgate slow {}.zip", std::process::id()));
    std::fs::write(&file, "slow").unwrap();
    let mut child = stand.command(&[]).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    write!(input, "{PASSWORD}\npackage upload \"{}\"\n", file.display()).unwrap();
    let begun = std::time::Instant::now();
    while bodies.lock().unwrap().is_empty() && begun.elapsed() < Duration::from_secs(6) {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::remove_file(&file).unwrap();
    let id = child.id().to_string();
    assert!(
        Command::new("kill")
            .args(["-INT", &id])
            .status()
            .unwrap()
            .success()
    );
    drop(input);
    let o = child.wait_with_output().unwrap();
    let err = String::from_utf8(o.stderr).unwrap();
    assert!(
        err.contains("not waited for any longer, it goes on"),
        "{err}"
    );
    assert_eq!(o.status.code(), Some(0), "{err}");
    assert!(begun.elapsed() < Duration::from_secs(6), "{err}");
}

/* ---------------------------- a card's actions ---------------------------- */

/// A worker whose cards have actions. Each step of a run answers with the
/// next of `steps`, and what is sent is kept
struct Cards {
    steps: Vec<Value>,
    bodies: Bodies,
}

impl Engine for Cards {
    fn sent(&mut self, line: &str, body: &Value) -> Option<(&'static str, Value)> {
        if line.starts_with("GET") || line.starts_with("POST /auth") {
            let mut w = worker("a1", "router", "started");
            w["resources"] = json!({ "niceNow": 5, "limitsChanged": ["memoryMax"] });
            return (line == "GET /worker@a1").then(|| ("200 OK", json!({ "payload": w })));
        }
        let sent = (line.to_owned(), body.clone());
        self.bodies.lock().unwrap().push(sent);
        let mut w = worker("a1", "router", "started");
        /* Given back, but where a step says that it cannot be */
        if line.ends_with("/resources/apply") && !self.steps.is_empty() {
            w["resources"] = self.steps.remove(0);
        }
        Some(match line {
            "POST /worker@a1/dashboards/actions" => ("200 OK", self.steps.remove(0)),
            _ => ("200 OK", json!({ "payload": w })),
        })
    }

    fn asked(&mut self, event: &str, _: &[Value]) -> (Value, Vec<Then>) {
        let all = json!({ "live": true,
            "dashboards": [{ "title": "Ops", "widgets": [{ "path": "ops/beds", "title": "Beds",
                "type": "core.card@1", "properties": { "actions": [
                    { "name": "free", "label": { "en": "Free it" } },
                    { "name": "define", "label": "Define" }] } }] }],
            "data": { "ops/beds": { "kind": "table", "rows": [
                { "key": "b1", "row": { "bed": 1 }, "actions": ["free"] },
                { "key": "b2", "row": { "bed": 2 }, "actions": [] }] } } });
        match event {
            "worker/listen-dashboards" => (all, vec![]),
            _ => (some(), vec![]),
        }
    }
}

const RUN: &str = "worker dashboard action run router ops/beds b1 free";

fn cards(steps: Value) -> (Stand, Bodies) {
    let bodies = Bodies::default();
    let engine = Cards {
        steps: steps.as_array().unwrap().clone(),
        bodies: bodies.clone(),
    };
    (Stand::new(engine), bodies)
}

fn bodies_of(bodies: &Bodies) -> Vec<Value> {
    let bodies = bodies.lock().unwrap();
    bodies.iter().map(|(_, body)| body.clone()).collect()
}

#[test]
fn runs_a_cards_action() {
    let (stand, bodies) =
        cards(json!([{ "status": "done", "message": { "en": "Bed 1 is free" } }]));
    let ran = stand.run(&[], &["worker dashboard action list router", RUN]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(
        ran.out.contains("ops/beds  b1    free    Free it"),
        "{ran:?}"
    );
    assert!(!ran.out.contains("b2") && ran.out.contains("Bed 1 is free"));
    assert_eq!(
        bodies_of(&bodies),
        [json!({ "widget": "ops/beds", "key": "b1", "action": "free" })]
    );
    /* How it ended is in the answer, not in its status */
    for (step, code, told) in [
        (
            json!({ "status": "failed", "code": "DASHBOARD_ACTION_FAILED", "message": "No bed" }),
            1,
            "No bed",
        ),
        (
            json!({ "status": "failed", "code": "DASHBOARD_ACTION_ROW_GONE" }),
            1,
            "no such action now",
        ),
        (json!({ "status": "unknown" }), 6, "may have been done"),
    ] {
        let (stand, bodies) = cards(json!([step]));
        let ran = stand.run(&[], &[RUN]);
        assert!(ran.code == code && ran.err.contains(told), "{ran:?}");
        assert_eq!(bodies_of(&bodies).len(), 1, "never run again");
    }
}

#[test]
fn gives_up_what_no_one_answers() {
    let sure = json!({ "status": "ask", "run": "r1", "ask": { "title": "Sure?" } });
    let fields = json!({ "status": "ask", "run": "r1", "ask": { "title": "Which?",
        "variables": { "bed": { "type": "integer" } } } });
    let (stand, bodies) = cards(json!([sure, { "status": "done" }]));
    let ran = stand.run(&["--yes"], &[RUN]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert_eq!(
        bodies_of(&bodies)[1],
        json!({ "run": "r1", "answer": true })
    );
    /* The next command is not taken for an answer */
    for (ask, args) in [(&sure, &[][..]), (&fields, &["--yes"][..])] {
        let (stand, bodies) = cards(json!([ask, { "status": "done", "message": "Left" }]));
        let ran = stand.run(args, &[RUN, "workers list"]);
        assert!(
            ran.code == 2 && ran.err.contains("no one is there") && ran.err.contains("Left"),
            "{ran:?}"
        );
        assert!(ran.out.contains("router"), "{ran:?}");
        assert_eq!(
            bodies_of(&bodies)[1],
            json!({ "run": "r1", "answer": null })
        );
    }
}

#[test]
fn gives_limits_again_and_clears_every_log() {
    let (stand, bodies) = cards(json!([]));
    let ran = stand.run(&[], &["worker show router", "worker apply-limits router"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(
        ran.out
            .contains("changed outside SyncBridge: priority, memoryMax"),
        "{ran:?}"
    );
    assert!(ran.out.contains("router: its priority and limits are as"));
    let sent = |bodies: &Bodies| bodies.lock().unwrap().last().unwrap().0.clone();
    assert_eq!(sent(&bodies), "POST /worker@a1/resources/apply");
    let (docker, _) = cards(json!([{ "niceNow": 5, "niceAtRestart": true }]));
    let ran = docker.run(&[], &["worker apply-limits router"]);
    assert!(
        ran.code == 1 && ran.err.contains("at its next start"),
        "{ran:?}"
    );
    let ran = stand.run(&[], &["system log clear --all"]);
    assert!(
        ran.code == 2 && ran.err.contains("each worker's"),
        "{ran:?}"
    );
    assert_eq!(bodies.lock().unwrap().len(), 1);
    assert_eq!(stand.run(&["-y"], &["system log clear --all"]).code, 0);
    assert_eq!(sent(&bodies), "DELETE /logs/all");
    assert_eq!(
        stand.run(&["-y"], &["system log clear --all router"]).code,
        2
    );
}

/// What its workers ask to be allowed, and its plugins. `old`: from before
/// any of it could be asked for
#[derive(Default)]
struct Allowing {
    bodies: Bodies,
    old: bool,
}

impl Allowing {
    fn router() -> Value {
        let mut w = worker("a1", "router", "started");
        w["networkRequests"] = json!(2);
        w["captures"] = json!({
            "waiting": [
                { "interface": "eth0", "filter": "tcp port 2575", "at": "2026-12-27T10:00:00Z" },
                { "interface": "eth0", "filter": "", "at": "2026-12-27T10:00:00Z" },
                { "interface": "eth1", "filter": "", "at": "2026-12-27T10:00:00Z" },
            ],
            "approved": [{ "interface": "lo", "filter": "udp", "by": "eve", "at": "2026-12-27T10:00:00Z" }],
            "refused": [{ "interface": "wlan0", "filter": "", "by": "eve", "at": "2026-12-27T10:00:00Z" }],
        });
        w
    }

    fn network() -> Value {
        json!({
            "rules": [
                { "id": "r-open", "direction": "out", "protocol": "any", "address": "any", "port": "any",
                  "allow": true, "at": "2026-12-27T10:00:00Z" },
                { "id": "r-no", "direction": "out", "protocol": "tcp", "address": "10.0.0.0/8", "port": "any",
                  "allow": false, "by": "eve", "at": "2026-12-27T10:00:00Z" },
            ],
            "requests": [{ "id": "q", "direction": "in", "protocol": "tcp", "address": "any", "port": "2575",
                "first": "2026-12-27T10:00:00Z", "last": "2026-12-27T10:00:00Z",
                "inConfiguration": true, "name": "lis.lab",
                "reason": { "tr": "HL7 alır", "en": "Takes HL7\u{1b}[2J" } }],
            "notHeld": "IN_CONTAINER",
        })
    }

    fn disk(pending: bool) -> Value {
        json!({ "whole": true, "isolated": true, "closable": true, "pending": pending, "user": "sbw-a1",
            "folders": [{ "path": "/srv/in", "access": "read", "by": "eve", "at": "2026-12-27T10:00:00Z",
                          "problem": "denied", "command": "setfacl -m u:sbw-a1:rx /srv/in" }] })
    }

    fn plugin(name: &str) -> Value {
        json!({ "name": name, "package": "@acme/audit", "version": "1.2.0", "title": "Audit",
            "enabled": true, "status": "approval", "settings": [], "permissions": ["log:read"],
            "needsApproval": { "permissions": ["network:connect"], "hosts": ["db.lab"] } })
    }
}

impl Engine for Allowing {
    fn sent(&mut self, line: &str, body: &Value) -> Option<(&'static str, Value)> {
        let (method, path) = line.split_once(' ')?;
        if method == "POST" && !path.starts_with("/auth") {
            let sent = (line.to_owned(), body.clone());
            self.bodies.lock().unwrap().push(sent);
        }
        let of = |payload: Value| Some(("200 OK", json!({ "payload": payload })));
        if self.old && (path.ends_with("/network") || path.contains("/captures/")) {
            /* As 1.44.1 answers a path it does not have */
            let told = json!({ "errors": [{ "message": format!("Cannot {method} /api{path}"),
                "severity": "error", "code": "NotFoundException" }] });
            return Some(("404 Not Found", told));
        }
        match path {
            "/worker@a1" => of(Self::router()),
            "/worker@a1/network" | "/worker@a1/network/remove" => of(Self::network()),
            "/worker@a1/network/add" if body["rules"][0]["port"] == "81" => Some((
                "422 Unprocessable Entity",
                json!({ "errors": [{ "message": "Saved, but not applied yet: nft",
                                     "code": "NETWORK_NOT_APPLIED" }] }),
            )),
            "/worker@a1/network/add" => of(Self::network()),
            "/worker@a1/disk" => of(Self::disk(false)),
            p if p.starts_with("/worker@a1/disk/") => of(Self::disk(true)),
            p if p.starts_with("/worker@a1/captures/") => of(Self::router()),
            "/settings/plugins" => of(json!([Self::plugin("audit"), Self::plugin("broken")])),
            "/settings/plugins/audit/approve" => of(Self::plugin("audit")),
            "/settings/plugins/audit/turn-on" => Some((
                "200 OK",
                json!({ "result": "active", "plugin": { "questions": [{ "title": "The license" }] } }),
            )),
            "/settings/plugins/broken/turn-on" => Some((
                "200 OK",
                json!({ "result": "failed", "plugin": { "error": "no such table" } }),
            )),
            _ => None,
        }
    }

    fn asked(&mut self, event: &str, _: &[Value]) -> (Value, Vec<Then>) {
        match event {
            "workers/listen" => (json!([Self::router()]), vec![]),
            _ => (Value::Null, vec![]),
        }
    }
}

fn allowing(options: &[&str], lines: &[&str]) -> (Ran, Vec<(String, Value)>) {
    let bodies = Bodies::default();
    let stand = Stand::new(Allowing {
        bodies: bodies.clone(),
        old: false,
    });
    let ran = stand.run(options, lines);
    let sent = bodies.lock().unwrap().clone();
    (ran, sent)
}

/// The id of what is listed so
fn permission(what: &str) -> String {
    let (ran, _) = allowing(&["--json"], &["worker permission list router"]);
    let told: Value = serde_json::from_str(&ran.out).unwrap();
    let all = told["permissions"].as_array().unwrap();
    let one = all.iter().find(|p| p["what"] == what);
    let one = one.unwrap_or_else(|| panic!("{what}: {told:#}"));
    one["id"].as_str().unwrap().to_owned()
}

#[test]
fn tells_what_a_worker_is_allowed() {
    let (ran, sent) = allowing(
        &[],
        &[
            "worker permission list router",
            "worker show router",
            "plugin list",
            "plugin show audit",
        ],
    );
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(sent.is_empty());
    for told in [
        "waiting network in tcp any 2575 2026-12-27 10:00:00 Takes HL7, in its settings as lis.lab",
        "waiting capture eth0, tcp port 2575 2026-12-27 10:00:00",
        "allowed network out any any any 2026",
        "allowed disk the whole disk ",
        "allowed disk /srv/in, read eve 2026-12-27 10:00:00 its user may not reach it",
        "allowed capture lo, udp eve",
        "refused network out tcp 10.0.0.0/8 any eve",
        "refused capture wlan0, everything eve",
    ] {
        let squeezed = ran.out.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(squeezed.contains(told), "{told}\n{}", ran.out);
    }
    for told in [
        "2 network connections, 3 packet captures",
        "waits for approval  network:connect (hosts: db.lab)",
        "Needs:       log:read\n",
    ] {
        assert!(ran.out.contains(told), "{told}\n{}", ran.out);
    }
    let waits = "router: waits for approval of 2 network connections, 3 packet captures";
    assert!(ran.err.contains(waits), "{}", ran.err);
    let not_held = "hold nothing back on this machine: SyncBridge runs in a container";
    assert!(ran.err.contains(not_held), "{}", ran.err);
    assert!(ran.err.contains("worker permission allow router <id>"));
    let id = permission("lo, udp");
    assert!(ran.out.contains(&format!("{id}  allowed")), "{}", ran.out);
}

#[test]
fn allows_and_takes_back() {
    let of = |does: &str, what: &str| {
        let id = permission(what);
        /* As much of it as one types */
        format!("worker permission {does} router {}", &id[..5])
    };
    let answers = [
        of("allow", "in tcp any 2575"),
        of("refuse", "in tcp any 2575"),
        of("revoke", "out any any any"),
        of("revoke", "/srv/in, read"),
        of("revoke", "the whole disk"),
        of("allow", "eth0, everything"),
        of("refuse", "eth1, everything"),
        of("revoke", "lo, udp"),
        of("revoke", "wlan0, everything"),
    ];
    let given = [
        "worker permission allow router network out tcp 10.0.0.5 5432",
        "worker permission refuse router network in udp 10.0.0.0/8 any --close-rest",
        "worker permission allow router disk /srv/in/ write",
        "worker permission allow router whole-disk",
        "plugin approve audit",
        "plugin enable audit",
    ];
    let lines = answers.iter().map(String::as_str).chain(given);
    let (ran, sent) = allowing(&["--yes"], &lines.collect::<Vec<_>>());
    let of = |what: &str| format!("POST /worker@a1/{what}");
    let rule = |direction: &str, protocol: &str, address: &str, port: &str, allow: bool| {
        json!({ "direction": direction, "protocol": protocol, "address": address, "port": port,
                "allow": allow })
    };
    let capture = |interface: &str| json!({ "interface": interface, "filter": "" });
    let add = |rule: Value, close: bool| json!({ "rules": [rule], "closeOpen": close });
    let expected = [
        (
            of("network/add"),
            add(rule("in", "tcp", "any", "2575", true), false),
        ),
        (
            of("network/add"),
            add(rule("in", "tcp", "any", "2575", false), false),
        ),
        (of("network/remove"), json!({ "id": "r-open" })),
        (of("disk/remove"), json!({ "path": "/srv/in" })),
        (of("disk/whole"), json!({ "open": false })),
        (of("captures/approve"), capture("eth0")),
        (of("captures/refuse"), capture("eth1")),
        (of("captures/revoke"), json!({ "interface": "lo" })),
        (of("captures/forget"), capture("wlan0")),
        (
            of("network/add"),
            add(rule("out", "tcp", "10.0.0.5", "5432", true), false),
        ),
        (
            of("network/add"),
            add(rule("in", "udp", "10.0.0.0/8", "any", false), true),
        ),
        (
            of("disk/add"),
            json!({ "path": "/srv/in/", "access": "write" }),
        ),
        (of("disk/whole"), json!({ "open": true })),
        ("POST /settings/plugins/audit/approve".into(), json!({})),
        ("POST /settings/plugins/audit/turn-on".into(), json!({})),
    ];
    assert_eq!(sent, expected, "{ran:?}");
    assert_eq!(ran.code, 0, "{ran:?}");
    for told in [
        "router: in tcp any 2575 allowed",
        "router: in tcp any 2575 refused",
        "router: out any any any is no longer allowed by a rule",
        "router: /srv/in is taken back",
        "router: eth0, everything may be captured",
        "router: out tcp 10.0.0.5 5432 allowed",
        "Taken when it starts again: worker restart router",
        "Taken when SyncBridge restarts: system restart",
        "One that runs goes on until it ends",
        "audit: runs",
    ] {
        assert!(ran.out.contains(told), "{told}\n{ran:?}");
    }
    for told in [
        "also where this allows it: out tcp 10.0.0.0/8 any",
        "Everything going out is allowed to it already",
        "It asks: The license (`plugin answer audit`)",
        "/srv/in: its user may not reach it",
        "reach /srv/in, run on the host: setfacl -m u:sbw-a1:rx /srv/in",
    ] {
        assert!(ran.err.contains(told), "{told}\n{ran:?}");
    }
}

/// What opens the most, or cuts all the rest, is asked first: here no one is
/// there to answer
#[test]
fn asks_before_it_opens_or_cuts_much() {
    let of =
        |does: &str, what: &str| format!("worker permission {does} router {}", permission(what));
    for line in [
        "worker permission allow router network in tcp any 80",
        "worker permission allow router network in tcp 0.0.0.0/0 80",
        "worker permission allow router network out any ::/0 443",
        "worker permission refuse router network in tcp any 2575",
        "worker permission refuse router network out any any any",
        "worker permission allow router network out tcp 10.0.0.5 80 --close-rest",
        "worker permission allow router whole-disk",
        &of("allow", "in tcp any 2575"),
        &of("allow", "eth1, everything"),
        &of("refuse", "in tcp any 2575"),
        &of("revoke", "out any any any"),
        &of("revoke", "the whole disk"),
        &of("revoke", "/srv/in, read"),
        &of("revoke", "lo, udp"),
        "plugin approve audit",
        "plugin enable audit",
    ] {
        let (ran, sent) = allowing(&[], &[line]);
        assert_eq!(ran.code, 2, "{line}: {ran:?}");
        assert!(ran.err.contains("--yes"), "{line}: {ran:?}");
        assert!(sent.is_empty(), "{line}: {sent:?}");
    }
}

#[test]
fn allows_nothing_that_is_not_plain() {
    let of =
        |does: &str, what: &str| format!("worker permission {does} router {}", permission(what));
    for (line, code, told) in [
        (
            "worker permission allow router network out tcp 10.0.0.5",
            2,
            "<PORT>",
        ),
        (
            "worker permission allow router 000000",
            1,
            "no permission with the id 000000",
        ),
        /* Too short to be meant */
        ("worker permission allow router 00", 1, "no permission"),
        (
            &of("allow", "lo, udp"),
            1,
            "waits for no answer: it is allowed already",
        ),
        (
            &of("revoke", "eth1, everything"),
            1,
            "`worker permission allow` or `refuse` gives it",
        ),
        (
            "worker permission allow router network out sctp 10.0.0.5 80",
            2,
            "tcp, udp, any",
        ),
        (
            "worker permission allow router 4f2a out tcp 10.0.0.5 80",
            2,
            "4f2a is no kind",
        ),
        (
            "worker permission refuse router disk /srv/in read",
            2,
            "worker permission revoke router <id>",
        ),
        (
            "worker permission network show router",
            2,
            "Permissions are one list",
        ),
        ("plugin enable aud", 1, "Did you mean audit?"),
    ] {
        let (ran, sent) = allowing(&["--yes"], &[line]);
        assert_eq!(ran.code, code, "{line}: {ran:?}");
        assert!(ran.err.contains(told), "{line}: {ran:?}");
        assert!(sent.is_empty(), "{line}: {sent:?}");
    }
    /* Sent, and not as it was wished */
    for (line, told) in [
        (
            "worker permission allow router network out tcp 10.0.0.5 81",
            "Saved, but not applied yet",
        ),
        ("plugin enable broken", "not running: no such table"),
    ] {
        let (ran, sent) = allowing(&["--yes"], &[line]);
        assert_eq!((ran.code, sent.len()), (1, 1), "{line}: {ran:?}");
        assert!(ran.err.contains(told), "{line}: {ran:?}");
    }
}

#[test]
fn knows_an_engine_too_old_to_ask() {
    let stand = Stand::new(Allowing {
        old: true,
        ..Allowing::default()
    });
    let refuse = format!(
        "worker permission refuse router {}",
        permission("eth1, everything")
    );
    let ran = stand.run(&[], &[&refuse]);
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(ran.err.contains("The engine is too old for it"), "{ran:?}");
    /* What it can tell is told */
    let ran = stand.run(&[], &["worker permission list router"]);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(ran.out.contains("eth1, everything"), "{ran:?}");
    assert!(
        ran.err.contains("allowed of the network is not told"),
        "{ran:?}"
    );
}
