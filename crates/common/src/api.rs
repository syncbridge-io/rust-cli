use std::cell::Cell;
use std::fs::File;
use std::io::{self, Cursor, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use ureq::http::{Method, Request, Response, Uri};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::{Agent, Body, SendBody};

use crate::busy;
use crate::error::{Exit, Failure, Result};
use crate::output::{changing, note};
use crate::pace::{paced, sleep};

/// What an access token begins with
pub const TOKEN_PREFIX: &str = "sbpat_";
/// What a person's sign-in from `sbgate` begins with
pub const SIGN_IN_PREFIX: &str = "sbgs_";
pub const DEFAULT_URL: &str = "https://api.syncbridge.io/v1";

/* A host is asked for up to 30 seconds, for some changes 90, and more than
 * once for one: given up sooner, a change made would be told as not known */
const READ_TIME: Duration = Duration::from_secs(60);
const CHANGE_TIME: Duration = Duration::from_secs(240);
/// For what is answered once packages are installed, or apt was asked
pub const INSTALL_TIME: Duration = Duration::from_secs(12 * 60);
const UPLOAD_TIME: Duration = Duration::from_secs(60 * 60);
const ANSWER_MAX: u64 = 64 * 1024 * 1024;
const MOST_WAITS: u32 = 5;

/// The program that asks, as it tells itself: `name/version`
static PROGRAM: OnceLock<&str> = OnceLock::new();

pub fn asks_as(program: &'static str) {
    let _ = PROGRAM.set(program);
}

/// What a request does if it goes through: when no answer comes, a change
/// may have been made all the same
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Does {
    Read,
    Change,
}

/// What tells the server who asks
#[derive(Clone)]
pub enum Credential {
    /// An access token, for Console's API
    Token(String),
    /// A sign-in's cookie, for an engine
    Cookie(String),
}

#[derive(Clone)]
pub struct Api {
    agent: Agent,
    base: String,
    credential: Credential,
    /// An engine reached through Console's gate, which answers for itself too
    gate: Option<Arc<Gate>>,
}

type Link = Box<dyn Fn() -> Result<String> + Send + Sync>;

thread_local! {
    static STOPS: Cell<Option<fn() -> bool>> = const { Cell::new(None) };
}

/// Until it is dropped, nothing more is read on this thread once `stop` says
/// so. For what only reads: a change is followed to its end
pub struct Stops(());

pub fn stops_when(stop: fn() -> bool) -> Stops {
    STOPS.set(Some(stop));
    Stops(())
}

impl Drop for Stops {
    fn drop(&mut self) {
        STOPS.set(None);
    }
}

/// What the gate gave for a host. All that ask share it: it may end before
/// they do, and is then asked for anew
struct Gate {
    cookie: Mutex<String>,
    /// One asks for a new cookie, the others wait for that one
    asking: Mutex<()>,
    /// Asks Console for a link to the host, taken once
    link: Link,
    /// The host's own address there, as a path
    own: String,
}

fn locked<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|e| e.into_inner())
}

/// Who asks, as `asks_as` was told
pub(crate) fn asks_by() -> &'static str {
    PROGRAM.get().copied().unwrap_or("syncbridge-cli")
}

pub(crate) fn tls(own: bool) -> TlsConfig {
    TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .root_certs(RootCerts::PlatformVerifier)
        .disable_verification(own)
        .build()
}

/// `own`: an engine of this machine, whose certificate no one vouches for
fn agent(base: &str, own: bool) -> Agent {
    let mut config = Agent::config_builder();
    if is_here(base) {
        /* What is for this machine does not leave it for a proxy */
        config = config.proxy(None);
    }
    config
        .tls_config(tls(own))
        .user_agent(asks_by())
        .http_status_as_error(false)
        /* The token goes where it was given for, nowhere else */
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_connect(Some(Duration::from_secs(15)))
        .max_idle_age(Duration::from_secs(4))
        .build()
        .new_agent()
}

impl Api {
    pub fn new(base: String, credential: Credential) -> Self {
        let own = matches!(credential, Credential::Cookie(_)) && is_here(&base);
        Self {
            agent: agent(&base, own),
            base,
            credential,
            gate: None,
        }
    }

    /// An engine, for what it tells anyone
    pub fn signed_out(base: String) -> Self {
        Self::new(base, Credential::Cookie(String::new()))
    }

