//! A secret sealed for one host, as `@syncbridge/common` seals it: only the
//! host's private key opens it, and Console never reads it. X25519 with a key
//! of its own each time, HKDF-SHA256, AES-256-GCM
use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use aws_lc_rs::agreement::{EphemeralPrivateKey, UnparsedPublicKey, X25519, agree_ephemeral};
use aws_lc_rs::hkdf::{HKDF_SHA256, Salt};
use aws_lc_rs::rand::{SystemRandom, fill};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use sbcommon::error::{Failure, Result};

const PREFIX: &str = "sbseal1.";
const INFO: &[u8] = b"syncbridge sealed box v1";
/// An X25519 public key's SPKI, but for its 32 bytes
const SPKI: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x6e, 0x03, 0x21, 0x00,
];
/// What Console takes of one, sealed
const SEALED_MAX: usize = 16384;

fn failed<E>(_: E) -> Failure {
    Failure::failed("The secret could not be sealed. Nothing was changed")
}

/// For whom `public_key` is of: an X25519 key's SPKI, in base64
pub fn seal(public_key: &str, value: &str) -> Result<String> {
    let recipient = STANDARD.decode(public_key.trim()).unwrap_or_default();
    let Some(theirs) = recipient
        .strip_prefix(&SPKI[..])
        .filter(|key| key.len() == 32)
    else {
        return Err(Failure::failed(
            "What the host's secrets are sealed with is not a key. Nothing was changed",
        ));
    };
    let own = EphemeralPrivateKey::generate(&X25519, &SystemRandom::new()).map_err(failed)?;
    let mut ephemeral = SPKI.to_vec();
    ephemeral.extend(own.compute_public_key().map_err(failed)?.as_ref());

    let salt = [&ephemeral[..], &recipient].concat();
    let mut key = [0; 32];
    let theirs = UnparsedPublicKey::new(&X25519, theirs);
    agree_ephemeral(own, theirs, aws_lc_rs::error::Unspecified, |shared| {
        Salt::new(HKDF_SHA256, &salt)
            .extract(shared)
            .expand(&[INFO], HKDF_SHA256)?
            .fill(&mut key)
    })
    .map_err(failed)?;

    let mut iv = [0; 12];
    fill(&mut iv).map_err(failed)?;
    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &key).map_err(failed)?);
    let mut text = value.as_bytes().to_vec();
    let nonce = Nonce::assume_unique_for_key(iv);
    let tag = key
        .seal_in_place_separate_tag(nonce, Aad::empty(), &mut text)
        .map_err(failed)?;

    let mut all = vec![ephemeral.len() as u8];
    for part in [&ephemeral[..], &iv, tag.as_ref(), &text] {
        all.extend(part);
    }
    let sealed = format!("{PREFIX}{}", STANDARD.encode(all));
    if sealed.len() > SEALED_MAX {
        return Err(Failure::usage(
            "Too long for a secret: 12 KB at most. Nothing was changed",
        ));
    }
    Ok(sealed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::agreement::{PrivateKey, agree};

    fn open(own: &PrivateKey, own_spki: &[u8], sealed: &str) -> String {
        let all = STANDARD.decode(&sealed[PREFIX.len()..]).unwrap();
        let (ephemeral, rest) = all[1..].split_at(all[0] as usize);
        let (iv, rest) = rest.split_at(12);
        let (tag, text) = rest.split_at(16);
        let mut key = [0; 32];
        let theirs = UnparsedPublicKey::new(&X25519, &ephemeral[SPKI.len()..]);
        agree(own, theirs, aws_lc_rs::error::Unspecified, |shared| {
            Salt::new(HKDF_SHA256, &[ephemeral, own_spki].concat())
                .extract(shared)
                .expand(&[INFO], HKDF_SHA256)?
                .fill(&mut key)
        })
        .unwrap();
        let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &key).unwrap());
        let mut text = [text, tag].concat();
        let nonce = Nonce::try_assume_unique_for_key(iv).unwrap();
        let text = key.open_in_place(nonce, Aad::empty(), &mut text).unwrap();
        String::from_utf8(text.to_vec()).unwrap()
    }

    #[test]
    fn is_opened_by_the_host_alone() {
        let own = PrivateKey::generate(&X25519).unwrap();
        let mut spki = SPKI.to_vec();
        spki.extend(own.compute_public_key().unwrap().as_ref());
        let public = STANDARD.encode(&spki);
        let sealed = seal(&public, "hunter2 ğüşİ").unwrap();
        assert!(sealed.starts_with(PREFIX) && !sealed.contains("hunter2"));
        assert_eq!(open(&own, &spki, &sealed), "hunter2 ğüşİ");
        assert_ne!(seal(&public, "x").unwrap(), seal(&public, "x").unwrap());
        assert!(seal(&public, &"x".repeat(12_200)).is_ok());
        assert!(seal(&public, &"x".repeat(12_300)).is_err());
        assert!(seal("bm90IGEga2V5", "x").is_err() && seal("", "x").is_err());
    }
}
