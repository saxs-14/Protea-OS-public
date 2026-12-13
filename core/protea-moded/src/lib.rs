//! The Protea mode engine. `protea-moded` (root) owns the PC's current
//! mode. Switching runs in four steps:
//!
//! 1. **Snapshot**: read every system setting the target mode touches.
//! 2. **Apply**: write the new values. Settings this PC does not have
//!    (no power profiles, no CPU frequency scaling) are skipped, not failed.
//! 3. **Health check**: read each value back and run the commit step
//!    (saving the mode and publishing the profile for the shell).
//! 4. **Commit or roll back**: on any failure, every snapshot value is
//!    written back and the previous mode stays in force.
//!
//! The desktop asks over `/run/protea/mode.sock` (root:protea, 0660):
//!
//! ```text
//! get                  -> ok <mode>
//! list                 -> ok desktop office gaming dev
//! set <mode>           -> ok <mode> applied=<settings> skipped=<settings>
//! set <mode> inject-failure  (only when the service was started with
//!                       --allow-fault-injection, for the QEMU test)
//! ```
//!
//! Failures: `error rolled-back <reason>`, `error rollback-failed <reason>`,
//! `error <reason>` for a refused request.

use protea_core::modes::{Governor, ModeProfile};
use protea_core::ProteaMode;
use std::fmt;
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;
use std::time::Duration;

pub const SOCKET_PATH: &str = "/run/protea/mode.sock";
/// The committed mode, restored at boot. Root only.
pub const STATE_PATH: &str = "/var/lib/protea/mode";
/// The committed mode's profile, world-readable, for the shell.
pub const POLICY_PATH: &str = "/run/protea/mode-policy";
pub const MAX_LINE: usize = 64;
pub const IO_TIMEOUT: Duration = Duration::from_secs(10);

/// A system setting the engine manages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    PowerProfile,
    CpuGovernor,
    Swappiness,
}

impl Setting {
    pub const ALL: [Setting; 3] = [
        Setting::PowerProfile,
        Setting::CpuGovernor,
        Setting::Swappiness,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Setting::PowerProfile => "power",
            Setting::CpuGovernor => "governor",
            Setting::Swappiness => "swappiness",
        }
    }
}

/// Reads and writes the real settings (or fakes them in tests).
pub trait System {
    /// The current value, or `Ok(None)` when this PC lacks the setting.
    fn read(&mut self, setting: Setting) -> Result<Option<String>, String>;
    fn write(&mut self, setting: Setting, value: &str) -> Result<(), String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub applied: Vec<Setting>,
    pub skipped: Vec<Setting>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchError {
    /// Nothing changed: the previous mode and its settings are in force.
    RolledBack(String),
    /// The switch failed and so did restoring a setting. Rare; the next
    /// successful switch puts every setting right.
    RollbackFailed(String),
}

impl fmt::Display for SwitchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SwitchError::RolledBack(reason) => write!(f, "rolled-back {reason}"),
            SwitchError::RollbackFailed(reason) => write!(f, "rollback-failed {reason}"),
        }
    }
}

pub struct Engine<S: System> {
    system: S,
    current: ProteaMode,
    /// Values found at start-up, used for "default" (the boot governor).
    baseline: Vec<(Setting, Option<String>)>,
}

impl<S: System> Engine<S> {
    /// Records the boot values. `current` is the mode assumed in force
    /// before the first switch.
    pub fn new(mut system: S, current: ProteaMode) -> Self {
        let baseline = Setting::ALL
            .iter()
            .map(|&setting| (setting, system.read(setting).ok().flatten()))
            .collect();
        Self {
            system,
            current,
            baseline,
        }
    }

    pub fn current(&self) -> ProteaMode {
        self.current
    }

    pub fn system(&self) -> &S {
        &self.system
    }

    fn baseline(&self, setting: Setting) -> Option<String> {
        self.baseline
            .iter()
            .find(|(s, _)| *s == setting)
            .and_then(|(_, value)| value.clone())
    }

