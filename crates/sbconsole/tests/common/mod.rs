//! A stand-in for the API, and the program run against it. Its answers are
//! made up; its requests are checked against the API's own reference by
//! `requests_are_the_api_s`, where that is at hand.
#![allow(dead_code)]

use std::io::Write;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tempfile::TempDir;

/// Made up: no token of anyone's
pub const TOKEN: &str = "sbpat_MadeUpForTests000000000000000000000000000000";
pub const HOST: &str = "11111111-1111-4111-8111-111111111111";
pub const OTHER: &str = "22222222-2222-4222-8222-222222222222";

#[derive(Clone, Debug)]
pub struct Asked {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub body: Value,
    pub raw: String,
    pub token: String,
}

impl Asked {
    pub fn line(&self) -> String {
        format!("{} {}", self.method, self.path)
    }

    pub fn param(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

pub struct Reply {
    pub status: u16,
    pub body: String,
    pub headers: Vec<(String, String)>,
    /// The link cut with no answer
    pub cut: bool,
}

pub fn ok(body: Value) -> Reply {
    Reply {
        status: 200,
        body: body.to_string(),
        headers: vec![],
        cut: false,
    }
}

pub fn list(items: Value) -> Reply {
    ok(json!({ "payload": items }))
}

pub fn done() -> Reply {
    Reply {
        status: 204,
        body: String::new(),
        headers: vec![],
        cut: false,
    }
}

pub fn cut() -> Reply {
    Reply {
        cut: true,
        ..done()
    }
}

pub fn text(status: u16, body: &str) -> Reply {
    Reply {
        status,
        body: body.into(),
        headers: vec![],
        cut: false,
    }
}

pub fn error(status: u16, code: &str, message: &str) -> Reply {
    text(
        status,
        &json!({ "errors": [{ "message": message, "severity": "error", "code": code }] })
            .to_string(),
    )
}

pub struct Stand {
    pub url: String,
    asked: Arc<Mutex<Vec<Asked>>>,
    pub dir: TempDir,
}

pub struct Ran {
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl From<Output> for Ran {
    fn from(o: Output) -> Self {
        Self {
            code: o.status.code().unwrap_or(-1),
            out: String::from_utf8(o.stdout).unwrap(),
            err: String::from_utf8(o.stderr).unwrap(),
        }
    }
}

impl Ran {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.out)
            .unwrap_or_else(|e| panic!("{e}: {}\n{}", self.out, self.err))
    }

    #[track_caller]
    pub fn code(self, code: i32) -> Self {
        assert_eq!(self.code, code, "out: {}\nerr: {}", self.out, self.err);
        self
    }
}

impl Stand {
    /// Answers `/hosts` with one host, and the rest with what is given
    pub fn new(answer: impl Fn(&Asked) -> Option<Reply> + Send + Sync + 'static) -> Self {
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let url = format!("http://{}", server.server_addr());
        let asked = Arc::new(Mutex::new(vec![]));
        let log = asked.clone();
        let answer = Arc::new(answer);
        for _ in 0..4 {
            let (server, log, answer) = (server.clone(), log.clone(), answer.clone());
            std::thread::spawn(move || {
                while let Ok(request) = server.recv() {
                    serve(request, &log, &*answer);
                }
            });
        }
        Self {
            url,
            asked,
            dir: TempDir::new().unwrap(),
        }
    }

    pub fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }

    /// Those that change something
    pub fn changes(&self) -> Vec<String> {
        self.asked()
            .iter()
            .filter(|a| a.method != "GET")
            .map(Asked::line)
            .collect()
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_sbconsole"));
        let system: Vec<_> = ["SYSTEMROOT", "PATH", "LLVM_PROFILE_FILE"]
            .into_iter()
            .filter_map(|n| Some((n, std::env::var_os(n)?)))
            .collect();
        c.args(args)
            .env_clear()
            .envs(system)
            .env("HOME", self.dir.path())
            .env("SBCONSOLE_CONFIG_DIR", self.dir.path().join("sbconsole"))
            /* Never the keychain of whoever runs the tests */
            .env("SBCONSOLE_STORE", "file")
            .env("SB_TEST_FASTER", "20")
            .env("TZ", "UTC")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }

    pub fn with_token(&self, args: &[&str]) -> Command {
        let mut c = self.command(args);
        c.env("SYNCBRIDGE_TOKEN", TOKEN)
            .env("SYNCBRIDGE_API_URL", &self.url);
        c
    }

    pub fn run(&self, args: &[&str]) -> Ran {
        self.with_token(args).output().unwrap().into()
    }

    pub fn file(&self, name: &str, text: &str) -> String {
        let file = self.dir.path().join(name);
        std::fs::write(&file, text).unwrap();
        file.to_str().unwrap().to_owned()
    }
}

pub fn typed(mut command: Command, input: &str) -> Ran {
    let mut child = command.stdin(Stdio::piped()).spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap().into()
}

fn serve(
    mut request: tiny_http::Request,
    log: &Mutex<Vec<Asked>>,
    answer: &(dyn Fn(&Asked) -> Option<Reply> + Send + Sync),
) {
    let mut raw = String::new();
    request.as_reader().read_to_string(&mut raw).unwrap();
    let url = request.url().to_owned();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let header = |name: &'static str| {
        request
            .headers()
            .iter()
            .find(|h| h.field.equiv(name))
            .map(|h| h.value.to_string())
            .unwrap_or_default()
    };
    let own = concat!("sbconsole/", env!("CARGO_PKG_VERSION"));
    assert_eq!(header("User-Agent"), own);
    let asked = Asked {
        method: request.method().to_string(),
        path: path.strip_prefix("/v1").unwrap_or(path).to_owned(),
        query: query
            .split('&')
            .filter_map(|p| p.split_once('='))
            .map(|(n, v)| (n.to_owned(), decode(v)))
            .collect(),
        body: serde_json::from_str(&raw).unwrap_or(Value::Null),
        raw,
        token: header("Authorization"),
    };
    log.lock().unwrap().push(asked.clone());
    let reply = answer(&asked).unwrap_or_else(|| {
        if asked.line() == "GET /hosts" {
            list(json!([host(HOST, "lab-1", "north")]))
        } else {
            text(500, &format!("not told what to answer: {}", asked.line()))
        }
    });
    if reply.cut {
        drop(request.into_writer());
        return;
    }
    let mut response = tiny_http::Response::from_string(reply.body).with_status_code(reply.status);
    for (n, v) in reply.headers {
        response.add_header(tiny_http::Header::from_bytes(n.as_bytes(), v.as_bytes()).unwrap());
    }
    let _ = request.respond(response);
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let (mut out, mut i) = (vec![], 0);
    while i < bytes.len() {
        if bytes[i] == b'%' {
            out.push(u8::from_str_radix(&text[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

pub fn host(id: &str, name: &str, workspace: &str) -> Value {
    json!({
        "id": id, "name": name, "state": "online", "online": true, "version": "1.44.0",
        "workspace": { "id": "33333333-3333-4333-8333-333333333333", "name": workspace, "owner": "acme" },
        "workers": { "total": 3, "started": 2, "stopped": 1, "problem": 0 },
    })
}

pub fn worker(id: &str, name: &str, status: &str) -> Value {
    json!({ "id": id, "displayName": name, "status": status, "appUri": "@acme/hl7:Router", "version": "2.0.1" })
}
