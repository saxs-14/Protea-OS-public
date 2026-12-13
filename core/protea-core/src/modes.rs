//! Mode profiles: what each Protea mode changes on the system and in the
//! shell, read from small `key = value` files (a TOML subset) so a mode can
//! be tuned without recompiling.
//!
//! Each mode starts from the built-in profile below. The image ships the
//! same values in `/usr/share/protea/modes/<id>.toml`; an administrator can
//! override any key in `/etc/protea/modes/<id>.toml`. A file that does not
//! parse is ignored (with a warning) and the previous layer stays in force.

use crate::ProteaMode;
use std::fmt::Write as _;
use std::path::Path;

pub const SHIPPED_DIR: &str = "/usr/share/protea/modes";
pub const OVERRIDE_DIR: &str = "/etc/protea/modes";

impl ProteaMode {
    /// Every mode, in the order the shell lists them.
    pub const ALL: [ProteaMode; 4] = [
        ProteaMode::Desktop,
        ProteaMode::Office,
        ProteaMode::Gaming,
        ProteaMode::Dev,
    ];

    /// Lower-case name used in files, sockets and the command line.
    pub fn id(self) -> &'static str {
        match self {
            ProteaMode::Desktop => "desktop",
            ProteaMode::Office => "office",
            ProteaMode::Gaming => "gaming",
            ProteaMode::Dev => "dev",
        }
    }

    pub fn from_id(id: &str) -> Option<ProteaMode> {
        ProteaMode::ALL.into_iter().find(|mode| mode.id() == id)
    }

    /// Name shown to people.
    pub fn label(self) -> &'static str {
        match self {
            ProteaMode::Desktop => "Desktop",
            ProteaMode::Office => "Office",
            ProteaMode::Gaming => "Gaming",
            ProteaMode::Dev => "Dev",
        }
    }
}

/// The power profile a mode asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerSetting {
    Balanced,
    Performance,
    PowerSaver,
}

impl PowerSetting {
    pub fn as_str(self) -> &'static str {
        match self {
            PowerSetting::Balanced => "balanced",
            PowerSetting::Performance => "performance",
            PowerSetting::PowerSaver => "power-saver",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "balanced" => Some(PowerSetting::Balanced),
            "performance" => Some(PowerSetting::Performance),
            "power-saver" => Some(PowerSetting::PowerSaver),
            _ => None,
        }
    }
}

/// Which notifications are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifyLevel {
    All,
    /// Non-essential notifications are held back.
    Focused,
    /// Only alarms, calls and warnings such as low battery.
    Critical,
}

/// Whether apps may sync in the background.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncPolicy {
    On,
    Metered,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Standard,
    Reduced,
}

/// A CPU frequency governor, or the one the PC booted with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Governor {
    BootDefault,
    Named(String),
}

/// Everything one mode changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeProfile {
    pub mode: ProteaMode,
    pub power: PowerSetting,
    pub cpu_governor: Governor,
    /// `vm.swappiness`, 0-100: lower keeps the running app in memory.
    pub swappiness: u8,
    pub notifications: NotifyLevel,
    pub background_sync: SyncPolicy,
    pub motion: Motion,
    /// `#rrggbb`.
    pub accent: String,
}

impl ModeProfile {
    /// The built-in profile (the same values the image ships as files).
    pub fn builtin(mode: ProteaMode) -> Self {
        let profile = |power,
                       governor: Option<&str>,
                       swappiness,
                       notifications,
                       sync,
                       motion,
                       accent: &str| {
            ModeProfile {
                mode,
                power,
                cpu_governor: governor
                    .map(|g| Governor::Named(g.to_string()))
                    .unwrap_or(Governor::BootDefault),
                swappiness,
                notifications,
                background_sync: sync,
                motion,
                accent: accent.to_string(),
            }
        };
        use Motion::*;
        use NotifyLevel::*;
        use PowerSetting::*;
        use SyncPolicy::*;
        match mode {
            ProteaMode::Desktop => profile(Balanced, None, 60, All, On, Standard, "#e8735a"),
            ProteaMode::Office => {
                profile(PowerSaver, None, 50, Focused, Metered, Standard, "#2a9d8f")
            }
            ProteaMode::Gaming => profile(
                Performance,
                Some("performance"),
                10,
                Critical,
                Paused,
                Reduced,
                "#e0218a",
            ),
            ProteaMode::Dev => profile(Performance, None, 30, Focused, On, Standard, "#39b54a"),
        }
    }

