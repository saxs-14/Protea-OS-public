use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use crate::{
    DeviceClass, DeviceProfile, HardwareTier, PermissionSet, ProteaIdentity, ProteaMode,
    ProteaState, Settings,
};

/// Format written by this build.
///
/// v2 (current): a `mode` value this build does not recognise falls back to
/// `ProteaMode::Desktop` instead of failing the whole load, so a state file
/// written by a newer build with an extra mode still opens.
/// v1: same keys, but an unknown mode was a hard error. v1 files are read
/// as-is and rewritten as v2 on the next save.
const FORMAT_VERSION: u32 = 2;
/// Oldest format this build can still read.
const MIN_FORMAT_VERSION: u32 = 1;

#[derive(Debug)]
pub enum StateStoreError {
    Io(io::Error),
    InvalidFormat(String),
}

impl From<io::Error> for StateStoreError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

pub struct StateStore {
    path: PathBuf,
}

impl StateStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn save(&self, state: &ProteaState) -> Result<(), StateStoreError> {
        let data = serialize(state);
        let tmp = self.path.with_extension("tmp");

        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }

        let mut file = {
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                OpenOptions::new()
                    .create(true)
                    .truncate(true)
                    .write(true)
                    .mode(0o600)
                    .open(&tmp)?
            }
            #[cfg(not(unix))]
            {
                OpenOptions::new()
                    .create(true)
                    .truncate(true)
                    .write(true)
                    .open(&tmp)?
            }
        };
        file.write_all(data.as_bytes())?;
        file.sync_all()?;
        drop(file);

        fs::rename(tmp, &self.path)?;
        Ok(())
    }

    pub fn load(&self) -> Result<ProteaState, StateStoreError> {
        let mut data = String::new();
        File::open(&self.path)?.read_to_string(&mut data)?;
        deserialize(&data)
    }

    /// Loads the saved state, or creates and saves one from `init` when there
    /// is none yet.
    ///
    /// An existing file is never silently overwritten: if it exists but cannot
    /// be parsed (corrupt, or written by a newer build), it is first renamed to
    /// `<name>.unreadable` (or `.unreadable.N`) so the user's identity and
    /// settings can still be recovered, and `LoadOutcome::Recovered` names it.
    /// Any other I/O error (for example permission denied) is returned without
    /// touching the file.
    pub fn load_or_init(
        &self,
        init: impl FnOnce() -> ProteaState,
    ) -> Result<(ProteaState, LoadOutcome), StateStoreError> {
        match self.load() {
            Ok(state) => Ok((state, LoadOutcome::Loaded)),
            Err(StateStoreError::Io(e)) if e.kind() == io::ErrorKind::NotFound => {
                let state = init();
                self.save(&state)?;
                Ok((state, LoadOutcome::Created))
            }
            Err(StateStoreError::InvalidFormat(_)) => {
                let backup = self.unused_backup_path();
                fs::rename(&self.path, &backup)?;
                let state = init();
                self.save(&state)?;
                Ok((state, LoadOutcome::Recovered(backup)))
            }
            Err(other) => Err(other),
        }
    }

    fn unused_backup_path(&self) -> PathBuf {
        let mut name = self.path.as_os_str().to_owned();
        name.push(".unreadable");
        let first = PathBuf::from(&name);
        if !first.exists() {
            return first;
        }
        (1u32..)
            .map(|n| {
                let mut numbered = name.clone();
                numbered.push(format!(".{n}"));
                PathBuf::from(numbered)
            })
            .find(|p| !p.exists())
            .expect("an unused backup name exists")
    }
}

/// What `StateStore::load_or_init` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadOutcome {
    /// The existing state file was read.
    Loaded,
    /// No state file existed; a new one was created.
    Created,
    /// The existing file could not be read; it was moved to this path and a
    /// new state was created.
    Recovered(PathBuf),
}

