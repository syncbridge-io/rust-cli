//! What the release workflow signs with. The programs read what it writes with
//! the same code
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use aws_lc_rs::digest;
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use clap::{Args, Parser, Subcommand};
use jiff::Timestamp;
use sbcommon::release::{File, Release, Version, keys};
use sbcommon::update::hex;

/// The private key, in base64. Never an argument: those are seen by others
const KEY: &str = "SB_RELEASE_KEY";
const PROGRAMS: [&str; 2] = ["sbgate", "sbconsole"];
/// Each release has all of them
const PLATFORMS: [&str; 6] = [
    "linux-aarch64",
    "linux-x86_64",
    "macos-aarch64",
    "macos-x86_64",
    "windows-aarch64",
    "windows-x86_64",
];
/// It is read on one line of a terminal
const REASON_MAX: usize = 120;

type Done<T = ()> = Result<T, String>;

/// Signs what sbgate and sbconsole are told of their newest version
#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Makes a key: the private one into a new file, the public one is shown
    Key { file: PathBuf },
    /// Tells of a new version, whose programs are in a folder
    New {
        program: String,
        version: Version,
        /// Holds `<program>-<platform>`, with .exe for Windows
        #[arg(long)]
        files: PathBuf,
        /// There is no file before this one
        #[arg(long, conflicts_with = "before")]
        first: bool,
        #[command(flatten)]
        told: Told,
    },
    /// Tells that versions already out are not safe, with no new one
    Mark {
        program: String,
        #[command(flatten)]
        told: Told,
    },
}

#[derive(Args)]
struct Told {
    /// The file that is told now: what it says of safety is kept
    #[arg(long)]
    before: Option<PathBuf>,
    /// The versions before this one are to be left at once
    #[arg(long)]
    oldest_safe: Option<String>,
    /// Why, in a short line
    #[arg(long)]
    reason: Option<String>,
    /// The signed file that is made
    #[arg(long)]
    to: PathBuf,
}

fn main() -> ExitCode {
    let done = match Cli::parse().command {
        Command::Key { file } => make_key(&file),
        Command::New {
            program,
            version,
            files,
            first,
            told,
        } => tell_new(&program, version, &files, first, &told),
        Command::Mark { program, told } => mark(&program, &told),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

fn make_key(file: &Path) -> Done {
    let wrong = |e: &dyn std::fmt::Display| format!("{}: {e}", file.display());
    let made = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).map_err(|e| wrong(&e))?;
    let key = Ed25519KeyPair::from_pkcs8(made.as_ref()).map_err(|e| wrong(&e))?;
    let mut options = std::fs::OpenOptions::new();
    /* Never over another: a key that is lost cannot be made again */
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(file)
        .and_then(|mut f| f.write_all(STANDARD.encode(made.as_ref()).as_bytes()))
        .map_err(|e| wrong(&e))?;
    println!("{}", STANDARD.encode(key.public_key().as_ref()));
    eprintln!(
        "The line above is the public key: it goes to crates/common/src/release-keys.txt.\n\
         The private one is in {}. Keep a copy where it is not lost, and show it to no one",
        file.display()
    );
    Ok(())
}

fn tell_new(program: &str, version: Version, files: &Path, first: bool, told: &Told) -> Done {
    let before = before(program, told)?;
    match &before {
        None if !first => {
            return Err("Tell what is there now with --before, or that nothing is: --first".into());
        }
        Some(before) if version <= before.latest => {
            return Err(format!("{} is out, {version} is not newer", before.latest));
        }
        _ => {}
    }
    let release = Release {
        program: known(program)?,
        latest: version,
        made: Timestamp::now(),
        oldest_safe: before.as_ref().and_then(|b| b.oldest_safe),
        reason: before.and_then(|b| b.reason),
        files: files_in(files, program)?,
    };
    write(safe_from(release, told)?, told)
}

fn mark(program: &str, told: &Told) -> Done {
    let mut release = before(program, told)?.ok_or("--before is needed: what is told now")?;
    if given(told.oldest_safe.as_deref()).is_none() {
        return Err("--oldest-safe is needed: the first version that is safe".into());
    }
    release.made = Timestamp::now();
    write(safe_from(release, told)?, told)
}

fn known(program: &str) -> Done<String> {
    if !PROGRAMS.contains(&program) {
        return Err(format!("{program} is none of {}", PROGRAMS.join(", ")));
    }
    Ok(program.to_owned())
}

fn before(program: &str, told: &Told) -> Done<Option<Release>> {
    let program = known(program)?;
    let Some(file) = &told.before else {
        return Ok(None);
    };
    let text = read(file)?;
    let text = String::from_utf8_lossy(&text);
    Release::open(&text, &program, &keys())
        .map(Some)
        .map_err(|why| format!("{}: {why}", file.display()))
}

/// A form's field that was left empty is not told
fn given(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|t| !t.is_empty())
}

