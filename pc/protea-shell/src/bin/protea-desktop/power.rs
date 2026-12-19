//! Load-shedding warnings: once a minute, checks the user's outage
//! schedule against the battery and files advice in the notification
//! centre (prepare, save power, save your work now). The logic is
//! `protea_core::loadshedding`; this module only reads the schedule file
//! and the battery and shows the result.

use super::*;
use protea_core::loadshedding::{advise, message, parse_schedule, Advice, Outage, PowerFacts};

/// One line per cut, e.g. `2026-12-14 18:00-20:30 4` (date, SAST times,
/// stage). Edited in Settings.
pub(crate) fn loadshedding_path() -> std::path::PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    std::path::PathBuf::from(home).join(".config/protea/loadshedding.txt")
}

pub(crate) fn load_schedule() -> Vec<Outage> {
    std::fs::read_to_string(loadshedding_path())
        .map(|text| parse_schedule(&text).0)
        .unwrap_or_default()
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// (on mains, battery percent) from /sys/class/power_supply. A PC with no
/// battery reports None; with no mains adapter listed, it counts as on
/// mains only when the battery is not discharging.
fn read_power_supply() -> (bool, Option<u8>) {
    let mut mains_online = None;
    let mut battery = None;
    let mut discharging = false;
    let read = |path: std::path::PathBuf| {
        std::fs::read_to_string(path)
            .map(|text| text.trim().to_string())
            .unwrap_or_default()
    };
    if let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") {
        for entry in entries.flatten() {
            let dir = entry.path();
            match read(dir.join("type")).as_str() {
                "Mains" => {
                    mains_online =
                        Some(mains_online.unwrap_or(false) || read(dir.join("online")) == "1")
                }
                "Battery" => {
                    if let Ok(percent) = read(dir.join("capacity")).parse::<u8>() {
                        battery = Some(percent.min(100));
                    }
                    discharging |= read(dir.join("status")) == "Discharging";
                }
                _ => {}
            }
        }
    }
    (mains_online.unwrap_or(!discharging), battery)
}

/// Battery drain in percent per hour since discharging started, or 0
/// until there are at least 10 minutes of data to go on.
pub(crate) fn drain_per_hour(start: (u64, u8), now: (u64, u8)) -> u8 {
    let (start_time, start_percent) = start;
    let (now_time, now_percent) = now;
    let elapsed = now_time.saturating_sub(start_time);
    if elapsed < 600 || now_percent >= start_percent {
        return 0;
    }
    let used = u64::from(start_percent - now_percent);
    (used * 3600 / elapsed).clamp(1, 255) as u8
}

/// A key that changes only when the advice means something new, so the
/// same warning is not filed every minute.
fn advice_key(advice: &Advice, outages: &[Outage], now: u64) -> String {
    let outage = outages
        .iter()
        .find(|o| now < o.end)
        .map(|o| o.start)
        .unwrap_or(0);
    let kind = match advice {
        Advice::Normal => "normal",
        Advice::Prepare { .. } => "prepare",
        Advice::SavePower { .. } => "save-power",
        Advice::SaveWorkNow { .. } => "save-work",
        Advice::NoBattery { .. } => "no-battery",
    };
    format!("{kind}:{outage}")
}

pub(crate) fn start_loadshedding_watch(
    center: Rc<NotificationCenter>,
    display_toast: DisplayToast,
) {
    let last_key = Rc::new(RefCell::new(String::new()));
    let discharge_start: Rc<Cell<Option<(u64, u8)>>> = Rc::new(Cell::new(None));
    glib::timeout_add_seconds_local(60, move || {
        let outages = load_schedule();
        if outages.is_empty() {
            return glib::ControlFlow::Continue;
        }
        let now = unix_now();
        let (on_mains, battery_percent) = read_power_supply();
        let drain = match (on_mains, battery_percent) {
            (false, Some(percent)) => {
                let start = discharge_start.get().unwrap_or((now, percent));
                discharge_start.set(Some(start));
                drain_per_hour(start, (now, percent))
            }
            _ => {
                discharge_start.set(None);
                0
            }
        };
        let advice = advise(
            &outages,
            PowerFacts {
                now,
                on_mains,
                battery_percent,
                drain_percent_per_hour: drain,
            },
        );
        let key = advice_key(&advice, &outages, now);
        if *last_key.borrow() != key {
            *last_key.borrow_mut() = key;
            if let Some(text) = message(&advice) {
                // Saving work is urgent; it shows even in Gaming/Dev mode.
                let urgent = matches!(advice, Advice::SaveWorkNow { .. });
                center.record(NotificationEntry::simple(&tr("Load-shedding"), &text));
                if urgent || !current_mode_policy().suppress_nonessential_notifications {
                    display_toast(&text, TOAST_DEFAULT_MS * 2);
                }
            }
        }
        glib::ControlFlow::Continue
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drain_needs_ten_minutes_of_discharge() {
        assert_eq!(drain_per_hour((0, 90), (300, 85)), 0);
        assert_eq!(drain_per_hour((0, 90), (1800, 80)), 20);
        // Charging or no change: unknown, not negative.
        assert_eq!(drain_per_hour((0, 50), (3600, 60)), 0);
        // Very slow drain still counts as at least 1% an hour.
        assert_eq!(drain_per_hour((0, 90), (36_000, 89)), 1);
    }
}

/// Test mode only: runs the load-shedding advice on a fixed schedule with
/// the PC's real power readings (QEMU has no battery). Half an hour before
/// a cut it must say "prepare" with the stage; during a cut with no battery
/// it must warn that the PC has none. Prints PROTEA_DESKTOP_LOADSHEDDING_OK
/// or PROTEA_DESKTOP_LOADSHEDDING_FAILED.
pub(crate) fn run_loadshedding_self_test() {
    let check = || -> Result<String, String> {
        let (outages, bad) = parse_schedule("2026-12-14 18:00-20:30 4\nnot a line\n");
        let [cut] = outages.as_slice() else {
            return Err(format!("parsed {} cuts, expected 1", outages.len()));
        };
        if bad != [2] {
            return Err(format!("bad lines {bad:?}, expected [2]"));
        }
        let (on_mains, battery_percent) = read_power_supply();
        let before = advise(
            &outages,
            PowerFacts {
                now: cut.start - 1800,
                on_mains,
                battery_percent,
                drain_percent_per_hour: 0,
            },
        );
        if before
            != (Advice::Prepare {
                starts_in_secs: 1800,
                stage: 4,
            })
            || message(&before).is_none()
        {
            return Err(format!("before the cut: {before:?}"));
        }
        let during = advise(
            &outages,
            PowerFacts {
                now: cut.start + 600,
                on_mains: false,
                battery_percent: None,
                drain_percent_per_hour: 0,
            },
        );
        if !matches!(during, Advice::NoBattery { ends_in_secs: 8400 }) || message(&during).is_none()
        {
            return Err(format!("during the cut: {during:?}"));
        }
        Ok(format!("mains={on_mains} battery={battery_percent:?}"))
    };
    match check() {
        Ok(summary) => eprintln!("PROTEA_DESKTOP_LOADSHEDDING_OK {summary}"),
        Err(error) => eprintln!("PROTEA_DESKTOP_LOADSHEDDING_FAILED {error}"),
    }
}
