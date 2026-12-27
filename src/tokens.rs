use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::api::{Api, DEFAULT_URL, address};
use crate::error::{Exit, Failure, Result};

/// What an access token begins with
pub const PREFIX: &str = "sbpat_";
const SERVICE: &str = "sbgate";

#[derive(Default, Serialize, Deserialize)]
pub struct Config {
    /// The name of the one used when none is told
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    #[serde(default)]
    pub tokens: BTreeMap<String, Kept>,
}

/// A token kept: all but itself
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Kept {
    /// The one address it is sent to
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    pub store: Store,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Store {
    Keychain,
    File,
}

pub struct Tokens {
    dir: PathBuf,
    pub config: Config,
}

impl Tokens {
    pub fn open() -> Result<Self> {
        let dir = folder()?;
        let config = read_json(&dir.join("config.json"))?;
        Ok(Self { dir, config })
    }

    /// Keeps a token: in the system's keychain, else in a file of its user's
    pub fn add(
        &mut self,
        name: &str,
        token: &str,
        url: &str,
        expires_at: Option<String>,
    ) -> Result<Store> {
        let store = if !file_alone() && keep_in_keychain(name, url, token) {
            Store::Keychain
        } else {
            let mut secrets = self.secrets()?;
            secrets.insert(name.to_owned(), token.to_owned());
            write_json(&self.dir, "secrets.json", &secrets)?;
            Store::File
        };
        self.config.tokens.insert(
            name.to_owned(),
            Kept {
                url: url.to_owned(),
                expires_at,
                store,
            },
        );
        if self.config.current.is_none() {
            self.config.current = Some(name.to_owned());
        }
        self.save()?;
        Ok(store)
    }

    pub fn use_one(&mut self, name: &str) -> Result<()> {
        self.kept(name)?;
        self.config.current = Some(name.to_owned());
        self.save()
    }

    pub fn remove(&mut self, name: &str) -> Result<()> {
        let kept = self.kept(name)?;
        match kept.store {
            Store::Keychain => match entry(name, &kept.url).and_then(|e| e.delete_credential()) {
                Ok(()) | Err(keyring::Error::NoEntry) => {}
                Err(e) => {
                    return Err(Failure::failed(format!(
                        "The keychain did not remove it: {e}"
                    )));
                }
            },
            Store::File => {
                let mut secrets = self.secrets()?;
                secrets.remove(name);
                write_json(&self.dir, "secrets.json", &secrets)?;
            }
        }
        self.config.tokens.remove(name);
        if self.config.current.as_deref() == Some(name) {
            self.config.current = None;
        }
        self.save()
    }

    pub fn secrets_file(&self) -> PathBuf {
        self.dir.join("secrets.json")
    }

    pub fn kept(&self, name: &str) -> Result<Kept> {
        self.config.tokens.get(name).cloned().ok_or_else(|| {
            Failure::new(
                Exit::NoToken,
                format!("No token is kept as \"{name}\" (sbgate token list)"),
            )
        })
    }

    fn read(&self, name: &str) -> Result<(String, Kept)> {
        let kept = self.kept(name)?;
        let lost = |why: String| {
            Failure::new(
                Exit::NoToken,
                format!("The token \"{name}\" could not be read: {why}"),
            )
        };
        let token = match kept.store {
            Store::Keychain => entry(name, &kept.url)
                .and_then(|e| e.get_password())
                .map_err(|e| lost(e.to_string()))?,
            Store::File => self
                .secrets()?
                .remove(name)
                .ok_or_else(|| lost(format!("not in {}", self.secrets_file().display())))?,
        };
        Ok((token, kept))
    }

    fn secrets(&self) -> Result<BTreeMap<String, String>> {
        read_json(&self.secrets_file())
    }

    fn save(&self) -> Result<()> {
        write_json(&self.dir, "config.json", &self.config)
    }
}

/// The token a command is run with: `SYNCBRIDGE_TOKEN`, the one named, or
/// the one in use
pub fn api(named: Option<&str>) -> Result<Api> {
    if let Some(token) = variable("SYNCBRIDGE_TOKEN") {
        if named.is_some() {
            return Err(Failure::usage(
                "SYNCBRIDGE_TOKEN is set, and --as names another token: one of them",
            ));
        }
        return Ok(Api::new(address_told()?, checked(&token)?));
    }
    let tokens = Tokens::open()?;
    let name = match (named, &tokens.config.current) {
        (Some(name), _) => name.to_owned(),
        (None, Some(name)) => name.clone(),
        (None, None) if tokens.config.tokens.is_empty() => {
            return Err(Failure::new(
                Exit::NoToken,
                "No access token: make one in Console (Account settings > Access tokens), then run: sbgate token add",
            ));
        }
        (None, None) => {
            return Err(Failure::new(
                Exit::NoToken,
                "No token is in use: sbgate token use <name>, or --as <name>",
            ));
        }
    };
    let (token, kept) = tokens.read(&name)?;
    Ok(Api::new(address(&kept.url)?, token))
}

/// The address that goes with `SYNCBRIDGE_TOKEN`
fn address_told() -> Result<String> {
    address(
        variable("SYNCBRIDGE_API_URL")
            .as_deref()
            .unwrap_or(DEFAULT_URL),
    )
}

/// A token as given: the server tells whether it is one of its own
pub fn checked(token: &str) -> Result<String> {
    let token = token.trim();
    if !token.starts_with(PREFIX) || !token.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(Failure::new(
            Exit::NoToken,
            format!("That is not an access token: one begins with {PREFIX}"),
        ));
    }
    Ok(token.to_owned())
}

