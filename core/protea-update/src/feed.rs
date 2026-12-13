//! The signed update feed.
//!
//! The feed is a short `key = value` text published next to each release,
//! with a detached Ed25519 signature (hex) over its exact bytes:
//!
//! ```text
//! version = 0.3.0
//! compatible = protea-pc-x86_64
//! bundle = https://updates.example/protea-pc-0.3.0.raucb
//! sha256 = 9f86d0...
//! size = 734003200
//! issued = 1765600000
//! expires = 1766809600
//! ```
//!
//! The PC trusts a feed only if the signature checks out against the
//! release public key built into the image, the feed has not expired (so a
//! mirror cannot keep serving an old feed to hide a security fix), it is
//! for this kind of PC, and it offers something newer than what is
//! installed (so an old, vulnerable release cannot be pushed back on).

use crate::from_hex;
use crate::version::Version;
use ed25519_dalek::{Signature, VerifyingKey};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feed {
    pub version: Version,
    pub compatible: String,
    pub bundle_url: String,
    pub sha256: String,
    pub size: u64,
    pub issued: u64,
    pub expires: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedError {
    BadKey,
    BadSignature,
    Malformed(String),
    Expired,
    IssuedInFuture,
    WrongDevice(String),
    NotNewer { installed: String, offered: String },
    InsecureUrl,
}

impl std::fmt::Display for FeedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FeedError::BadKey => f.write_str("the release key is not a valid Ed25519 key"),
            FeedError::BadSignature => f.write_str("the update feed signature is not valid"),
            FeedError::Malformed(why) => write!(f, "the update feed is malformed: {why}"),
            FeedError::Expired => f.write_str("the update feed has expired"),
            FeedError::IssuedInFuture => f.write_str("the update feed is dated in the future"),
            FeedError::WrongDevice(c) => write!(f, "the update is for {c}, not this PC"),
            FeedError::NotNewer { installed, offered } => {
                write!(
                    f,
                    "offered {offered} is not newer than installed {installed}"
                )
            }
            FeedError::InsecureUrl => f.write_str("the bundle URL must use https"),
        }
    }
}

/// How far a feed's issue time may be ahead of the PC clock (clock skew).
pub const CLOCK_SKEW_SECS: u64 = 24 * 60 * 60;

fn parse(text: &str) -> Result<Feed, FeedError> {
    let mut fields = std::collections::BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| FeedError::Malformed(format!("bad line {line:?}")))?;
        if fields
            .insert(key.trim().to_string(), value.trim().to_string())
            .is_some()
        {
            return Err(FeedError::Malformed(format!("{} given twice", key.trim())));
        }
    }
    let mut take = |key: &str| {
        fields
            .remove(key)
            .ok_or_else(|| FeedError::Malformed(format!("missing {key}")))
    };
    let number = |key: &str, value: String| {
        value
            .parse::<u64>()
            .map_err(|_| FeedError::Malformed(format!("{key} is not a number")))
    };
    let version = take("version")?;
    let version = Version::parse(&version)
        .ok_or_else(|| FeedError::Malformed(format!("bad version {version:?}")))?;
    let compatible = take("compatible")?;
    let bundle_url = take("bundle")?;
    let sha256 = take("sha256")?.to_lowercase();
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(FeedError::Malformed("sha256 must be 64 hex digits".into()));
    }
    let size = number("size", take("size")?)?;
    let issued = number("issued", take("issued")?)?;
    let expires = number("expires", take("expires")?)?;
    if let Some(key) = fields.keys().next() {
        return Err(FeedError::Malformed(format!("unknown key {key}")));
    }
    Ok(Feed {
        version,
        compatible,
        bundle_url,
        sha256,
        size,
        issued,
        expires,
    })
}

