//! The sign-in service: `protea-authd` runs as root and keeps the
//! credential in `/var/lib/protea`, which the desktop user can neither
//! read, replace nor delete, so the lock-out counter cannot be reset by
//! editing a file (threat 4 in docs/THREAT-MODEL.md). The desktop asks it
//! over a Unix socket, one request per connection:
//!
//! ```text
//! status                                 -> ok none | ok pin | ok password
//! set <kind> <hex secret>                -> ok set   (only while none is set)
//! verify <hex secret>                    -> ok accepted | ok rejected <left> | ok locked <secs>
//! change <hex current> <kind> <hex new>  -> same as verify; saved only when accepted
//! ```
//!
//! Failures are `error <code>` (see [`error_code`]). Secrets travel
//! hex-encoded so a space in a password never splits the line, and they are
//! never written to the service's log.

use crate::{AuthError, CredentialKind, CredentialStore, PolicyError, Verification};
use std::io::{self, BufRead, BufReader, Read};
use std::path::PathBuf;
use std::time::Duration;

pub const SOCKET_PATH: &str = "/run/protea/auth.sock";
pub const CREDENTIAL_PATH: &str = "/var/lib/protea/credential";
/// Longest accepted request line: a 128-character password of 4-byte
/// characters is 1024 hex digits, twice for `change`, plus the words.
pub const MAX_LINE: usize = 2200;
/// Hashing takes up to about a second on a slow PC; leave plenty of room.
pub const IO_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, PartialEq, Eq)]
pub enum Request {
    Status,
    Set {
        kind: CredentialKind,
        secret: String,
    },
    Verify {
        secret: String,
    },
    Change {
        current: String,
        kind: CredentialKind,
        secret: String,
    },
}

/// Never prints a secret, so a request can be logged or shown in a test
/// failure safely.
impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

impl Request {
    /// The request's name, for logs.
    pub fn name(&self) -> &'static str {
        match self {
            Request::Status => "status",
            Request::Set { .. } => "set",
            Request::Verify { .. } => "verify",
            Request::Change { .. } => "change",
        }
    }

    /// The wire form, without the trailing newline.
    pub fn encode(&self) -> String {
        match self {
            Request::Status => "status".into(),
            Request::Set { kind, secret } => format!("set {} {}", kind.as_str(), hex(secret)),
            Request::Verify { secret } => format!("verify {}", hex(secret)),
            Request::Change {
                current,
                kind,
                secret,
            } => format!("change {} {} {}", hex(current), kind.as_str(), hex(secret)),
        }
    }

    pub fn parse(line: &str) -> Result<Request, &'static str> {
        if line.len() > MAX_LINE {
            return Err("too long");
        }
        let words: Vec<&str> = line.trim_end_matches(['\n', '\r']).split(' ').collect();
        let kind = |word: &str| CredentialKind::parse(word).ok_or("unknown kind");
        match words.as_slice() {
            ["status"] => Ok(Request::Status),
            ["set", k, s] => Ok(Request::Set {
                kind: kind(k)?,
                secret: unhex(s)?,
            }),
            ["verify", s] => Ok(Request::Verify { secret: unhex(s)? }),
            ["change", c, k, s] => Ok(Request::Change {
                current: unhex(c)?,
                kind: kind(k)?,
                secret: unhex(s)?,
            }),
            _ => Err("unknown request"),
        }
    }
}

fn hex(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Result<String, &'static str> {
    if text.len() % 2 != 0 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("bad secret encoding");
    }
    let bytes = (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).map_err(|_| "bad secret encoding"))
        .collect::<Result<Vec<u8>, _>>()?;
    String::from_utf8(bytes).map_err(|_| "secret is not UTF-8")
}

/// The code sent back for an error. The secret never appears in it.
pub fn error_code(error: &AuthError) -> &'static str {
    match error {
        AuthError::NotSet => "not-set",
        AuthError::AlreadySet => "exists",
        AuthError::Policy(PolicyError::PinNotDigits) => "policy-pin-digits",
        AuthError::Policy(PolicyError::PinLength) => "policy-pin-length",
        AuthError::Policy(PolicyError::PasswordLength) => "policy-password-length",
        AuthError::Corrupt(_) => "corrupt",
        AuthError::Io(_) | AuthError::Hash(_) => "unavailable",
    }
}

