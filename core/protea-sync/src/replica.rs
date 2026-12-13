//! The shared state one device holds.
//!
//! Everything is a last-writer-wins register under a key:
//!
//! | Key | Value |
//! |---|---|
//! | `setting/<name>` | the setting's value |
//! | `playlist/<id>/name` | playlist name |
//! | `playlist/<id>/deleted` | `1` once deleted |
//! | `entry/<playlist id>/<entry id>` | `<position>` U+001F `<track id>`, or removed |
//!
//! A playlist's order comes from each entry's position, a string chosen to
//! sort between its neighbours ([`position_between`]); two devices adding at
//! the same spot get the same position and the entry ids break the tie, so
//! both songs stay. Moving a song gives it a new position; removing it
//! clears the register. Ids are the stamp of the change that created the
//! thing, so they are unique without coordination.

use crate::hlc::{Clock, Stamp};
use std::collections::BTreeMap;

/// One change: a key set to a value (or cleared) at a stamp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub key: String,
    pub value: Option<String>,
    pub stamp: Stamp,
}

/// For each device, the newest of its stamps this replica has seen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VersionVector(pub BTreeMap<u64, Stamp>);

impl VersionVector {
    fn covers(&self, stamp: Stamp) -> bool {
        self.0.get(&stamp.device).is_some_and(|seen| stamp <= *seen)
    }

    fn note(&mut self, stamp: Stamp) {
        let entry = self.0.entry(stamp.device).or_insert(stamp);
        if stamp > *entry {
            *entry = stamp;
        }
    }

    pub fn merge(&mut self, other: &VersionVector) {
        for stamp in other.0.values() {
            self.note(*stamp);
        }
    }
}

const SEP: char = '\u{1f}';

/// A position string that sorts strictly between `lo` and `hi` (`None` =
/// open end). Positions use the letters a-z and never end in `a`, so there
/// is always room between any two of them.
pub fn position_between(lo: Option<&str>, hi: Option<&str>) -> String {
    let lo = lo.unwrap_or("").as_bytes();
    let mut hi = hi.map(str::as_bytes);
    let mut out = String::new();
    let mut i = 0;
    loop {
        let l = lo.get(i).map_or(0, |c| u32::from(c - b'a'));
        let h = match hi {
            Some(h) => u32::from(h[i] - b'a'),
            None => 26,
        };
        if h > l + 1 {
            out.push(char::from(b'a' + ((l + h) / 2) as u8));
            return out;
        }
        out.push(char::from(b'a' + l as u8));
        if h == l + 1 {
            // Any continuation of `out` is now below `hi`.
            hi = None;
        }
        i += 1;
    }
}

#[derive(Debug, Clone)]
pub struct Replica {
    clock: Clock,
    entries: BTreeMap<String, (Option<String>, Stamp)>,
    seen: VersionVector,
}

impl Replica {
    pub fn new(device: u64) -> Self {
        Replica {
            clock: Clock::new(device),
            entries: BTreeMap::new(),
            seen: VersionVector::default(),
        }
    }

    pub fn device(&self) -> u64 {
        self.clock.device()
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.entries.get(key).and_then(|(v, _)| v.as_deref())
    }

    /// Records a local change and returns its stamp.
    fn write(&mut self, key: String, value: Option<String>, now: u64) -> Stamp {
        let stamp = self.clock.tick(now);
        self.seen.note(stamp);
        self.entries.insert(key, (value, stamp));
        stamp
    }

    pub fn set_setting(&mut self, name: &str, value: &str, now: u64) {
        self.write(format!("setting/{name}"), Some(value.to_string()), now);
    }

    pub fn setting(&self, name: &str) -> Option<&str> {
        self.get(&format!("setting/{name}"))
    }

    pub fn create_playlist(&mut self, name: &str, now: u64) -> String {
        let stamp = self.clock.tick(now);
        let id = stamp.to_string();
        self.seen.note(stamp);
        self.entries.insert(
            format!("playlist/{id}/name"),
            (Some(name.to_string()), stamp),
        );
        id
    }