    /// The built-in profile with the shipped and override files applied.
    /// Returns warnings for files that could not be used.
    pub fn load(mode: ProteaMode, shipped_dir: &Path, override_dir: &Path) -> (Self, Vec<String>) {
        let mut profile = ModeProfile::builtin(mode);
        let mut warnings = Vec::new();
        for dir in [shipped_dir, override_dir] {
            let path = dir.join(format!("{}.toml", mode.id()));
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            match profile.with_file(&text) {
                Ok(updated) => profile = updated,
                Err(error) => warnings.push(format!("{}: {error}", path.display())),
            }
        }
        (profile, warnings)
    }

    /// This profile with every key in `text` applied. All-or-nothing: an
    /// error leaves nothing changed.
    pub fn with_file(&self, text: &str) -> Result<Self, String> {
        let mut profile = self.clone();
        for (number, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let fail = |what: &str| format!("line {}: {what}", number + 1);
            let (key, value) = line
                .split_once('=')
                .ok_or_else(|| fail("expected key = value"))?;
            let key = key.trim();
            let value = value.trim();
            let text_value = || -> Result<&str, String> {
                value
                    .strip_prefix('"')
                    .and_then(|v| v.strip_suffix('"'))
                    .filter(|v| !v.contains('"'))
                    .ok_or_else(|| fail("expected a \"quoted\" value"))
            };
            match key {
                "mode" => {
                    if text_value()? != profile.mode.id() {
                        return Err(fail("profile is for a different mode"));
                    }
                }
                "power" => {
                    profile.power =
                        PowerSetting::parse(text_value()?).ok_or_else(|| fail("unknown power"))?
                }
                "cpu_governor" => {
                    let name = text_value()?;
                    profile.cpu_governor = match name {
                        "default" => Governor::BootDefault,
                        _ if !name.is_empty()
                            && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') =>
                        {
                            Governor::Named(name.to_string())
                        }
                        _ => return Err(fail("invalid governor name")),
                    }
                }
                "swappiness" => {
                    profile.swappiness = value
                        .parse::<u8>()
                        .ok()
                        .filter(|v| *v <= 100)
                        .ok_or_else(|| fail("swappiness must be 0-100"))?
                }
                "notifications" => {
                    profile.notifications = match text_value()? {
                        "all" => NotifyLevel::All,
                        "focused" => NotifyLevel::Focused,
                        "critical" => NotifyLevel::Critical,
                        _ => return Err(fail("unknown notifications level")),
                    }
                }
                "background_sync" => {
                    profile.background_sync = match text_value()? {
                        "on" => SyncPolicy::On,
                        "metered" => SyncPolicy::Metered,
                        "paused" => SyncPolicy::Paused,
                        _ => return Err(fail("unknown background_sync")),
                    }
                }
                "motion" => {
                    profile.motion = match text_value()? {
                        "standard" => Motion::Standard,
                        "reduced" => Motion::Reduced,
                        _ => return Err(fail("unknown motion")),
                    }
                }
                "accent" => {
                    let colour = text_value()?;
                    let hex = colour.strip_prefix('#').unwrap_or("");
                    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err(fail("accent must be #rrggbb"));
                    }
                    profile.accent = colour.to_ascii_lowercase();
                }
                _ => return Err(fail("unknown key")),
            }
        }
        Ok(profile)
    }

    /// The file form; [`ModeProfile::with_file`] reads it back.
    pub fn to_file(&self) -> String {
        let mut out = String::new();
        let governor = match &self.cpu_governor {
            Governor::BootDefault => "default",
            Governor::Named(name) => name,
        };
        let notifications = match self.notifications {
            NotifyLevel::All => "all",
            NotifyLevel::Focused => "focused",
            NotifyLevel::Critical => "critical",
        };
        let sync = match self.background_sync {
            SyncPolicy::On => "on",
            SyncPolicy::Metered => "metered",
            SyncPolicy::Paused => "paused",
        };
        let motion = match self.motion {
            Motion::Standard => "standard",
            Motion::Reduced => "reduced",
        };
        let _ = writeln!(out, "mode = \"{}\"", self.mode.id());
        let _ = writeln!(out, "power = \"{}\"", self.power.as_str());
        let _ = writeln!(out, "cpu_governor = \"{governor}\"");
        let _ = writeln!(out, "swappiness = {}", self.swappiness);
        let _ = writeln!(out, "notifications = \"{notifications}\"");
        let _ = writeln!(out, "background_sync = \"{sync}\"");
        let _ = writeln!(out, "motion = \"{motion}\"");
        let _ = writeln!(out, "accent = \"{}\"", self.accent);
        out
    }

    /// One line per change, for the mode switcher's preview.
    pub fn summary(&self) -> Vec<String> {
        let power = match self.power {
            PowerSetting::Balanced => "Balanced power",
            PowerSetting::Performance => "Full performance",
            PowerSetting::PowerSaver => "Power saving",
        };
        let notifications = match self.notifications {
            NotifyLevel::All => "All notifications",
            NotifyLevel::Focused => "Only important notifications",
            NotifyLevel::Critical => "Only alarms, calls and warnings",
        };
        let sync = match self.background_sync {
            SyncPolicy::On => "Background sync on",
            SyncPolicy::Metered => "Background sync saves data",
            SyncPolicy::Paused => "Background sync paused",
        };
        let mut lines = vec![
            power.to_string(),
            notifications.to_string(),
            sync.to_string(),
        ];
        if self.motion == Motion::Reduced {
            lines.push("Reduced animation".to_string());
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip() {
        for mode in ProteaMode::ALL {
            assert_eq!(ProteaMode::from_id(mode.id()), Some(mode));
            assert_eq!(mode.label().to_ascii_lowercase(), mode.id());
        }
        assert_eq!(ProteaMode::from_id("Gaming"), None);
        assert_eq!(ProteaMode::from_id("normal"), None);
    }

    #[test]
    fn builtin_profiles_differ_where_it_matters() {
        let gaming = ModeProfile::builtin(ProteaMode::Gaming);
        let desktop = ModeProfile::builtin(ProteaMode::Desktop);
        assert_eq!(gaming.power, PowerSetting::Performance);
        assert_eq!(gaming.notifications, NotifyLevel::Critical);
        assert!(gaming.swappiness < desktop.swappiness);
        assert_eq!(desktop.cpu_governor, Governor::BootDefault);
        assert_eq!(
            ModeProfile::builtin(ProteaMode::Office).power,
            PowerSetting::PowerSaver
        );
        // Every pair of modes is distinguishable by its system settings, so
        // a transition test can tell which mode is really in force.
        for a in ProteaMode::ALL {
            for b in ProteaMode::ALL {
                if a != b {
                    let (pa, pb) = (ModeProfile::builtin(a), ModeProfile::builtin(b));
                    assert!(pa.swappiness != pb.swappiness, "{a:?} and {b:?}");
                    assert!(pa.accent != pb.accent, "{a:?} and {b:?} share an accent");
                }
            }
        }
    }

    #[test]
    fn file_form_round_trips() {
        for mode in ProteaMode::ALL {
            let profile = ModeProfile::builtin(mode);
            let text = profile.to_file();
            assert_eq!(ModeProfile::builtin(mode).with_file(&text), Ok(profile));
        }
    }

    #[test]
    fn overrides_apply_and_errors_change_nothing() {
        let base = ModeProfile::builtin(ProteaMode::Dev);
        let tuned = base
            .with_file("# quieter builds\nswappiness = 45\naccent = \"#ABCDEF\"\ncpu_governor = \"schedutil\"\n")
            .unwrap();
        assert_eq!(tuned.swappiness, 45);
        assert_eq!(tuned.accent, "#abcdef");
        assert_eq!(tuned.cpu_governor, Governor::Named("schedutil".into()));
        assert_eq!(tuned.power, base.power);

        for bad in [
            "swappiness = 101",
            "swappiness = \"10\"",
            "power = \"turbo\"",
            "power = balanced",
            "accent = \"#12345\"",
            "cpu_governor = \"../../etc\"",
            "mode = \"gaming\"",
            "[gaming]",
            "colour = \"red\"",
            "swappiness = 20\nmotion = \"wobbly\"",
        ] {
            assert!(base.with_file(bad).is_err(), "{bad:?} was accepted");
        }
    }

    #[test]
    fn load_layers_files_and_reports_bad_ones() {
        let root = std::env::temp_dir().join(format!("protea-modes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (shipped, overrides) = (root.join("share"), root.join("etc"));
        std::fs::create_dir_all(&shipped).unwrap();
        std::fs::create_dir_all(&overrides).unwrap();
        std::fs::write(shipped.join("gaming.toml"), "swappiness = 5\n").unwrap();
        std::fs::write(overrides.join("gaming.toml"), "motion = \"wobbly\"\n").unwrap();

        let (profile, warnings) = ModeProfile::load(ProteaMode::Gaming, &shipped, &overrides);
        assert_eq!(profile.swappiness, 5);
        assert_eq!(profile.motion, Motion::Reduced);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("line 1"));

        let (missing, none) = ModeProfile::load(ProteaMode::Office, &shipped, &overrides);
        assert_eq!(missing, ModeProfile::builtin(ProteaMode::Office));
        assert!(none.is_empty());
    }
}