// Only the Unix client reads replies.
#[cfg_attr(not(unix), allow(dead_code))]
fn error_from_code(code: &str) -> AuthError {
    match code {
        "not-set" => AuthError::NotSet,
        "exists" => AuthError::AlreadySet,
        "policy-pin-digits" => AuthError::Policy(PolicyError::PinNotDigits),
        "policy-pin-length" => AuthError::Policy(PolicyError::PinLength),
        "policy-password-length" => AuthError::Policy(PolicyError::PasswordLength),
        "corrupt" => AuthError::Corrupt("reported by the sign-in service".into()),
        other => AuthError::Io(io::Error::other(format!("sign-in service: {other}"))),
    }
}

fn verification_reply(verification: &Verification) -> String {
    match verification {
        Verification::Accepted => "ok accepted".into(),
        Verification::Rejected { attempts_left } => format!("ok rejected {attempts_left}"),
        Verification::LockedOut { retry_after_secs } => format!("ok locked {retry_after_secs}"),
    }
}

fn parse_verification(reply: &str) -> Result<Verification, AuthError> {
    let bad = || AuthError::Io(io::Error::other(format!("unexpected reply '{reply}'")));
    let mut words = reply.split(' ');
    match (words.next(), words.next(), words.next()) {
        (Some("accepted"), None, _) => Ok(Verification::Accepted),
        (Some("rejected"), Some(n), None) => Ok(Verification::Rejected {
            attempts_left: n.parse().map_err(|_| bad())?,
        }),
        (Some("locked"), Some(n), None) => Ok(Verification::LockedOut {
            retry_after_secs: n.parse().map_err(|_| bad())?,
        }),
        _ => Err(bad()),
    }
}

/// Runs one request against the store (service side) and returns the reply
/// line, without its newline.
pub fn handle(store: &CredentialStore, request: &Request, now: u64) -> String {
    let result = match request {
        Request::Status => store.kind().map(|kind| match kind {
            None => "ok none".to_string(),
            Some(kind) => format!("ok {}", kind.as_str()),
        }),
        Request::Set { kind, secret } => {
            if store.is_set() {
                Err(AuthError::AlreadySet)
            } else {
                store.set(*kind, secret).map(|()| "ok set".to_string())
            }
        }
        Request::Verify { secret } => store.verify(secret, now).map(|v| verification_reply(&v)),
        Request::Change {
            current,
            kind,
            secret,
        } => store
            .change(current, *kind, secret, now)
            .map(|v| verification_reply(&v)),
    };
    result.unwrap_or_else(|error| format!("error {}", error_code(&error)))
}

/// Reads one request line of at most [`MAX_LINE`] bytes. An over-long line
/// comes back too long, so [`Request::parse`] refuses it.
pub fn read_request_line(stream: impl Read) -> io::Result<String> {
    let mut reader = BufReader::new(stream.take(MAX_LINE as u64 + 1));
    let mut buffer = Vec::new();
    reader.read_until(b'\n', &mut buffer)?;
    if buffer.len() > MAX_LINE {
        return Ok("x".repeat(MAX_LINE + 1));
    }
    Ok(String::from_utf8_lossy(&buffer).into_owned())
}

/// Where the desktop's credential lives: the root service on the PC image,
/// or a file in the user's own folder when no service is running
/// (development builds on a normal Linux desktop).
pub enum Credentials {
    Service(PathBuf),
    Local(CredentialStore),
}

impl Credentials {
    /// The service if its socket exists, otherwise the local file.
    pub fn detect(local_file: PathBuf) -> Self {
        let socket = PathBuf::from(SOCKET_PATH);
        if socket.exists() {
            Credentials::Service(socket)
        } else {
            Credentials::Local(CredentialStore::new(local_file))
        }
    }