    /// Signs in to an engine: what goes on from there, and its user
    pub fn sign_in(base: String, user: &str, password: &str) -> Result<(Self, Value)> {
        let mut api = Self::signed_out(base);
        let url = format!("{}/auth/login", api.base);
        let body = serde_json::json!({ "username": user, "password": password });
        let answer = api.send(READ_TIME, Does::Read, &Method::POST, &url, Some(&body))?;
        let cookie = cookie_of(&answer);
        let mut user = read(Does::Read, answer, false)?;
        api.credential = Credential::Cookie(cookie.ok_or_else(not_ours)?);
        Ok((api, user["payload"].take()))
    }

    /// The engine of a host of Console's. `link` asks Console for the way to
    /// it, now and again when the gate knows its cookie no more
    pub fn through_gate(
        host: &str,
        link: impl Fn() -> Result<String> + Send + Sync + 'static,
    ) -> Result<Self> {
        let first = link()?;
        let own = format!("/console/hosts/{host}/ui/");
        let mut api = Self::signed_out(format!("{}api", place_told(&first, &own)?));
        let gate = Gate {
            cookie: Mutex::default(),
            asking: Mutex::default(),
            link: Box::new(link),
            own,
        };
        let cookie = api.trade(&first)?;
        *locked(&gate.cookie) = cookie;
        api.gate = Some(Arc::new(gate));
        Ok(api)
    }

    /// A link is taken once, and traded at the gate for a cookie
    fn trade(&self, link: &str) -> Result<String> {
        let mut clean = self.clone();
        (clean.gate, clean.credential) = (None, Credential::Cookie(String::new()));
        let answer = clean.send(READ_TIME, Does::Read, &Method::GET, link, None)?;
        match (answer.status().is_redirection(), cookie_of(&answer)) {
            (true, Some(cookie)) => Ok(cookie),
            _ => {
                read(Does::Read, answer, true)?;
                Err(not_ours())
            }
        }
    }

    /// Another cookie of the gate's, `known` being taken no more. Whoever
    /// asked meanwhile has it already
    pub fn renew(&self, known: &str) -> Result<()> {
        let Some(gate) = &self.gate else {
            return Err(not_ours());
        };
        let _asking = locked(&gate.asking);
        if *locked(&gate.cookie) != known {
            return Ok(());
        }
        self.enter(gate)
    }

    /// For whoever signed in to Console just now. Refused, nothing goes on by
    /// the cookie of the one before
    pub fn enter_anew(&self) -> Result<()> {
        let Some(gate) = &self.gate else {
            return Err(not_ours());
        };
        let _asking = locked(&gate.asking);
        locked(&gate.cookie).clear();
        self.enter(gate)
    }

    fn enter(&self, gate: &Gate) -> Result<()> {
        let link = (gate.link)()?;
        if format!("{}api", place_told(&link, &gate.own)?) != self.base {
            return Err(Failure::new(
                Exit::NotReached,
                "The host is at another address by now: connect to it again",
            ));
        }
        let cookie = self.trade(&link)?;
        *locked(&gate.cookie) = cookie;
        Ok(())
    }

    /// Whether Console's gate is between
    pub fn is_through_gate(&self) -> bool {
        self.gate.is_some()
    }

