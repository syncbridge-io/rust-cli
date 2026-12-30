//! Whether a newer version is out, told to a person, and `upgrade`, which puts
//! it in this one's place. Nothing is installed unasked
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use aws_lc_rs::digest;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::json;
use ureq::{Agent, Body, http::Response};

use crate::api::{self, is_here};
use crate::error::{Exit, Failure, Result};
use crate::keep::{Keep, variable};
use crate::look::{Look, Row};
use crate::output::{Out, size};
use crate::release::{File, Release, Version, keys};

/// Where the releases are
const RELEASES: &str = "https://github.com/syncbridge-io/rust-cli/releases/download";
/// The release that holds what is told of the newest of each program
const TOLD_IN: &str = "updates";
const ASKS_EACH: SignedDuration = SignedDuration::from_hours(1);
const TELLS_EACH: SignedDuration = SignedDuration::from_hours(24);
/// Far more than what is told takes
const TOLD_MAX: u64 = 256 * 1024;
const KEPT: &str = "update.json";
const TOLD: &str = "update-told.json";
const LEFT_BEHIND: Duration = Duration::from_secs(24 * 60 * 60);

/// As it was asked last. The one that asks alone writes it
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    asked: Option<Timestamp>,
    /// As it came, with its signature
    release: Option<String>,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default)]
struct Told {
    version: Option<Version>,
    at: Option<Timestamp>,
}

struct Source {
    base: String,
    keys: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum News {
    Newer(Version),
    /// This one is not safe, and why
    Unsafe(String),
}

pub struct Updates {
    program: &'static str,
    version: &'static str,
    /// Whether a person is there to be told, and wants to be
    tells: bool,
    asked: Mutex<Option<Instant>>,
    told: Mutex<Told>,
}

impl Updates {
    pub fn new(program: &'static str, version: &'static str, out: &Out) -> Self {
        let off = variable(&format!("{}_UPDATE_CHECK", program.to_uppercase()));
        let person = io::stdin().is_terminal() && io::stderr().is_terminal() || acts_as_person();
        Self {
            program,
            version,
            tells: source().is_some()
                && wanted(person, out.json, variable("CI").is_some(), off.as_deref()),
            asked: Mutex::default(),
            told: Mutex::default(),
        }
    }