fn serialize(state: &ProteaState) -> String {
    let identity = state
        .identity
        .as_ref()
        .map(|v| format!("{}|{}", escape(&v.local_id), escape(&v.display_name)))
        .unwrap_or_default();

    let mut lines = vec![
        format!("format={FORMAT_VERSION}"),
        format!("device_class={:?}", state.device.class),
        format!("hardware_tier={:?}", state.device.tier),
        format!("memory_mb={}", state.device.memory_mb),
        format!("storage_mb={}", state.device.storage_mb),
        format!("has_gpu={}", state.device.has_gpu),
        format!("has_battery={}", state.device.has_battery),
        format!("mode={:?}", state.mode),
        format!("identity={identity}"),
    ];

    for (key, value) in settings_pairs(&state.settings) {
        lines.push(format!("setting={}|{}", escape(&key), escape(&value)));
    }

    for permission in [
        crate::Permission::Storage,
        crate::Permission::Network,
        crate::Permission::Notifications,
        crate::Permission::DeviceInformation,
        crate::Permission::AccountData,
    ] {
        if state.permissions.is_granted(permission) {
            lines.push(format!("permission={permission:?}"));
        }
    }

    lines.join("\n") + "\n"
}

fn settings_pairs(settings: &Settings) -> Vec<(String, String)> {
    settings
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

fn deserialize(data: &str) -> Result<ProteaState, StateStoreError> {
    let mut format = None;
    let mut class = None;
    let mut tier = None;
    let mut memory = None;
    let mut storage = None;
    let mut gpu = None;
    let mut battery = None;
    let mut mode = None;
    let mut identity = None;
    let mut settings = Settings::default();
    let mut permissions = PermissionSet::default();

    for line in data.lines() {
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| StateStoreError::InvalidFormat(format!("invalid line: {line}")))?;

        match key {
            "format" => format = Some(parse_u32(value, "format")?),
            "device_class" => class = Some(parse_class(value)?),
            "hardware_tier" => tier = Some(parse_tier(value)?),
            "memory_mb" => memory = Some(parse_u64(value, "memory_mb")?),
            "storage_mb" => storage = Some(parse_u64(value, "storage_mb")?),
            "has_gpu" => gpu = Some(parse_bool(value, "has_gpu")?),
            "has_battery" => battery = Some(parse_bool(value, "has_battery")?),
            "mode" => mode = Some(parse_mode(value)),
            "identity" if !value.is_empty() => {
                let (id, name) = value
                    .split_once('|')
                    .ok_or_else(|| StateStoreError::InvalidFormat("invalid identity".into()))?;
                identity = Some(ProteaIdentity::new(unescape(id), unescape(name)));
            }
            "setting" => {
                let (key, value) = value
                    .split_once('|')
                    .ok_or_else(|| StateStoreError::InvalidFormat("invalid setting".into()))?;
                settings.set(unescape(key), unescape(value));
            }
            "permission" => {
                permissions.grant(parse_permission(value)?);
            }
            _ => {}
        }
    }

    match format {
        Some(v) if (MIN_FORMAT_VERSION..=FORMAT_VERSION).contains(&v) => {}
        Some(v) => {
            return Err(StateStoreError::InvalidFormat(format!(
                "unsupported format version {v} (this build reads {MIN_FORMAT_VERSION} to {FORMAT_VERSION})"
            )));
        }
        None => return Err(missing("format")),
    }

    let device = DeviceProfile::new(
        class.ok_or_else(|| missing("device_class"))?,
        tier.ok_or_else(|| missing("hardware_tier"))?,
        memory.ok_or_else(|| missing("memory_mb"))?,
        storage.ok_or_else(|| missing("storage_mb"))?,
        gpu.ok_or_else(|| missing("has_gpu"))?,
        battery.ok_or_else(|| missing("has_battery"))?,
    );

    let mut state = ProteaState::new(device);
    state.identity = identity;
    state.settings = settings;
    state.permissions = permissions;
    state.mode = mode.ok_or_else(|| missing("mode"))?;
    Ok(state)
}

fn escape(value: &str) -> String {
    value
        .replace('%', "%25")
        .replace('|', "%7C")
        .replace("\n", "%0A")
}

fn unescape(value: &str) -> String {
    value
        .replace("%0A", "\n")
        .replace("%7C", "|")
        .replace("%25", "%")
}

