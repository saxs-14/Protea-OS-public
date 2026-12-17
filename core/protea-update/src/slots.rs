//! The A/B boot rules, as RAUC's GRUB backend applies them.
//!
//! GRUB keeps four variables per PC in its environment block:
//! `ORDER` ("A B" or "B A"), and for each slot `X_OK` (the slot holds a
//! complete system) and `X_TRY` (the slot was started and has not yet been
//! confirmed). At boot GRUB walks `ORDER` and starts the first slot with
//! `OK=1` and `TRY=0`, setting its `TRY=1` first. After a healthy start
//! `protea-update mark-good` (`rauc status mark-good`) sets `TRY=0` again.
//! So an unconfirmed slot gets exactly one chance, and the next reboot falls
//! back to the other slot.
//!
//! RAUC installs into the slot that is not running: it sets that slot's
//! `OK=0` before writing and only sets `OK=1`, `TRY=0` and puts it first in
//! `ORDER` once the write has finished. `build/pc-overlay/boot/grub/grub.cfg`
//! holds the same logic in GRUB script; this module lets it be tested.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    A,
    B,
}

impl Slot {
    pub fn other(self) -> Slot {
        match self {
            Slot::A => Slot::B,
            Slot::B => Slot::A,
        }
    }

    fn index(self) -> usize {
        match self {
            Slot::A => 0,
            Slot::B => 1,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Slot::A => "A",
            Slot::B => "B",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotStatus {
    /// Holds a confirmed system.
    Good,
    /// Started once, not confirmed yet: will be skipped next boot.
    Trying,
    /// Incomplete or failed.
    Bad,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotState {
    pub order: [Slot; 2],
    pub ok: [bool; 2],
    pub tried: [bool; 2],
}

impl Default for SlotState {
    /// A freshly installed PC: A holds the system, B is empty.
    fn default() -> Self {
        SlotState {
            order: [Slot::A, Slot::B],
            ok: [true, false],
            tried: [false, false],
        }
    }
}

impl SlotState {
    pub fn status(&self, slot: Slot) -> SlotStatus {
        match (self.ok[slot.index()], self.tried[slot.index()]) {
            (false, _) => SlotStatus::Bad,
            (true, true) => SlotStatus::Trying,
            (true, false) => SlotStatus::Good,
        }
    }

    /// What GRUB does at power-on. None means no bootable slot, which the
    /// rules below never allow to happen after a first install.
    pub fn boot(&mut self) -> Option<Slot> {
        for slot in self.order {
            let i = slot.index();
            if self.ok[i] && !self.tried[i] {
                self.tried[i] = true;
                return Some(slot);
            }
        }
        None
    }

    /// After a healthy start of `slot`.
    pub fn mark_good(&mut self, slot: Slot) {
        self.ok[slot.index()] = true;
        self.tried[slot.index()] = false;
    }

    /// RAUC, before writing to `target`.
    pub fn begin_install(&mut self, target: Slot) {
        self.ok[target.index()] = false;
    }

    /// RAUC, after `target` has been written completely.
    pub fn finish_install(&mut self, target: Slot) {
        self.ok[target.index()] = true;
        self.tried[target.index()] = false;
        self.order = [target, target.other()];
    }

    /// The GRUB environment variables for this state.
    pub fn to_grubenv(&self) -> String {
        let flag = |b: bool| if b { "1" } else { "0" };
        format!(
            "ORDER={} {}\nA_OK={}\nA_TRY={}\nB_OK={}\nB_TRY={}\n",
            self.order[0].name(),
            self.order[1].name(),
            flag(self.ok[0]),
            flag(self.tried[0]),
            flag(self.ok[1]),
            flag(self.tried[1]),
        )
    }

    /// Reads `grub-editenv list` output. Missing variables keep defaults.
    pub fn from_grubenv(text: &str) -> Option<Self> {
        let mut state = SlotState::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let flag = || match value.trim() {
                "1" => Some(true),
                "0" => Some(false),
                _ => None,
            };
            match key.trim() {
                "ORDER" => {
                    state.order = match value.trim() {
                        "A B" => [Slot::A, Slot::B],
                        "B A" => [Slot::B, Slot::A],
                        _ => return None,
                    }
                }
                "A_OK" => state.ok[0] = flag()?,
                "A_TRY" => state.tried[0] = flag()?,
                "B_OK" => state.ok[1] = flag()?,
                "B_TRY" => state.tried[1] = flag()?,
                _ => {}
            }
        }
        Some(state)
    }
}

impl fmt::Display for SlotState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for slot in [Slot::A, Slot::B] {
            let status = match self.status(slot) {
                SlotStatus::Good => "good",
                SlotStatus::Trying => "trying",
                SlotStatus::Bad => "bad",
            };
            let primary = if self.order[0] == slot {
                " (first)"
            } else {
                ""
            };
            writeln!(f, "slot {}: {status}{primary}", slot.name())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A simulated PC: the slot state plus what each slot really contains.
    #[derive(Clone)]
    struct Pc {
        state: SlotState,
        /// The version fully written to each slot, if any.
        content: [Option<u32>; 2],
    }

    impl Pc {
        fn new() -> Self {
            Pc {
                state: SlotState::default(),
                content: [Some(1), None],
            }
        }

        /// Boots and returns the version that started.
        fn power_on(&mut self) -> u32 {
            let slot = self.state.boot().expect("a bootable slot");
            self.content[slot.index()].expect("booted slot holds a complete system")
        }
    }

    /// The update from version `from` to `to`, as a list of steps; a power
    /// cut can happen after any of them.
    fn update_steps(pc: &mut Pc, running: Slot, to: u32, step: usize) {
        let target = running.other();
        let steps: [&dyn Fn(&mut Pc); 4] = [
            &|pc| pc.state.begin_install(target),
            // Writing the image is many steps; a cut part-way leaves junk.
            &|pc| pc.content[target.index()] = None,
            &|pc| pc.content[target.index()] = Some(to),
            &|pc| pc.state.finish_install(target),
        ];
        for action in steps.iter().take(step) {
            action(pc);
        }
    }

    #[test]
    fn power_cut_at_any_point_of_an_update_still_boots() {
        for cut_after in 0..=4 {
            let mut pc = Pc::new();
            assert_eq!(pc.power_on(), 1);
            pc.state.mark_good(Slot::A);
            update_steps(&mut pc, Slot::A, 2, cut_after);
            // Power is cut and comes back.
            let version = pc.power_on();
            if cut_after == 4 {
                assert_eq!(version, 2, "a finished update starts the new system");
            } else {
                assert_eq!(
                    version, 1,
                    "cut after step {cut_after} keeps the old system"
                );
            }
        }
    }

    #[test]
    fn a_new_system_that_never_confirms_falls_back() {
        let mut pc = Pc::new();
        pc.power_on();
        pc.state.mark_good(Slot::A);
        update_steps(&mut pc, Slot::A, 2, 4);
        assert_eq!(pc.power_on(), 2);
        // The health check fails, so no mark_good; the PC reboots.
        assert_eq!(pc.state.status(Slot::B), SlotStatus::Trying);
        assert_eq!(pc.power_on(), 1);
        // And keeps choosing the old system after that.
        pc.state.mark_good(Slot::A);
        assert_eq!(pc.power_on(), 1);
    }

    #[test]
    fn a_confirmed_update_sticks_and_the_next_one_goes_to_the_other_slot() {
        let mut pc = Pc::new();
        pc.power_on();
        pc.state.mark_good(Slot::A);
        update_steps(&mut pc, Slot::A, 2, 4);
        assert_eq!(pc.power_on(), 2);
        pc.state.mark_good(Slot::B);
        assert_eq!(pc.power_on(), 2);
        pc.state.mark_good(Slot::B);
        // Version 3 goes into A, and a cut mid-way keeps version 2.
        update_steps(&mut pc, Slot::B, 3, 2);
        assert_eq!(pc.power_on(), 2);
    }

    #[test]
    fn grubenv_round_trip() {
        let mut state = SlotState::default();
        state.finish_install(Slot::B);
        state.boot();
        let text = state.to_grubenv();
        assert_eq!(text, "ORDER=B A\nA_OK=1\nA_TRY=0\nB_OK=1\nB_TRY=1\n");
        assert_eq!(SlotState::from_grubenv(&text), Some(state.clone()));
        assert!(SlotState::from_grubenv("ORDER=C A").is_none());
        assert!(SlotState::from_grubenv("A_OK=yes").is_none());
        assert_eq!(state.to_string(), "slot A: good\nslot B: trying (first)\n");
    }
}
