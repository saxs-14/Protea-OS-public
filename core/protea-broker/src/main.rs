//! `protea-broker`: the root service behind `protea_broker`. Started by
//! /etc/init.d/S50protea-broker before the desktop session.

#[cfg(unix)]
fn main() {
    if let Err(error) = server::run() {
        eprintln!("protea-broker: {error}");
        std::process::exit(1);
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("protea-broker runs only on Unix systems");
    std::process::exit(1);
}

#[cfg(unix)]
mod server {
    use protea_broker::{
        handle_line, log_line, read_request_line, PowerProfile, System, IO_TIMEOUT, SOCKET_PATH,
    };
    use std::fs::{self, OpenOptions};
    use std::io::{self, Write};
    use std::os::unix::fs::{chown, PermissionsExt};
    use std::os::unix::net::UnixListener;
    use std::path::Path;
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    const LOG_PATH: &str = "/var/log/protea-broker.log";
    /// Only members of this group (and root) may open the socket.
    const CLIENT_GROUP: &str = "protea";

    struct RealSystem;

    fn run_command(program: &str, args: &[&str]) -> Result<(), String> {
        match Command::new(program).args(args).status() {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(format!("{program} failed ({status})")),
            Err(error) => Err(format!("{program} is not available ({error})")),
        }
    }

    impl System for RealSystem {
        fn reboot(&mut self) -> Result<(), String> {
            run_command("/sbin/reboot", &[])
        }
        fn power_off(&mut self) -> Result<(), String> {
            run_command("/sbin/poweroff", &[])
        }
        fn set_power_profile(&mut self, profile: PowerProfile) -> Result<(), String> {
            // Prefer power-profiles-daemon; fall back to the kernel's ACPI
            // platform profile, which uses slightly different names.
            if run_command("powerprofilesctl", &["set", profile.as_str()]).is_ok() {
                return Ok(());
            }
            let acpi = Path::new("/sys/firmware/acpi/platform_profile");
            if !acpi.exists() {
                return Err("this PC does not support power profiles".into());
            }
            let value = match profile {
                PowerProfile::Balanced => "balanced",
                PowerProfile::Performance => "performance",
                PowerProfile::PowerSaver => "low-power",
            };
            fs::write(acpi, value).map_err(|e| format!("could not set power profile ({e})"))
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
        eprintln!("protea-broker: {line}");
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(LOG_PATH) {
            let _ = writeln!(file, "{line}");
        }
    }

    pub(crate) fn run() -> io::Result<()> {
        let socket = Path::new(SOCKET_PATH);
        let dir = socket.parent().expect("socket path has a parent");
        fs::create_dir_all(dir)?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755))?;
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
        log(&format!("listening on {SOCKET_PATH}"));

        let mut system = RealSystem;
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
            let (reply, request) = handle_line(&line, &mut system);
            log(&log_line(now(), request, &line, &reply));
            let _ = stream.write_all(format!("{reply}\n").as_bytes());
        }
        Ok(())
    }
}
