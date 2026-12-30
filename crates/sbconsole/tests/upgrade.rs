//! A newer version told of, and put in place: of a copy of the program, never
//! of the one that is tested
mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aws_lc_rs::digest;
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use common::*;
use sbcommon::release::{File, Release};
use sbcommon::update::{hex, platform};
use tempfile::TempDir;

const TOLD: &str = "/updates/sbconsole.json";
const THIS: &str = env!("CARGO_PKG_VERSION");

struct Releases {
    server: Arc<tiny_http::Server>,
    key: Ed25519KeyPair,
    answers: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    asked: Arc<Mutex<Vec<String>>>,
    dir: TempDir,
}

fn release(latest: &str) -> Release {
    Release {
        program: "sbconsole".into(),
        latest: latest.parse().unwrap(),
        made: "2026-12-28T10:00:00Z".parse().unwrap(),
        oldest_safe: None,
        reason: None,
        files: BTreeMap::new(),
    }
}

fn unsafe_before(mut release: Release, oldest: &str) -> Release {
    release.oldest_safe = Some(oldest.parse().unwrap());
    release.reason = Some("tokens were shown".into());
    release
}

impl Releases {
    fn new() -> Self {
        let made = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let answers: Arc<Mutex<BTreeMap<String, Vec<u8>>>> = Arc::default();
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
        let (serves, answered, log) = (server.clone(), answers.clone(), asked.clone());
        std::thread::spawn(move || {
            while let Ok(request) = serves.recv() {
                let path = request.url().to_owned();
                log.lock().unwrap().push(path.clone());
                /* As GitHub: the files are at another address */
                let found = path
                    .strip_prefix("/sent-on")
                    .and_then(|p| answered.lock().unwrap().get(p).cloned());
                let is_known = answered.lock().unwrap().contains_key(&path);
                let _ = if let Some(body) = found {
                    request.respond(tiny_http::Response::from_data(body))
                } else {
                    let to = format!("Location: /sent-on{path}");
                    request.respond(
                        tiny_http::Response::empty(if is_known { 302 } else { 404 })
                            .with_header(to.parse::<tiny_http::Header>().unwrap()),
                    )
                };
            }
        });
        let releases = Self {
            server,
            key: Ed25519KeyPair::from_pkcs8(made.as_ref()).unwrap(),
            answers,
            asked,
            dir: TempDir::new().unwrap(),
        };
        let bin = releases.bin();
        std::fs::create_dir(bin.parent().unwrap()).unwrap();
        std::fs::copy(env!("CARGO_BIN_EXE_sbconsole"), &bin).unwrap();
        /* Linux runs no file that is open to be written, and what another test
        started meanwhile holds it for a moment */
        let busy = std::io::ErrorKind::ExecutableFileBusy;
        let until = Instant::now() + Duration::from_secs(10);
        while Command::new(&bin)
            .arg("--version")
            .output()
            .is_err_and(|e| e.kind() == busy)
        {
            assert!(Instant::now() < until, "The copy stays busy");
            std::thread::sleep(Duration::from_millis(5));
        }
        releases
    }

    fn bin(&self) -> PathBuf {
        let name = format!("sbconsole{}", std::env::consts::EXE_SUFFIX);
        self.dir.path().join("bin").join(name)
    }

