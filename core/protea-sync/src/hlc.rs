//! Hybrid logical clocks.
//!
//! A stamp is (wall-clock milliseconds, counter, device id). It stays close
//! to real time, so "last edit wins" matches what people expect, but it
//! never goes backwards on one device even if the clock is set back, and
//! it always moves past any stamp the device has received. The device id
//! breaks ties, so no two changes ever share a stamp.

use std::cmp::Ordering;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Stamp {
    pub millis: u64,
    pub counter: u32,
    pub device: u64,
}

impl Ord for Stamp {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.millis, self.counter, self.device).cmp(&(other.millis, other.counter, other.device))
    }
}

impl PartialOrd for Stamp {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Stamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{:x}", self.millis, self.counter, self.device)
    }
}

impl Stamp {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.');
        let stamp = Stamp {
            millis: parts.next()?.parse().ok()?,
            counter: parts.next()?.parse().ok()?,
            device: u64::from_str_radix(parts.next()?, 16).ok()?,
        };
        parts.next().is_none().then_some(stamp)
    }
}

/// How far ahead of our own clock a received stamp may be. Stamps further
/// in the future come from a device with a badly wrong clock; accepting
/// them would let one device win every edit for years.
pub const MAX_DRIFT_MILLIS: u64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone)]
pub struct Clock {
    device: u64,
    last: Stamp,
}

impl Clock {
    pub fn new(device: u64) -> Self {
        Clock {
            device,
            last: Stamp {
                millis: 0,
                counter: 0,
                device,
            },
        }
    }

    pub fn device(&self) -> u64 {
        self.device
    }

    /// A stamp for a local change, given the wall clock.
    pub fn tick(&mut self, wall_millis: u64) -> Stamp {
        let next = if wall_millis > self.last.millis {
            Stamp {
                millis: wall_millis,
                counter: 0,
                device: self.device,
            }
        } else {
            Stamp {
                millis: self.last.millis,
                counter: self.last.counter + 1,
                device: self.device,
            }
        };
        self.last = next;
        next
    }

    /// Moves the clock past a received stamp. Returns false (and ignores
    /// the stamp) if it is implausibly far in the future.
    pub fn observe(&mut self, remote: Stamp, wall_millis: u64) -> bool {
        if remote.millis > wall_millis.saturating_add(MAX_DRIFT_MILLIS) {
            return false;
        }
        if (remote.millis, remote.counter) > (self.last.millis, self.last.counter) {
            self.last = Stamp {
                millis: remote.millis,
                counter: remote.counter,
                device: self.device,
            };
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_goes_backwards() {
        let mut clock = Clock::new(1);
        let a = clock.tick(1_000);
        let b = clock.tick(500); // clock set back
        let c = clock.tick(1_000);
        assert!(a < b && b < c);
        assert_eq!(b.millis, 1_000);
    }

    #[test]
    fn moves_past_received_stamps() {
        let mut phone = Clock::new(2);
        let mut pc = Clock::new(1);
        let remote = phone.tick(5_000);
        assert!(pc.observe(remote, 1_000));
        assert!(pc.tick(1_000) > remote);
    }

    #[test]
    fn refuses_stamps_from_the_far_future() {
        let mut pc = Clock::new(1);
        let bad = Stamp {
            millis: 10 * MAX_DRIFT_MILLIS,
            counter: 0,
            device: 9,
        };
        assert!(!pc.observe(bad, 0));
        assert!(pc.tick(0) < bad);
    }

    #[test]
    fn device_breaks_ties_and_text_round_trips() {
        let a = Stamp {
            millis: 1,
            counter: 0,
            device: 1,
        };
        let b = Stamp {
            millis: 1,
            counter: 0,
            device: 2,
        };
        assert!(a < b);
        assert_eq!(Stamp::parse(&b.to_string()), Some(b));
        assert_eq!(Stamp::parse("1.2.zz"), None);
        assert_eq!(Stamp::parse("1.2.3.4"), None);
    }
}
