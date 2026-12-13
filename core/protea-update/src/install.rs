//! The disk layout the installer writes.
//!
//! ```text
//! GPT  | bios-boot 1M | boot 256M | recovery 1G | system A | system B | data (rest) |
//! ```
//!
//! Systems A and B are the same size (the update slots). Recovery holds a
//! copy of the installer's kernel and initrd and is started from a GRUB menu
//! entry when both slots fail. Data is mounted at `/home` and survives
//! every update. Partition labels (`protea-a`, ...) are what RAUC and GRUB
//! use to find the slots, so the layout works whatever the disk is called.

/// One mebibyte.
pub const MIB: u64 = 1024 * 1024;

pub const BIOS_BOOT_MIB: u64 = 1;
/// Shared boot partition: GRUB, its menu and the A/B counters.
pub const BOOT_MIB: u64 = 256;
pub const RECOVERY_MIB: u64 = 1024;
/// Smallest and largest size for each system slot.
pub const MIN_SLOT_MIB: u64 = 4 * 1024;
pub const MAX_SLOT_MIB: u64 = 8 * 1024;
/// Smallest data partition worth installing on.
pub const MIN_DATA_MIB: u64 = 4 * 1024;
/// First partition starts at 1 MiB; GPT's backup table needs the last 1 MiB.
const LEAD_MIB: u64 = 1;
const TAIL_MIB: u64 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Partition {
    pub label: &'static str,
    /// GPT type GUID.
    pub type_guid: &'static str,
    pub start_mib: u64,
    pub size_mib: u64,
}

pub const BIOS_BOOT_GUID: &str = "21686148-6449-6E6F-744E-656564454649";

pub const LINUX_FS_GUID: &str = "0FC63DAF-8483-4772-8E79-3D69D8477DE4";
/// "Linux root (x86-64)" from the Discoverable Partitions Specification.
pub const ROOT_X86_64_GUID: &str = "4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709";
pub const HOME_GUID: &str = "933AC7E1-2EB4-4F13-B844-0E14E2AEF915";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    DiskTooSmall { disk_mib: u64, needed_mib: u64 },
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlanError::DiskTooSmall {
                disk_mib,
                needed_mib,
            } => write!(
                f,
                "the disk has {} GB; Protea needs at least {} GB",
                (disk_mib * MIB + 500_000_000) / 1_000_000_000,
                (needed_mib * MIB).div_ceil(1_000_000_000)
            ),
        }
    }
}

/// The smallest disk Protea installs on.
pub fn minimum_disk_mib() -> u64 {
    LEAD_MIB + BIOS_BOOT_MIB + BOOT_MIB + RECOVERY_MIB + 2 * MIN_SLOT_MIB + MIN_DATA_MIB + TAIL_MIB
}

/// Lays out a disk of `disk_bytes`. Each slot gets a quarter of what is
/// left after the fixed partitions, clamped to 4-8 GiB; data gets the rest.
pub fn plan(disk_bytes: u64) -> Result<Vec<Partition>, PlanError> {
    let disk_mib = disk_bytes / MIB;
    let needed_mib = minimum_disk_mib();
    if disk_mib < needed_mib {
        return Err(PlanError::DiskTooSmall {
            disk_mib,
            needed_mib,
        });
    }
    let fixed = LEAD_MIB + BIOS_BOOT_MIB + BOOT_MIB + RECOVERY_MIB + TAIL_MIB;
    let flexible = disk_mib - fixed;
    let slot = (flexible / 4).clamp(MIN_SLOT_MIB, MAX_SLOT_MIB);
    let data = flexible - 2 * slot;

    let mut start = LEAD_MIB;
    let mut partitions = Vec::new();
    for (label, type_guid, size_mib) in [
        ("bios-boot", BIOS_BOOT_GUID, BIOS_BOOT_MIB),
        ("protea-boot", LINUX_FS_GUID, BOOT_MIB),
        ("protea-recovery", LINUX_FS_GUID, RECOVERY_MIB),
        ("protea-a", ROOT_X86_64_GUID, slot),
        ("protea-b", ROOT_X86_64_GUID, slot),
        ("protea-data", HOME_GUID, data),
    ] {
        partitions.push(Partition {
            label,
            type_guid,
            start_mib: start,
            size_mib,
        });
        start += size_mib;
    }
    Ok(partitions)
}

/// The layout as an `sfdisk` script (sizes in 512-byte sectors).
pub fn sfdisk_script(partitions: &[Partition]) -> String {
    let sectors_per_mib = MIB / 512;
    let mut script = String::from("label: gpt\nunit: sectors\n\n");
    for p in partitions {
        script.push_str(&format!(
            "start={}, size={}, type={}, name=\"{}\"\n",
            p.start_mib * sectors_per_mib,
            p.size_mib * sectors_per_mib,
            p.type_guid,
            p.label
        ));
    }
    script
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1024 * MIB;

    #[test]
    fn refuses_small_disks() {
        assert_eq!(minimum_disk_mib(), 13_571);
        let err = plan(8_000_000_000).unwrap_err();
        assert_eq!(
            err.to_string(),
            "the disk has 8 GB; Protea needs at least 15 GB"
        );
        assert!(plan(minimum_disk_mib() * MIB - 1).is_err());
        assert!(plan(minimum_disk_mib() * MIB).is_ok());
    }

    #[test]
    fn partitions_are_contiguous_and_fit() {
        for disk_gib in [15, 32, 64, 128, 500, 2000] {
            let disk = disk_gib * GIB;
            let Ok(parts) = plan(disk) else { continue };
            assert_eq!(parts[0].start_mib, 1);
            for pair in parts.windows(2) {
                assert_eq!(pair[0].start_mib + pair[0].size_mib, pair[1].start_mib);
            }
            let last = parts.last().unwrap();
            assert!(
                last.start_mib + last.size_mib < disk / MIB,
                "{disk_gib} GiB"
            );
            assert_eq!(parts[3].size_mib, parts[4].size_mib, "slots match");
            assert!((MIN_SLOT_MIB..=MAX_SLOT_MIB).contains(&parts[3].size_mib));
            assert!(last.size_mib >= MIN_DATA_MIB);
        }
    }

    #[test]
    fn slot_size_scales_then_caps() {
        // 32 GiB: (32768 - 1283 fixed) / 4 = 7871 MiB per slot.
        assert_eq!(plan(32 * GIB).unwrap()[3].size_mib, 7_871);
        assert_eq!(plan(15 * GIB).unwrap()[3].size_mib, MIN_SLOT_MIB);
        assert_eq!(plan(500 * GIB).unwrap()[3].size_mib, MAX_SLOT_MIB);
    }

    #[test]
    fn sfdisk_script_uses_sectors_and_labels() {
        let script = sfdisk_script(&plan(64 * GIB).unwrap());
        assert!(script.starts_with("label: gpt\n"));
        assert!(script.contains("start=2048, size=2048, type=21686148"));
        assert!(script.contains("name=\"protea-b\""));
        assert_eq!(
            script.lines().filter(|l| l.starts_with("start=")).count(),
            6
        );
    }
}
