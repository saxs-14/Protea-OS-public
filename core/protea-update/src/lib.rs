//! Protea updates.
//!
//! The PC has two system slots, A and B. An update is written to the slot
//! that is not running, the bootloader is told to try it a limited number
//! of times, and only a boot that passes the health check marks it good.
//! If power is cut while writing, or the new system fails to boot three
//! times, the PC starts the old slot again. RAUC does the writing and GRUB
//! the counting; [`slots`] models the same rules so they can be tested.
//!
//! Before anything is downloaded, the update feed (a few lines naming the
//! newest version and its bundle) must carry a valid Ed25519 signature from
//! the Protea release key, must not have expired, must be for this kind of
//! PC and must be newer than what is installed ([`feed`]). [`policy`]
//! decides whether now is a good time.

pub mod feed;
pub mod install;
pub mod policy;
pub mod slots;
pub mod version;

pub use feed::{verify_feed, Feed, FeedError};
pub use policy::{decide, Decision, Situation};
pub use slots::{Slot, SlotState, SlotStatus};
pub use version::Version;

use sha2::{Digest, Sha256};
use std::io::{self, Read};

/// SHA-256 of everything `reader` yields, as lower-case hex.
pub fn sha256_hex(mut reader: impl Read) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(to_hex(&hasher.finalize()))
}

pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn from_hex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if text.len() % 2 != 0 {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_answer() {
        assert_eq!(
            sha256_hex(&b"abc"[..]).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn hex_round_trip() {
        assert_eq!(from_hex(&to_hex(&[0, 15, 255])).unwrap(), [0, 15, 255]);
        assert!(from_hex("abc").is_none());
        assert!(from_hex("zz").is_none());
    }
}
