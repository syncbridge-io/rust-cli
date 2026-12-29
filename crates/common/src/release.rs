//! What is told of a program's newest release: one file, signed, so that a
//! program is replaced by no other than its makers'
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use aws_lc_rs::signature::{ED25519, Ed25519KeyPair, UnparsedPublicKey};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

const KEYS: &str = include_str!("release-keys.txt");

/// Its parts are numbers, and compared as such
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Version(u64, u64, u64);

impl FromStr for Version {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let parts: Option<Vec<u64>> = text.split('.').map(|p| p.parse().ok()).collect();
        match parts.as_deref() {
            Some(&[major, minor, patch]) => Ok(Self(major, minor, patch)),
            _ => Err(format!("{text} is not a version as 1.4.2")),
        }
    }
}

impl TryFrom<String> for Version {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        text.parse()
    }
}

impl From<Version> for String {
    fn from(version: Version) -> Self {
        version.to_string()
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub program: String,
    pub latest: Version,
    /// Of two, the one made later is right: an old one is not taken again
    pub made: Timestamp,
    /// Those before it are to be left at once, and why
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oldest_safe: Option<Version>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// By the platform: `linux-x86_64`
    pub files: BTreeMap<String, File>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

/// In one file with its signature: they are never read of two releases
#[derive(Serialize, Deserialize)]
struct Signed {
    payload: String,
    signature: String,
}

/// The public keys built into the program
pub fn keys() -> Vec<String> {
    keys_in(KEYS)
}

fn keys_in(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

impl Release {
    /// Read only once its signature is known to be right
    pub fn open(text: &str, program: &str, keys: &[String]) -> Result<Self, String> {
        let not_whole = || "it is not a release's file".to_owned();
        let signed: Signed = serde_json::from_str(text).map_err(|_| not_whole())?;
        let payload = STANDARD.decode(signed.payload).map_err(|_| not_whole())?;
        let signature = STANDARD.decode(signed.signature).map_err(|_| not_whole())?;
        let is_by = |key: &String| {
            STANDARD.decode(key).is_ok_and(|key| {
                UnparsedPublicKey::new(&ED25519, key)
                    .verify(&payload, &signature)
                    .is_ok()
            })
        };
        if !keys.iter().any(is_by) {
            return Err("its signature is not SyncBridge's".into());
        }
        let release: Self = serde_json::from_slice(&payload).map_err(|_| not_whole())?;
        if release.program != program {
            return Err(format!("it is of {}", release.program));
        }
        Ok(release)
    }

    pub fn sign(&self, key: &Ed25519KeyPair) -> serde_json::Result<String> {
        let payload = serde_json::to_vec(self)?;
        serde_json::to_string(&Signed {
            signature: STANDARD.encode(key.sign(&payload)),
            payload: STANDARD.encode(payload),
        })
    }

    /// Why a version is to be left at once
    pub fn unsafe_for(&self, version: Version) -> Option<&str> {
        self.oldest_safe
            .filter(|oldest| version < *oldest)
            .map(|_| self.reason.as_deref().unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use aws_lc_rs::rand::SystemRandom;
    use aws_lc_rs::signature::KeyPair;

    use super::*;

    fn version(text: &str) -> Version {
        text.parse().unwrap()
    }

    fn release() -> Release {
        Release {
            program: "sbgate".into(),
            latest: version("1.5.0"),
            made: "2026-12-28T10:00:00Z".parse().unwrap(),
            oldest_safe: Some(version("1.4.2")),
            reason: Some("a leak".into()),
            files: BTreeMap::new(),
        }
    }

    fn key() -> (Ed25519KeyPair, String) {
        let made = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let key = Ed25519KeyPair::from_pkcs8(made.as_ref()).unwrap();
        let public = STANDARD.encode(key.public_key().as_ref());
        (key, public)
    }

    #[test]
    fn compares_versions_by_number() {
        assert!(version("1.10.0") > version("1.9.9"));
        assert!(version("0.1.10") > version("0.1.9"));
        for wrong in ["1.2", "1.2.3.4", "v1.2.3", "1.2.3-rc.1", ""] {
            assert!(wrong.parse::<Version>().is_err(), "{wrong}");
        }
    }

    #[test]
    fn takes_only_what_is_signed() {
        let ((mine, public), (other, others)) = (key(), key());
        let text = release().sign(&mine).unwrap();
        let open = |text: &str, program: &str, keys: &[&String]| {
            let keys: Vec<String> = keys.iter().map(|k| (*k).clone()).collect();
            Release::open(text, program, &keys)
        };
        /* A second key is there for when the first is lost */
        assert_eq!(open(&text, "sbgate", &[&others, &public]), Ok(release()));
        assert!(open(&text, "sbconsole", &[&public]).is_err());
        assert!(open(&text, "sbgate", &[&others]).is_err());
        assert!(open(&text, "sbgate", &[]).is_err());
        assert!(open(&release().sign(&other).unwrap(), "sbgate", &[&public]).is_err());
        /* Another payload under the same signature */
        let mut changed: Signed = serde_json::from_str(&text).unwrap();
        let payload = STANDARD.decode(&changed.payload).unwrap();
        let payload = String::from_utf8(payload)
            .unwrap()
            .replace("1.5.0", "1.6.0");
        changed.payload = STANDARD.encode(payload);
        let changed = serde_json::to_string(&changed).unwrap();
        assert!(open(&changed, "sbgate", &[&public]).is_err());
        assert!(open("{}", "sbgate", &[&public]).is_err());
    }

    #[test]
    fn warns_still_after_a_plain_release() {
        let release = release();
        assert_eq!(release.unsafe_for(version("1.4.1")), Some("a leak"));
        assert_eq!(release.unsafe_for(version("1.4.2")), None);
        let mut plain = release;
        plain.oldest_safe = None;
        assert_eq!(plain.unsafe_for(version("0.0.1")), None);
    }

    #[test]
    fn reads_the_keys_alone() {
        assert_eq!(keys_in("# one\n\n abc= \nd\n"), ["abc=", "d"]);
        for key in keys() {
            assert_eq!(STANDARD.decode(key).unwrap().len(), 32);
        }
    }
}
