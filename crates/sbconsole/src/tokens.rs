use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub use sbcommon::api::TOKEN_PREFIX as PREFIX;
use sbcommon::api::{Api, Credential, DEFAULT_URL, address};
use sbcommon::error::{Exit, Failure, Result};
pub use sbcommon::keep::Store;
use sbcommon::keep::{Keep, Secret, variable};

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

pub struct Tokens {
    keep: Keep,
    pub config: Config,
}

impl Tokens {
    pub fn open() -> Result<Self> {
        let keep = Keep::open("sbconsole")?;
        let config = keep.read("config.json")?;
        Ok(Self { keep, config })
    }

    /// Keeps a token: in the system's keychain, else in a file of its user's
    pub fn add(
        &mut self,
        name: &str,
        token: &str,
        url: &str,
        expires_at: Option<String>,
    ) -> Result<Store> {
        let store = self.keep.put(&Secret { name, url }, token)?;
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
        self.keep.forget(&secret(name, &kept), kept.store)?;
        self.config.tokens.remove(name);
        if self.config.current.as_deref() == Some(name) {
            self.config.current = None;
        }
        self.save()
    }

    pub fn secrets_file(&self) -> PathBuf {
        self.keep.secrets_file()
    }

    pub fn kept(&self, name: &str) -> Result<Kept> {
        self.config.tokens.get(name).cloned().ok_or_else(|| {
            Failure::new(
                Exit::NoToken,
                format!("No token is kept as \"{name}\" (sbconsole token list)"),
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
        let token = self
            .keep
            .get(&secret(name, &kept), kept.store)
            .map_err(lost)?;
        Ok((token, kept))
    }

    fn save(&self) -> Result<()> {
        self.keep.write("config.json", &self.config)
    }
}

fn secret<'a>(name: &'a str, kept: &'a Kept) -> Secret<'a> {
    Secret {
        name,
        url: &kept.url,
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
        return Ok(Api::new(
            address_told()?,
            Credential::Token(checked(&token)?),
        ));
    }
    let tokens = Tokens::open()?;
    let name = match (named, &tokens.config.current) {
        (Some(name), _) => name.to_owned(),
        (None, Some(name)) => name.clone(),
        (None, None) if tokens.config.tokens.is_empty() => {
            return Err(Failure::new(
                Exit::NoToken,
                "No access token: make one in Console (Account settings > Access tokens), then run: sbconsole token add",
            ));
        }
        (None, None) => {
            return Err(Failure::new(
                Exit::NoToken,
                "No token is in use: sbconsole token use <name>, or --as <name>",
            ));
        }
    };
    let (token, kept) = tokens.read(&name)?;
    Ok(Api::new(address(&kept.url)?, Credential::Token(token)))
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
