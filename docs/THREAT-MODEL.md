# Protea OS — Threat model (PC)

**As of 2026-12-12.** Scope: the Buildroot PC image and the GTK4 shell. Phone, watch and TV are out of scope until they run on devices. Review this document whenever a component below gains a new privilege, file, socket or network listener.

## Who we defend against

| Attacker | Example | In scope |
|---|---|---|
| Someone with brief physical access | A family member or classmate using an unlocked or unattended PC | Yes — the main case for a shared, low-cost home PC |
| A malicious or buggy app the user runs | A downloaded script, a compromised `.desktop` entry, a web page in the browser | Yes |
| A device on the same network | Another machine on home or campus Wi-Fi/LAN | Yes |
| Someone who steals the disk | Reads files from another computer | Partly — only once disk encryption exists (Phase 5+) |
| A well-funded targeted attacker | Firmware implants, hardware attacks | No |

## Assets

1. The user's files: Documents, Pictures, Music, notes, calendar.
2. The state file (`~/.local/share/protea/state`): identity, settings, mode.
3. The sign-in credential: `/var/lib/protea/credential`, root only, held by `protea-authd`.
4. Control of the machine: power, network, modes, installing software.

## Trust boundaries today

```text
 [keyboard/screen] ──> Weston (root) <── Wayland socket, chmod 777 ── protea-desktop (user "protea")
                                                                          │  launches
                                                                          ▼
                                                                apps, foot, cog (user "protea")
 [network] ──> udhcpc (root, DHCP client only) — no listening services are configured
```

Every app runs as the same `protea` user with the shell's full rights; there is no sandbox yet. Privileged actions go through `protea-broker`, sign-in through `protea-authd` and mode switches through `protea-moded`, all root services on Unix sockets that only the `protea` group can open.

## Threats by component (STRIDE)

S = spoofing, T = tampering, R = repudiation, I = information disclosure, D = denial of service, E = elevation of privilege.

| # | Component | STRIDE | Threat | Status today | Mitigation (phase) |
|---|---|---|---|---|---|
| 1 | Lock screen | S | Anyone at the keyboard signs in: the screen said "no password required" | **Mitigated (Phase 1)**: first sign-in creates a PIN or password; every sign-in after needs it | PIN or password hashed with Argon2id; lock-out after repeated failures (1) |
| 2 | Lock screen | D | Lock-out used to lock the owner out | **Mitigated (Phase 1)**: 5 free attempts, then 30 s doubling to a 15-minute cap; never permanent | Time-limited lock-out (doubling delay, capped), never permanent (1) |
| 3 | Credential file | I | Stolen file cracked offline | **Mitigated (Phase 1)**: only an Argon2id hash is stored; a 4-digit PIN is still guessable offline, so a longer PIN or a password is recommended | Argon2id at 19 MiB / 2 passes, random 16-byte salt; file mode 0600 (1) |
| 4 | Credential file | T | Another process deletes or edits the file to remove the PIN or reset the lock-out | **Mitigated (Phase 1)**: the file is in `/var/lib/protea` (root, 0700) and only `protea-authd` (root) reads or writes it. The desktop asks over `/run/protea/auth.sock` (root:protea, 0660): status, set (only while none exists), verify, change (needs the current secret). The service enforces the lock-out | - |
| 5 | Root console | E | Buildroot ships root with an empty password and a console login; anyone at the text console could log in as root | **Fixed (Phase 1)**: root login disabled (locked password); image validation fails if any account has an empty password | — |
| 6 | Weston | E | Compositor runs as root; any local process can connect to its socket (`chmod 777`) | **Open** | Run Weston/compositor as the `protea` user with seatd; socket 0700 (3, with the new compositor) |
| 7 | Power, mode, network actions | E | The shell called `reboot`, `poweroff`, `powerprofilesctl` directly | **Mitigated (Phase 1)**: these go through `protea-broker` (root), which accepts only ping, reboot, poweroff and power-profile from members of the `protea` group. Any app the user runs is also in that group, so the broker limits *what* can be done, not *who* asks | Privilege broker: one small root service that checks the request and the signed-in session (1) |
| 8 | Apps | I, T | Every app can read and change all of the user's files and the state file | **Open** | Per-app sandbox with bubblewrap + Landlock + seccomp (5) |
| 9 | Apps | E | A launched app gets the shell's D-Bus session and can impersonate system notifications | Open | Sandboxed apps get a filtered bus; notification sender shown (5) |
| 10 | Browser (cog/WPE WebKit) | I, E | Malicious page exploits the engine | Partly — WebKit's own process separation | Run the browser in its own sandbox profile (5); keep WebKit updated (5) |
| 11 | Network | S, I | Rogue DHCP server hands out a hostile DNS or gateway | Open | Accept, document; HTTPS with the CA store (already present) limits impact |
| 12 | Network | E | A future service listens on the network | **Mitigated (Phase 1)**: nftables drops all unsolicited inbound traffic (allows replies, ping, DHCP) | nftables default-deny inbound before any listener is added (1) |
| 13 | State file | T, D | Corrupt or newer-format file wipes identity and settings | **Fixed in Phase 0** — kept as `.unreadable` | — |
| 14 | Updates | T, D | A forged, stale or older update is installed, or a failed update leaves the PC unbootable | **Designed (Phase 5), not yet on an image**: the feed needs an Ed25519 signature from the release key and is refused if expired (freeze attack), for another device, not https, or not newer (rollback attack); the bundle's SHA-256 is checked, then RAUC checks its own signature; A/B slots with one unconfirmed boot each fall back to the old system. No release key exists yet, so every update is refused. The secret key must stay offline with the owner | Signed A/B updates with RAUC (5) |
| 15 | Logs | R | No record of sign-in attempts or privileged actions | **Partly (Phase 1)**: every broker request and its result go to `/var/log/protea-broker.log` (root-owned). `protea-authd` logs each sign-in request and its result (never the secret) to `/var/log/protea-authd.log`. `protea-moded` logs every mode request and its result to `/var/log/protea-moded.log` | Broker and auth log failures and privileged actions to a root-owned log (1) |
| 16 | Mode engine (`protea-moded`) | E, T, D | A program running as the desktop user switches modes to change system settings, or a crafted mode file runs something as root | **Mitigated (Phase 2)**: the service (root, std-only) accepts only `get`, `list` and `set <mode>` for the four built-in modes over `/run/protea/mode.sock` (root:protea, 0660). It writes only three settings: the power profile (via `powerprofilesctl` or the ACPI platform profile), the CPU governor (only a name the kernel lists as available) and `vm.swappiness` (0-100). Mode files (`/usr/share/protea/modes`, overridden by root-only `/etc/protea/modes`) hold values, never commands, and a file that does not parse is ignored. Every switch is snapshotted and rolled back on failure. The forced-failure request needs `--allow-fault-injection`, which only the QEMU test image passes. A desktop program can still switch between the four modes; each is a normal, safe state | Mode service with a fixed request list (2) |