    pub fn kind(&self) -> Result<Option<CredentialKind>, AuthError> {
        match self {
            Credentials::Local(store) => store.kind(),
            Credentials::Service(socket) => match call(socket, &Request::Status)?.as_str() {
                "none" => Ok(None),
                word => CredentialKind::parse(word).map(Some).ok_or_else(|| {
                    AuthError::Io(io::Error::other(format!("unexpected reply '{word}'")))
                }),
            },
        }
    }

    /// Sets the first credential. Refused with [`AuthError::AlreadySet`]
    /// once one exists: replacing it needs [`Credentials::change`].
    pub fn set(&self, kind: CredentialKind, secret: &str) -> Result<(), AuthError> {
        match self {
            Credentials::Local(store) => {
                if store.is_set() {
                    return Err(AuthError::AlreadySet);
                }
                store.set(kind, secret)
            }
            Credentials::Service(socket) => {
                let request = Request::Set {
                    kind,
                    secret: secret.into(),
                };
                call(socket, &request).map(|_| ())
            }
        }
    }

    pub fn verify(&self, secret: &str, now: u64) -> Result<Verification, AuthError> {
        match self {
            Credentials::Local(store) => store.verify(secret, now),
            Credentials::Service(socket) => {
                let request = Request::Verify {
                    secret: secret.into(),
                };
                parse_verification(&call(socket, &request)?)
            }
        }
    }

    pub fn change(
        &self,
        current: &str,
        kind: CredentialKind,
        secret: &str,
        now: u64,
    ) -> Result<Verification, AuthError> {
        match self {
            Credentials::Local(store) => store.change(current, kind, secret, now),
            Credentials::Service(socket) => {
                let request = Request::Change {
                    current: current.into(),
                    kind,
                    secret: secret.into(),
                };
                parse_verification(&call(socket, &request)?)
            }
        }
    }
}

/// Sends one request; returns the reply after `ok `, or the error it names.
#[cfg(unix)]
fn call(socket: &std::path::Path, request: &Request) -> Result<String, AuthError> {
    use std::io::Write;
    use std::os::unix::net::UnixStream;

    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    stream.write_all(format!("{}\n", request.encode()).as_bytes())?;
    let mut reply = String::new();
    BufReader::new(stream).take(256).read_line(&mut reply)?;
    let reply = reply.trim_end();
    if let Some(code) = reply.strip_prefix("error ") {
        return Err(error_from_code(code));
    }
    match reply.strip_prefix("ok ") {
        Some(rest) => Ok(rest.to_string()),
        None => Err(AuthError::Io(io::Error::other(format!(
            "unexpected reply '{reply}'"
        )))),
    }
}

