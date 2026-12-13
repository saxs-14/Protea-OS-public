//! When an update may be downloaded and installed.
//!
//! Updates never interrupt: not in Gaming mode, not on a low battery, and
//! not over a metered connection without asking (mobile data is expensive
//! in South Africa). Security updates may skip the "later" button, but not
//! the battery rule — a PC that dies mid-install is worse than a late fix.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Situation {
    /// The current Protea mode's id (`desktop`, `office`, `gaming`, `dev`).
    pub mode: &'static str,
    pub on_mains_power: bool,
    /// None on a desktop with no battery.
    pub battery_percent: Option<u8>,
    pub metered_connection: bool,
    /// The person pressed "later" until this time (Unix seconds).
    pub postponed_until: Option<u64>,
    pub now: u64,
    pub security_fix: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    InstallNow,
    /// Try again later; the reason is shown in Settings.
    Defer(&'static str),
    /// Show the size and ask before using mobile data.
    AskFirst,
}

/// Below this, on battery, nothing is installed.
pub const MIN_BATTERY_PERCENT: u8 = 40;

pub fn decide(situation: &Situation) -> Decision {
    if situation.mode == "gaming" {
        return Decision::Defer("not while in Gaming mode");
    }
    if !situation.on_mains_power {
        if let Some(percent) = situation.battery_percent {
            if percent < MIN_BATTERY_PERCENT {
                return Decision::Defer("battery too low; plug in to update");
            }
        }
    }
    if !situation.security_fix {
        if let Some(until) = situation.postponed_until {
            if situation.now < until {
                return Decision::Defer("postponed");
            }
        }
    }
    if situation.metered_connection {
        return Decision::AskFirst;
    }
    Decision::InstallNow
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Situation {
        Situation {
            mode: "desktop",
            on_mains_power: true,
            battery_percent: Some(90),
            metered_connection: false,
            postponed_until: None,
            now: 1_000,
            security_fix: false,
        }
    }

    #[test]
    fn rules() {
        assert_eq!(decide(&base()), Decision::InstallNow);
        assert!(matches!(
            decide(&Situation {
                mode: "gaming",
                ..base()
            }),
            Decision::Defer(_)
        ));
        let low = Situation {
            on_mains_power: false,
            battery_percent: Some(20),
            ..base()
        };
        assert!(matches!(decide(&low), Decision::Defer(_)));
        // Low battery but plugged in is fine.
        assert_eq!(
            decide(&Situation {
                on_mains_power: true,
                ..low
            }),
            Decision::InstallNow
        );
        // A desktop with no battery.
        assert_eq!(
            decide(&Situation {
                on_mains_power: false,
                battery_percent: None,
                ..base()
            }),
            Decision::InstallNow
        );
        assert_eq!(
            decide(&Situation {
                metered_connection: true,
                ..base()
            }),
            Decision::AskFirst
        );
    }

    #[test]
    fn postponing_does_not_hold_back_security_fixes() {
        let later = Situation {
            postponed_until: Some(2_000),
            ..base()
        };
        assert!(matches!(decide(&later), Decision::Defer(_)));
        assert_eq!(
            decide(&Situation {
                security_fix: true,
                ..later
            }),
            Decision::InstallNow
        );
        assert_eq!(
            decide(&Situation {
                now: 2_000,
                ..later
            }),
            Decision::InstallNow
        );
        // Security fixes still respect Gaming mode and the battery.
        assert!(matches!(
            decide(&Situation {
                security_fix: true,
                mode: "gaming",
                ..later
            }),
            Decision::Defer(_)
        ));
    }
}
