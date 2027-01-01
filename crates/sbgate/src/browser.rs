//! A sign-in in the browser: OAuth's authorization code with PKCE (RFC 7636),
//! back to this machine (RFC 8252). What it gives is traded at Console, and
//! revoked: nothing of it is kept
use std::io::{self, BufRead, BufReader, IsTerminal, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::rand::fill;
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use serde_json::Value;

use sbcommon::api::{Api, encode, is_safe, post_form};
use sbcommon::error::{Exit, Failure, Result};
use sbcommon::output::{Out, clean, text};
use sbcommon::pace::paced;

/// How long one has for it
const DONE_IN: Duration = Duration::from_secs(10 * 60);
/// A browser opens connections it may send nothing on
const SENT_IN: Duration = Duration::from_secs(5);
const PATH: &str = "/callback";
/// The second factor asked for, by Keycloak's own numbers
const SECOND_FACTOR: &str = "2";

const PAGE: &str = "<!doctype html><meta charset=\"utf-8\"><title>sbgate</title>\
    <body style=\"font:16px system-ui;margin:20vh auto;max-width:28em;text-align:center\">\
    <p>Go back to the terminal: sbgate goes on there.</p><p>This page may be closed.</p>";

/// Where one signs in, as Console tells it
pub struct Place {
    client: String,
    issuer: String,
    page: String,
    token: String,
    revocation: Option<String>,
}

/// What the server one signs in at gave: for one trade
pub struct Given {
    pub access: String,
    refresh: String,
}

/// Someone is there to do it: a script does not wait for a browser
pub fn has_a_person() -> bool {
    in_a_test() || io::stdin().is_terminal() && io::stderr().is_terminal()
}

/// A test is the person, and the browser. A released program reads no such
/// thing
fn in_a_test() -> bool {
    cfg!(debug_assertions) && std::env::var_os("SB_TEST_PERSON").is_some()
}

impl Place {
    pub fn told_by(console: &str) -> Result<Self> {
        let not_yet = || Failure::failed("This Console does not take a sign-in of sbgate's yet");
        let told = Api::signed_out(console.to_owned()).get("/console/auth/cli");
        let told = told.map_err(|e| match e.status {
            /* One from before it: an address it does not know */
            Some(401 | 404) => not_yet(),
            _ => e,
        })?;
        let (issuer, client) = (text(&told, "issuer"), text(&told, "clientId"));
        if client.is_empty() {
            return Err(not_yet());
        }
        let not_told = || {
            Failure::new(
                Exit::NotReached,
                "Where to sign in is not told as it is to be: is the address Console's?",
            )
        };
        if !is_safe(&issuer) {
            return Err(not_told());
        }
        let base = issuer.trim_end_matches('/').to_owned();
        let told = Api::signed_out(base).get("/.well-known/openid-configuration")?;
        let place = |name: &str| Some(text(&told, name)).filter(|u| is_safe(u));
        if text(&told, "issuer") != issuer {
            return Err(not_told());
        }
        Ok(Self {
            page: place("authorization_endpoint").ok_or_else(not_told)?,
            token: place("token_endpoint").ok_or_else(not_told)?,
            revocation: place("revocation_endpoint"),
            client,
            issuer,
        })
    }

    /// Opens the browser and waits for what it comes back with. `asks_who`:
    /// though the browser is signed in already, as one it may not be now
    pub fn sign_in(&self, out: &Out, asks_who: bool, stop: fn() -> bool) -> Result<Given> {
        let failed = |e: io::Error| Failure::failed(format!("The sign-in could not begin: {e}"));
        let (verifier, state) = (random()?, random()?);
        let door = TcpListener::bind("127.0.0.1:0").map_err(failed)?;
        let port = door.local_addr().map_err(failed)?.port();
        door.set_nonblocking(true).map_err(failed)?;
        let back = format!("http://127.0.0.1:{port}{PATH}");
        let challenge = BASE64_URL_SAFE_NO_PAD.encode(digest(&SHA256, verifier.as_bytes()));
        let fields = [
            ("response_type", "code"),
            ("client_id", &self.client),
            ("redirect_uri", &back),
            ("scope", "openid"),
            ("state", &state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("acr_values", SECOND_FACTOR),
        ];
        let fields = fields.map(|(name, value)| format!("{name}={}", encode(value)));
        let join = if self.page.contains('?') { '&' } else { '?' };
        let mut page = format!("{}{join}{}", self.page, fields.join("&"));
        if asks_who {
            page.push_str("&prompt=login");
        }
        out.note(&format!(
            "The sign-in goes on in your browser. If it does not open, go to:\n{page}\n\
             Without two-step verification, you are asked to set it up there. Waiting..."
        ));
        if far_from_the_screen() {
            out.note(
                "The browser is to be on this very machine: the sign-in comes back to it alone",
            );
        } else if has_a_person() && !in_a_test() {
            open(&page);
        }
        let code = self.wait(&door, &state, stop)?;
        let (status, given) = post_form(
            &self.token,
            &[
                ("grant_type", "authorization_code"),
                ("client_id", &self.client),
                ("code", &code),
                ("redirect_uri", &back),
                ("code_verifier", &verifier),
            ],
        )?;
        let access = text(&given, "access_token");
        if status != 200 || access.is_empty() {
            return Err(refused(&given, &format!("answered {status}")));
        }
        Ok(Given {
            access,
            refresh: text(&given, "refresh_token"),
        })
    }

    /// It has done its one thing. One not revoked ends by itself soon
    pub fn revoke(&self, given: &Given) {
        let (Some(place), false) = (&self.revocation, given.refresh.is_empty()) else {
            return;
        };
        let fields = [
            ("client_id", self.client.as_str()),
            ("token", &given.refresh),
            ("token_type_hint", "refresh_token"),
        ];
        let _ = post_form(place, &fields);
    }

    /// The code the browser brings. What else comes to the door is answered,
    /// and not heeded
    fn wait(&self, door: &TcpListener, state: &str, stop: fn() -> bool) -> Result<String> {
        let (tx, rx) = mpsc::channel();
        let until = Instant::now() + paced(DONE_IN);
        while Instant::now() < until {
            if stop() {
                return Err(Failure::new(Exit::NoToken, "The sign-in was left"));
            }
            if let Ok((stream, _)) = door.accept() {
                let tx = tx.clone();
                std::thread::spawn(move || {
                    let _ = answer(stream, &tx);
                });
                continue;
            }
            let Ok(told) = rx.recv_timeout(Duration::from_millis(50)) else {
                continue;
            };
            let of = |name: &str| {
                let found = told.iter().find(|(n, _)| n == name);
                found.map(|(_, value)| value.as_str())
            };
            if of("state") != Some(state) || of("iss").is_some_and(|iss| iss != self.issuer) {
                continue;
            }
            if let Some(code) = of("code") {
                return Ok(code.to_owned());
            }
            let why = [of("error_description"), of("error")];
            let why = why.into_iter().flatten().map(clean).next();
            return Err(Failure::new(
                Exit::NoToken,
                format!("The sign-in was refused: {}", why.unwrap_or_default()),
            ));
        }
        Err(Failure::new(
            Exit::NoToken,
            "The sign-in was not finished in the browser in time",
        ))
    }
}

type Fields = Vec<(String, String)>;

fn answer(stream: TcpStream, tell: &Sender<Fields>) -> io::Result<()> {
    /* As the door's own on some systems */
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(SENT_IN))?;
    let mut reader = BufReader::new(stream.try_clone()?.take(64 * 1024));
    let mut first = String::new();
    reader.read_line(&mut first)?;
    /* To its end: closed on what is unread, the answer may be lost */
    let mut line = String::new();
    while reader.read_line(&mut line)? > 2 {
        line.clear();
    }
    let told = asked(&first);
    let (status, page) = match told {
        Some(_) => ("200 OK", PAGE),
        None => ("404 Not Found", ""),
    };
    let mut stream = stream;
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\
         Referrer-Policy: no-referrer\r\n\
         Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\n\r\n{page}",
        page.len()
    )?;
    stream.flush()?;
    if let Some(told) = told {
        let _ = tell.send(told);
    }
    Ok(())
}