    pub fn rename_playlist(&mut self, id: &str, name: &str, now: u64) {
        self.write(format!("playlist/{id}/name"), Some(name.to_string()), now);
    }

    pub fn delete_playlist(&mut self, id: &str, now: u64) {
        self.write(format!("playlist/{id}/deleted"), Some("1".into()), now);
    }

    /// Playlists that exist and are not deleted, as (id, name), by name.
    pub fn playlists(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = self
            .entries
            .iter()
            .filter_map(|(key, (value, _))| {
                let id = key.strip_prefix("playlist/")?.strip_suffix("/name")?;
                let name = value.clone()?;
                (self.get(&format!("playlist/{id}/deleted")) != Some("1"))
                    .then(|| (id.to_string(), name))
            })
            .collect();
        out.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
        out
    }

    /// The playlist's live entries in order: (entry key, position, track).
    fn ordered_entries(&self, playlist: &str) -> Vec<(String, String, String)> {
        let prefix = format!("entry/{playlist}/");
        let mut out: Vec<(String, String, String)> = self
            .entries
            .range(prefix.clone()..)
            .take_while(|(key, _)| key.starts_with(&prefix))
            .filter_map(|(key, (value, _))| {
                let (position, track) = value.as_deref()?.split_once(SEP)?;
                Some((key.clone(), position.to_string(), track.to_string()))
            })
            .collect();
        out.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
        out
    }

    pub fn playlist_tracks(&self, playlist: &str) -> Vec<String> {
        self.ordered_entries(playlist)
            .into_iter()
            .map(|(_, _, track)| track)
            .collect()
    }

    fn position_at(&self, entries: &[(String, String, String)], index: usize) -> String {
        let lo = index.checked_sub(1).map(|i| entries[i].1.as_str());
        let hi = entries.get(index).map(|e| e.1.as_str());
        // Equal neighbours (from concurrent inserts) leave no gap between
        // them; place after the lower one instead.
        match (lo, hi) {
            (Some(l), Some(h)) if l == h => position_between(Some(l), None),
            _ => position_between(lo, hi),
        }
    }

    /// Inserts `track` so it ends up at `index` (clamped to the end).
    pub fn playlist_insert(&mut self, playlist: &str, index: usize, track: &str, now: u64) {
        let entries = self.ordered_entries(playlist);
        let index = index.min(entries.len());
        let position = self.position_at(&entries, index);
        let stamp = self.clock.tick(now);
        self.seen.note(stamp);
        self.entries.insert(
            format!("entry/{playlist}/{stamp}"),
            (Some(format!("{position}{SEP}{track}")), stamp),
        );
    }

    pub fn playlist_remove(&mut self, playlist: &str, index: usize, now: u64) -> bool {
        let entries = self.ordered_entries(playlist);
        let Some((key, _, _)) = entries.get(index) else {
            return false;
        };
        self.write(key.clone(), None, now);
        true
    }

    pub fn playlist_move(&mut self, playlist: &str, from: usize, to: usize, now: u64) -> bool {
        let mut entries = self.ordered_entries(playlist);
        if from >= entries.len() {
            return false;
        }
        let (key, _, track) = entries.remove(from);
        let to = to.min(entries.len());
        let position = self.position_at(&entries, to);
        self.write(key, Some(format!("{position}{SEP}{track}")), now);
        true
    }

    pub fn version_vector(&self) -> &VersionVector {
        &self.seen
    }

    /// Everything a peer that has seen `theirs` is missing.
    pub fn changes_since(&self, theirs: &VersionVector) -> Vec<Change> {
        self.entries
            .iter()
            .filter(|(_, (_, stamp))| !theirs.covers(*stamp))
            .map(|(key, (value, stamp))| Change {
                key: key.clone(),
                value: value.clone(),
                stamp: *stamp,
            })
            .collect()
    }