    /// The value each setting should take under `profile`, or `None` to
    /// leave it alone.
    fn targets(&self, profile: &ModeProfile) -> Vec<(Setting, Option<String>)> {
        let governor = match &profile.cpu_governor {
            Governor::BootDefault => self.baseline(Setting::CpuGovernor),
            Governor::Named(name) => Some(name.clone()),
        };
        vec![
            (
                Setting::PowerProfile,
                Some(profile.power.as_str().to_string()),
            ),
            (Setting::CpuGovernor, governor),
            (Setting::Swappiness, Some(profile.swappiness.to_string())),
        ]
    }

    /// Switches to `profile.mode`. `commit` runs last, as part of the
    /// health check: if it fails, the switch is rolled back too.
    pub fn switch(
        &mut self,
        profile: &ModeProfile,
        inject_failure: bool,
        commit: impl FnOnce(&ModeProfile) -> Result<(), String>,
    ) -> Result<Outcome, SwitchError> {
        let targets = self.targets(profile);

        // 1. Snapshot. A read error stops the switch before anything changes.
        let mut snapshot = Vec::new();
        for (setting, _) in &targets {
            let value = self.system.read(*setting).map_err(|e| {
                SwitchError::RolledBack(format!("could not read {}: {e}", setting.as_str()))
            })?;
            snapshot.push((*setting, value));
        }

        // 2. Apply.
        let mut outcome = Outcome {
            applied: Vec::new(),
            skipped: Vec::new(),
        };
        let mut failure = None;
        for ((setting, target), (_, before)) in targets.iter().zip(&snapshot) {
            let (Some(target), Some(_)) = (target, before) else {
                outcome.skipped.push(*setting);
                continue;
            };
            if let Err(e) = self.system.write(*setting, target) {
                failure = Some(format!("could not set {}: {e}", setting.as_str()));
                break;
            }
            outcome.applied.push(*setting);
        }

        // 3. Health check: every applied value reads back, then the commit.
        if failure.is_none() {
            for (setting, target) in &targets {
                if !outcome.applied.contains(setting) {
                    continue;
                }
                match self.system.read(*setting) {
                    Ok(Some(value)) if Some(&value) == target.as_ref() => {}
                    Ok(value) => {
                        failure = Some(format!(
                            "{} reads {:?} after setting it",
                            setting.as_str(),
                            value.unwrap_or_default()
                        ));
                        break;
                    }
                    Err(e) => {
                        failure = Some(format!("could not check {}: {e}", setting.as_str()));
                        break;
                    }
                }
            }
        }
        if failure.is_none() && inject_failure {
            failure = Some("injected test failure".to_string());
        }
        if failure.is_none() {
            if let Err(e) = commit(profile) {
                failure = Some(format!("could not save the mode: {e}"));
            }
        }

        // 4. Commit or roll back.
        match failure {
            None => {
                self.current = profile.mode;
                Ok(outcome)
            }
            Some(reason) => {
                let mut restore_errors = Vec::new();
                for (setting, before) in &snapshot {
                    let Some(before) = before else { continue };
                    if let Err(e) = self.system.write(*setting, before) {
                        restore_errors.push(format!("{}: {e}", setting.as_str()));
                    }
                }
                if restore_errors.is_empty() {
                    Err(SwitchError::RolledBack(reason))
                } else {
                    Err(SwitchError::RollbackFailed(format!(
                        "{reason}; restoring failed for {}",
                        restore_errors.join(", ")
                    )))
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Get,
    List,
    Set {
        mode: ProteaMode,
        inject_failure: bool,
    },
}

impl fmt::Display for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Request::Get => f.write_str("get"),
            Request::List => f.write_str("list"),
            Request::Set {
                mode,
                inject_failure: false,
            } => write!(f, "set {}", mode.id()),
            Request::Set {
                mode,
                inject_failure: true,
            } => write!(f, "set {} inject-failure", mode.id()),
        }
    }
}

impl Request {
    pub fn parse(line: &str) -> Result<Request, String> {
        if line.len() > MAX_LINE {
            return Err("request too long".into());
        }
        let words: Vec<&str> = line.trim_end_matches(['\n', '\r']).split(' ').collect();
        let mode = |id: &str| ProteaMode::from_id(id).ok_or_else(|| format!("unknown mode '{id}'"));
        match words.as_slice() {
            ["get"] => Ok(Request::Get),
            ["list"] => Ok(Request::List),
            ["set", id] => Ok(Request::Set {
                mode: mode(id)?,
                inject_failure: false,
            }),
            ["set", id, "inject-failure"] => Ok(Request::Set {
                mode: mode(id)?,
                inject_failure: true,
            }),
            _ => Err("unknown request".into()),
        }
    }
}

fn names(settings: &[Setting]) -> String {
    if settings.is_empty() {
        return "none".into();
    }
    settings
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join(",")
}

/// Runs one request line and returns the reply (without newline).
/// `profile` loads a mode's profile; `commit` saves a committed switch.
pub fn handle_line<S: System>(
    line: &str,
    engine: &mut Engine<S>,
    allow_fault_injection: bool,
    profile: impl Fn(ProteaMode) -> ModeProfile,
    commit: impl FnOnce(&ModeProfile) -> Result<(), String>,
) -> String {
    let request = match Request::parse(line) {
        Ok(request) => request,
        Err(reason) => return format!("error {reason}"),
    };
    match request {
        Request::Get => format!("ok {}", engine.current().id()),
        Request::List => {
            let ids: Vec<&str> = ProteaMode::ALL.iter().map(|m| m.id()).collect();
            format!("ok {}", ids.join(" "))
        }
        Request::Set {
            inject_failure: true,
            ..
        } if !allow_fault_injection => "error fault injection is disabled".into(),
        Request::Set {
            mode,
            inject_failure,
        } => match engine.switch(&profile(mode), inject_failure, commit) {
            Ok(outcome) => format!(
                "ok {} applied={} skipped={}",
                mode.id(),
                names(&outcome.applied),
                names(&outcome.skipped)
            ),
            Err(error) => format!("error {}", one_line(&error.to_string())),
        },
    }
}

fn one_line(text: &str) -> String {
    text.replace(['\n', '\r'], " ")
}

/// Reads one request line of at most [`MAX_LINE`] bytes.
pub fn read_request_line(stream: impl Read) -> io::Result<String> {
    let mut reader = BufReader::new(stream.take(MAX_LINE as u64 + 1));
    let mut buffer = Vec::new();
    reader.read_until(b'\n', &mut buffer)?;
    if buffer.len() > MAX_LINE {
        return Ok("x".repeat(MAX_LINE + 1));
    }
    Ok(String::from_utf8_lossy(&buffer).into_owned())
}

/// Client: sends one request; returns the reply after `ok `, or the error.
#[cfg(unix)]
pub fn send(socket: &Path, request: Request) -> Result<String, String> {
    use std::io::Write;
    use std::os::unix::net::UnixStream;

    let mut stream =
        UnixStream::connect(socket).map_err(|e| format!("mode service unavailable ({e})"))?;
    stream.set_read_timeout(Some(IO_TIMEOUT)).ok();
    stream.set_write_timeout(Some(IO_TIMEOUT)).ok();
    stream
        .write_all(format!("{request}\n").as_bytes())
        .map_err(|e| format!("could not send request ({e})"))?;
    let mut reply = String::new();
    BufReader::new(stream)
        .take(512)
        .read_line(&mut reply)
        .map_err(|e| format!("no reply from mode service ({e})"))?;
    let reply = reply.trim_end();
    if let Some(error) = reply.strip_prefix("error ") {
        return Err(error.to_string());
    }
    reply
        .strip_prefix("ok ")
        .map(str::to_string)
        .ok_or_else(|| format!("unexpected reply '{reply}'"))
}

#[cfg(not(unix))]
pub fn send(_socket: &Path, _request: Request) -> Result<String, String> {
    Err("the mode service needs a Unix system".into())
}

/// Asks the service which mode is in force.
pub fn current_mode(socket: &Path) -> Result<ProteaMode, String> {
    let reply = send(socket, Request::Get)?;
    ProteaMode::from_id(&reply).ok_or_else(|| format!("unexpected reply '{reply}'"))
}

/// Reads the profile the service published for the shell, if any.
pub fn published_profile(path: &Path) -> Option<ModeProfile> {
    let text = std::fs::read_to_string(path).ok()?;
    let id = text.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == "mode").then(|| value.trim().trim_matches('"').to_string())
    })?;
    let mode = ProteaMode::from_id(&id)?;
    ModeProfile::builtin(mode).with_file(&text).ok()
}