/// The fields of `GET /callback?...`; none for another
fn asked(line: &str) -> Option<Fields> {
    let mut words = line.split_whitespace();
    let (method, target) = (words.next()?, words.next()?);
    let (path, query) = target.split_once('?')?;
    (method == "GET" && path == PATH).then(|| {
        let fields = query.split('&').filter_map(|f| f.split_once('='));
        fields.map(|(n, v)| (plain(n), plain(v))).collect()
    })
}

/// What a query's `%20` and `+` stand for
fn plain(text: &str) -> String {
    let bytes = text.as_bytes();
    let (mut out, mut at) = (vec![], 0);
    while let Some(b) = bytes.get(at) {
        let hex = |n: usize| (*bytes.get(at + n)? as char).to_digit(16);
        match (b, hex(1), hex(2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                at += 3;
                continue;
            }
            (b'+', ..) => out.push(b' '),
            _ => out.push(*b),
        }
        at += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn random() -> Result<String> {
    let mut bytes = [0; 32];
    fill(&mut bytes).map_err(|_| Failure::failed("The system gave no random numbers"))?;
    Ok(BASE64_URL_SAFE_NO_PAD.encode(bytes))
}

fn refused(body: &Value, or: &str) -> Failure {
    let why = ["error_description", "error"]
        .iter()
        .map(|name| clean(&text(body, name)))
        .find(|t| !t.is_empty());
    Failure::failed(format!(
        "The sign-in failed: {}",
        why.as_deref().unwrap_or(or)
    ))
}

/// A browser would open where no one looks
fn far_from_the_screen() -> bool {
    std::env::var_os("SSH_CONNECTION").is_some()
}

fn open(url: &str) {
    let mut command = if cfg!(target_os = "macos") {
        Command::new("/usr/bin/open")
    } else if cfg!(windows) {
        let mut c = Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else {
        Command::new("xdg-open")
    };
    let _ = command
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heeds_its_own_address_alone() {
        let told = asked("GET /callback?state=a%2Bb&code=x+y%C5%9F%zz HTTP/1.1\r\n").unwrap();
        let told: Vec<_> = told.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
        assert_eq!(told, [("state", "a+b"), ("code", "x yş%zz")]);
        for other in [
            "GET /favicon.ico HTTP/1.1",
            "GET /callback HTTP/1.1",
            "GET /callback/x?code=1 HTTP/1.1",
            "POST /callback?code=1 HTTP/1.1",
            "",
        ] {
            assert!(asked(other).is_none(), "{other}");
        }
    }
}