    /// The sign-in's cookie, for the socket beside this API
    pub fn cookie(&self) -> String {
        match (&self.gate, &self.credential) {
            (Some(gate), _) => locked(&gate.cookie).clone(),
            (None, Credential::Cookie(cookie)) => cookie.clone(),
            (None, Credential::Token(_)) => String::new(),
        }
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn get(&self, path: &str) -> Result<Value> {
        self.call(Does::Read, Method::GET, path, &[], None)
    }

    pub fn list(&self, path: &str, query: &[(&str, String)]) -> Result<Vec<Value>> {
        list_of(self.call(Does::Read, Method::GET, path, query, None)?)
    }

    pub fn call(
        &self,
        does: Does,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<Value> {
        let time = match does {
            Does::Read => READ_TIME,
            Does::Change => CHANGE_TIME,
        };
        self.call_within(time, does, method, path, query, body)
    }

    /// `call`, for what takes its time to answer
    pub fn call_within(
        &self,
        time: Duration,
        does: Does,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<Value> {
        if does == Does::Read && STOPS.get().is_some_and(|stop| stop()) {
            return Err(Failure::failed("Stopped"));
        }
        let _busy = busy::begin();
        let mut url = format!("{}{path}", self.base);
        for (i, (name, value)) in query.iter().enumerate() {
            url.push(if i == 0 { '?' } else { '&' });
            url.push_str(name);
            url.push('=');
            url.push_str(&encode(value));
        }
        if does == Does::Change {
            changing();
        }
        let (mut waits, mut renewed) = (0, false);
        loop {
            let cookie = self.cookie();
            let answer = self.send(time, does, &method, &url, body)?;
            /* The gate's own: nothing was passed on to the host */
            if self.gate.is_some() && !renewed && refused_by_gate(&answer) {
                renewed = true;
                self.renew(&cookie)?;
                continue;
            }
            /* Refused before anything was done: safe to send again */
            if answer.status().as_u16() == 429 && waits < MOST_WAITS {
                waits += 1;
                let seconds = answer
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok()?.trim().parse::<u64>().ok())
                    .unwrap_or(5)
                    .clamp(1, 90);
                note(&format!("Too many requests: waiting {seconds} s"));
                sleep(Duration::from_secs(seconds));
                continue;
            }
            return read(does, answer, self.gate.is_some());
        }
    }

    /// A file, as a form sends it: read as it is sent, never whole in memory.
    /// One not sent whole changes nothing; `stop` ends it on the way
    pub fn upload(&self, path: &str, file: &Path, kind: &str, stop: fn() -> bool) -> Result<Value> {
        let cookie = self.cookie();
        match self.upload_once(path, file, kind, stop) {
            Err(e) if e.code.as_deref() == Some(GATE_SIGNED_OUT) => {
                self.renew(&cookie)?;
                self.upload_once(path, file, kind, stop)
            }
            ended => ended,
        }
    }

    fn upload_once(
        &self,
        path: &str,
        file: &Path,
        kind: &str,
        stop: fn() -> bool,
    ) -> Result<Value> {
        let called = file.display();
        let not_read = |e: io::Error| Failure::usage(format!("{called} is not read: {e}"));
        let opened = File::open(file).map_err(not_read)?;
        let about = opened.metadata().map_err(not_read)?;
        if !about.is_file() || about.len() == 0 {
            return Err(Failure::usage(format!(
                "{called} is not a file, or is empty"
            )));
        }
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let name: String = name
            .chars()
            .map(|c| if c.is_control() || c == '"' { '_' } else { c })
            .collect();
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let edge = format!(
            "sb-{}-{}",
            std::process::id(),
            now.unwrap_or_default().as_nanos()
        );
        let head = format!(
            "--{edge}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\
             Content-Type: {kind}\r\n\r\n"
        );
        let tail = format!("\r\n--{edge}--\r\n");
        let length = head.len() as u64 + about.len() + tail.len() as u64;
        let whole = Arc::new(AtomicBool::new(false));
        let body = Sent {
            /* No more than was told of, should it grow meanwhile */
            from: Cursor::new(head)
                .chain(opened.take(about.len()))
                .chain(Cursor::new(tail)),
            left: length,
            whole: whole.clone(),
            stop,
        };
        changing();
        let request = self
            .request(&Method::POST, &format!("{}{path}", self.base))
            .header(
                "Content-Type",
                format!("multipart/form-data; boundary={edge}"),
            )
            .header("Content-Length", length)
            .body(SendBody::from_owned_reader(body))
            .map_err(|e| Failure::usage(format!("Not a request to send: {e}")))?;
        match self.run(request, UPLOAD_TIME) {
            Ok(answer) => read(Does::Change, answer, self.gate.is_some()),
            Err(e) if whole.load(Ordering::Relaxed) || never_left(&e) => {
                Err(not_answered(Does::Change, &self.base, &e))
            }
            Err(_) if stop() => Err(Failure::failed(
                "Stopped: not sent whole, nothing was changed",
            )),
            Err(e) => Err(Failure::failed(format!(
                "Not sent whole, or refused on the way; nothing was changed: {e}"
            ))),
        }
    }

    fn request(&self, method: &Method, url: &str) -> ureq::http::request::Builder {
        let request = Request::builder()
            .method(method.clone())
            .uri(url)
            .header("Accept", "application/json");
        if let Credential::Token(token) = &self.credential {
            return request.header("Authorization", format!("Bearer {token}"));
        }
        match self.cookie() {
            cookie if cookie.is_empty() => request,
            cookie => request.header("Cookie", cookie),
        }
    }

    fn send(
        &self,
        time: Duration,
        does: Does,
        method: &Method,
        url: &str,
        body: Option<&Value>,
    ) -> Result<Response<Body>> {
        let _busy = busy::begin();
        let time = paced(time);
        let request = self.request(method, url);
        let wrong = |e: ureq::http::Error| Failure::usage(format!("Not a request to send: {e}"));
        let sent = match body {
            Some(body) => {
                let request = request
                    .header("Content-Type", "application/json")
                    .body(body.to_string())
                    .map_err(wrong)?;
                self.run(request, time)
            }
            /* With its length, 0: with no body told it would go in chunks, and a
             * server that answers before the last one is read may close on it */
            None if matches!(*method, Method::POST | Method::PUT | Method::PATCH) => {
                self.run(request.body("").map_err(wrong)?, time)
            }
            None => self.run(request.body(()).map_err(wrong)?, time),
        };
        sent.map_err(|e| not_answered(does, &self.base, &e))
    }

    fn run<B: ureq::AsSendBody>(
        &self,
        request: Request<B>,
        time: Duration,
    ) -> std::result::Result<Response<Body>, ureq::Error> {
        let configured = self
            .agent
            .configure_request(request)
            .timeout_global(Some(time))
            .build();
        self.agent.run(configured)
    }
}

/// A form, as a sign-in's server takes it: its status, and what it answers
pub fn post_form(url: &str, fields: &[(&str, &str)]) -> Result<(u16, Value)> {
    let _busy = busy::begin();
    let form: Vec<String> = fields
        .iter()
        .map(|(name, value)| format!("{name}={}", encode(value)))
        .collect();
    let mut answer = agent(url, false)
        .post(url)
        .config()
        .timeout_global(Some(paced(READ_TIME)))
        .build()
        .header("Accept", "application/json")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .send(form.join("&"))
        .map_err(|e| not_answered(Does::Read, url, &e))?;
    let status = answer.status().as_u16();
    let body = answer.body_mut().read_to_vec().unwrap_or_default();
    Ok((status, serde_json::from_slice(&body).unwrap_or_default()))
}

/// The cookies an answer sets, as they are sent back
fn cookie_of(answer: &Response<Body>) -> Option<String> {
    let cookies: Vec<_> = answer
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|c| c.to_str().ok()?.split(';').next())
        .map(str::trim)
        .collect();
    (!cookies.is_empty()).then(|| cookies.join("; "))
}

/// Where a link of Console's leads: to the host's own address alone
fn place_told<'a>(link: &'a str, own: &str) -> Result<&'a str> {
    let place = link.split_once('?').map(|(place, _)| place);
    place
        .filter(|p| is_safe(p) && p.parse::<Uri>().is_ok_and(|u| u.path().ends_with(own)))
        .ok_or_else(|| {
            Failure::new(
                Exit::NotReached,
                "Console gave an address that is not the host's: not gone to",
            )
        })
}