pub fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn entry(name: &str, url: &str) -> keyring::Result<keyring::Entry> {
    keyring::Entry::new(SERVICE, &format!("{name} ({url})"))
}

/// Read back: a keychain that takes one and does not give it is of no use
fn keep_in_keychain(name: &str, url: &str, token: &str) -> bool {
    entry(name, url)
        .and_then(|e| {
            e.set_password(token)?;
            e.get_password()
        })
        .is_ok_and(|kept| kept == token)
}

/// `SBGATE_STORE=file`: the keychain left alone
fn file_alone() -> bool {
    variable("SBGATE_STORE").as_deref() == Some("file")
}

fn folder() -> Result<PathBuf> {
    if let Some(dir) = variable("SBGATE_CONFIG_DIR") {
        return Ok(dir.into());
    }
    let base = if cfg!(windows) {
        variable("APPDATA").map(PathBuf::from)
    } else {
        variable("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from(variable("HOME")?).join(".config")))
    };
    base.map(|b| b.join("sbgate"))
        .ok_or_else(|| Failure::failed("No folder to keep tokens in: set SBGATE_CONFIG_DIR"))
}

fn read_json<T: Default + DeserializeOwned>(file: &Path) -> Result<T> {
    let text = match fs::read(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
        Err(e) => return Err(Failure::failed(format!("{}: {e}", file.display()))),
    };
    /* What is wrong in it is not told: it may quote a token */
    serde_json::from_slice(&text).map_err(|_| {
        Failure::failed(format!(
            "{} is not readable: mend it or remove it",
            file.display()
        ))
    })
}

/// Written beside it and put in its place: never half a file, and never one
/// another user could read
fn write_json(dir: &Path, name: &str, value: &impl Serialize) -> Result<()> {
    let file = dir.join(name);
    let failed = |e: std::io::Error| Failure::failed(format!("{}: {e}", file.display()));
    make_folder(dir).map_err(failed)?;
    let beside = dir.join(format!(".{name}.{}", std::process::id()));
    let _ = fs::remove_file(&beside);
    let text = serde_json::to_vec_pretty(value).map_err(|e| failed(e.into()))?;
    let written = own_file(&beside)
        .and_then(|mut f| {
            f.write_all(&text)?;
            f.sync_all()
        })
        .and_then(|()| fs::rename(&beside, &file));
    if written.is_err() {
        let _ = fs::remove_file(&beside);
    }
    written.map_err(failed)
}

#[cfg(unix)]
fn make_folder(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

#[cfg(unix)]
fn own_file(file: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(file)
}

/* A user's own application data is theirs alone on Windows */
#[cfg(not(unix))]
fn make_folder(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)
}

#[cfg(not(unix))]
fn own_file(file: &Path) -> std::io::Result<fs::File> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(file)
}
