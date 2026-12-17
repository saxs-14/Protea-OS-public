//! Smart-home devices that speak the Tasmota MQTT conventions, used by
//! most cheap Wi-Fi plugs and relays:
//!
//! | Topic | Meaning |
//! |---|---|
//! | `stat/<device>/POWER` | `ON` / `OFF`: the relay's state |
//! | `tele/<device>/LWT` | `Online` / `Offline`: is the device reachable |
//! | `cmnd/<device>/POWER` | `ON` / `OFF` / `TOGGLE`: switch it |

use std::collections::BTreeMap;

pub const SUBSCRIPTIONS: [&str; 2] = ["stat/+/POWER", "tele/+/LWT"];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Device {
    /// None until the device has reported.
    pub on: Option<bool>,
    pub online: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    On,
    Off,
    Toggle,
}

/// Device names become topic levels, so they must not contain MQTT
/// separators or wildcards.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

#[derive(Debug, Clone, Default)]
pub struct Home {
    devices: BTreeMap<String, Device>,
}

impl Home {
    pub fn devices(&self) -> impl Iterator<Item = (&str, &Device)> {
        self.devices.iter().map(|(n, d)| (n.as_str(), d))
    }

    pub fn device(&self, name: &str) -> Option<&Device> {
        self.devices.get(name)
    }

    /// Applies a received message. Returns the device it changed, if any.
    pub fn apply(&mut self, topic: &str, payload: &[u8]) -> Option<String> {
        let levels: Vec<&str> = topic.split('/').collect();
        let [prefix, name, kind] = levels.as_slice() else {
            return None;
        };
        if !valid_name(name) {
            return None;
        }
        let payload = std::str::from_utf8(payload).ok()?.trim();
        let device = self.devices.entry(name.to_string()).or_default();
        let before = device.clone();
        match (*prefix, *kind, payload) {
            ("stat", "POWER", "ON") => {
                device.on = Some(true);
                device.online = true;
            }
            ("stat", "POWER", "OFF") => {
                device.on = Some(false);
                device.online = true;
            }
            ("tele", "LWT", "Online") => device.online = true,
            ("tele", "LWT", "Offline") => device.online = false,
            _ => {}
        }
        (*device != before).then(|| name.to_string())
    }

    /// The topic and payload that switch a device.
    pub fn command(name: &str, action: Action) -> Option<(String, &'static str)> {
        valid_name(name).then(|| {
            (
                format!("cmnd/{name}/POWER"),
                match action {
                    Action::On => "ON",
                    Action::Off => "OFF",
                    Action::Toggle => "TOGGLE",
                },
            )
        })
    }
}

/// When power returns after load-shedding, every appliance that was on
/// starts at once and the surge can trip the main breaker or a small
/// inverter. This staggers heavy loads: the returned list is (seconds after
/// power returns, device) for each heavy device that should be on,
/// `gap_secs` apart, in the order given.
pub fn staggered_restore(wanted_on: &[&str], heavy: &[&str], gap_secs: u64) -> Vec<(u64, String)> {
    let mut delay = 0;
    let mut plan = Vec::new();
    for name in heavy.iter().filter(|h| wanted_on.contains(h)) {
        plan.push((delay, name.to_string()));
        delay += gap_secs;
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_state_and_presence() {
        let mut home = Home::default();
        assert_eq!(
            home.apply("stat/geyser/POWER", b"ON"),
            Some("geyser".into())
        );
        assert_eq!(home.apply("stat/geyser/POWER", b"ON"), None);
        assert_eq!(home.device("geyser").unwrap().on, Some(true));
        home.apply("tele/geyser/LWT", b"Offline");
        assert!(!home.device("geyser").unwrap().online);
        // Junk is ignored.
        assert_eq!(home.apply("stat/geyser/POWER", b"MAYBE"), None);
        assert_eq!(home.apply("stat/a/b/POWER", b"ON"), None);
        assert_eq!(home.apply("stat/bad+name/POWER", b"ON"), None);
        assert_eq!(home.apply("stat/x/POWER", &[0xff]), None);
        assert_eq!(home.devices().count(), 1);
    }

    #[test]
    fn commands_only_for_safe_names() {
        assert_eq!(
            Home::command("pool_pump", Action::Off),
            Some(("cmnd/pool_pump/POWER".into(), "OFF"))
        );
        assert_eq!(Home::command("#", Action::On), None);
        assert_eq!(Home::command("a/b", Action::On), None);
    }

    #[test]
    fn heavy_loads_come_back_one_at_a_time() {
        let plan = staggered_restore(
            &["geyser", "kettle", "lights", "pool_pump"],
            &["geyser", "pool_pump", "oven"],
            90,
        );
        assert_eq!(plan, [(0, "geyser".into()), (90, "pool_pump".into())]);
    }
}