fn refused_by_gate(answer: &Response<Body>) -> bool {
    answer.status().as_u16() == 401 && is_plain(answer)
}

fn is_plain(answer: &Response<Body>) -> bool {
    let kind = answer.headers().get("content-type");
    kind.is_some_and(|t| t.as_bytes().starts_with(b"text/plain"))
}

fn not_ours() -> Failure {
    Failure::new(
        Exit::NotReached,
        "The answer is not SyncBridge's: is the address right?",
    )
}

/// What takes its time to answer, asked beside: Ctrl-C goes back to the
/// prompt, `None`, and what was asked goes on
pub fn wait_for<T: Send + 'static>(
    api: &Api,
    stopped: fn() -> bool,
    ask: impl FnOnce(&Api) -> Result<T> + Send + 'static,
) -> Result<Option<T>> {
    let (api, (tell, told)) = (api.clone(), mpsc::channel());
    std::thread::spawn(move || tell.send(ask(&api)));
    let mut left = 10;
    loop {
        match told.recv_timeout(Duration::from_millis(50)) {
            Ok(answer) => return answer.map(Some),
            /* A file on its way ends by itself, and tells so */
            Err(RecvTimeoutError::Timeout) if stopped() => {
                left -= 1;
                if left == 0 {
                    return Ok(None);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(Failure::new(Exit::Unknown, "How it ended is not known"));
            }
        }
    }
}

/// What is sent of a file, and whether all of it was
struct Sent<R> {
    from: R,
    left: u64,
    whole: Arc<AtomicBool>,
    stop: fn() -> bool,
}

impl<R: Read> Read for Sent<R> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        if (self.stop)() {
            return Err(io::Error::other("stopped"));
        }
        let read = self.from.read(into)?;
        self.left = self.left.saturating_sub(read as u64);
        if self.left == 0 {
            self.whole.store(true, Ordering::Relaxed);
        } else if read == 0 && !into.is_empty() {
            return Err(io::Error::other("the file became shorter meanwhile"));
        }
        Ok(read)
    }
}