    fn left(&self) -> Vec<String> {
        let folder = std::fs::read_dir(self.dir.path().join("bin")).unwrap();
        folder
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| *n != format!("sbconsole{}", std::env::consts::EXE_SUFFIX))
            .collect()
    }

    fn answer(&self, path: &str, body: impl Into<Vec<u8>>) {
        self.answers
            .lock()
            .unwrap()
            .insert(path.into(), body.into());
    }

    fn tells(&self, release: &Release) {
        self.answer(TOLD, release.sign(&self.key).unwrap());
    }

    /// A version with a program for this platform
    fn gives(&self, latest: &str, program: &[u8]) -> Release {
        let mut release = release(latest);
        let name = format!("sbconsole-{}", platform());
        self.answer(&format!("/sbconsole-v{latest}/{name}"), program);
        let file = File {
            size: program.len() as u64,
            sha256: hex(digest::digest(&digest::SHA256, program).as_ref()),
            name,
        };
        release.files.insert(platform(), file);
        self.tells(&release);
        release
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(self.bin());
        let public = STANDARD.encode(self.key.public_key().as_ref());
        let system: Vec<_> = ["SYSTEMROOT", "PATH", "LLVM_PROFILE_FILE"]
            .into_iter()
            .filter_map(|n| Some((n, std::env::var_os(n)?)))
            .collect();
        c.args(args)
            .env_clear()
            .envs(system)
            .env("HOME", self.dir.path())
            .env("SBCONSOLE_CONFIG_DIR", self.dir.path().join("kept"))
            .env("SBCONSOLE_STORE", "file")
            .env("SB_TEST_PERSON", "1")
            .env(
                "SB_TEST_UPDATES",
                format!("http://{} {public}", self.server.server_addr()),
            )
            .stdin(std::process::Stdio::null());
        c
    }

    fn run(&self, args: &[&str]) -> Ran {
        self.command(args).output().unwrap().into()
    }

    fn asked(&self) -> usize {
        let asked = self.asked.lock().unwrap();
        asked.iter().filter(|p| *p == TOLD).count()
    }

    /// The first run asks beside; what it hears is for the next
    fn heard(&self) {
        self.run(&["token", "list"]);
        let until = Instant::now() + Duration::from_secs(10);
        let kept = self.dir.path().join("kept").join("update.json");
        while !std::fs::read_to_string(&kept).is_ok_and(|t| t.contains("signature")) {
            assert!(Instant::now() < until, "It was not asked");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// A program that tells its version, and no more
fn program(tells: &str) -> Vec<u8> {
    if cfg!(windows) {
        let dir = TempDir::new().unwrap();
        let (from, to) = (dir.path().join("p.rs"), dir.path().join("p.exe"));
        std::fs::write(&from, format!("fn main() {{ println!({tells:?}) }}")).unwrap();
        let made = Command::new("rustc").arg(&from).arg("-o").arg(&to).status();
        assert!(made.unwrap().success());
        return std::fs::read(to).unwrap();
    }
    format!("#!/bin/sh\necho '{tells}'\n").into_bytes()
}

#[test]
fn puts_the_newest_in_its_place() {
    let releases = Releases::new();
    releases.gives("0.2.0", &program("sbconsole 0.2.0"));
    let ran = releases.run(&["upgrade"]).code(0);
    assert!(
        ran.out.contains(&format!("sbconsole {THIS} is now 0.2.0")),
        "{}",
        ran.out
    );
    assert_eq!(releases.run(&["--version"]).out.trim(), "sbconsole 0.2.0");
    /* Windows keeps the one that ran until another time */
    let most = usize::from(cfg!(windows));
    assert!(releases.left().len() <= most, "{:?}", releases.left());
}

#[test]
fn changes_nothing_when_it_is_the_newest() {
    let releases = Releases::new();
    for latest in [THIS, "0.0.9"] {
        releases.gives(latest, b"not to be read");
        let ran = releases.run(&["upgrade"]).code(0);
        assert!(ran.out.contains(&format!("sbconsole {THIS} is the newest")));
    }
    assert_eq!(releases.asked.lock().unwrap().len(), 4);
}

#[test]
fn takes_no_other_file() {
    let releases = Releases::new();
    let good = program("sbconsole 0.2.0");
    let refused = |why: &str| {
        let ran = releases.run(&["upgrade"]).code(1);
        assert!(ran.err.contains(why), "{}", ran.err);
        let version = releases.run(&["--version"]).out;
        assert_eq!(version.trim(), format!("sbconsole {THIS}"));
        assert!(releases.left().is_empty(), "{:?}", releases.left());
    };
    let at = format!("/sbconsole-v0.2.0/sbconsole-{}", platform());
    releases.gives("0.2.0", &good);
    let mut other = good.clone();
    *other.last_mut().unwrap() ^= 1;
    releases.answer(&at, other);
    refused("is not the file that was signed");
    releases.answer(&at, &good[..good.len() - 1]);
    refused("is not the file that was signed");
    releases.answer(&at, [&good[..], b"more"].concat());
    refused("is not the file that was signed");
    releases.answers.lock().unwrap().remove(&at);
    refused("answers 404");
    /* Signed, but of another version */
    releases.gives("0.2.0", &program("sbconsole 0.1.9"));
    refused("does not run here");
    releases.tells(&release("0.2.0"));
    refused("is not made for");
}

#[test]
fn takes_no_word_but_its_makers() {
    let releases = Releases::new();
    let others = Releases::new();
    let told = others.gives("0.2.0", &program("sbconsole 0.2.0"));
    releases.answer(TOLD, told.sign(&others.key).unwrap());
    let ran = releases.run(&["upgrade"]).code(1);
    assert!(ran.err.contains("signature"), "{}", ran.err);
    let mut of_the_other = told;
    of_the_other.program = "sbgate".into();
    releases.tells(&of_the_other);
    let ran = releases.run(&["upgrade"]).code(1);
    assert!(ran.err.contains("it is of sbgate"), "{}", ran.err);
}

#[cfg(unix)]
#[test]
fn tells_who_may_not_write_there() {
    use std::os::unix::fs::PermissionsExt;
    let releases = Releases::new();
    releases.gives("0.2.0", &program("sbconsole 0.2.0"));
    let bin = releases.dir.path().join("bin");
    let mode = |m| std::fs::set_permissions(&bin, PermissionsExt::from_mode(m)).unwrap();
    mode(0o555);
    /* Nothing stops root, as in a container */
    let may = std::fs::write(bin.join("x"), "").is_ok();
    let ran = releases.run(&["upgrade"]);
    mode(0o755);
    if !may {
        let ran = ran.code(1);
        assert!(ran.err.contains("sudo sbconsole upgrade"), "{}", ran.err);
        let asked = releases.asked.lock().unwrap();
        assert!(!asked.iter().any(|p| p.contains("v0.2.0")));
    }
}

#[test]
fn tells_of_a_newer_one_once_a_day() {
    let releases = Releases::new();
    releases.tells(&release("0.2.0"));
    releases.heard();
    let ran = releases.run(&["token", "list"]);
    let line = format!("sbconsole 0.2.0 is out, this is {THIS}. To update: sbconsole upgrade");
    assert!(ran.err.contains(&line), "{}", ran.err);
    let ran = releases.run(&["token", "list"]);
    assert!(!ran.err.contains("is out"), "{}", ran.err);
    /* And it is asked once an hour */
    assert_eq!(releases.asked(), 1);
}

#[test]
fn warns_each_time_of_one_that_is_not_safe() {
    let releases = Releases::new();
    releases.tells(&unsafe_before(release("0.3.0"), "0.2.0"));
    releases.heard();
    for _ in 0..2 {
        let ran = releases.run(&["token", "list"]);
        let line = "Not safe, update: `sbconsole upgrade`. tokens were shown";
        assert!(ran.err.contains(line), "{}", ran.err);
    }
    /* What was told before it does not take it back */
    let mut old = release("0.0.9");
    old.made = "2026-12-01T10:00:00Z".parse().unwrap();
    releases.tells(&old);
    releases.run(&["upgrade", "--look"]).code(0);
    assert_eq!(releases.asked(), 2);
    let ran = releases.run(&["token", "list"]);
    assert!(ran.err.contains("Not safe"), "{}", ran.err);
}

#[test]
fn leaves_apts_to_apt() {
    let apt = "sudo apt update && sudo apt install --only-upgrade sbconsole";
    let releases = Releases::new();
    let told = releases.gives("0.2.0", &program("sbconsole 0.2.0"));
    let run = |args: &[&str]| -> Ran {
        let mut c = releases.command(args);
        let ran = c.env("SB_TEST_APT", releases.dir.path()).output();
        ran.unwrap().into()
    };
    releases.heard();
    let info = releases.dir.path().join("info");
    std::fs::create_dir(&info).unwrap();
    std::fs::write(info.join("sbconsole.list"), "/usr/bin/sbconsole\n").unwrap();
    let ran = run(&["upgrade"]).code(1);
    assert!(ran.err.contains(&format!("`{apt}`")), "{}", ran.err);
    let version = releases.run(&["--version"]).out;
    assert_eq!(version.trim(), format!("sbconsole {THIS}"));
    assert!(releases.left().is_empty(), "{:?}", releases.left());
    /* The first run told of it already */
    let _ = std::fs::remove_file(releases.dir.path().join("kept").join("update-told.json"));
    let ran = run(&["token", "list"]);
    assert!(
        ran.err.contains(&format!("To update: {apt}")),
        "{}",
        ran.err
    );
    releases.tells(&unsafe_before(told, "0.2.0"));
    run(&["upgrade", "--look"]).code(0);
    let ran = run(&["token", "list"]);
    let line = format!("Not safe, update: `{apt}`. tokens were shown");
    assert!(ran.err.contains(&line), "{}", ran.err);
    /* The same file, where apt has no such package: its user's own */
    std::fs::remove_file(info.join("sbconsole.list")).unwrap();
    let ran = run(&["upgrade"]).code(0);
    assert!(ran.out.contains("is now 0.2.0"), "{}", ran.out);
}

#[test]
fn asks_nothing_where_no_person_is() {
    let releases = Releases::new();
    releases.tells(&unsafe_before(release("0.2.0"), "0.2.0"));
    releases.heard();
    let quiet = |command: &mut Command| {
        let ran: Ran = command.output().unwrap().into();
        assert!(!ran.err.contains("Not safe"), "{}", ran.err);
    };
    /* It would be due again */
    std::fs::write(
        releases.dir.path().join("kept").join("update.json"),
        std::fs::read_to_string(releases.dir.path().join("kept").join("update.json"))
            .unwrap()
            .replace("\"asked\": \"2", "\"asked\": \"1"),
    )
    .unwrap();
    quiet(&mut releases.command(&["token", "list", "--json"]));
    quiet(releases.command(&["token", "list"]).env("CI", "true"));
    quiet(
        releases
            .command(&["token", "list"])
            .env("SBCONSOLE_UPDATE_CHECK", "off"),
    );
    quiet(
        releases
            .command(&["token", "list"])
            .env_remove("SB_TEST_PERSON"),
    );
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(releases.asked(), 1);
}

#[test]
fn goes_on_with_no_way_there() {
    let releases = Releases::new();
    let mut c = releases.command(&["upgrade"]);
    c.env("SB_TEST_UPDATES", "http://127.0.0.1:9 AAAA");
    let ran: Ran = c.output().unwrap().into();
    ran.code(3);
    let away = |args: &[&str]| -> Ran {
        let mut c = releases.command(args);
        c.env("SB_TEST_UPDATES", "http://127.0.0.1:9 AAAA");
        c.output().unwrap().into()
    };
    let ran = away(&["upgrade", "--look"]).code(0);
    assert_eq!((ran.out.as_str(), ran.err.as_str()), ("", ""));
    /* That it was asked is kept: not again at each start */
    let kept = releases.dir.path().join("kept").join("update.json");
    assert!(
        std::fs::read_to_string(kept)
            .unwrap()
            .contains("\"asked\": \"2")
    );
    let mut plain = releases.command(&["upgrade"]);
    let ran: Ran = plain.env_remove("SB_TEST_UPDATES").output().unwrap().into();
    assert!(ran.code(1).err.contains("not a released one"));
}