/// The twelve ordered transitions between the four modes, as one walk that
/// starts and ends in Desktop and uses each ordered pair exactly once.
pub const TRANSITION_WALK: [ProteaMode; 13] = [
    ProteaMode::Desktop,
    ProteaMode::Office,
    ProteaMode::Desktop,
    ProteaMode::Gaming,
    ProteaMode::Desktop,
    ProteaMode::Dev,
    ProteaMode::Office,
    ProteaMode::Gaming,
    ProteaMode::Office,
    ProteaMode::Dev,
    ProteaMode::Gaming,
    ProteaMode::Dev,
    ProteaMode::Desktop,
];

/// Boot test, run against the live service: every transition, each checked
/// with `check` (which compares the real system to the mode's profile),
/// then a forced failure that must roll back. Returns a summary line.
pub fn transition_self_test(
    socket: &Path,
    mut check: impl FnMut(ProteaMode) -> Result<(), String>,
) -> Result<String, String> {
    let set = |mode, inject_failure| {
        send(
            socket,
            Request::Set {
                mode,
                inject_failure,
            },
        )
    };
    set(TRANSITION_WALK[0], false).map_err(|e| format!("start: {e}"))?;
    for pair in TRANSITION_WALK.windows(2) {
        let step = format!("{} -> {}", pair[0].id(), pair[1].id());
        set(pair[1], false).map_err(|e| format!("{step}: {e}"))?;
        match current_mode(socket) {
            Ok(mode) if mode == pair[1] => {}
            other => return Err(format!("{step}: service reports {other:?}")),
        }
        check(pair[1]).map_err(|e| format!("{step}: {e}"))?;
    }

    let before = current_mode(socket)?;
    let target = if before == ProteaMode::Gaming {
        ProteaMode::Office
    } else {
        ProteaMode::Gaming
    };
    match set(target, true) {
        Err(reason) if reason.starts_with("rolled-back") => {}
        other => {
            return Err(format!(
                "forced failure: expected a roll-back, got {other:?}"
            ))
        }
    }
    if current_mode(socket)? != before {
        return Err("forced failure: the mode changed".into());
    }
    check(before).map_err(|e| format!("after roll-back: {e}"))?;
    Ok(format!(
        "{} transitions, forced failure rolled back to {}",
        TRANSITION_WALK.len() - 1,
        before.id()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A PC with power profiles and swappiness but, optionally, no CPU
    /// frequency scaling; can be told to fail or lie about one setting.
    #[derive(Default)]
    struct Fake {
        values: HashMap<&'static str, String>,
        fail_write: Option<Setting>,
        /// How many writes of `fail_write` fail before it works again.
        failures_left: u32,
        ignore_write: Option<Setting>,
        writes: Vec<String>,
    }

    impl Fake {
        fn pc(with_governor: bool) -> Self {
            let mut fake = Fake::default();
            fake.values.insert("power", "balanced".into());
            fake.values.insert("swappiness", "60".into());
            if with_governor {
                fake.values.insert("governor", "schedutil".into());
            }
            fake
        }
        fn get(&self, s: Setting) -> Option<&str> {
            self.values.get(s.as_str()).map(String::as_str)
        }
    }

    impl System for Fake {
        fn read(&mut self, setting: Setting) -> Result<Option<String>, String> {
            Ok(self.values.get(setting.as_str()).cloned())
        }
        fn write(&mut self, setting: Setting, value: &str) -> Result<(), String> {
            self.writes.push(format!("{}={value}", setting.as_str()));
            if self.fail_write == Some(setting) && self.failures_left > 0 {
                self.failures_left -= 1;
                return Err("device busy".into());
            }
            if self.ignore_write == Some(setting) {
                return Ok(());
            }
            self.values.insert(setting.as_str(), value.to_string());
            Ok(())
        }
    }

    fn profile(mode: ProteaMode) -> ModeProfile {
        ModeProfile::builtin(mode)
    }

    #[test]
    fn shipped_files_match_the_builtin_profiles() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../build/pc-overlay")
            .join(protea_core::modes::SHIPPED_DIR.trim_start_matches('/'));
        for mode in ProteaMode::ALL {
            let path = dir.join(format!("{}.toml", mode.id()));
            let text = std::fs::read_to_string(&path).expect("shipped mode file");
            let builtin = profile(mode);
            assert_eq!(
                builtin.with_file(&text),
                Ok(builtin.clone()),
                "{}",
                path.display()
            );
        }
    }

    #[test]
    fn switch_applies_and_skips_missing_settings() {
        let mut engine = Engine::new(Fake::pc(false), ProteaMode::Desktop);
        let outcome = engine
            .switch(&profile(ProteaMode::Gaming), false, |_| Ok(()))
            .unwrap();
        assert_eq!(
            outcome.applied,
            vec![Setting::PowerProfile, Setting::Swappiness]
        );
        assert_eq!(outcome.skipped, vec![Setting::CpuGovernor]);
        assert_eq!(engine.current(), ProteaMode::Gaming);
        assert_eq!(
            engine.system().get(Setting::PowerProfile),
            Some("performance")
        );
        assert_eq!(engine.system().get(Setting::Swappiness), Some("10"));
    }

    #[test]
    fn default_governor_returns_to_the_boot_value() {
        let mut engine = Engine::new(Fake::pc(true), ProteaMode::Desktop);
        engine
            .switch(&profile(ProteaMode::Gaming), false, |_| Ok(()))
            .unwrap();
        assert_eq!(
            engine.system().get(Setting::CpuGovernor),
            Some("performance")
        );
        engine
            .switch(&profile(ProteaMode::Desktop), false, |_| Ok(()))
            .unwrap();
        assert_eq!(engine.system().get(Setting::CpuGovernor), Some("schedutil"));
    }

    #[test]
    fn all_twelve_transitions() {
        let path = TRANSITION_WALK;
        let mut seen = Vec::new();
        let mut engine = Engine::new(Fake::pc(true), ProteaMode::Desktop);
        for pair in path.windows(2) {
            assert!(!seen.contains(&(pair[0], pair[1])), "{pair:?} repeated");
            seen.push((pair[0], pair[1]));
            assert_eq!(engine.current(), pair[0]);
            engine.switch(&profile(pair[1]), false, |_| Ok(())).unwrap();
            let expected = profile(pair[1]).swappiness.to_string();
            assert_eq!(
                engine.system().get(Setting::Swappiness),
                Some(expected.as_str())
            );
        }
        assert_eq!(seen.len(), 12);
    }

    #[test]
    fn failures_roll_everything_back() {
        // A write that fails part-way, a value that does not stick, a
        // failing commit and an injected failure all leave the old mode.
        // (write that fails once, write that does not stick, inject, commit ok, reason)
        type Case = (Option<Setting>, Option<Setting>, bool, bool, &'static str);
        let cases: [Case; 4] = [
            (
                Some(Setting::Swappiness),
                None,
                false,
                true,
                "could not set swappiness",
            ),
            (
                None,
                Some(Setting::Swappiness),
                false,
                true,
                "swappiness reads",
            ),
            (None, None, false, false, "could not save the mode"),
            (None, None, true, true, "injected test failure"),
        ];
        for (fail_write, ignore_write, inject, commit_ok, reason) in cases {
            let mut fake = Fake::pc(true);
            fake.fail_write = fail_write;
            fake.failures_left = 1;
            fake.ignore_write = ignore_write;
            let mut engine = Engine::new(fake, ProteaMode::Office);
            let result = engine.switch(&profile(ProteaMode::Gaming), inject, |_| {
                if commit_ok {
                    Ok(())
                } else {
                    Err("disk full".into())
                }
            });
            match result {
                Err(SwitchError::RolledBack(message)) => {
                    assert!(message.contains(reason), "{message}")
                }
                other => panic!("{reason}: {other:?}"),
            }
            assert_eq!(engine.current(), ProteaMode::Office);
            let system = engine.system();
            assert_eq!(system.get(Setting::PowerProfile), Some("balanced"));
            assert_eq!(system.get(Setting::Swappiness), Some("60"));
            assert_eq!(system.get(Setting::CpuGovernor), Some("schedutil"));
        }
    }

    #[test]
    fn a_failed_restore_is_reported() {
        let mut fake = Fake::pc(false);
        fake.fail_write = Some(Setting::Swappiness);
        fake.failures_left = 2;
        let mut engine = Engine::new(fake, ProteaMode::Desktop);
        // Swappiness fails on apply and again on restore.
        let result = engine.switch(&profile(ProteaMode::Gaming), false, |_| Ok(()));
        assert!(matches!(result, Err(SwitchError::RollbackFailed(_))));
        assert_eq!(engine.current(), ProteaMode::Desktop);
    }

    #[test]
    fn protocol() {
        let mut engine = Engine::new(Fake::pc(false), ProteaMode::Desktop);
        let mut handle =
            |line: &str, allow: bool| handle_line(line, &mut engine, allow, profile, |_| Ok(()));
        assert_eq!(handle("get\n", false), "ok desktop");
        assert_eq!(handle("list", false), "ok desktop office gaming dev");
        assert_eq!(
            handle("set gaming\n", false),
            "ok gaming applied=power,swappiness skipped=governor"
        );
        assert_eq!(handle("get", false), "ok gaming");
        assert_eq!(
            handle("set dev inject-failure", false),
            "error fault injection is disabled"
        );
        assert_eq!(
            handle("set dev inject-failure", true),
            "error rolled-back injected test failure"
        );
        assert_eq!(handle("get", false), "ok gaming");
        assert_eq!(handle("set normal", false), "error unknown mode 'normal'");
        assert_eq!(handle("set Gaming", false), "error unknown mode 'Gaming'");
        assert_eq!(handle("reboot", false), "error unknown request");
        assert_eq!(
            handle(&"x".repeat(MAX_LINE + 1), false),
            "error request too long"
        );
    }

    #[test]
    fn requests_print_as_they_parse() {
        for mode in ProteaMode::ALL {
            for inject_failure in [false, true] {
                let request = Request::Set {
                    mode,
                    inject_failure,
                };
                assert_eq!(Request::parse(&request.to_string()), Ok(request));
            }
        }
        assert_eq!(Request::parse("get"), Ok(Request::Get));
    }

    #[test]
    fn published_profile_round_trips() {
        let path = std::env::temp_dir().join(format!("protea-mode-policy-{}", std::process::id()));
        let gaming = profile(ProteaMode::Gaming);
        std::fs::write(&path, gaming.to_file()).unwrap();
        assert_eq!(published_profile(&path), Some(gaming));
        std::fs::write(&path, "mode = \"nonsense\"\n").unwrap();
        assert_eq!(published_profile(&path), None);
        let _ = std::fs::remove_file(&path);
        assert_eq!(published_profile(&path), None);
    }

    #[cfg(unix)]
    #[test]
    fn real_socket_round_trip() {
        use std::io::Write;
        use std::os::unix::net::UnixListener;

        let dir = std::env::temp_dir().join(format!("protea-moded-sock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("mode.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let mut engine = Engine::new(Fake::pc(false), ProteaMode::Desktop);
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let line = read_request_line(&stream).unwrap();
                let reply = handle_line(&line, &mut engine, false, profile, |_| Ok(()));
                stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
            }
        });
        assert_eq!(current_mode(&socket), Ok(ProteaMode::Desktop));
        let set = Request::Set {
            mode: ProteaMode::Dev,
            inject_failure: false,
        };
        assert!(send(&socket, set).unwrap().starts_with("dev applied="));
        assert_eq!(current_mode(&socket), Ok(ProteaMode::Dev));
        server.join().unwrap();
    }
}
