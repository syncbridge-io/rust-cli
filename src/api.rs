use std::io;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use ureq::http::{Method, Request, Response, Uri};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::{Agent, Body};

use crate::error::{Exit, Failure, Result};
use crate::output::changing;
use crate::pace::{paced, sleep};

pub const DEFAULT_URL: &str = "https://api.syncbridge.io/v1";

/* A host is asked for up to 30 seconds, for some changes 90, and more than
 * once for one: given up sooner, a change made would be told as not known */
const READ_TIME: Duration = Duration::from_secs(60);
const CHANGE_TIME: Duration = Duration::from_secs(240);
const ANSWER_MAX: u64 = 64 * 1024 * 1024;
const MOST_WAITS: u32 = 5;

/// What a request does if it goes through: when no answer comes, a change
/// may have been made all the same
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Does {
    Read,
    Change,
}

pub struct Api {
    agent: Agent,
    base: String,
    token: String,
}

impl Api {
    pub fn new(base: String, token: String) -> Self {
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .unversioned_rustls_crypto_provider(Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ))
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let agent = Agent::config_builder()
            .tls_config(tls)
            .user_agent(concat!("sbgate/", env!("CARGO_PKG_VERSION")))
            .http_status_as_error(false)
            /* The token goes where it was given for, nowhere else */
            .max_redirects(0)
            .max_redirects_will_error(false)
            .timeout_connect(Some(Duration::from_secs(15)))
            .max_idle_age(Duration::from_secs(4))
            .build()
            .new_agent();
        Self { agent, base, token }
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
        let mut waits = 0;
        loop {
            let answer = self.send(does, &method, &url, body)?;
            /* Refused before anything was done: safe to send again */
            if answer.status().as_u16() == 429 && waits < MOST_WAITS {
                waits += 1;
                let seconds = answer
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok()?.trim().parse::<u64>().ok())
                    .unwrap_or(5)
                    .clamp(1, 90);
                eprintln!("Too many requests: waiting {seconds} s");
                sleep(Duration::from_secs(seconds));
                continue;
            }
            return read(does, answer);
        }
    }

    fn send(
        &self,
        does: Does,
        method: &Method,
        url: &str,
        body: Option<&Value>,
    ) -> Result<Response<Body>> {
        let time = paced(match does {
            Does::Read => READ_TIME,
            Does::Change => CHANGE_TIME,
        });
        let request = Request::builder()
            .method(method.clone())
            .uri(url)
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Accept", "application/json");
        let wrong = |e: ureq::http::Error| Failure::usage(format!("Not a request to send: {e}"));
        let sent = match body {
            Some(body) => {
                let request = request
                    .header("Content-Type", "application/json")
                    .body(body.to_string())
                    .map_err(wrong)?;
                self.run(request, time)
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

fn read(does: Does, mut answer: Response<Body>) -> Result<Value> {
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
    Err(refused(does, status, body.as_ref()))
}

/// An error answered: `{ errors: [{ message, code }] }`
fn refused(does: Does, status: u16, body: Option<&Value>) -> Failure {
    let errors = body.and_then(|b| b["errors"].as_array());
    let first = errors.and_then(|e| e.first());
    let code = first.and_then(|e| e["code"].as_str()).map(str::to_owned);
    let message = errors
        .map(|all| {
            all.iter()
                .filter_map(|e| e["message"].as_str())
                .collect::<Vec<_>>()
                .join("; ")
        })
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| {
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
        (_, "NO_PERMISSION") => Failure::new(Exit::NoPermission, message),
        _ => Failure::failed(message),
    };
    failure.code = code;
    failure.status = Some(status);
    failure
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

/// An API's address: https, but this machine's own; `/v1` if it tells no path
pub fn address(text: &str) -> Result<String> {
    let wrong = |why: &str| Failure::usage(format!("Not an address to use: {why}"));
    let uri: Uri = text.trim().parse().map_err(|_| wrong("it is not a URL"))?;
    let host = uri.host().unwrap_or_default();
    let here = matches!(host, "localhost" | "127.0.0.1" | "[::1]");
    match uri.scheme_str() {
        Some("https") => {}
        Some("http") if here => {}
        Some("http") => return Err(wrong("https is needed, the token goes with each request")),
        _ => return Err(wrong("it begins with https://")),
    }
    if uri.authority().is_some_and(|a| a.as_str().contains('@')) || uri.query().is_some() {
        return Err(wrong("an address alone, with no user and no query"));
    }
    let path = uri.path().trim_end_matches('/');
    Ok(format!(
        "{}://{}{}",
        uri.scheme_str().unwrap_or("https"),
        uri.authority().map(|a| a.as_str()).unwrap_or_default(),
        if path.is_empty() { "/v1" } else { path }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn keeps_a_name_in_its_segment() {
        assert_eq!(encode("../a b/ç?#%"), "..%2Fa%20b%2F%C3%A7%3F%23%25");
        assert_eq!(encode(".."), "%2E%2E");
        assert_eq!(encode("lab-1.a"), "lab-1.a");
    }
}
