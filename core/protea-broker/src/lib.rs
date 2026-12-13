//! Protea privilege broker: the only way the desktop session (an
//! unprivileged user) can ask for a privileged system action.
//!
//! The broker runs as root and listens on a Unix socket that only root and
//! the `protea` group can open. Each connection sends one request line and
//! gets one reply line. Only the requests in [`Request`] exist; anything
//! else is refused. Every request is logged with its outcome.
//!
//! Protocol (ASCII, newline-terminated, at most [`MAX_LINE`] bytes):
//!
//! | request                   | effect                          |
//! |---------------------------|---------------------------------|
//! | `ping`                    | none; proves the broker is up   |
//! | `reboot`                  | restarts the PC                 |
//! | `poweroff`                | shuts the PC down               |
//! | `power-profile <profile>` | `balanced`, `performance` or `power-saver` |
//!
//! Replies: `ok` or `ok <detail>`, or `error <message>`.

use std::fmt;
// Write is only used by the Unix client.
#[cfg_attr(not(unix), allow(unused_imports))]
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::time::Duration;

/// Default socket path.
pub const SOCKET_PATH: &str = "/run/protea/broker.sock";
/// Longest request line accepted, newline included.
pub const MAX_LINE: usize = 128;
/// How long the broker waits for a request, and a client for the reply.
pub const IO_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerProfile {
    Balanced,
    Performance,
    PowerSaver,
}

impl PowerProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            PowerProfile::Balanced => "balanced",
            PowerProfile::Performance => "performance",
            PowerProfile::PowerSaver => "power-saver",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "balanced" => Some(PowerProfile::Balanced),
            "performance" => Some(PowerProfile::Performance),
            "power-saver" => Some(PowerProfile::PowerSaver),
            _ => None,
        }
    }
}

/// Everything the broker can be asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Ping,
    Reboot,
    PowerOff,
    PowerProfile(PowerProfile),
}

impl fmt::Display for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Request::Ping => f.write_str("ping"),
            Request::Reboot => f.write_str("reboot"),
            Request::PowerOff => f.write_str("poweroff"),
            Request::PowerProfile(p) => write!(f, "power-profile {}", p.as_str()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    Empty,
    TooLong,
    NotAscii,
    Unknown(String),
    BadArgument(String),
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::Empty => f.write_str("empty request"),
            ParseError::TooLong => write!(f, "request longer than {MAX_LINE} bytes"),
            ParseError::NotAscii => f.write_str("request is not plain ASCII"),
            ParseError::Unknown(word) => write!(f, "unknown request '{word}'"),
            ParseError::BadArgument(detail) => f.write_str(detail),
        }
    }
}

impl Request {
    /// Parses one request line (without or with its trailing newline).
    pub fn parse(line: &str) -> Result<Request, ParseError> {
        if line.len() > MAX_LINE {
            return Err(ParseError::TooLong);
        }
        if !line.is_ascii() || line.bytes().any(|b| b.is_ascii_control() && b != b'\n') {
            return Err(ParseError::NotAscii);
        }
        let mut words = line.split_ascii_whitespace();
        let Some(verb) = words.next() else {
            return Err(ParseError::Empty);
        };
        let rest: Vec<&str> = words.collect();
        let no_args = |request: Request| {
            if rest.is_empty() {
                Ok(request)
            } else {
                Err(ParseError::BadArgument(format!(
                    "'{verb}' takes no arguments"
                )))
            }
        };
        match verb {
            "ping" => no_args(Request::Ping),
            "reboot" => no_args(Request::Reboot),
            "poweroff" => no_args(Request::PowerOff),
            "power-profile" => match rest.as_slice() {
                [profile] => PowerProfile::parse(profile)
                    .map(Request::PowerProfile)
                    .ok_or_else(|| {
                        ParseError::BadArgument(format!(
                            "unknown power profile '{profile}' \
                             (use balanced, performance or power-saver)"
                        ))
                    }),
                _ => Err(ParseError::BadArgument(
                    "power-profile takes exactly one profile".into(),
                )),
            },
            other => Err(ParseError::Unknown(other.chars().take(32).collect())),
        }
    }
}