    /// Asks beside, once an hour at most: no command waits for it, and it goes
    /// on when this one has ended
    pub fn look(&self) {
        let mut asked = self.asked.lock().unwrap_or_else(|e| e.into_inner());
        let hour = ASKS_EACH.unsigned_abs();
        if !self.tells || asked.is_some_and(|a| a.elapsed() < hour) {
            return;
        }
        let kept: Kept = self.read(KEPT);
        if !is_due(kept.asked, ASKS_EACH, Timestamp::now()) {
            return;
        }
        *asked = Some(Instant::now());
        let Ok(program) = std::env::current_exe() else {
            return;
        };
        let mut beside = Command::new(program);
        beside
            .args(["upgrade", "--look"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        on_its_own(&mut beside);
        if let Ok(mut child) = beside.spawn() {
            std::thread::spawn(move || child.wait());
        }
    }

    /// What was heard last, for this version
    pub fn news(&self) -> Option<News> {
        if !self.tells {
            return None;
        }
        let version = self.version.parse().ok()?;
        let release = self.known(&source()?)?;
        if let Some(why) = release.unsafe_for(version) {
            return Some(News::Unsafe(why.to_owned()));
        }
        (release.latest > version).then_some(News::Newer(release.latest))
    }

    /// Of a version that is to be left at once: each time
    pub fn warn(&self, out: &Out) {
        if let Some(News::Unsafe(why)) = self.news() {
            out.note_row(&self.warning(&why));
        }
    }

    pub fn warning(&self, why: &str) -> Row {
        let how = how_to(self.program);
        /* Short, as a narrow terminal cuts the end: apt's is long */
        Row::of(format!("Not safe, update: `{how}`"), Look::Error).and(
            if why.is_empty() {
                String::new()
            } else {
                format!(". {why}")
            },
            Look::Error,
        )
    }

    /// Of a newer one: once a day
    pub fn tell(&self, out: &Out) {
        let Some(News::Newer(version)) = self.news() else {
            return;
        };
        let now = Timestamp::now();
        let mut here = self.told.lock().unwrap_or_else(|e| e.into_inner());
        let is_told = |t: &Told| t.version == Some(version) && !is_due(t.at, TELLS_EACH, now);
        if is_told(&here) || is_told(&self.read(TOLD)) {
            return;
        }
        *here = Told {
            version: Some(version),
            at: Some(now),
        };
        if let Ok(keep) = Keep::open(self.program) {
            let _ = keep.write(TOLD, &*here);
        }
        let (program, this, how) = (self.program, self.version, how_to(self.program));
        out.note(&format!(
            "{program} {version} is out, this is {this}. To update: {how}"
        ));
    }

    /// Unreadable is as none: what it is about goes on without it
    fn read<T: Default + serde::de::DeserializeOwned>(&self, name: &str) -> T {
        Keep::open(self.program)
            .and_then(|k| k.read(name))
            .unwrap_or_default()
    }

    fn known(&self, source: &Source) -> Option<Release> {
        let kept: Kept = self.read(KEPT);
        Release::open(&kept.release?, self.program, &source.keys).ok()
    }

    /// What `look` started: it tells no one anything
    pub fn refresh(&self) -> Result<Exit> {
        let (Some(source), Ok(keep)) = (source(), Keep::open(self.program)) else {
            return Ok(Exit::Done);
        };
        let mut kept: Kept = self.read(KEPT);
        kept.asked = Some(Timestamp::now());
        /* Before it is asked: with no way there it is not tried at each start */
        let _ = keep.write(KEPT, &kept);
        let _ = self.newest(&source);
        clean_up();
        Ok(Exit::Done)
    }

    /// Asked now, and kept
    fn newest(&self, source: &Source) -> Result<Release> {
        let address = format!("{}/{TOLD_IN}/{}.json", source.base, self.program);
        let mut answer = get(&address, Duration::from_secs(30))?;
        let text = answer
            .body_mut()
            .with_config()
            .limit(TOLD_MAX)
            .read_to_string()
            .map_err(|e| not_reached(&address, &e))?;
        let release = Release::open(&text, self.program, &source.keys)
            .map_err(|why| Failure::failed(format!("What {address} tells is not taken: {why}")))?;
        /* An older one told again would hide what is not safe */
        if let Some(known) = self.known(source).filter(|k| k.made > release.made) {
            return Ok(known);
        }
        if let Ok(keep) = Keep::open(self.program) {
            let kept = Kept {
                asked: Some(Timestamp::now()),
                release: Some(text),
            };
            let _ = keep.write(KEPT, &kept);
        }
        Ok(release)
    }

    pub fn upgrade(&self, out: &Out) -> Result<Exit> {
        let (program, this) = (self.program, self.version);
        let source = source().ok_or_else(|| {
            Failure::failed(format!(
                "This {program} is not a released one: it does not update itself"
            ))
        })?;
        let own = own_file()?;
        if is_apts(&own, program) {
            return Err(Failure::failed(format!(
                "{program} was installed with apt, which updates it too: `{}`. Nothing was changed",
                how_to(program)
            )));
        }
        if let Some(by) = managed_by(&own) {
            return Err(Failure::failed(format!(
                "{program} was installed with {by}, which updates it too. Nothing was changed"
            )));
        }
        let release = self.newest(&source)?;
        let latest = release.latest;
        let has: Version = this.parse().map_err(Failure::failed)?;
        let answer = |updated: bool| json!({ "program": program, "before": this, "version": latest.to_string(), "updated": updated });
        if latest <= has {
            if out.json {
                out.json(&answer(false));
            }
            out.tell(&format!("{program} {this} is the newest"));
            return Ok(Exit::Done);
        }
        let platform = platform();
        let file = release.files.get(&platform).ok_or_else(|| {
            Failure::failed(format!("{program} {latest} is not made for {platform}"))
        })?;
        clean_up();
        let beside = Beside::make(&own, program)?;
        if !out.json {
            out.note(&format!(
                "Downloading {program} {latest}, {}",
                size(file.size as f64)
            ));
        }
        let address = format!("{}/{program}-v{latest}/{}", source.base, file.name);
        beside.fill(&address, file)?;
        beside.starts_as(&own, &format!("{program} {latest}"))?;
        beside.replace(&own)?;
        if out.json {
            out.json(&answer(true));
        }
        out.tell(&format!("{program} {this} is now {latest}"));
        Ok(Exit::Done)
    }
}

fn wanted(person: bool, json: bool, ci: bool, told: Option<&str>) -> bool {
    person && !json && !ci && told != Some("off")
}

/// A clock set back does not put it off for good
fn is_due(last: Option<Timestamp>, each: SignedDuration, now: Timestamp) -> bool {
    last.is_none_or(|last| last > now || now.duration_since(last) >= each)
}

/// None: it is not a released program
#[cfg(not(debug_assertions))]
fn source() -> Option<Source> {
    let keys = keys();
    (!keys.is_empty()).then(|| Source {
        base: RELEASES.into(),
        keys,
    })
}

/// The tests' own: `<address> <key>`. Released ones read no such thing
#[cfg(debug_assertions)]
fn source() -> Option<Source> {
    let told = variable("SB_TEST_UPDATES")?;
    let (base, key) = told.split_once(' ')?;
    let base = if base.is_empty() { RELEASES } else { base };
    let mut keys = keys();
    keys.push(key.into());
    Some(Source {
        base: base.into(),
        keys,
    })
}

fn acts_as_person() -> bool {
    cfg!(debug_assertions) && variable("SB_TEST_PERSON").is_some()
}

pub fn platform() -> String {
    use std::env::consts::{ARCH, OS};
    format!("{OS}-{ARCH}")
}

/// It gives nothing of the user's away, so it may be sent on to where the
/// files are
fn get(address: &str, time: Duration) -> Result<Response<Body>> {
    let here = is_here(address);
    let mut config = Agent::config_builder();
    if here {
        config = config.proxy(None);
    }
    let agent = config
        .tls_config(api::tls(false))
        .user_agent(api::asks_by())
        .https_only(!here)
        .http_status_as_error(false)
        .max_redirects(5)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(time))
        .build()
        .new_agent();
    let answer = agent
        .get(address)
        .call()
        .map_err(|e| not_reached(address, &e))?;
    match answer.status().as_u16() {
        200 => Ok(answer),
        status => Err(Failure::failed(format!(
            "{address} answers {status}. Nothing was changed"
        ))),
    }
}

fn not_reached(address: &str, e: &dyn std::fmt::Display) -> Failure {
    Failure::new(
        Exit::NotReached,
        format!("{address} was not read: {e}. Nothing was changed"),
    )
}

/// The program's file, not a link to it
fn own_file() -> Result<PathBuf> {
    std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .map_err(|e| Failure::failed(format!("Where this program is is not known: {e}")))
}

/// The command that brings the newest of this one
pub fn how_to(program: &str) -> String {
    if own_file().is_ok_and(|own| is_apts(&own, program)) {
        format!("sudo apt update && sudo apt install --only-upgrade {program}")
    } else {
        format!("{program} upgrade")
    }
}

/// Whether it is the Debian package's file: a copy elsewhere is its user's
fn is_apts(own: &Path, program: &str) -> bool {
    let (bin, lists) = packages();
    let file = bin.join(format!("{program}{}", std::env::consts::EXE_SUFFIX));
    file.canonicalize().is_ok_and(|f| f == own) && lists.join(format!("{program}.list")).is_file()
}

/// Where a package's programs are, and what dpkg keeps of each package
fn packages() -> (PathBuf, PathBuf) {
    #[cfg(debug_assertions)]
    if let Some(dir) = variable("SB_TEST_APT").map(PathBuf::from) {
        return (dir.join("bin"), dir.join("info"));
    }
    ("/usr/bin".into(), "/var/lib/dpkg/info".into())
}

fn managed_by(own: &Path) -> Option<&'static str> {
    let path = own.to_string_lossy().replace('\\', "/").to_lowercase();
    if path.contains("/cellar/") {
        Some("Homebrew")
    } else if path.contains("/winget/packages/") {
        Some("winget")
    } else {
        None
    }
}

/// Windows' own way to write a long path is no one's to read
fn shown(path: &Path) -> String {
    let path = path.display().to_string();
    path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
}

/// The new one, in the folder it is to be in: put in its place at once, whole
struct Beside {
    path: PathBuf,
}

impl Drop for Beside {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Beside {
    /// Made before anything is downloaded: who may not write there is told so
    fn make(own: &Path, program: &str) -> Result<Self> {
        /* Windows runs a file by its name's end alone */
        let end = if cfg!(windows) { ".exe" } else { "" };
        let name = format!(".{program}.new-{}{end}", std::process::id());
        let path = own.with_file_name(name);
        let made = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path);
        made.map_err(|e| {
            let folder = shown(own.parent().unwrap_or(own));
            let how = if e.kind() != io::ErrorKind::PermissionDenied {
                String::new()
            } else if cfg!(windows) {
                ". Run it as administrator".into()
            } else {
                format!(". Run it as who may: sudo {program} upgrade")
            };
            Failure::failed(format!(
                "{folder} cannot be written: {e}{how}. Nothing was changed"
            ))
        })?;
        Ok(Self { path })
    }

