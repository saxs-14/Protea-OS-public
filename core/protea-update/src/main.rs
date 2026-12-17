//! `protea-update`: checks the signed feed, verifies downloaded bundles,
//! shows the A/B slot state and confirms a healthy boot.
//!
//! ```text
//! protea-update status
//! protea-update check <feed-file> <signature-file>
//! protea-update verify-bundle <bundle-file> <sha256>
//! protea-update install-plan <disk-bytes>
//! protea-update mark-good
//! protea-update sign-feed <feed-file> <secret-key-file>   (release machines only)
//! ```

use protea_update::{from_hex, sha256_hex, to_hex, verify_feed, SlotState, Version};
use std::fs;
use std::process::{Command, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

const RELEASE_KEY: &str = "/usr/share/protea/release-key.pub";
const GRUBENV: &str = "/boot/shared/grub/grubenv";
const COMPATIBLE: &str = "protea-pc-x86_64";

fn installed_version() -> Result<Version, String> {
    let text =
        fs::read_to_string("/etc/os-release").map_err(|e| format!("/etc/os-release: {e}"))?;
    text.lines()
        .find_map(|line| line.strip_prefix("VERSION_ID="))
        .map(|v| v.trim_matches('"'))
        .and_then(Version::parse)
        .ok_or_else(|| "no VERSION_ID in /etc/os-release".to_string())
}

fn run(args: &[String]) -> Result<String, String> {
    let read = |path: &str| fs::read_to_string(path).map_err(|e| format!("{path}: {e}"));
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["status"] => {
            let output = Command::new("grub-editenv")
                .args([GRUBENV, "list"])
                .output()
                .map_err(|e| format!("grub-editenv: {e}"))?;
            let state = SlotState::from_grubenv(&String::from_utf8_lossy(&output.stdout))
                .ok_or("unreadable grub environment")?;
            Ok(state.to_string())
        }
        ["check", feed, signature] => {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_secs();
            let feed = verify_feed(
                &read(feed)?,
                &read(signature)?,
                read(RELEASE_KEY)?.trim(),
                now,
                &installed_version()?,
                COMPATIBLE,
            )
            .map_err(|e| e.to_string())?;
            Ok(format!(
                "update {} available ({} MB): {}",
                feed.version,
                feed.size / 1_000_000,
                feed.bundle_url
            ))
        }
        ["verify-bundle", bundle, expected] => {
            let file = fs::File::open(bundle).map_err(|e| format!("{bundle}: {e}"))?;
            let actual = sha256_hex(file).map_err(|e| e.to_string())?;
            if actual.eq_ignore_ascii_case(expected.trim()) {
                Ok("bundle checksum ok".into())
            } else {
                Err(format!("bundle checksum mismatch: {actual}"))
            }
        }
        ["install-plan", disk_bytes] => {
            let bytes: u64 = disk_bytes
                .parse()
                .map_err(|_| "disk size must be a number of bytes")?;
            let plan = protea_update::install::plan(bytes).map_err(|e| e.to_string())?;
            Ok(protea_update::install::sfdisk_script(&plan)
                .trim_end()
                .to_string())
        }
        ["mark-good"] => {
            let status = Command::new("rauc")
                .args(["status", "mark-good"])
                .status()
                .map_err(|e| format!("rauc: {e}"))?;
            if status.success() {
                Ok("this system is confirmed good".into())
            } else {
                Err(format!("rauc status mark-good failed: {status}"))
            }
        }
        ["sign-feed", feed, secret] => {
            use ed25519_dalek::{Signer, SigningKey};
            let secret: [u8; 32] = from_hex(&read(secret)?)
                .and_then(|b| b.try_into().ok())
                .ok_or("secret key file must hold 64 hex digits")?;
            let key = SigningKey::from_bytes(&secret);
            Ok(to_hex(&key.sign(read(feed)?.as_bytes()).to_bytes()))
        }
        _ => Err("usage: protea-update status | check <feed> <sig> | \
                  verify-bundle <file> <sha256> | install-plan <bytes> | mark-good | sign-feed <feed> <secret>"
            .into()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(message) => {
            println!("{message}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("protea-update: {message}");
            ExitCode::FAILURE
        }
    }
}