/// No answer: whether the request had left tells what may have been done
fn not_answered(does: Does, base: &str, e: &ureq::Error) -> Failure {
    let host = place_of(base);
    let why = match e {
        ureq::Error::Timeout(_) => "it did not answer in time".to_owned(),
        ureq::Error::HostNotFound => "no such address".to_owned(),
        ureq::Error::Io(e) => e.to_string(),
        e => e.to_string(),
    };
    if does == Does::Read || never_left(e) {
        return Failure::new(Exit::NotReached, format!("{host} was not reached: {why}"));
    }
    not_known(format!("{host} gave no answer: {why}"))
}

fn never_left(e: &ureq::Error) -> bool {
    use ureq::Timeout::{Connect, Resolve};
    match e {
        ureq::Error::HostNotFound
        | ureq::Error::ConnectionFailed
        | ureq::Error::BadUri(_)
        | ureq::Error::InvalidProxyUrl
        | ureq::Error::ConnectProxyFailed(_)
        | ureq::Error::Tls(_)
        | ureq::Error::Rustls(_)
        | ureq::Error::Timeout(Connect | Resolve) => true,
        ureq::Error::Io(e) => {
            matches!(
                e.kind(),
                io::ErrorKind::ConnectionRefused
                    | io::ErrorKind::NetworkUnreachable
                    | io::ErrorKind::HostUnreachable
            ) || e.to_string().starts_with("failed to lookup address")
                || matches!(
                    e.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>()),
                    Some(rustls::Error::InvalidCertificate(_))
                )
        }
        _ => false,
    }
}

fn not_known(why: String) -> Failure {
    Failure::new(
        Exit::Unknown,
        format!("{why}. The change may have been made all the same: look before trying again"),
    )
}

fn read(does: Does, mut answer: Response<Body>, gate: bool) -> Result<Value> {
    let status = answer.status().as_u16();
    let bytes = answer
        .body_mut()
        .with_config()
        .limit(ANSWER_MAX)
        .read_to_vec();
    let body = match &bytes {
        Ok(bytes) if bytes.is_empty() => Some(Value::Null),
        Ok(bytes) => serde_json::from_slice::<Value>(bytes).ok(),
        Err(_) => None,
    };
    if (200..300).contains(&status) {
        return match body {
            Some(body) => Ok(body),
            None if does == Does::Change => {
                Err(not_known(format!("Answered {status}, but not readably")))
            }
            None => Err(Failure::new(
                Exit::NotReached,
                "The answer is not SyncBridge's: is the address right?",
            )),
        };
    }
    let plain = is_plain(&answer);
    if gate && body.is_none() && plain {
        let said = bytes.unwrap_or_default();
        return Err(refused(
            does,
            status,
            Some(&gate_said(status, &String::from_utf8_lossy(&said))),
        ));
    }
    Err(refused(does, status, body.as_ref()))
}

const GATE_SIGNED_OUT: &str = "GATE_SIGNED_OUT";

/// The gate refuses in a plain line, as a page shows it: told as the API
/// would. With no link to the host, nothing was passed on to it
fn gate_said(status: u16, said: &str) -> Value {
    let code = match status {
        401 => GATE_SIGNED_OUT,
        403 => "NO_PERMISSION",
        503 => "HOST_NOT_CONNECTED",
        _ => "GATE",
    };
    serde_json::json!({ "errors": [{ "message": said.trim(), "code": code }] })
}

