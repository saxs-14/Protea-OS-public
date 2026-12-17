//! Network and Wi-Fi model for the settings screen.
//!
//! Protea talks to NetworkManager through `nmcli` in terse mode. This module
//! parses that output and builds the argument lists for connecting; it runs
//! nothing itself. Commands that change the system go through
//! `protea-broker`, which runs them as root.
//!
//! Wi-Fi passwords never appear on a command line (where any user could
//! read them in the process list): [`connect_plan`] returns a password file
//! for `nmcli connection up ... passwd-file`, which the broker writes with
//! mode 0600 and deletes afterwards.

/// Splits one line of `nmcli -t` output. Fields are separated by `:`;
/// a literal `:` or `\` inside a field is escaped with `\`.
pub fn split_terse(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(next) = chars.next() {
                    field.push(next);
                }
            }
            ':' => fields.push(std::mem::take(&mut field)),
            _ => field.push(c),
        }
    }
    fields.push(field);
    fields
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiNetwork {
    pub ssid: String,
    /// 0-100.
    pub signal: u8,
    pub secure: bool,
    pub in_use: bool,
}

impl WifiNetwork {
    /// Signal as 0-4 bars.
    pub fn bars(&self) -> u8 {
        match self.signal {
            0..=19 => 0,
            20..=39 => 1,
            40..=59 => 2,
            60..=79 => 3,
            _ => 4,
        }
    }
}

/// The fields Protea asks for, in this order.
pub const WIFI_LIST_ARGS: [&str; 8] = [
    "-t",
    "-f",
    "IN-USE,SSID,SIGNAL,SECURITY",
    "device",
    "wifi",
    "list",
    "--rescan",
    "auto",
];

/// Parses `nmcli -t -f IN-USE,SSID,SIGNAL,SECURITY device wifi list`.
/// Hidden networks (empty SSID) are skipped; when an SSID is seen on
/// several access points the strongest wins. The network in use comes
/// first, then by signal, then by name.
pub fn parse_wifi_list(output: &str) -> Vec<WifiNetwork> {
    let mut networks: Vec<WifiNetwork> = Vec::new();
    for line in output.lines() {
        let fields = split_terse(line);
        if fields.len() < 4 || fields[1].is_empty() {
            continue;
        }
        let network = WifiNetwork {
            ssid: fields[1].clone(),
            signal: fields[2].trim().parse::<u8>().unwrap_or(0).min(100),
            secure: !matches!(fields[3].trim(), "" | "--"),
            in_use: fields[0].trim() == "*",
        };
        match networks.iter_mut().find(|n| n.ssid == network.ssid) {
            Some(existing) => {
                existing.in_use |= network.in_use;
                if network.signal > existing.signal {
                    existing.signal = network.signal;
                    existing.secure = network.secure;
                }
            }
            None => networks.push(network),
        }
    }
    networks.sort_by(|a, b| {
        b.in_use
            .cmp(&a.in_use)
            .then(b.signal.cmp(&a.signal))
            .then(a.ssid.to_lowercase().cmp(&b.ssid.to_lowercase()))
    });
    networks
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkError {
    BadSsid,
    BadPassword,
}

impl std::fmt::Display for NetworkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetworkError::BadSsid => f.write_str("network name must be 1-32 bytes"),
            NetworkError::BadPassword => {
                f.write_str("Wi-Fi password must be 8-63 characters (or 64 hex digits)")
            }
        }
    }
}

pub fn validate_ssid(ssid: &str) -> Result<(), NetworkError> {
    if ssid.is_empty() || ssid.len() > 32 || ssid.contains('\0') || ssid.contains('\n') {
        return Err(NetworkError::BadSsid);
    }
    Ok(())
}

/// WPA-PSK: 8-63 printable ASCII characters, or exactly 64 hex digits.
pub fn validate_psk(psk: &str) -> Result<(), NetworkError> {
    let printable = psk.bytes().all(|b| (0x20..=0x7e).contains(&b));
    let passphrase = (8..=63).contains(&psk.len()) && printable;
    let raw_key = psk.len() == 64 && psk.bytes().all(|b| b.is_ascii_hexdigit());
    if passphrase || raw_key {
        Ok(())
    } else {
        Err(NetworkError::BadPassword)
    }
}

/// What the broker runs to join a network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectPlan {
    /// `nmcli` argument lists, run in order.
    pub commands: Vec<Vec<String>>,
    /// Contents for the 0600 password file named by `{passwd-file}` in the
    /// last command, if the network is secured.
    pub password_file: Option<String>,
}

