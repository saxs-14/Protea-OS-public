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
3. The sign-in credential (Phase 1: `~/.local/share/protea/credential`).
4. Control of the machine: power, network, modes, installing software.

## Trust boundaries today

```text
 [keyboard/screen] ──> Weston (root) <── Wayland socket, chmod 777 ── protea-desktop (user "protea")
                                                                          │  launches
                                                                          ▼
                                                                apps, foot, cog (user "protea")
 [network] ──> udhcpc (root, DHCP client only) — no listening services are configured
```

Every app runs as the same `protea` user with the shell's full rights; there is no sandbox and no privilege broker.

## Threats by component (STRIDE)

S = spoofing, T = tampering, R = repudiation, I = information disclosure, D = denial of service, E = elevation of privilege.

| # | Component | STRIDE | Threat | Status today | Mitigation (phase) |
|---|---|---|---|---|---|
| 1 | Lock screen | S | Anyone at the keyboard signs in: the screen said "no password required" | **Mitigated (Phase 1)**: first sign-in creates a PIN or password; every sign-in after needs it | PIN or password hashed with Argon2id; lock-out after repeated failures (1) |
| 2 | Lock screen | D | Lock-out used to lock the owner out | **Mitigated (Phase 1)**: 5 free attempts, then 30 s doubling to a 15-minute cap; never permanent | Time-limited lock-out (doubling delay, capped), never permanent (1) |
| 3 | Credential file | I | Stolen file cracked offline | **Mitigated (Phase 1)**: only an Argon2id hash is stored; a 4-digit PIN is still guessable offline, so a longer PIN or a password is recommended | Argon2id at 19 MiB / 2 passes, random 16-byte salt; file mode 0600 (1) |
| 4 | Credential file | T | Another process deletes or edits the file to remove the PIN | **Open** — same user owns it | Move ownership to a root-owned auth service via the privilege broker (1, later step) |
| 5 | Root console | E | Buildroot ships root with an empty password and a console login; anyone at the text console could log in as root | **Fixed (Phase 1)**: root login disabled (locked password); image validation fails if any account has an empty password | — |
| 6 | Weston | E | Compositor runs as root; any local process can connect to its socket (`chmod 777`) | **Open** | Run Weston/compositor as the `protea` user with seatd; socket 0700 (3, with the new compositor) |
| 7 | Power, mode, network actions | E | The shell called `reboot`, `poweroff`, `powerprofilesctl` directly | **Mitigated (Phase 1)**: these go through `protea-broker` (root), which accepts only ping, reboot, poweroff and power-profile from members of the `protea` group. Any app the user runs is also in that group, so the broker limits *what* can be done, not *who* asks | Privilege broker: one small root service that checks the request and the signed-in session (1) |
| 8 | Apps | I, T | Every app can read and change all of the user's files and the state file | **Open** | Per-app sandbox with bubblewrap + Landlock + seccomp (5) |
| 9 | Apps | E | A launched app gets the shell's D-Bus session and can impersonate system notifications | Open | Sandboxed apps get a filtered bus; notification sender shown (5) |
| 10 | Browser (cog/WPE WebKit) | I, E | Malicious page exploits the engine | Partly — WebKit's own process separation | Run the browser in its own sandbox profile (5); keep WebKit updated (5) |
| 11 | Network | S, I | Rogue DHCP server hands out a hostile DNS or gateway | Open | Accept, document; HTTPS with the CA store (already present) limits impact |
| 12 | Network | E | A future service listens on the network | **Mitigated (Phase 1)**: nftables drops all unsolicited inbound traffic (allows replies, ping, DHCP) | nftables default-deny inbound before any listener is added (1) |
| 13 | State file | T, D | Corrupt or newer-format file wipes identity and settings | **Fixed in Phase 0** — kept as `.unreadable` | — |
| 14 | Updates | T | No update channel yet, so no signed updates; a future unsigned one could be hijacked | Not applicable yet | Signed A/B updates with RAUC (5) |
| 15 | Logs | R | No record of sign-in attempts or privileged actions | **Partly (Phase 1)**: every broker request and its result go to `/var/log/protea-broker.log` (root-owned). Sign-in attempts are counted in the credential file but not yet logged separately | Broker and auth log failures and privileged actions to a root-owned log (1) |

## Phase 1 commitments

Phase 1 closes or reduces threats 1, 2, 3, 5, 7, 12 and 15:

- [x] `protea-auth` crate: Argon2id PIN/password storage, verification and time-limited lock-out.
- [x] Lock screen requires the credential; first sign-in asks the user to create one. Hashing runs off the main thread.
- [x] Root login disabled; checked by `build/validate-pc-image.sh` on every image.
- [x] Privilege broker (`protea-broker`) for restart, shut down and power profile; every request logged. The shell has no network-changing actions yet; they will go through the broker when added.
- [x] nftables default-deny inbound, loaded before networking services and the desktop.

Known limit: the credential file lives in the user's own home directory (threat 4), so a program running as that user could delete it and force a new PIN on the next sign-in. Moving verification into a root service is the next step for threat 4.

Threats 4, 6, 8, 9 and 10 need the broker, the new compositor or sandboxing and stay open until Phases 3 and 5.

## Assumptions

- Single local user per device (multi-user is out of scope for Phase 1).
- No secrets are synced off the device; cross-device sync (Phase 7) will need its own threat model.
- POPIA: identity and personal files stay on the device by default; nothing is sent to a cloud service.
