use super::*;

pub(crate) fn detect_memory_mb() -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|line| line.starts_with("MemTotal:"))
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|value| value.parse::<u64>().ok())
                .map(|kb| kb / 1024)
        })
        .unwrap_or(0)
}

pub(crate) fn detect_storage_mb() -> u64 {
    std::process::Command::new("df")
        .args(["-Pm", "/"])
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .and_then(|text| text.lines().nth(1).map(str::to_string))
        .and_then(|line| {
            line.split_whitespace()
                .nth(1)
                .and_then(|v| v.parse::<u64>().ok())
        })
        .unwrap_or(0)
}

pub(crate) fn detect_gpu() -> bool {
    std::fs::read_dir("/sys/class/drm")
        .ok()
        .map(|entries| {
            entries
                .flatten()
                .any(|entry| entry.file_name().to_string_lossy().starts_with("card"))
        })
        .unwrap_or(false)
}

pub(crate) fn detect_battery() -> bool {
    std::fs::read_dir("/sys/class/power_supply")
        .ok()
        .map(|entries| {
            entries.flatten().any(|entry| {
                let name = entry.file_name().to_string_lossy().to_ascii_uppercase();
                name.starts_with("BAT")
            })
        })
        .unwrap_or(false)
}

/// Wired interfaces as S20network sees them: real network devices that
/// aren't loopback or wireless (real PCs name theirs enp3s0/eno1, not
/// eth0). There is no Wi-Fi stack and no static-IP configuration, so
/// this is a status readout, not a settings surface.
pub(crate) fn wired_interfaces() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir("/sys/class/net")
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| {
                    let path = entry.path();
                    entry.file_name() != "lo"
                        && !path.join("wireless").exists()
                        && !path.join("phy80211").exists()
                        && path.join("device").exists()
                })
                .map(|entry| entry.file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

pub(crate) fn detect_network_status() -> String {
    let interfaces = wired_interfaces();
    if interfaces.is_empty() {
        return "No wired network adapter found".to_string();
    }
    let mut lines = Vec::new();
    for iface in interfaces {
        let operstate = std::fs::read_to_string(format!("/sys/class/net/{iface}/operstate"))
            .map(|value| value.trim().to_string())
            .unwrap_or_else(|_| "unknown".to_string());
        if operstate != "up" {
            lines.push(format!("{iface}: not connected"));
            continue;
        }
        let address = std::process::Command::new("ip")
            .args(["-4", "-o", "addr", "show", &iface])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .and_then(|text| {
                let mut words = text.split_whitespace();
                words.find(|&word| word == "inet")?;
                words
                    .next()
                    .map(|cidr| cidr.split('/').next().unwrap_or(cidr).to_string())
            });
        lines.push(match address {
            Some(ip) => format!("{iface}: {ip} (DHCP)"),
            None => format!("{iface}: connected, no address yet"),
        });
    }
    lines.join("\n")
}

pub(crate) fn request_power_action(action: &str) {
    let command = if action == "reboot" {
        "reboot"
    } else {
        "poweroff"
    }
    .to_string();
    let action_name = if action == "reboot" {
        "restart"
    } else {
        "shut down"
    }
    .to_string();

    let dialog = gtk::MessageDialog::builder()
        .text(format!("Confirm {action_name}?"))
        .secondary_text("Any unsaved application data may be lost.")
        .buttons(gtk::ButtonsType::Cancel)
        .build();
    dialog.add_button(&action_name, gtk::ResponseType::Accept);

    dialog.connect_response(move |dialog, response| {
        dialog.close();
        if response != gtk::ResponseType::Accept {
            return;
        }

        let status = std::process::Command::new("loginctl")
            .arg(&command)
            .status();

        if !matches!(status, Ok(status) if status.success()) {
            match std::process::Command::new(&command).status() {
                Ok(status) if status.success() => {}
                Ok(status) => eprintln!("Protea: {} exited with {}", command, status),
                Err(error) => eprintln!("Protea: could not execute {}: {}", command, error),
            }
        }
    });

    dialog.present();
}

/// Derives the power-profile string from protea_core's own ModePolicy
/// instead of a second, separate mode->profile mapping that used to
/// live only here - same four results as before (Desktop=balanced,
/// Office=power-saver, Gaming/Dev=performance), but now genuinely read
/// from the policy struct rather than coincidentally agreeing with it.
pub(crate) fn apply_mode_policy(mode: ProteaMode) {
    let policy = ModePolicy::for_mode(mode);
    let profile = if policy.prefer_performance {
        "performance"
    } else if policy.prefer_battery {
        "power-saver"
    } else {
        "balanced"
    };

    let result = std::process::Command::new("powerprofilesctl")
        .args(["set", profile])
        .status();

    if result.is_err() {
        eprintln!("Protea: powerprofilesctl unavailable; keeping existing system power profile");
    }
}