/// An error answered: `{ errors: [{ message, code }] }`
fn refused(does: Does, status: u16, body: Option<&Value>) -> Failure {
    let errors = body.and_then(|b| b["errors"].as_array());
    let first = errors.and_then(|e| e.first());
    let code = first.and_then(|e| e["code"].as_str()).map(str::to_owned);
    let message = body.and_then(errors_told).unwrap_or_else(|| {
        format!("Answered {status}, not as SyncBridge's API does: is the address right?")
    });
    let code_text = code.as_deref().unwrap_or("");
    let mut failure = match (status, code_text) {
        (_, "HOST_NOT_CONNECTED") => Failure::new(Exit::NotReached, message),
        (500.., _) if does == Does::Change => not_known(message),
        (502..=504, "HOST_ERROR" | "HOST_ANSWER_TOO_LARGE") => Failure::failed(message),
        (502..=504, _) => Failure::new(Exit::NotReached, message),
        (401, _) | (_, "ADDRESS_NOT_ALLOWED" | "ACCOUNT_SUSPENDED") => {
            Failure::new(Exit::NoToken, message)
        }
        /* Console's, and an engine's own two */
        (_, "NO_PERMISSION") | (403, "FORBIDDEN" | "ForbiddenError") => {
            Failure::new(Exit::NoPermission, message)
        }
        _ => Failure::failed(message),
    };
    failure.code = code;
    failure.status = Some(status);
    let details = first.map(|e| e["details"].clone());
    failure.details = details.filter(|d| !d.is_null()).map(Box::new);
    failure
}

/// `{ errors: [{ message, details: [{ message }] }] }`: what they say, the
/// details a message does not tell itself with it
pub fn errors_told(answer: &Value) -> Option<String> {
    let said: Vec<String> = answer["errors"]
        .as_array()?
        .iter()
        .filter_map(|e| {
            let message = e["message"].as_str()?;
            let details = e["details"].as_array().into_iter().flatten();
            let more: Vec<_> = details
                .filter_map(|d| d["message"].as_str())
                .filter(|d| !message.contains(d))
                .collect();
            Some(if more.is_empty() {
                message.to_owned()
            } else {
                format!("{message}: {}", more.join("; "))
            })
        })
        .collect();
    (!said.is_empty()).then(|| said.join("; "))
}

/// A list comes in `payload`
pub fn list_of(answer: Value) -> Result<Vec<Value>> {
    let list = match answer {
        Value::Object(mut fields) => fields.remove("payload"),
        other => Some(other),
    };
    match list {
        Some(Value::Array(list)) => Ok(list),
        Some(Value::Null) | None => Ok(vec![]),
        Some(_) => Err(Failure::new(
            Exit::NotReached,
            "The answer is not SyncBridge's: is the address right?",
        )),
    }
}