/// The privileged operations, behind a trait so tests never touch the
/// real system.
pub trait System {
    fn reboot(&mut self) -> Result<(), String>;
    fn power_off(&mut self) -> Result<(), String>;
    fn set_power_profile(&mut self, profile: PowerProfile) -> Result<(), String>;
}

/// Runs a parsed request and returns the reply line (without newline).
pub fn execute(request: Request, system: &mut dyn System) -> String {
    let result = match request {
        Request::Ping => return "ok pong".into(),
        Request::Reboot => system.reboot(),
        Request::PowerOff => system.power_off(),
        Request::PowerProfile(profile) => system.set_power_profile(profile),
    };
    match result {
        Ok(()) => "ok".into(),
        Err(message) => format!("error {}", one_line(&message)),
    }
}

/// Handles one raw request line: parse, run, reply.
pub fn handle_line(line: &str, system: &mut dyn System) -> (String, Option<Request>) {
    match Request::parse(line) {
        Ok(request) => (execute(request, system), Some(request)),
        Err(error) => (format!("error {}", one_line(&error.to_string())), None),
    }
}

fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(200)
        .collect()
}

/// Reads one request line of at most [`MAX_LINE`] bytes from `stream`.
pub fn read_request_line(stream: impl Read) -> io::Result<String> {
    let mut reader = BufReader::new(stream.take(MAX_LINE as u64 + 1));
    let mut buffer = Vec::new();
    reader.read_until(b'\n', &mut buffer)?;
    if buffer.len() > MAX_LINE {
        // Hand back something parse() rejects as too long.
        return Ok("x".repeat(MAX_LINE + 1));
    }
    Ok(String::from_utf8_lossy(&buffer).into_owned())
}

/// One log line: `<unix time> <request or rejected input> -> <reply>`.
pub fn log_line(unix_time: u64, request: Option<Request>, raw: &str, reply: &str) -> String {
    let what = match request {
        Some(request) => request.to_string(),
        None => format!("rejected:{:?}", one_line(raw.trim_end())),
    };
    format!("{unix_time} {what} -> {reply}")
}

/// Client side, used by the desktop shell: sends one request and returns
/// the reply, or an error if the broker is unreachable or refuses.
#[cfg(unix)]
pub fn send(socket: &Path, request: Request) -> Result<String, String> {
    use std::os::unix::net::UnixStream;

    let mut stream =
        UnixStream::connect(socket).map_err(|e| format!("system service unavailable ({e})"))?;
    stream.set_read_timeout(Some(IO_TIMEOUT)).ok();
    stream.set_write_timeout(Some(IO_TIMEOUT)).ok();
    stream
        .write_all(format!("{request}\n").as_bytes())
        .map_err(|e| format!("could not send request ({e})"))?;
    let mut reply = String::new();
    BufReader::new(stream)
        .take(512)
        .read_line(&mut reply)
        .map_err(|e| format!("no reply from system service ({e})"))?;
    let reply = reply.trim_end().to_string();
    match reply.strip_prefix("error ") {
        Some(message) => Err(message.to_string()),
        None if reply == "ok" || reply.starts_with("ok ") => Ok(reply),
        None => Err(format!("unexpected reply '{reply}'")),
    }
}