#[cfg(not(unix))]
fn call(_socket: &std::path::Path, _request: &Request) -> Result<String, AuthError> {
    Err(AuthError::Io(io::Error::other(
        "the sign-in service needs a Unix system",
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HashCost;

    const TEST_COST: HashCost = HashCost {
        memory_kib: 64,
        passes: 1,
        lanes: 1,
    };

    fn store(name: &str) -> CredentialStore {
        let dir =
            std::env::temp_dir().join(format!("protea-auth-service-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        CredentialStore::with_cost(dir.join("credential"), TEST_COST)
    }

    #[test]
    fn requests_round_trip_and_hide_secrets() {
        let requests = [
            Request::Status,
            Request::Set {
                kind: CredentialKind::Password,
                secret: "correct horse ṱhohoyandou".into(),
            },
            Request::Verify {
                secret: "1234".into(),
            },
            Request::Change {
                current: "1234".into(),
                kind: CredentialKind::Pin,
                secret: "246810".into(),
            },
        ];
        for request in requests {
            let line = request.encode();
            assert!(!line.contains("horse") && !line.contains("246810"));
            assert_eq!(Request::parse(&format!("{line}\n")), Ok(request.clone()));
            assert!(!format!("{request:?}").contains("1234"));
        }
    }

    #[test]
    fn bad_requests_are_refused() {
        for line in [
            "",
            "status extra",
            "set pin",
            "set fingerprint 31323334",
            "verify 313",
            "verify zz",
            "verify ff",
            "change 31 pin",
            "reboot",
        ] {
            assert!(Request::parse(line).is_err(), "{line:?} was accepted");
        }
        assert!(Request::parse(&format!("verify {}", "31".repeat(MAX_LINE))).is_err());
    }

    #[test]
    fn service_flow() {
        let s = store("flow");
        let pin = |secret: &str| Request::Verify {
            secret: secret.into(),
        };
        assert_eq!(handle(&s, &Request::Status, 0), "ok none");
        assert_eq!(handle(&s, &pin("1234"), 0), "error not-set");
        let short = Request::Set {
            kind: CredentialKind::Pin,
            secret: "12".into(),
        };
        assert_eq!(handle(&s, &short, 0), "error policy-pin-length");
        let set = Request::Set {
            kind: CredentialKind::Pin,
            secret: "1234".into(),
        };
        assert_eq!(handle(&s, &set, 0), "ok set");
        // A second set would let anyone replace the PIN without knowing it.
        assert_eq!(handle(&s, &set, 0), "error exists");
        assert_eq!(handle(&s, &Request::Status, 0), "ok pin");
        assert_eq!(handle(&s, &pin("1234"), 0), "ok accepted");
        assert_eq!(handle(&s, &pin("9999"), 0), "ok rejected 4");

        let wrong_change = Request::Change {
            current: "0000".into(),
            kind: CredentialKind::Password,
            secret: "correct horse".into(),
        };
        assert_eq!(handle(&s, &wrong_change, 0), "ok rejected 3");
        let change = Request::Change {
            current: "1234".into(),
            kind: CredentialKind::Password,
            secret: "correct horse".into(),
        };
        assert_eq!(handle(&s, &change, 0), "ok accepted");
        assert_eq!(handle(&s, &Request::Status, 0), "ok password");
        assert_eq!(handle(&s, &pin("1234"), 0), "ok rejected 4");
        for _ in 0..5 {
            handle(&s, &pin("nope"), 10);
        }
        assert_eq!(handle(&s, &pin("correct horse"), 10), "ok locked 30");
    }

    #[test]
    fn replies_map_back_to_results() {
        assert_eq!(
            parse_verification("accepted").unwrap(),
            Verification::Accepted
        );
        assert_eq!(
            parse_verification("rejected 2").unwrap(),
            Verification::Rejected { attempts_left: 2 }
        );
        assert_eq!(
            parse_verification("locked 60").unwrap(),
            Verification::LockedOut {
                retry_after_secs: 60
            }
        );
        assert!(parse_verification("locked soon").is_err());
        for error in [
            AuthError::NotSet,
            AuthError::AlreadySet,
            AuthError::Policy(PolicyError::PinNotDigits),
            AuthError::Policy(PolicyError::PinLength),
            AuthError::Policy(PolicyError::PasswordLength),
            AuthError::Corrupt("x".into()),
        ] {
            let code = error_code(&error);
            assert_eq!(error_code(&error_from_code(code)), code);
        }
    }

    #[test]
    fn local_credentials_refuse_a_second_set() {
        let creds = Credentials::Local(store("local"));
        assert_eq!(creds.kind().unwrap(), None);
        creds.set(CredentialKind::Pin, "1234").unwrap();
        assert!(matches!(
            creds.set(CredentialKind::Pin, "5678"),
            Err(AuthError::AlreadySet)
        ));
        assert_eq!(creds.verify("1234", 0).unwrap(), Verification::Accepted);
    }

    #[cfg(unix)]
    #[test]
    fn real_socket_round_trip() {
        use std::io::Write;
        use std::os::unix::net::UnixListener;

        let dir = std::env::temp_dir().join(format!("protea-authd-sock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("auth.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let backing = store("socket");
        let server = std::thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let line = read_request_line(&stream).unwrap();
                let reply = match Request::parse(&line) {
                    Ok(request) => handle(&backing, &request, 0),
                    Err(_) => "error bad-request".into(),
                };
                stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
            }
        });

        let creds = Credentials::Service(socket);
        assert_eq!(creds.kind().unwrap(), None);
        creds.set(CredentialKind::Pin, "246810").unwrap();
        assert_eq!(
            creds.verify("000000", 0).unwrap(),
            Verification::Rejected { attempts_left: 4 }
        );
        server.join().unwrap();
    }
}