    /// Merges changes from a peer whose version vector is `their_seen`.
    /// Returns how many changes won. Changes stamped implausibly far in the
    /// future are refused, and then the peer's version vector is not
    /// adopted (so they are asked for again once the clocks agree).
    pub fn apply(&mut self, changes: &[Change], their_seen: &VersionVector, now: u64) -> usize {
        let mut won = 0;
        let mut refused = false;
        for change in changes {
            if !self.clock.observe(change.stamp, now) {
                refused = true;
                continue;
            }
            let newer = self
                .entries
                .get(&change.key)
                .is_none_or(|(_, stamp)| change.stamp > *stamp);
            if newer {
                self.entries
                    .insert(change.key.clone(), (change.value.clone(), change.stamp));
                won += 1;
            }
            self.seen.note(change.stamp);
        }
        if !refused {
            self.seen.merge(their_seen);
        }
        won
    }

    /// The visible state, for comparing replicas.
    pub fn snapshot(&self) -> BTreeMap<String, Option<String>> {
        self.entries
            .iter()
            .map(|(k, (v, _))| (k.clone(), v.clone()))
            .collect()
    }
}

/// Brings two replicas up to date with each other, as a sync session does.
pub fn sync_pair(a: &mut Replica, b: &mut Replica, now: u64) {
    let to_b = a.changes_since(b.version_vector());
    let a_seen = a.version_vector().clone();
    let to_a = b.changes_since(&a_seen);
    let b_seen = b.version_vector().clone();
    b.apply(&to_b, &a_seen, now);
    a.apply(&to_a, &b_seen, now);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Small deterministic random numbers (no extra crates).
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
    }

    #[test]
    fn positions_always_fit_between() {
        let mut rng = Rng(42);
        let mut list: Vec<String> = Vec::new();
        for _ in 0..2_000 {
            let i = rng.below(list.len() + 1);
            let lo = i.checked_sub(1).map(|j| list[j].as_str());
            let hi = list.get(i).map(String::as_str);
            let p = position_between(lo, hi);
            assert!(lo.is_none_or(|l| l < p.as_str()), "{lo:?} < {p}");
            assert!(hi.is_none_or(|h| p.as_str() < h), "{p} < {hi:?}");
            assert!(!p.ends_with('a'));
            list.insert(i, p);
        }
        // Appending stays short.
        let mut last: Option<String> = None;
        for _ in 0..100 {
            last = Some(position_between(last.as_deref(), None));
        }
        assert!(last.unwrap().len() <= 30);
    }

    #[test]
    fn two_devices_edit_offline_reconnect_and_converge() {
        let mut pc = Replica::new(1);
        let mut phone = Replica::new(2);
        let list = pc.create_playlist("Road trip", 1_000);
        pc.playlist_insert(&list, 0, "pata-pata", 1_001);
        pc.playlist_insert(&list, 1, "jerusalema", 1_002);
        sync_pair(&mut pc, &mut phone, 1_003);
        assert_eq!(phone.playlist_tracks(&list), ["pata-pata", "jerusalema"]);

        // Offline: both add a song at the front, both change the theme,
        // the phone removes one song and the PC renames the list.
        pc.playlist_insert(&list, 0, "from-pc", 2_000);
        phone.playlist_insert(&list, 0, "from-phone", 2_000);
        pc.set_setting("theme", "dark", 2_001);
        phone.set_setting("theme", "light", 2_002);
        phone.playlist_remove(&list, 2, 2_003); // jerusalema on the phone
        pc.rename_playlist(&list, "Road trip 2026", 2_004);

        sync_pair(&mut pc, &mut phone, 3_000);
        assert_eq!(pc.snapshot(), phone.snapshot());
        let tracks = pc.playlist_tracks(&list);
        assert_eq!(tracks.len(), 3);
        assert!(tracks.contains(&"from-pc".to_string()));
        assert!(tracks.contains(&"from-phone".to_string()));
        assert_eq!(tracks[2], "pata-pata");
        // Last edit wins.
        assert_eq!(pc.setting("theme"), Some("light"));
        assert_eq!(phone.playlists()[0].1, "Road trip 2026");
    }

    #[test]
    fn only_missing_changes_are_sent() {
        let mut pc = Replica::new(1);
        let mut phone = Replica::new(2);
        for i in 0..10 {
            pc.set_setting(&format!("k{i}"), "v", 100 + i);
        }
        sync_pair(&mut pc, &mut phone, 200);
        assert!(pc.changes_since(phone.version_vector()).is_empty());
        pc.set_setting("k3", "w", 300);
        assert_eq!(pc.changes_since(phone.version_vector()).len(), 1);
    }

    #[test]
    fn far_future_changes_are_refused_and_asked_for_again() {
        let mut pc = Replica::new(1);
        let mut broken = Replica::new(2);
        broken.set_setting("theme", "neon", 10_000_000_000);
        let changes = broken.changes_since(pc.version_vector());
        assert_eq!(pc.apply(&changes, broken.version_vector(), 1_000), 0);
        assert_eq!(pc.setting("theme"), None);
        // Still missing, so it would be sent again next time.
        assert_eq!(broken.changes_since(pc.version_vector()).len(), 1);
    }

    #[test]
    fn deleted_playlists_disappear_everywhere() {
        let mut pc = Replica::new(1);
        let mut phone = Replica::new(2);
        let a = pc.create_playlist("A", 1);
        pc.create_playlist("B", 2);
        sync_pair(&mut pc, &mut phone, 3);
        phone.delete_playlist(&a, 4);
        sync_pair(&mut pc, &mut phone, 5);
        let names: Vec<_> = pc.playlists().into_iter().map(|(_, n)| n).collect();
        assert_eq!(names, ["B"]);
    }

    #[test]
    fn many_devices_random_edits_random_gossip_converge() {
        for seed in 1..=20u64 {
            let mut rng = Rng(seed * 7_919);
            let mut devices: Vec<Replica> = (1..=4).map(Replica::new).collect();
            let list = devices[0].create_playlist("Shared", 1);
            for round in 0..40u64 {
                let now = 10 + round * 10;
                // A few devices edit offline.
                for (d, replica) in devices.iter_mut().enumerate() {
                    if rng.below(2) == 0 {
                        continue;
                    }
                    let len = replica.playlist_tracks(&list).len();
                    match rng.below(5) {
                        0 => replica.set_setting(
                            &format!("s{}", rng.below(3)),
                            &format!("{d}-{round}"),
                            now,
                        ),
                        1 | 2 => replica.playlist_insert(
                            &list,
                            rng.below(len + 1),
                            &format!("t{d}-{round}"),
                            now,
                        ),
                        3 => {
                            replica.playlist_remove(&list, rng.below(len + 1), now);
                        }
                        _ => {
                            replica.playlist_move(
                                &list,
                                rng.below(len + 1),
                                rng.below(len + 1),
                                now,
                            );
                        }
                    }
                }
                // Two random devices meet.
                let a = rng.below(devices.len());
                let b = rng.below(devices.len());
                if a != b {
                    let (x, y) = if a < b { (a, b) } else { (b, a) };
                    let (left, right) = devices.split_at_mut(y);
                    sync_pair(&mut left[x], &mut right[0], now + 5);
                }
            }
            // Everyone meets everyone once more.
            for _ in 0..2 {
                for x in 0..devices.len() {
                    for y in x + 1..devices.len() {
                        let (left, right) = devices.split_at_mut(y);
                        sync_pair(&mut left[x], &mut right[0], 100_000);
                    }
                }
            }
            let first = devices[0].snapshot();
            let order = devices[0].playlist_tracks(&list);
            for device in &devices[1..] {
                assert_eq!(device.snapshot(), first, "seed {seed}");
                assert_eq!(device.playlist_tracks(&list), order, "seed {seed}");
            }
        }
    }
}