#[cfg(not(unix))]
pub fn send(_socket: &Path, _request: Request) -> Result<String, String> {
    Err("the system service needs a Unix system".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        calls: Vec<String>,
        fail: bool,
    }

    impl System for Fake {
        fn reboot(&mut self) -> Result<(), String> {
            self.calls.push("reboot".into());
            if self.fail {
                Err("no\nway".into())
            } else {
                Ok(())
            }
        }
        fn power_off(&mut self) -> Result<(), String> {
            self.calls.push("poweroff".into());
            Ok(())
        }
        fn set_power_profile(&mut self, profile: PowerProfile) -> Result<(), String> {
            self.calls.push(format!("profile {}", profile.as_str()));
            Ok(())
        }
    }

    #[test]
    fn parses_every_request_and_round_trips() {
        for line in [
            "ping",
            "reboot",
            "poweroff",
            "power-profile balanced",
            "power-profile performance",
            "power-profile power-saver",
        ] {
            let request = Request::parse(&format!("{line}\n")).unwrap();
            assert_eq!(request.to_string(), line);
        }
    }

    #[test]
    fn refuses_anything_else() {
        assert_eq!(Request::parse(""), Err(ParseError::Empty));
        assert_eq!(Request::parse("   \n"), Err(ParseError::Empty));
        assert!(matches!(
            Request::parse("rm -rf /"),
            Err(ParseError::Unknown(_))
        ));
        assert!(matches!(
            Request::parse("REBOOT"),
            Err(ParseError::Unknown(_))
        ));
        assert!(matches!(
            Request::parse("reboot now"),
            Err(ParseError::BadArgument(_))
        ));
        assert!(matches!(
            Request::parse("power-profile turbo"),
            Err(ParseError::BadArgument(_))
        ));
        assert!(matches!(
            Request::parse("power-profile"),
            Err(ParseError::BadArgument(_))
        ));
        assert!(matches!(
            Request::parse("power-profile balanced extra"),
            Err(ParseError::BadArgument(_))
        ));
        assert_eq!(Request::parse("ping\0"), Err(ParseError::NotAscii));
        assert_eq!(Request::parse("pïng"), Err(ParseError::NotAscii));
        assert_eq!(
            Request::parse(&"p".repeat(MAX_LINE + 1)),
            Err(ParseError::TooLong)
        );
    }

    #[test]
    fn executes_only_the_parsed_action() {
        let mut fake = Fake::default();
        assert_eq!(handle_line("ping\n", &mut fake).0, "ok pong");
        assert!(fake.calls.is_empty(), "ping must not touch the system");
        assert_eq!(handle_line("reboot\n", &mut fake).0, "ok");
        assert_eq!(handle_line("power-profile power-saver", &mut fake).0, "ok");
        assert_eq!(fake.calls, ["reboot", "profile power-saver"]);
    }

    #[test]
    fn rejected_requests_run_nothing() {
        let mut fake = Fake::default();
        let (reply, request) = handle_line("shutdown -h now\n", &mut fake);
        assert!(reply.starts_with("error unknown request"));
        assert_eq!(request, None);
        assert!(fake.calls.is_empty());
    }

    #[test]
    fn failures_become_single_line_errors() {
        let mut fake = Fake {
            fail: true,
            ..Fake::default()
        };
        assert_eq!(handle_line("reboot", &mut fake).0, "error no way");
    }

    #[test]
    fn reads_at_most_one_bounded_line() {
        let line = read_request_line("ping\nreboot\n".as_bytes()).unwrap();
        assert_eq!(line, "ping\n");
        let long = "a".repeat(10_000);
        let line = read_request_line(long.as_bytes()).unwrap();
        assert_eq!(Request::parse(&line), Err(ParseError::TooLong));
    }

    #[test]
    fn log_lines_name_the_request_or_the_rejected_input() {
        assert_eq!(
            log_line(7, Some(Request::Reboot), "reboot\n", "ok"),
            "7 reboot -> ok"
        );
        assert_eq!(
            log_line(7, None, "bad\u{1b}[31m\n", "error x"),
            "7 rejected:\"bad [31m\" -> error x"
        );
    }

    #[cfg(unix)]
    #[test]
    fn client_and_server_talk_over_a_socket() {
        use std::os::unix::net::UnixListener;

        let dir = std::env::temp_dir().join(format!("protea-broker-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("broker.sock");
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let mut fake = Fake::default();
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let line = read_request_line(&stream).unwrap();
                let (reply, _) = handle_line(&line, &mut fake);
                stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
            }
            fake.calls
        });
        assert_eq!(send(&socket, Request::Ping), Ok("ok pong".into()));
        assert_eq!(
            send(&socket, Request::PowerProfile(PowerProfile::Performance)),
            Ok("ok".into())
        );
        assert_eq!(server.join().unwrap(), ["profile performance"]);
        assert!(send(&dir.join("missing.sock"), Request::Ping).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