fn parse_u32(v: &str, k: &str) -> Result<u32, StateStoreError> {
    v.parse().map_err(|_| invalid(k))
}
fn parse_u64(v: &str, k: &str) -> Result<u64, StateStoreError> {
    v.parse().map_err(|_| invalid(k))
}
fn parse_bool(v: &str, k: &str) -> Result<bool, StateStoreError> {
    v.parse().map_err(|_| invalid(k))
}
fn invalid(k: &str) -> StateStoreError {
    StateStoreError::InvalidFormat(format!("invalid {k}"))
}
fn missing(k: &str) -> StateStoreError {
    StateStoreError::InvalidFormat(format!("missing {k}"))
}

fn parse_class(v: &str) -> Result<DeviceClass, StateStoreError> {
    match v {
        "Pc" => Ok(DeviceClass::Pc),
        "Phone" => Ok(DeviceClass::Phone),
        "Watch" => Ok(DeviceClass::Watch),
        "Tv" => Ok(DeviceClass::Tv),
        _ => Err(invalid("device_class")),
    }
}
fn parse_tier(v: &str) -> Result<HardwareTier, StateStoreError> {
    match v {
        "Minimum" => Ok(HardwareTier::Minimum),
        "Recommended" => Ok(HardwareTier::Recommended),
        "Full" => Ok(HardwareTier::Full),
        _ => Err(invalid("hardware_tier")),
    }
}
/// Unknown modes (for example one added by a newer build) fall back to
/// Desktop, the default mode, rather than making the whole state unreadable.
fn parse_mode(v: &str) -> ProteaMode {
    match v {
        "Desktop" => ProteaMode::Desktop,
        "Office" => ProteaMode::Office,
        "Gaming" => ProteaMode::Gaming,
        "Dev" => ProteaMode::Dev,
        _ => ProteaMode::Desktop,
    }
}
fn parse_permission(v: &str) -> Result<crate::Permission, StateStoreError> {
    match v {
        "Storage" => Ok(crate::Permission::Storage),
        "Network" => Ok(crate::Permission::Network),
        "Notifications" => Ok(crate::Permission::Notifications),
        "DeviceInformation" => Ok(crate::Permission::DeviceInformation),
        "AccountData" => Ok(crate::Permission::AccountData),
        _ => Err(invalid("permission")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn state_round_trips() {
        let dir = std::env::temp_dir();
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = dir.join(format!("protea-test-{id}.state"));
        let store = StateStore::new(&path);

        let mut state = ProteaState::new(DeviceProfile::new(
            DeviceClass::Pc,
            HardwareTier::Minimum,
            2048,
            32000,
            false,
            true,
        ));
        state.set_identity(ProteaIdentity::new("user-1", "Protea User"));
        state.settings.set("theme", "coral");
        state.settings.set("multiline", "line1\nline2");
        state.permissions.grant(crate::Permission::Network);
        state.set_mode(ProteaMode::Gaming);

        store.save(&state).unwrap();
        let loaded = store.load().unwrap();

        assert_eq!(loaded, state);
        assert_eq!(loaded.settings.get("multiline"), Some("line1\nline2"));
        let _ = fs::remove_file(path);
    }

    fn temp_state_path(tag: &str) -> PathBuf {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("protea-test-{tag}-{id}.state"))
    }

    fn fresh_state() -> ProteaState {
        ProteaState::new(DeviceProfile::new(
            DeviceClass::Pc,
            HardwareTier::Minimum,
            2048,
            32000,
            false,
            true,
        ))
    }

    #[test]
    fn load_or_init_creates_when_missing() {
        let path = temp_state_path("create");
        let store = StateStore::new(&path);
        let (state, outcome) = store.load_or_init(fresh_state).unwrap();
        assert_eq!(outcome, LoadOutcome::Created);
        assert_eq!(store.load().unwrap(), state);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn load_or_init_loads_existing() {
        let path = temp_state_path("load");
        fs::write(&path, v1_file("Gaming")).unwrap();
        let store = StateStore::new(&path);
        let (state, outcome) = store
            .load_or_init(|| panic!("must not reinitialise"))
            .unwrap();
        assert_eq!(outcome, LoadOutcome::Loaded);
        assert_eq!(state.mode, ProteaMode::Gaming);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn load_or_init_keeps_unreadable_file() {
        let path = temp_state_path("recover");
        let newer = v1_file("Desktop").replace("format=1", "format=9");
        fs::write(&path, &newer).unwrap();
        let store = StateStore::new(&path);

        let (_, outcome) = store.load_or_init(fresh_state).unwrap();
        let LoadOutcome::Recovered(backup) = outcome else {
            panic!("expected Recovered, got {outcome:?}");
        };
        assert_eq!(fs::read_to_string(&backup).unwrap(), newer);
        assert!(store.load().is_ok());

        // A second unreadable file gets a numbered backup, not an overwrite.
        fs::write(&path, "garbage").unwrap();
        let (_, outcome) = store.load_or_init(fresh_state).unwrap();
        let LoadOutcome::Recovered(second) = outcome else {
            panic!("expected Recovered, got {outcome:?}");
        };
        assert_ne!(second, backup);
        assert_eq!(fs::read_to_string(&second).unwrap(), "garbage");
        assert_eq!(fs::read_to_string(&backup).unwrap(), newer);

        for p in [path, backup, second] {
            let _ = fs::remove_file(p);
        }
    }

    fn v1_file(mode: &str) -> String {
        format!(
            "format=1\ndevice_class=Pc\nhardware_tier=Minimum\nmemory_mb=2048\n\
             storage_mb=32000\nhas_gpu=false\nhas_battery=true\nmode={mode}\n\
             identity=user-1|Protea User\nsetting=theme|coral\npermission=Network\n"
        )
    }

    #[test]
    fn writes_current_format_version() {
        let state = ProteaState::new(DeviceProfile::new(
            DeviceClass::Pc,
            HardwareTier::Minimum,
            2048,
            32000,
            false,
            true,
        ));
        assert!(serialize(&state).starts_with(&format!("format={FORMAT_VERSION}\n")));
        assert_eq!(FORMAT_VERSION, 2);
    }

    #[test]
    fn reads_every_v1_mode() {
        for (name, mode) in [
            ("Desktop", ProteaMode::Desktop),
            ("Office", ProteaMode::Office),
            ("Gaming", ProteaMode::Gaming),
            ("Dev", ProteaMode::Dev),
        ] {
            let state = deserialize(&v1_file(name)).unwrap();
            assert_eq!(state.mode, mode, "v1 mode {name}");
            assert_eq!(state.settings.get("theme"), Some("coral"));
            assert!(state.permissions.is_granted(crate::Permission::Network));
            assert_eq!(
                state.identity.as_ref().map(|i| i.display_name.as_str()),
                Some("Protea User")
            );
        }
    }

    #[test]
    fn v1_file_is_rewritten_as_v2() {
        let state = deserialize(&v1_file("Office")).unwrap();
        let rewritten = serialize(&state);
        assert!(rewritten.starts_with("format=2\n"));
        assert_eq!(deserialize(&rewritten).unwrap(), state);
    }

    #[test]
    fn unknown_mode_falls_back_to_desktop() {
        let data = v1_file("Office")
            .replace("format=1", "format=2")
            .replace("mode=Office", "mode=Cinema");
        let state = deserialize(&data).unwrap();
        assert_eq!(state.mode, ProteaMode::Desktop);
        assert_eq!(state.settings.get("theme"), Some("coral"));
    }

    #[test]
    fn rejects_newer_and_missing_format() {
        let newer = v1_file("Desktop").replace("format=1", "format=3");
        assert!(matches!(
            deserialize(&newer),
            Err(StateStoreError::InvalidFormat(msg)) if msg.contains("unsupported format version 3")
        ));

        let older = v1_file("Desktop").replace("format=1", "format=0");
        assert!(deserialize(&older).is_err());

        let none = v1_file("Desktop").replace("format=1\n", "");
        assert!(matches!(
            deserialize(&none),
            Err(StateStoreError::InvalidFormat(msg)) if msg == "missing format"
        ));
    }
}