| 17 | Sync and pairing (`protea-sync`) | S, I, T | A stranger on the same Wi-Fi pairs with the PC, sits in the middle of a pairing, or reads and changes synced settings | **Designed (Phase 7), no listener yet**: pairing needs the 32-byte one-time secret shown in the QR code (Noise `XXpsk3`), so a device that did not see the code cannot complete it or sit in the middle; later sessions use Noise `KK` with the remembered key, so unpaired devices are refused; every message is encrypted and authenticated, and tampered or replayed frames are rejected. A paired device is trusted to edit settings and playlists; stamps more than a day in the future are refused so a device with a wrong clock cannot win every edit. When the listener is added it must be opened in nftables for the local network only, and only while pairing or for paired devices | Encrypted, mutually authenticated sync (7) |
| 18 | Smart-home client (`protea-iot`) | I, T, D | A hostile broker or device sends huge or malformed packets, or someone on the network reads MQTT traffic | **Partly (Phase 8)**: the client only connects out (no listener), runs as the desktop user, caps packets at 256 KiB and messages held at 1024, rejects malformed packets and device names with topic separators. MQTT has no encryption here, so it is for the home network only and should use broker credentials; TLS is not implemented | TLS to the broker (8) |
| 19 | Local database (`protea-store`) | I, T | A crafted `-wal` file makes the bundled SQLite (before 3.54, CVE-2026-119375) return stale memory | **Mitigated**: the store refuses a database whose folder or files another user could have written. The real fix (rusqlite 0.41) needs Rust 1.89; upgrade when Buildroot's Rust allows. Recorded in `core/deny.toml` | Upgrade SQLite (5) |
| 20 | Installer (`protea-install`) | D | The wrong disk is erased | **Mitigated**: root only, needs `--yes`, refuses to run on an installed system and refuses a disk with mounted partitions (such as the installer USB) | — |

## Phase 1 commitments

Phase 1 closes or reduces threats 1, 2, 3, 4, 5, 7, 12 and 15:

- [x] `protea-auth` crate: Argon2id PIN/password storage, verification and time-limited lock-out.
- [x] Lock screen requires the credential; first sign-in asks the user to create one. Hashing runs off the main thread.
- [x] Root login disabled; checked by `build/validate-pc-image.sh` on every image.
- [x] Privilege broker (`protea-broker`) for restart, shut down and power profile; every request logged. The shell has no network-changing actions yet; they will go through the broker when added.
- [x] nftables default-deny inbound, loaded before networking services and the desktop.
- [x] `protea-authd`: root sign-in service holding the credential out of the desktop user's reach (threat 4). Settings can change the PIN or password with the current one.

Known limit: any program running as the desktop user can ask `protea-authd` to verify guesses. The lock-out (5 free attempts, then 30 s doubling to 15 minutes) bounds that to a handful of guesses per hour. A forgotten PIN can only be reset by root deleting the credential file.

## Phase 2 commitments

- [x] `protea-moded`: root mode engine with a fixed request list, values-only mode files and roll-back on failure (threat 16); every request logged.

Threats 6, 8, 9 and 10 need the broker, the new compositor or sandboxing and stay open until Phases 3 and 5.

## Assumptions

- Single local user per device (multi-user is out of scope for Phase 1).
- No secrets are synced off the device. Sync (threat 17) carries settings and playlists only, never the sign-in credential, and only between devices the owner paired.
- POPIA: identity and personal files stay on the device by default; nothing is sent to a cloud service.