/// What is not told stays as it was. It never goes back: who was warned would
/// be told that all is well
fn safe_from(mut release: Release, told: &Told) -> Done<Release> {
    let (oldest, reason) = match (
        given(told.oldest_safe.as_deref()),
        given(told.reason.as_deref()),
    ) {
        (None, None) => return Ok(release),
        (Some(oldest), Some(reason)) => (oldest.parse::<Version>()?, reason),
        _ => return Err("--oldest-safe and --reason are told together".into()),
    };
    if oldest > release.latest {
        return Err(format!(
            "{} is the newest: no one could go to {oldest}",
            release.latest
        ));
    }
    if release.oldest_safe.is_some_and(|before| oldest < before) {
        return Err(format!("{oldest} was told not to be safe before"));
    }
    if reason.chars().count() > REASON_MAX || reason.chars().any(char::is_control) {
        return Err(format!(
            "The reason is one line, {REASON_MAX} letters at most"
        ));
    }
    release.oldest_safe = Some(oldest);
    release.reason = Some(reason.to_owned());
    Ok(release)
}

fn files_in(folder: &Path, program: &str) -> Done<BTreeMap<String, File>> {
    let of = |platform: &str| {
        let end = if platform.starts_with("windows") {
            ".exe"
        } else {
            ""
        };
        let name = format!("{program}-{platform}{end}");
        let bytes = read(&folder.join(&name))?;
        let file = File {
            size: bytes.len() as u64,
            sha256: hex(digest::digest(&digest::SHA256, &bytes).as_ref()),
            name,
        };
        Ok((platform.to_owned(), file))
    };
    PLATFORMS.into_iter().map(of).collect()
}

fn read(file: &Path) -> Done<Vec<u8>> {
    std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))
}

fn write(release: Release, told: &Told) -> Done {
    let text = std::env::var(KEY).map_err(|_| format!("{KEY} holds no key"))?;
    let key = STANDARD
        .decode(text.trim())
        .ok()
        .and_then(|k| Ed25519KeyPair::from_pkcs8(&k).ok())
        .ok_or_else(|| format!("{KEY} is not a key of `sbrelease key`"))?;
    let signed = release.sign(&key).map_err(|e| e.to_string())?;
    /* As the programs will: a key they do not know is found here, not there */
    Release::open(&signed, &release.program, &keys())
        .map_err(|why| format!("The programs would not take it: {why}"))?;
    std::fs::write(&told.to, signed).map_err(|e| format!("{}: {e}", told.to.display()))?;
    let safe = release.oldest_safe.map(|v| format!(", safe from {v}"));
    println!(
        "{} {}{}",
        release.program,
        release.latest,
        safe.unwrap_or_default()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &str) -> Version {
        text.parse().unwrap()
    }

    fn told(oldest: Option<&str>, reason: Option<&str>) -> Told {
        Told {
            before: None,
            oldest_safe: oldest.map(str::to_owned),
            reason: reason.map(str::to_owned),
            to: PathBuf::new(),
        }
    }

    fn release() -> Release {
        Release {
            program: "sbgate".into(),
            latest: version("1.5.0"),
            made: Timestamp::now(),
            oldest_safe: Some(version("1.4.2")),
            reason: Some("a leak".into()),
            files: BTreeMap::new(),
        }
    }

    #[test]
    fn keeps_what_was_not_safe() {
        /* A form's empty fields */
        let kept = safe_from(release(), &told(Some(""), Some(" "))).unwrap();
        assert_eq!(kept, {
            let mut same = release();
            same.made = kept.made;
            same
        });
        let marked = safe_from(release(), &told(Some("1.5.0"), Some("another"))).unwrap();
        assert_eq!(marked.oldest_safe, Some(version("1.5.0")));
        assert_eq!(marked.reason.as_deref(), Some("another"));
    }

    #[test]
    fn refuses_what_would_mislead() {
        let refused = |oldest, reason| safe_from(release(), &told(oldest, reason)).is_err();
        assert!(refused(Some("1.5.1"), Some("not out yet")));
        assert!(refused(Some("1.4.1"), Some("goes back")));
        assert!(refused(Some("1.5.0"), None));
        assert!(refused(None, Some("of nothing")));
        assert!(refused(Some("1.5.0"), Some("two\nlines")));
        assert!(refused(Some("1.5.0"), Some(&"x".repeat(REASON_MAX + 1))));
        assert!(known("other").is_err());
    }

    #[test]
    fn takes_every_platform_or_none() {
        let dir = tempfile::tempdir().unwrap();
        for platform in &PLATFORMS[..5] {
            let end = if platform.starts_with("windows") {
                ".exe"
            } else {
                ""
            };
            std::fs::write(dir.path().join(format!("sbgate-{platform}{end}")), "abc").unwrap();
        }
        assert!(files_in(dir.path(), "sbgate").is_err());
        std::fs::write(dir.path().join("sbgate-windows-x86_64.exe"), "abc").unwrap();
        let files = files_in(dir.path(), "sbgate").unwrap();
        assert_eq!(files.len(), PLATFORMS.len());
        let file = &files["windows-x86_64"];
        assert_eq!(
            (file.name.as_str(), file.size),
            ("sbgate-windows-x86_64.exe", 3)
        );
        assert!(file.sha256.starts_with("ba7816bf8f01cfea"));
    }
}
