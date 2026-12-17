//! `protea-moded`: the root mode service (see the library docs). Started by
//! /etc/init.d/S48protea-moded before the desktop session. At start-up it
//! re-applies the saved mode, falling back to Desktop if that fails.
//!
//! `--allow-fault-injection` enables `set <mode> inject-failure`; only the
//! QEMU test image starts it that way.

#[cfg(unix)]
fn main() {
    if std::env::args().any(|a| a == "--self-test") {
        server::self_test();
        return;
    }
    let allow_fault_injection = std::env::args().any(|a| a == "--allow-fault-injection");
    if let Err(error) = server::run(allow_fault_injection) {
        eprintln!("protea-moded: {error}");
        std::process::exit(1);
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("protea-moded runs only on Unix systems");
    std::process::exit(1);
}

#[cfg(unix)]
mod server {
    use protea_core::modes::{ModeProfile, OVERRIDE_DIR, SHIPPED_DIR};
    use protea_core::ProteaMode;
    use protea_moded::{
        handle_line, read_request_line, Engine, Setting, System, IO_TIMEOUT, POLICY_PATH,
        SOCKET_PATH, STATE_PATH,
    };
    use std::fs::{self, OpenOptions};
    use std::io::{self, Write};
    use std::os::unix::fs::{chown, OpenOptionsExt, PermissionsExt};
    use std::os::unix::net::UnixListener;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    const LOG_PATH: &str = "/var/log/protea-moded.log";
    const CLIENT_GROUP: &str = "protea";
    const ACPI_PROFILE: &str = "/sys/firmware/acpi/platform_profile";
    const SWAPPINESS: &str = "/proc/sys/vm/swappiness";
    const CPUS: &str = "/sys/devices/system/cpu";

    struct RealSystem;

    fn read_trimmed(path: &Path) -> Result<Option<String>, String> {
        match fs::read_to_string(path) {
            Ok(text) => Ok(Some(text.trim().to_string())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    fn write_value(path: &Path, value: &str) -> Result<(), String> {
        fs::write(path, value).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn powerprofilesctl(args: &[&str]) -> Option<String> {
        let output = Command::new("powerprofilesctl").args(args).output().ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    /// Every CPU's scaling_governor file.
    fn governor_files() -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(CPUS) else {
            return Vec::new();
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| {
                let name = e.file_name();
                let name = name.to_string_lossy();
                name.starts_with("cpu") && name[3..].bytes().all(|b| b.is_ascii_digit())
            })
            .map(|e| e.path().join("cpufreq/scaling_governor"))
            .filter(|p| p.exists())
            .collect();
        files.sort();
        files
    }

    impl System for RealSystem {
        fn read(&mut self, setting: Setting) -> Result<Option<String>, String> {
            match setting {
                Setting::PowerProfile => {
                    if let Some(profile) = powerprofilesctl(&["get"]) {
                        return Ok(Some(profile));
                    }
                    Ok(read_trimmed(Path::new(ACPI_PROFILE))?.map(|value| {
                        if value == "low-power" {
                            "power-saver".to_string()
                        } else {
                            value
                        }
                    }))
                }
                Setting::CpuGovernor => match governor_files().first() {
                    Some(file) => read_trimmed(file),
                    None => Ok(None),
                },
                Setting::Swappiness => read_trimmed(Path::new(SWAPPINESS)),
            }
        }

        fn write(&mut self, setting: Setting, value: &str) -> Result<(), String> {
            match setting {
                Setting::PowerProfile => {
                    if powerprofilesctl(&["set", value]).is_some() {
                        return Ok(());
                    }
                    let acpi_value = if value == "power-saver" {
                        "low-power"
                    } else {
                        value
                    };
                    write_value(Path::new(ACPI_PROFILE), acpi_value)
                }
                Setting::CpuGovernor => {
                    let files = governor_files();
                    let available = files
                        .first()
                        .and_then(|f| {
                            fs::read_to_string(f.with_file_name("scaling_available_governors")).ok()
                        })
                        .unwrap_or_default();
                    if !available.split_whitespace().any(|g| g == value) {
                        return Err(format!("governor '{value}' is not available"));
                    }
                    for file in files {
                        write_value(&file, value)?;
                    }
                    Ok(())
                }
                Setting::Swappiness => write_value(Path::new(SWAPPINESS), value),
            }
        }
    }

    fn group_id(name: &str) -> Option<u32> {
        let groups = fs::read_to_string("/etc/group").ok()?;
        groups.lines().find_map(|line| {
            let mut fields = line.split(':');
            if fields.next()? != name {
                return None;
            }
            fields.nth(1)?.parse().ok()
        })
    }

    fn now() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    fn log(line: &str) {
        eprintln!("protea-moded: {line}");
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(LOG_PATH) {
            let _ = writeln!(file, "{} {line}", now());
        }
    }

    fn profile(mode: ProteaMode) -> ModeProfile {
        let (profile, warnings) =
            ModeProfile::load(mode, Path::new(SHIPPED_DIR), Path::new(OVERRIDE_DIR));
        for warning in warnings {
            log(&format!("ignored {warning}"));
        }
        profile
    }

    /// Writes `text` to `path` atomically with the given permissions.
    fn write_file(path: &Path, text: &str, mode: u32) -> io::Result<()> {
        let tmp = path.with_extension("tmp");
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(mode)
            .open(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))?;
        fs::rename(tmp, path)
    }

    /// Saves a committed mode and publishes its profile for the shell.
    fn commit(profile: &ModeProfile) -> Result<(), String> {
        write_file(
            Path::new(STATE_PATH),
            &format!("{}\n", profile.mode.id()),
            0o600,
        )
        .map_err(|e| format!("{STATE_PATH}: {e}"))?;
        write_file(Path::new(POLICY_PATH), &profile.to_file(), 0o644)
            .map_err(|e| format!("{POLICY_PATH}: {e}"))
    }

    fn saved_mode() -> ProteaMode {
        fs::read_to_string(STATE_PATH)
            .ok()
            .and_then(|text| ProteaMode::from_id(text.trim()))
            .unwrap_or(ProteaMode::Desktop)
    }

    /// Boot test (QEMU image only): drives the running service through
    /// every transition and a forced roll-back, checking the real
    /// swappiness each time. Prints PROTEA_MODED_TRANSITIONS_OK or _FAILED.
    pub(crate) fn self_test() {
        let check = |mode: ProteaMode| {
            let want = profile(mode).swappiness.to_string();
            match read_trimmed(Path::new(SWAPPINESS)) {
                Ok(Some(value)) if value == want => Ok(()),
                other => Err(format!("swappiness is {other:?}, expected {want}")),
            }
        };
        match protea_moded::transition_self_test(Path::new(SOCKET_PATH), check) {
            Ok(summary) => println!("PROTEA_MODED_TRANSITIONS_OK {summary}"),
            Err(error) => {
                println!("PROTEA_MODED_TRANSITIONS_FAILED {error}");
                std::process::exit(1);
            }
        }
    }

    pub(crate) fn run(allow_fault_injection: bool) -> io::Result<()> {
        for (dir, mode) in [
            (Path::new(STATE_PATH).parent(), 0o700),
            (Path::new(SOCKET_PATH).parent(), 0o755),
        ] {
            let dir = dir.expect("paths have parents");
            fs::create_dir_all(dir)?;
            fs::set_permissions(dir, fs::Permissions::from_mode(mode))?;
        }

        // Re-apply the saved mode; Desktop is the fallback after any failure.
        let saved = saved_mode();
        let mut engine = Engine::new(RealSystem, ProteaMode::Desktop);
        let mut boot_mode = saved;
        if let Err(error) = engine.switch(&profile(saved), false, commit) {
            log(&format!(
                "could not restore {} ({error}); using desktop",
                saved.id()
            ));
            boot_mode = ProteaMode::Desktop;
            if let Err(error) = engine.switch(&profile(ProteaMode::Desktop), false, commit) {
                log(&format!("desktop mode also failed ({error})"));
            }
        }
        log(&format!("boot mode {}", boot_mode.id()));

        let socket = Path::new(SOCKET_PATH);
        match fs::remove_file(socket) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let listener = UnixListener::bind(socket)?;
        let gid = group_id(CLIENT_GROUP).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("group '{CLIENT_GROUP}' not found"),
            )
        })?;
        chown(socket, Some(0), Some(gid))?;
        fs::set_permissions(socket, fs::Permissions::from_mode(0o660))?;
        log(&format!(
            "listening on {SOCKET_PATH}{}",
            if allow_fault_injection {
                " (fault injection enabled)"
            } else {
                ""
            }
        ));

        for stream in listener.incoming() {
            let mut stream = match stream {
                Ok(stream) => stream,
                Err(error) => {
                    log(&format!("accept failed: {error}"));
                    continue;
                }
            };
            stream.set_read_timeout(Some(IO_TIMEOUT)).ok();
            stream.set_write_timeout(Some(IO_TIMEOUT)).ok();
            let line = match read_request_line(&stream) {
                Ok(line) => line,
                Err(error) => {
                    log(&format!("read failed: {error}"));
                    continue;
                }
            };
            let reply = handle_line(&line, &mut engine, allow_fault_injection, profile, commit);
            log(&format!("{:?} -> {reply}", line.trim_end()));
            let _ = stream.write_all(format!("{reply}\n").as_bytes());
        }
        Ok(())
    }
}