/// Placeholder the broker replaces with the real password-file path.
pub const PASSWD_FILE_PLACEHOLDER: &str = "{passwd-file}";

pub fn connect_plan(ssid: &str, psk: Option<&str>) -> Result<ConnectPlan, NetworkError> {
    validate_ssid(ssid)?;
    let name = format!("protea-wifi-{ssid}");
    let mut add: Vec<String> = [
        "connection",
        "add",
        "type",
        "wifi",
        "con-name",
        &name,
        "ssid",
        ssid,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let mut up: Vec<String> = ["connection", "up", "id", &name]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let password_file = match psk {
        Some(psk) => {
            validate_psk(psk)?;
            add.extend(["wifi-sec.key-mgmt", "wpa-psk"].map(String::from));
            up.extend(["passwd-file", PASSWD_FILE_PLACEHOLDER].map(String::from));
            Some(format!("802-11-wireless-security.psk:{psk}\n"))
        }
        None => None,
    };
    Ok(ConnectPlan {
        commands: vec![
            vec![
                "connection".to_string(),
                "delete".to_string(),
                "id".to_string(),
                name.clone(),
            ],
            add,
            up,
        ],
        password_file,
    })
}

/// Overall connectivity, from `nmcli -t -f STATE general`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connectivity {
    Connected,
    Connecting,
    Disconnected,
    Unknown,
}

pub fn parse_general_state(output: &str) -> Connectivity {
    match output.trim() {
        s if s.starts_with("connected") => Connectivity::Connected,
        "connecting" => Connectivity::Connecting,
        "disconnected" | "asleep" | "disconnecting" => Connectivity::Disconnected,
        _ => Connectivity::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terse_split_handles_escapes() {
        assert_eq!(
            split_terse(r"*:Cafe\:Wifi:70:WPA2"),
            ["*", "Cafe:Wifi", "70", "WPA2"]
        );
        assert_eq!(
            split_terse(r" :back\\slash:5:"),
            [" ", r"back\slash", "5", ""]
        );
    }

    #[test]
    fn wifi_list_dedupes_sorts_and_skips_hidden() {
        let output = " :Home:40:WPA2\n\
                      *:Office:55:WPA2 WPA3\n\
                      \x20:Home:80:WPA2\n\
                      \x20::90:WPA2\n\
                      \x20:Free:80:--\n\
                      \x20:abc:80:\n";
        let list = parse_wifi_list(output);
        let names: Vec<_> = list.iter().map(|n| n.ssid.as_str()).collect();
        assert_eq!(names, ["Office", "abc", "Free", "Home"]);
        assert!(list[0].in_use);
        assert_eq!(list[3].signal, 80);
        assert!(!list[2].secure);
        assert_eq!(list[3].bars(), 4);
        assert_eq!(list[0].bars(), 2);
    }

    #[test]
    fn psk_rules() {
        assert!(validate_psk("short").is_err());
        assert!(validate_psk("long enough").is_ok());
        assert!(validate_psk(&"a".repeat(64)).is_ok());
        assert!(validate_psk(&"z".repeat(64)).is_err());
        assert!(validate_psk("tab\tinside").is_err());
        assert!(validate_ssid("").is_err());
        assert!(validate_ssid(&"x".repeat(33)).is_err());
    }

    #[test]
    fn connect_plan_keeps_password_off_the_command_line() {
        let plan = connect_plan("Home", Some("hunter2hunter2")).unwrap();
        for command in &plan.commands {
            assert!(command.iter().all(|arg| !arg.contains("hunter2")));
        }
        assert_eq!(
            plan.password_file.as_deref(),
            Some("802-11-wireless-security.psk:hunter2hunter2\n")
        );
        assert_eq!(plan.commands[2].last().unwrap(), PASSWD_FILE_PLACEHOLDER);

        let open = connect_plan("Free", None).unwrap();
        assert!(open.password_file.is_none());
        assert!(!open.commands[1].contains(&"wifi-sec.key-mgmt".to_string()));
    }

    #[test]
    fn general_state() {
        assert_eq!(
            parse_general_state("connected (site only)\n"),
            Connectivity::Connected
        );
        assert_eq!(parse_general_state("asleep"), Connectivity::Disconnected);
        assert_eq!(parse_general_state("??"), Connectivity::Unknown);
    }
}
