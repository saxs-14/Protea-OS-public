# Protea PC: installing and updating

The ISO is a live system and the installer. `protea-install /dev/sdX --yes`
erases a disk and lays it out as:

| Partition | Size | Holds |
|---|---|---|
| bios-boot | 1 MiB | GRUB's core image (BIOS boot) |
| protea-boot | 256 MiB | GRUB, its menu and the A/B counters (`grubenv`) |
| protea-recovery | 1 GiB | A third copy of the installed system, started from the "Protea recovery" menu entry |
| protea-a, protea-b | 4-8 GiB each | The two system slots |
| protea-data | the rest | `/home`; never touched by updates |

The smallest disk accepted is about 15 GB (`protea-update install-plan <bytes>` prints the layout).

## How an update works

1. `protea-update check feed.txt feed.sig` accepts the feed only if its Ed25519
   signature matches `/usr/share/protea/release-key.pub`, it has not expired,
   it is for `protea-pc-x86_64`, its bundle URL is https and it is newer than
   the installed version.
2. The update policy (`protea_update::policy`) waits in Gaming mode and on a
   battery under 40%, and asks before using a metered connection.
3. After download, `protea-update verify-bundle` checks the SHA-256 from the feed,
   then RAUC (`/etc/rauc/system.conf`) checks the bundle's own signature and writes
   it into the idle slot, marking that slot incomplete while it writes.
4. When the write finishes, RAUC puts the new slot first. GRUB starts it once.
5. At the end of a healthy start `S95protea-confirm` runs `protea-update mark-good`.
   If that never happens (the new system hangs or the services do not come up),
   the next power-on starts the old slot again.

The same rules are modelled in `core/protea-update/src/slots.rs`, whose tests cut
the power after every step of an update and check that the PC always starts a
complete system.

## Releases

`tools/release.sh <version> <bundle-url> <secret-key-file>` writes the ISO, the
bundle, SHA256SUMS, a dependency list per workspace and the signed feed into
`release/<version>/`. CI's `audit` jobs (`cargo deny`, policies in `core/deny.toml`
and `pc/deny.toml`) block known vulnerabilities and copyleft licences.

## Not done yet

- No release key exists yet. Until `/usr/share/protea/release-key.pub` and
  `/etc/rauc/keyring.pem` are created (on an offline machine, by the owner),
  every feed and bundle is refused: updates fail closed.
- Building `.raucb` bundles in the image build, and UEFI boot (the installer
  writes BIOS GRUB only).
- None of this has been run on a booted image yet; the first image build must
  confirm `BR2_PACKAGE_GRUB2_TOOLS` exists in Buildroot 2025.02 and that
  `/boot/bzImage` is installed into the root filesystem.