/// As one segment of a path, or a query's value, whatever is in it
pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'~' => out.push(b as char),
            b'.' if text != "." && text != ".." => out.push('.'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn place_of(base: &str) -> String {
    base.parse::<Uri>()
        .ok()
        .and_then(|u| u.authority().map(|a| a.to_string()))
        .unwrap_or_else(|| base.to_owned())
}

/// An address of this very machine
pub fn is_here(base: &str) -> bool {
    base.parse::<Uri>()
        .ok()
        .and_then(|u| u.host().map(str::to_lowercase))
        .is_some_and(|h| matches!(h.as_str(), "localhost" | "127.0.0.1" | "[::1]"))
}

/// An API's address: https, but this machine's own; `/v1` if it tells no path
pub fn address(text: &str) -> Result<String> {
    address_with(text, "/v1")
}

/// Whether what is secret may go there: over https, or on this machine
pub fn is_safe(url: &str) -> bool {
    url.parse::<Uri>().is_ok_and(|u| {
        u.host().is_some_and(|h| !h.is_empty())
            && !u.authority().is_some_and(|a| a.as_str().contains('@'))
    }) && (url.starts_with("https://") || url.starts_with("http://") && is_here(url))
}

/// Console's own address, for a person's sign-in: `/v1` is for tokens
pub fn console_address(text: &str) -> Result<String> {
    address_with(text, "")
}

/// Whether what is told is an engine's address, and no name of a host
pub fn names_an_engine(text: &str) -> bool {
    let text = text.trim();
    let host = text.split('/').next().unwrap_or_default();
    text.contains("://") || text.contains([':', '@']) || is_here(&format!("https://{host}"))
}

/// An engine's, on this machine alone. A host may be told without `https://`,
/// and then without the port an engine has if none is set
pub fn engine_address(text: &str) -> Result<String> {
    let text = text.trim();
    let base = if text.contains("://") {
        address_with(text, "/api")?
    } else {
        let (host, path) = text.split_at(text.find('/').unwrap_or(text.len()));
        let named = host.rsplit(']').next().is_some_and(|end| end.contains(':'));
        let port = if named { "" } else { ":5001" };
        address_with(&format!("https://{host}{port}{path}"), "/api")?
    };
    if !is_here(&base) {
        return Err(Failure::usage(
            "Not an address to use: an engine is connected to on its own machine alone \
             (localhost:5001). A host elsewhere is told by its name in Console, or its id",
        ));
    }
    Ok(base)
}

fn address_with(text: &str, path: &str) -> Result<String> {
    let wrong = |why: &str| Failure::usage(format!("Not an address to use: {why}"));
    let uri: Uri = text.trim().parse().map_err(|_| wrong("it is not a URL"))?;
    let here = is_here(text.trim());
    match uri.scheme_str() {
        Some("https") => {}
        Some("http") if here => {}
        Some("http") => return Err(wrong("https is needed, the token goes with each request")),
        _ => return Err(wrong("it begins with https://")),
    }
    if uri.authority().is_some_and(|a| a.as_str().contains('@')) || uri.query().is_some() {
        return Err(wrong("an address alone, with no user and no query"));
    }
    let own = uri.path().trim_end_matches('/');
    Ok(format!(
        "{}://{}{}",
        uri.scheme_str().unwrap_or("https"),
        uri.authority().map(|a| a.as_str()).unwrap_or_default(),
        if own.is_empty() { path } else { own }
    ))
}

/// The socket's TLS: the certificates of the system. An engine makes its own
/// certificate, which no one vouches for: on this machine it is taken, as
/// plain http is
pub fn tls_config(base: &str) -> Result<Arc<rustls::ClientConfig>> {
    use rustls_platform_verifier::BuilderVerifierExt;
    let wrong = |e: rustls::Error| Failure::new(Exit::NotReached, format!("No TLS: {e}"));
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(wrong)?;
    let config = if is_here(base) {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(OwnMachine(provider)))
            .with_no_client_auth()
    } else {
        builder
            .with_platform_verifier()
            .map_err(wrong)?
            .with_no_client_auth()
    };
    Ok(Arc::new(config))
}

/// Takes any certificate: for an address of this machine alone
#[derive(Debug)]
struct OwnMachine(Arc<rustls::crypto::CryptoProvider>);

mod own_machine {
    use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
    use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
    use rustls::{DigitallySignedStruct, Error, SignatureScheme};