/// Checks everything about a feed. `public_key_hex` is the release key
/// built into the image.
pub fn verify_feed(
    text: &str,
    signature_hex: &str,
    public_key_hex: &str,
    now: u64,
    installed: &Version,
    compatible: &str,
) -> Result<Feed, FeedError> {
    let key_bytes: [u8; 32] = from_hex(public_key_hex)
        .and_then(|b| b.try_into().ok())
        .ok_or(FeedError::BadKey)?;
    let key = VerifyingKey::from_bytes(&key_bytes).map_err(|_| FeedError::BadKey)?;
    let signature_bytes: [u8; 64] = from_hex(signature_hex)
        .and_then(|b| b.try_into().ok())
        .ok_or(FeedError::BadSignature)?;
    key.verify_strict(text.as_bytes(), &Signature::from_bytes(&signature_bytes))
        .map_err(|_| FeedError::BadSignature)?;

    // Only a signed feed is parsed any further.
    let feed = parse(text)?;
    if now >= feed.expires {
        return Err(FeedError::Expired);
    }
    if feed.issued > now + CLOCK_SKEW_SECS {
        return Err(FeedError::IssuedInFuture);
    }
    if feed.compatible != compatible {
        return Err(FeedError::WrongDevice(feed.compatible));
    }
    if !feed.bundle_url.starts_with("https://") {
        return Err(FeedError::InsecureUrl);
    }
    if feed.version <= *installed {
        return Err(FeedError::NotNewer {
            installed: installed.to_string(),
            offered: feed.version.to_string(),
        });
    }
    Ok(feed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::to_hex;
    use ed25519_dalek::{Signer, SigningKey};
    use rand_core::OsRng;

    const NOW: u64 = 1_765_600_000;

    fn feed_text(version: &str, expires: u64) -> String {
        format!(
            "version = {version}\ncompatible = protea-pc-x86_64\n\
             bundle = https://updates.example/protea.raucb\n\
             sha256 = {}\nsize = 10\nissued = {NOW}\nexpires = {expires}\n",
            "ab".repeat(32)
        )
    }

    fn signed(key: &SigningKey, text: &str) -> String {
        to_hex(&key.sign(text.as_bytes()).to_bytes())
    }

    fn check(key: &SigningKey, text: &str, sig: &str) -> Result<Feed, FeedError> {
        verify_feed(
            text,
            sig,
            &to_hex(key.verifying_key().as_bytes()),
            NOW,
            &Version::parse("0.2.0").unwrap(),
            "protea-pc-x86_64",
        )
    }

    #[test]
    fn accepts_a_good_feed() {
        let key = SigningKey::generate(&mut OsRng);
        let text = feed_text("0.3.0", NOW + 3600);
        let feed = check(&key, &text, &signed(&key, &text)).unwrap();
        assert_eq!(feed.version.to_string(), "0.3.0");
        assert_eq!(feed.size, 10);
    }

    #[test]
    fn rejects_tampering_and_other_keys() {
        let key = SigningKey::generate(&mut OsRng);
        let other = SigningKey::generate(&mut OsRng);
        let text = feed_text("0.3.0", NOW + 3600);
        let sig = signed(&key, &text);
        let tampered = text.replace("0.3.0", "9.9.9");
        assert_eq!(check(&key, &tampered, &sig), Err(FeedError::BadSignature));
        assert_eq!(
            check(&other, &text, &signed(&key, &text)),
            Err(FeedError::BadSignature)
        );
        assert_eq!(check(&key, &text, "00"), Err(FeedError::BadSignature));
    }

    #[test]
    fn rejects_stale_old_foreign_and_insecure_feeds() {
        let key = SigningKey::generate(&mut OsRng);
        let cases = [
            (feed_text("0.3.0", NOW), FeedError::Expired),
            (
                feed_text("0.2.0", NOW + 10),
                FeedError::NotNewer {
                    installed: "0.2.0".into(),
                    offered: "0.2.0".into(),
                },
            ),
            (
                feed_text("0.3.0", NOW + 10).replace("pc-x86_64", "phone-arm64"),
                FeedError::WrongDevice("protea-phone-arm64".into()),
            ),
            (
                feed_text("0.3.0", NOW + 10).replace("https://", "http://"),
                FeedError::InsecureUrl,
            ),
            (
                feed_text("0.3.0", NOW + 10).replace(
                    &format!("issued = {NOW}"),
                    &format!("issued = {}", NOW + 2 * CLOCK_SKEW_SECS),
                ),
                FeedError::IssuedInFuture,
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(check(&key, &text, &signed(&key, &text)), Err(expected));
        }
    }

    #[test]
    fn rejects_malformed_signed_feeds() {
        let key = SigningKey::generate(&mut OsRng);
        for text in [
            feed_text("0.3.0", NOW + 10).replace("size = 10", "size = ten"),
            feed_text("0.3.0", NOW + 10) + "extra = 1\n",
            feed_text("0.3.0", NOW + 10) + "size = 11\n",
            feed_text("0.3.0", NOW + 10).replace(&"ab".repeat(32), "abc"),
        ] {
            assert!(matches!(
                check(&key, &text, &signed(&key, &text)),
                Err(FeedError::Malformed(_))
            ));
        }
    }
}