    fn fill(&self, address: &str, told: &File) -> Result<()> {
        let mut answer = get(address, Duration::from_secs(15 * 60))?;
        /* One more than it is to have: a longer one is seen */
        let mut from = answer
            .body_mut()
            .with_config()
            .limit(told.size + 2)
            .reader()
            .take(told.size + 1);
        let mut into = std::fs::OpenOptions::new()
            .write(true)
            .open(&self.path)
            .map_err(|e| self.failed(&e))?;
        let mut sum = digest::Context::new(&digest::SHA256);
        let (mut has, mut buffer) = (0, vec![0; 64 * 1024]);
        loop {
            let read = from
                .read(&mut buffer)
                .map_err(|e| not_reached(address, &e))?;
            if read == 0 {
                break;
            }
            has += read as u64;
            sum.update(&buffer[..read]);
            into.write_all(&buffer[..read])
                .map_err(|e| self.failed(&e))?;
        }
        into.sync_all().map_err(|e| self.failed(&e))?;
        if has != told.size || hex(sum.finish().as_ref()) != told.sha256 {
            return Err(Failure::failed(format!(
                "{address} is not the file that was signed. Nothing was changed"
            )));
        }
        Ok(())
    }

    /// One that does not run here takes no one's place
    fn starts_as(&self, own: &Path, name: &str) -> Result<()> {
        std::fs::metadata(own)
            .and_then(|m| std::fs::set_permissions(&self.path, m.permissions()))
            .map_err(|e| self.failed(&e))?;
        let ran = Command::new(&self.path)
            .arg("--version")
            .stdin(Stdio::null())
            .output()
            .map_err(|e| {
                Failure::failed(format!(
                    "The new one does not run here: {e}. Nothing was changed"
                ))
            })?;
        if String::from_utf8_lossy(&ran.stdout).trim() != name {
            return Err(Failure::failed(
                "The new one does not run here. Nothing was changed",
            ));
        }
        Ok(())
    }

