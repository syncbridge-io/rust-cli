//! What a program keeps for its user: in the system's keychain, else in a
//! file that user alone reads
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::error::{Failure, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Store {
    Keychain,
    File,
}

/// A secret's name: with where it is sent in the keychain, alone in the file
pub struct Secret<'a> {
    pub name: &'a str,
    pub url: &'a str,
}

pub struct Keep {
    program: &'static str,
    dir: PathBuf,
    /// `<PROGRAM>_STORE=file`: the keychain left alone
    file_alone: bool,
}

impl Keep {
    pub fn open(program: &'static str) -> Result<Self> {
        let own = |what: &str| format!("{}_{what}", program.to_uppercase());
        Ok(Self {
            program,
            dir: folder(program, &own("CONFIG_DIR"))?,
            file_alone: variable(&own("STORE")).as_deref() == Some("file"),
        })
    }

    pub fn put(&self, secret: &Secret, value: &str) -> Result<Store> {
        if !self.file_alone && self.keep_in_keychain(secret, value) {
            return Ok(Store::Keychain);
        }
        let mut secrets = self.secrets()?;
        secrets.insert(secret.name.to_owned(), value.to_owned());
        self.write("secrets.json", &secrets)?;
        Ok(Store::File)
    }

    /// Why it was not read is told without it
    pub fn get(&self, secret: &Secret, store: Store) -> std::result::Result<String, String> {
        match store {
            Store::Keychain => self
                .entry(secret)
                .and_then(|e| e.get_password())
                .map_err(|e| e.to_string()),
            Store::File => self
                .secrets()
                .map_err(|e| e.message)?
                .remove(secret.name)
                .ok_or_else(|| format!("not in {}", self.secrets_file().display())),
        }
    }

    pub fn forget(&self, secret: &Secret, store: Store) -> Result<()> {
        match store {
            Store::Keychain => match self.entry(secret).and_then(|e| e.delete_credential()) {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(e) => Err(Failure::failed(format!(
                    "The keychain did not remove it: {e}"
                ))),
            },
            Store::File => {
                let mut secrets = self.secrets()?;
                secrets.remove(secret.name);
                self.write("secrets.json", &secrets)
            }
        }
    }

    pub fn secrets_file(&self) -> PathBuf {
        self.dir.join("secrets.json")
    }

    fn secrets(&self) -> Result<BTreeMap<String, String>> {
        self.read("secrets.json")
    }

    fn entry(&self, secret: &Secret) -> keyring::Result<keyring::Entry> {
        keyring::Entry::new(self.program, &format!("{} ({})", secret.name, secret.url))
    }

    /// Read back: a keychain that takes one and does not give it is of no use
    fn keep_in_keychain(&self, secret: &Secret, value: &str) -> bool {
        self.entry(secret)
            .and_then(|e| {
                e.set_password(value)?;
                e.get_password()
            })
            .is_ok_and(|kept| kept == value)
    }

    pub fn read<T: Default + DeserializeOwned>(&self, name: &str) -> Result<T> {
        let file = self.dir.join(name);
        let text = match fs::read(&file) {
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

    /// Written beside it and put in its place: never half a file, and never
    /// one another user could read
    pub fn write(&self, name: &str, value: &impl Serialize) -> Result<()> {
        let dir = &self.dir;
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
}

/// An environment variable that says something
pub fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn folder(program: &str, told: &str) -> Result<PathBuf> {
    if let Some(dir) = variable(told) {
        return Ok(dir.into());
    }
    let base = if cfg!(windows) {
        variable("APPDATA").map(PathBuf::from)
    } else {
        variable("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from(variable("HOME")?).join(".config")))
    };
    base.map(|b| b.join(program))
        .ok_or_else(|| Failure::failed(format!("No folder to keep tokens in: set {told}")))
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
