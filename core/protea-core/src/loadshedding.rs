//! Load-shedding awareness: plan around scheduled power cuts.
//!
//! The schedule is a short text file (one outage per line, South African
//! Standard Time, UTC+2, which has no daylight saving):
//!
//! ```text
//! # date       start-end    stage
//! 2026-12-13   16:00-18:30  4
//! 2026-12-14   22:00-00:30  2
//! ```
//!
//! An end time earlier than the start runs past midnight. From the schedule
//! and the battery, [`advise`] says what to do now: charge up before a cut,
//! save power during one, and warn early if the battery will not last.

use crate::modes::PowerSetting;

/// SAST is UTC+2 all year.
pub const SAST_OFFSET_SECS: i64 = 2 * 60 * 60;
/// Start charging advice this long before a cut.
pub const PREPARE_WINDOW_SECS: u64 = 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outage {
    /// Unix seconds.
    pub start: u64,
    pub end: u64,
    pub stage: u8,
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn parse_time(text: &str) -> Option<i64> {
    let (h, m) = text.split_once(':')?;
    let (h, m): (i64, i64) = (h.parse().ok()?, m.parse().ok()?);
    ((0..24).contains(&h) && (0..60).contains(&m)).then_some(h * 3600 + m * 60)
}

fn parse_date(text: &str) -> Option<i64> {
    let mut parts = text.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let day: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some(days_from_civil(year, month, day))
}

/// Parses the schedule. Returns the outages sorted by start and the line
/// numbers that could not be read (those lines are skipped, not fatal, so
/// one bad line does not hide the rest of the day's cuts).
pub fn parse_schedule(text: &str) -> (Vec<Outage>, Vec<usize>) {
    let mut outages = Vec::new();
    let mut bad = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parsed = (|| {
            let mut fields = line.split_whitespace();
            let day = parse_date(fields.next()?)?;
            let (from, to) = fields.next()?.split_once('-')?;
            let stage: u8 = fields.next()?.parse().ok()?;
            if fields.next().is_some() || !(1..=8).contains(&stage) {
                return None;
            }
            let (from, mut to) = (parse_time(from)?, parse_time(to)?);
            if to <= from {
                to += 24 * 3600;
            }
            let base = day * 86_400 - SAST_OFFSET_SECS;
            Some(Outage {
                start: u64::try_from(base + from).ok()?,
                end: u64::try_from(base + to).ok()?,
                stage,
            })
        })();
        match parsed {
            Some(outage) => outages.push(outage),
            None => bad.push(index + 1),
        }
    }
    outages.sort_by_key(|o| o.start);
    (outages, bad)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowerFacts {
    pub now: u64,
    pub on_mains: bool,
    /// None on a desktop with no battery.
    pub battery_percent: Option<u8>,
    /// Measured drain while on battery, percent per hour (0 if unknown).
    pub drain_percent_per_hour: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Advice {
    /// Nothing scheduled soon.
    Normal,
    /// A cut starts soon: keep charging, finish downloads now.
    Prepare { starts_in_secs: u64, stage: u8 },
    /// In a cut on battery: switch to power saving until it ends.
    SavePower {
        ends_in_secs: u64,
        power: PowerSetting,
    },
    /// In a cut, and the battery will run out first: save your work.
    SaveWorkNow {
        battery_minutes_left: u64,
        ends_in_secs: u64,
    },
    /// In a cut with no battery (a desktop on a UPS, or about to switch off).
    NoBattery { ends_in_secs: u64 },
}

/// What to do now, given the schedule and the battery.
pub fn advise(outages: &[Outage], facts: PowerFacts) -> Advice {
    let now = facts.now;
    if let Some(current) = outages.iter().find(|o| o.start <= now && now < o.end) {
        let ends_in = current.end - now;
        let Some(percent) = facts.battery_percent else {
            return Advice::NoBattery {
                ends_in_secs: ends_in,
            };
        };
        if facts.on_mains {
            // A UPS or inverter is carrying the PC; still save power.
            return Advice::SavePower {
                ends_in_secs: ends_in,
                power: PowerSetting::PowerSaver,
            };
        }
        if facts.drain_percent_per_hour > 0 {
            let minutes_left = u64::from(percent) * 60 / u64::from(facts.drain_percent_per_hour);
            if minutes_left * 60 < ends_in {
                return Advice::SaveWorkNow {
                    battery_minutes_left: minutes_left,
                    ends_in_secs: ends_in,
                };
            }
        }
        return Advice::SavePower {
            ends_in_secs: ends_in,
            power: PowerSetting::PowerSaver,
        };
    }
    if let Some(next) = outages.iter().find(|o| o.start > now) {
        let starts_in = next.start - now;
        if starts_in <= PREPARE_WINDOW_SECS {
            return Advice::Prepare {
                starts_in_secs: starts_in,
                stage: next.stage,
            };
        }
    }
    Advice::Normal
}

/// One-line message for the notification centre.
pub fn message(advice: &Advice) -> Option<String> {
    let minutes = |secs: u64| secs.div_ceil(60);
    match advice {
        Advice::Normal => None,
        Advice::Prepare {
            starts_in_secs,
            stage,
        } => Some(format!(
            "Load-shedding (stage {stage}) in {} min: keep charging and finish downloads",
            minutes(*starts_in_secs)
        )),
        Advice::SavePower { ends_in_secs, .. } => Some(format!(
            "Load-shedding: saving power until it ends in {} min",
            minutes(*ends_in_secs)
        )),
        Advice::SaveWorkNow {
            battery_minutes_left,
            ends_in_secs,
        } => Some(format!(
            "Save your work: battery lasts about {battery_minutes_left} min, power returns in {} min",
            minutes(*ends_in_secs)
        )),
        Advice::NoBattery { ends_in_secs } => Some(format!(
            "Load-shedding: power returns in {} min",
            minutes(*ends_in_secs)
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-13 16:00 SAST = 14:00 UTC.
    const CUT_START: u64 = 1_797_170_400;

    fn schedule() -> Vec<Outage> {
        let (outages, bad) = parse_schedule(
            "# date start-end stage\n\
             2026-12-14 22:00-00:30 2\n\
             2026-12-13 16:00-18:30 4\n\
             not a line\n\
             2026-13-01 10:00-11:00 2\n\
             2026-12-15 10:00-11:00 9\n",
        );
        assert_eq!(bad, [4, 5, 6]);
        outages
    }

    fn facts(now: u64, on_mains: bool, battery: Option<u8>, drain: u8) -> PowerFacts {
        PowerFacts {
            now,
            on_mains,
            battery_percent: battery,
            drain_percent_per_hour: drain,
        }
    }

    #[test]
    fn parses_sast_and_midnight_crossing() {
        let outages = schedule();
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(outages[0].start, CUT_START);
        assert_eq!(outages[0].end - outages[0].start, 150 * 60);
        assert_eq!(outages[0].stage, 4);
        // 22:00 to 00:30 the next day.
        assert_eq!(outages[1].end - outages[1].start, 150 * 60);
    }

    #[test]
    fn advice_through_an_evening() {
        let outages = schedule();
        // Two hours before: nothing yet.
        assert_eq!(
            advise(&outages, facts(CUT_START - 7200, true, Some(60), 0)),
            Advice::Normal
        );
        // 30 minutes before.
        let advice = advise(&outages, facts(CUT_START - 1800, true, Some(60), 0));
        assert_eq!(
            advice,
            Advice::Prepare {
                starts_in_secs: 1800,
                stage: 4
            }
        );
        assert_eq!(
            message(&advice).unwrap(),
            "Load-shedding (stage 4) in 30 min: keep charging and finish downloads"
        );
        // During the cut, on a battery that lasts.
        assert_eq!(
            advise(&outages, facts(CUT_START + 600, false, Some(90), 20)),
            Advice::SavePower {
                ends_in_secs: 140 * 60,
                power: PowerSetting::PowerSaver
            }
        );
        // During the cut, on a battery that will not last 2h20.
        assert_eq!(
            advise(&outages, facts(CUT_START + 600, false, Some(30), 30)),
            Advice::SaveWorkNow {
                battery_minutes_left: 60,
                ends_in_secs: 140 * 60
            }
        );
        // A desktop on a UPS, and a desktop with nothing.
        assert!(matches!(
            advise(&outages, facts(CUT_START, true, Some(100), 0)),
            Advice::SavePower { .. }
        ));
        assert!(matches!(
            advise(&outages, facts(CUT_START, false, None, 0)),
            Advice::NoBattery { .. }
        ));
        // After it ends.
        assert_eq!(
            advise(&outages, facts(CUT_START + 150 * 60, true, Some(40), 0)),
            Advice::Normal
        );
    }
}
