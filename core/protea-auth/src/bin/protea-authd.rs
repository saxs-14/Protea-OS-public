//! `protea-authd`: the root sign-in service (see `protea_auth::service`).
//! Started by /etc/init.d/S45protea-authd before the desktop session.

#[cfg(unix)]
fn main() {
    if let Err(error) = server::run() {
        eprintln!("protea-authd: {error}");
        std::process::exit(1);
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("protea-authd runs only on Unix systems");
    std::process::exit(1);
}

#[cfg(unix)]
mod server {
    use protea_auth::service::{
        handle, read_request_line, Request, CREDENTIAL_PATH, IO_TIMEOUT, SOCKET_PATH,
    };
    use protea_auth::{unix_now, CredentialStore};
    use std::fs::{self, OpenOptions};
    use std::io::{self, Write};
    use std::os::unix::fs::{chown, PermissionsExt};
    use std::os::unix::net::UnixListener;
    use std::path::Path;

    const LOG_PATH: &str = "/var/log/protea-authd.log";
    /// Only members of this group (and root) may open the socket.
    const CLIENT_GROUP: &str = "protea";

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

    /// Logs the request's name and the reply only, never a secret.
    fn log(line: &str) {
        eprintln!("protea-authd: {line}");
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(LOG_PATH) {
            let _ = writeln!(file, "{line}");
        }
    }

    pub(crate) fn run() -> io::Result<()> {
        // The credential's folder: root only, so the desktop user can't
        // read the hash, replace it or reset the lock-out counter.
        let credential = Path::new(CREDENTIAL_PATH);
        let data_dir = credential.parent().expect("credential path has a parent");
        fs::create_dir_all(data_dir)?;
        fs::set_permissions(data_dir, fs::Permissions::from_mode(0o700))?;

        let socket = Path::new(SOCKET_PATH);
        let run_dir = socket.parent().expect("socket path has a parent");
        fs::create_dir_all(run_dir)?;
        fs::set_permissions(run_dir, fs::Permissions::from_mode(0o755))?;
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

        let store = CredentialStore::new(credential);
        // One request at a time: hashing is deliberately slow, so this also
        // limits how fast anyone can guess.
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
            let now = unix_now();
            let (name, reply) = match Request::parse(&line) {
                Ok(request) => (request.name(), handle(&store, &request, now)),
                Err(reason) => ("rejected", format!("error bad-request ({reason})")),
            };
            log(&format!("{now} {name} -> {reply}"));
            let _ = stream.write_all(format!("{reply}\n").as_bytes());
        }
        Ok(())
    }
}
