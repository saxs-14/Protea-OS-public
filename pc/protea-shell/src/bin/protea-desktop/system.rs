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
    let request = if action == "reboot" {
        protea_broker::Request::Reboot
    } else {
        protea_broker::Request::PowerOff
    };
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

        // The session runs unprivileged; only the root broker may restart
        // or shut down the PC.
        if let Err(error) =
            protea_broker::send(std::path::Path::new(protea_broker::SOCKET_PATH), request)
        {
            eprintln!("Protea: could not {action_name}: {error}");
            let failed = gtk::MessageDialog::builder()
                .text(format!("Could not {action_name}"))
                .secondary_text(error.as_str())
                .buttons(gtk::ButtonsType::Close)
                .build();
            failed.connect_response(|dialog, _| dialog.close());
            failed.present();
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
        protea_broker::PowerProfile::Performance
    } else if policy.prefer_battery {
        protea_broker::PowerProfile::PowerSaver
    } else {
        protea_broker::PowerProfile::Balanced
    };

    // Through the root broker: the session itself has no right to change
    // system power settings. Off the image (no broker) this is a no-op.
    let request = protea_broker::Request::PowerProfile(profile);
    if let Err(error) =
        protea_broker::send(std::path::Path::new(protea_broker::SOCKET_PATH), request)
    {
        eprintln!("Protea: keeping the current power profile: {error}");
    }
}
