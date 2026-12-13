//! Text encoding of sync messages (sent inside the encrypted session).
//!
//! ```text
//! seen <device-hex> <stamp>          one line per device in the version vector
//! set <stamp> <key> <value>          a change that sets a value
//! del <stamp> <key>                  a change that clears a value
//! ```
//!
//! Fields are separated by tabs; `\`, tab and newline inside keys and values
//! are escaped as `\\`, `\t` and `\n`.

use crate::hlc::Stamp;
use crate::replica::{Change, VersionVector};

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out
}

fn unescape(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            out.push(match chars.next()? {
                '\\' => '\\',
                't' => '\t',
                'n' => '\n',
                'r' => '\r',
                _ => return None,
            });
        } else {
            out.push(c);
        }
    }
    Some(out)
}

pub fn encode(seen: &VersionVector, changes: &[Change]) -> String {
    let mut out = String::new();
    for (device, stamp) in &seen.0 {
        out.push_str(&format!("seen\t{device:x}\t{stamp}\n"));
    }
    for change in changes {
        match &change.value {
            Some(value) => out.push_str(&format!(
                "set\t{}\t{}\t{}\n",
                change.stamp,
                escape(&change.key),
                escape(value)
            )),
            None => out.push_str(&format!("del\t{}\t{}\n", change.stamp, escape(&change.key))),
        }
    }
    out
}

/// Size limit for one decoded message (a few thousand playlists' worth).
pub const MAX_MESSAGE_BYTES: usize = 8 * 1024 * 1024;

pub fn decode(text: &str) -> Result<(VersionVector, Vec<Change>), String> {
    if text.len() > MAX_MESSAGE_BYTES {
        return Err("message too large".into());
    }
    let mut seen = VersionVector::default();
    let mut changes = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let bad = || format!("line {}: malformed", number + 1);
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.as_slice() {
            ["seen", device, stamp] => {
                let device = u64::from_str_radix(device, 16).map_err(|_| bad())?;
                let stamp = Stamp::parse(stamp).ok_or_else(bad)?;
                if stamp.device != device {
                    return Err(bad());
                }
                seen.0.insert(device, stamp);
            }
            ["set", stamp, key, value] => changes.push(Change {
                stamp: Stamp::parse(stamp).ok_or_else(bad)?,
                key: unescape(key).ok_or_else(bad)?,
                value: Some(unescape(value).ok_or_else(bad)?),
            }),
            ["del", stamp, key] => changes.push(Change {
                stamp: Stamp::parse(stamp).ok_or_else(bad)?,
                key: unescape(key).ok_or_else(bad)?,
                value: None,
            }),
            [""] => {}
            _ => return Err(bad()),
        }
    }
    Ok((seen, changes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replica::Replica;

    #[test]
    fn round_trip_including_awkward_text() {
        let mut replica = Replica::new(0xbeef);
        replica.set_setting("greeting", "Sawubona\tnjani?\nLine two \\ done", 5);
        let list = replica.create_playlist("Tab\there", 6);
        replica.playlist_insert(&list, 0, "track", 7);
        replica.playlist_remove(&list, 0, 8);
        let all = replica.changes_since(&VersionVector::default());
        let text = encode(replica.version_vector(), &all);
        let (seen, changes) = decode(&text).unwrap();
        assert_eq!(&seen, replica.version_vector());
        assert_eq!(changes, all);
        assert!(changes.iter().any(|c| c.value.is_none()));
    }

    #[test]
    fn rejects_garbage() {
        for bad in [
            "set\t1.0.1\tkey",
            "nope\t1",
            "set\tx\tk\tv",
            "set\t1.0.1\tk\\q\tv",
            "seen\t2\t1.0.1",
        ] {
            assert!(decode(bad).is_err(), "{bad}");
        }
        assert!(decode(&"x".repeat(MAX_MESSAGE_BYTES + 1)).is_err());
    }
}