    fn replace(&self, own: &Path) -> Result<()> {
        put_in_place(&self.path, own).map_err(|e| self.failed(&e))
    }

    fn failed(&self, e: &io::Error) -> Failure {
        let folder = self.path.parent().unwrap_or(&self.path);
        Failure::failed(format!("{}: {e}. Nothing was changed", shown(folder)))
    }
}

#[cfg(not(windows))]
fn put_in_place(new: &Path, own: &Path) -> io::Result<()> {
    std::fs::rename(new, own)
}

/// A program that runs is not written over there, but it may be renamed. The
/// old one is removed another time, once it runs no more
#[cfg(windows)]
fn put_in_place(new: &Path, own: &Path) -> io::Result<()> {
    let mut old = own.as_os_str().to_owned();
    old.push(format!(".old-{}", std::process::id()));
    std::fs::rename(own, &old)?;
    std::fs::rename(new, own).inspect_err(|_| {
        let _ = std::fs::rename(&old, own);
    })
}

/// What earlier updates left in the program's folder
fn clean_up() {
    let Ok(own) = own_file() else { return };
    let (Some(folder), Some(name)) = (own.parent(), own.file_name()) else {
        return;
    };
    let name = name.to_string_lossy();
    let stem = name.strip_suffix(".exe").unwrap_or(&name);
    let (old, new) = (format!("{name}.old-"), format!(".{stem}.new-"));
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let found = entry.file_name();
        let found = found.to_string_lossy();
        /* One still on its way is another's */
        let is_left = || {
            let changed = entry.metadata().and_then(|m| m.modified()).ok();
            changed.is_some_and(|c| c.elapsed().is_ok_and(|e| e > LEFT_BEHIND))
        };
        if found.starts_with(&old) || found.starts_with(&new) && is_left() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Not ended with the terminal's command, and with no window of its own
#[cfg(unix)]
fn on_its_own(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

#[cfg(windows)]
fn on_its_own(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x8;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
    command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_for_a_person_alone() {
        assert!(wanted(true, false, false, None));
        assert!(wanted(true, false, false, Some("on")));
        assert!(!wanted(false, false, false, None));
        assert!(!wanted(true, true, false, None));
        assert!(!wanted(true, false, true, None));
        assert!(!wanted(true, false, false, Some("off")));
    }

    #[test]
    fn asks_once_in_a_time() {
        let now: Timestamp = "2026-12-28T10:00:00Z".parse().unwrap();
        let before = |minutes: i64| Some(now - SignedDuration::from_mins(minutes));
        assert!(is_due(None, ASKS_EACH, now));
        assert!(!is_due(before(59), ASKS_EACH, now));
        assert!(is_due(before(60), ASKS_EACH, now));
        assert!(is_due(before(-5), ASKS_EACH, now));
    }

    #[test]
    fn leaves_an_installers_to_it() {
        let by = |path: &str| managed_by(Path::new(path));
        assert_eq!(
            by("/opt/homebrew/Cellar/sbgate/1.0.0/bin/sbgate"),
            Some("Homebrew")
        );
        assert_eq!(
            by(r"C:\Users\a\AppData\Local\Microsoft\WinGet\Packages\x\sbgate.exe"),
            Some("winget")
        );
        assert_eq!(by("/usr/local/bin/sbgate"), None);
    }
}