    impl ServerCertVerifier for super::OwnMachine {
        fn verify_server_cert(
            &self,
            _: &CertificateDer<'_>,
            _: &[CertificateDer<'_>],
            _: &ServerName<'_>,
            _: &[u8],
            _: UnixTime,
        ) -> Result<ServerCertVerified, Error> {
            Ok(ServerCertVerified::assertion())
        }

        fn verify_tls12_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, Error> {
            let known = &self.0.signature_verification_algorithms;
            rustls::crypto::verify_tls12_signature(message, cert, dss, known)
        }

        fn verify_tls13_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, Error> {
            let known = &self.0.signature_verification_algorithms;
            rustls::crypto::verify_tls13_signature(message, cert, dss, known)
        }

        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            self.0.signature_verification_algorithms.supported_schemes()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_no_more_once_it_is_stopped() {
        /* No one is there: what is sent ends as not reached */
        let api = Api::signed_out("http://127.0.0.1:1".into());
        let read = || api.get("/workers").unwrap_err();
        let stops = stops_when(|| true);
        assert_eq!(read().message, "Stopped");
        let change = api.call(Does::Change, Method::POST, "/x", &[], None);
        assert_eq!(change.unwrap_err().exit, Exit::NotReached);
        drop(stops);
        assert_eq!(read().exit, Exit::NotReached);
        let _stops = stops_when(|| false);
        assert_eq!(read().exit, Exit::NotReached);
    }

    #[test]
    fn takes_an_address() {
        let ok = |t: &str| address(t).unwrap();
        assert_eq!(ok("https://api.example.com"), "https://api.example.com/v1");
        assert_eq!(ok("https://x.example/api/v1/"), "https://x.example/api/v1");
        assert_eq!(ok("http://localhost:8080"), "http://localhost:8080/v1");
        assert_eq!(ok("http://[::1]:80/v1"), "http://[::1]:80/v1");
        for wrong in [
            "http://api.example.com",
            "http://localhost.example.com",
            "https://me@api.example.com",
            "https://api.example.com?x=1",
            "ftp://x",
            "api.example.com",
            "",
        ] {
            assert_eq!(address(wrong).unwrap_err().exit, Exit::Usage, "{wrong}");
        }
    }

    #[test]
    fn takes_an_engine_of_this_machine_alone() {
        let ok = |t: &str| engine_address(t).unwrap();
        assert_eq!(ok("https://localhost:5001"), "https://localhost:5001/api");
        assert_eq!(ok("http://127.0.0.1:5001/"), "http://127.0.0.1:5001/api");
        assert_eq!(ok("localhost:5011"), "https://localhost:5011/api");
        assert_eq!(ok("localhost"), "https://localhost:5001/api");
        assert_eq!(ok("[::1]"), "https://[::1]:5001/api");
        assert_eq!(ok("[::1]:5011"), "https://[::1]:5011/api");
        for wrong in [
            "https://lab-1:5001",
            "http://10.0.0.4:5001",
            "lab-1",
            "lab-1:5001",
            "localhost@lab-1",
            "localhost:5001@lab-1:5001",
            "ftp://localhost",
            "",
        ] {
            assert_eq!(
                engine_address(wrong).unwrap_err().exit,
                Exit::Usage,
                "{wrong}"
            );
        }
    }

    #[test]
    fn tells_an_engine_from_a_host_of_console() {
        for engine in [
            "localhost",
            "localhost:5011",
            "LOCALHOST/api",
            "127.0.0.1",
            "[::1]",
            "http://x",
            "lab-1:5001",
            "localhost@lab-1",
        ] {
            assert!(names_an_engine(engine), "{engine}");
        }
        for host in [
            "lab-1",
            "north/lab-1",
            "acme/north/lab-1",
            "3f9a",
            "localhost-2",
            "",
        ] {
            assert!(!names_an_engine(host), "{host}");
        }
    }

    #[test]
    fn sends_nothing_secret_in_the_open() {
        assert!(is_safe("https://api.example/x") && is_safe("http://127.0.0.1:81/x"));
        for wrong in [
            "http://api.example",
            "https://a@b.example",
            "ftp://localhost",
            "x",
            "",
        ] {
            assert!(!is_safe(wrong), "{wrong}");
        }
        /* Refused before anything is sent */
        for link in [
            "http://gate.example/console/hosts/h1/ui/?sb_connect=t",
            "https://gate.example/console/hosts/h2/ui/?sb_connect=t",
            "https://gate.example/console/hosts/h1/ui/",
        ] {
            let e = Api::through_gate("h1", || Ok(link.to_owned()))
                .err()
                .unwrap();
            assert!(e.message.contains("not gone to"), "{link}: {}", e.message);
        }
    }

    #[test]
    fn reads_what_the_gate_says_itself() {
        let told = |does, status| {
            let e = refused(does, status, Some(&gate_said(status, "Said\n")));
            assert_eq!(
                (e.message.starts_with("Said"), e.status),
                (true, Some(status))
            );
            e.exit
        };
        assert_eq!(told(Does::Read, 401), Exit::NoToken);
        assert_eq!(told(Does::Read, 403), Exit::NoPermission);
        assert_eq!(told(Does::Change, 503), Exit::NotReached);
        assert_eq!(told(Does::Change, 502), Exit::Unknown);
        assert_eq!(told(Does::Read, 502), Exit::NotReached);
    }

    #[test]
    fn keeps_a_name_in_its_segment() {
        assert_eq!(encode("../a b/ç?#%"), "..%2Fa%20b%2F%C3%A7%3F%23%25");
        assert_eq!(encode(".."), "%2E%2E");
        assert_eq!(encode("lab-1.a"), "lab-1.a");
    }
}
