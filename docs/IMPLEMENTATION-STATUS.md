# Protea OS — Implementation Status

**This is the single source of truth for project status.** `ENGINEERING_STATUS.md` and `IMPLEMENTATION_LOG.md` are historical snapshots; `ROADMAP.md` tracks scope.

This document records what is actually implemented in the repository. It deliberately separates working software from work that still requires a real machine, emulator, device, signing keys, or production infrastructure.

## Implemented

### Shared core
- Rust workspace with a standard-library-only Protea core.
- Device classes: PC, Phone, Watch, TV.
- Hardware tiers: Minimum, Recommended, Full.
- Local identity model.
- Settings and local permissions.
- Desktop, Office, Gaming, and Dev mode contracts.
- Versioned local state format (v2). v1 files still load and are rewritten as v2 on the next save; an unrecognised mode falls back to Desktop instead of making the state unreadable; files from a newer, unknown format version are rejected.
- Atomic state-file replacement.
- Unix state-file permissions set to 0600 when saved.
- Unit tests for state, persistence, permissions, hardware tiers, and mode policies.
- `protea-broker` (Phase 1): a std-only root service on `/run/protea/broker.sock` (root:protea, 0660). It accepts exactly four one-line requests (ping, reboot, poweroff, power-profile balanced|performance|power-saver), refuses everything else, and logs every request and its result to `/var/log/protea-broker.log`. Unit-tested, including a real socket round trip. Started by `S50protea-broker` before the desktop.
- `protea-auth` crate (Phase 1, used by the lock screen): the sign-in PIN or password is stored only as an Argon2id hash (19 MiB, 2 passes, random salt) in a 0600 file. Five wrong attempts are free; each further one locks sign-in for 30 s, doubling to a 15-minute cap, and attempts during a lock-out are refused without checking the hash. Change requires the current secret; tampered files (non-Argon2id hash, unknown format) are rejected. Unit-tested, including the lock-out timing.
- Mode profiles (Phase 2, `protea_core::modes`): each of Desktop, Office, Gaming and Dev sets a power profile, CPU governor, `vm.swappiness`, notification level, background sync, motion and accent colour. Built-in values are shipped as `/usr/share/protea/modes/<mode>.toml` (a small `key = value` subset of TOML) and can be overridden per key in `/etc/protea/modes/<mode>.toml`; a file that does not parse is ignored with a logged warning. Unit-tested, including a check that the shipped files match the built-in values.
- `protea-moded` (Phase 2): a std-only root mode engine on `/run/protea/mode.sock` (root:protea, 0660) accepting `get`, `list` and `set <mode>`. A switch snapshots the settings it touches, applies them (settings this PC lacks are skipped, not failed), checks each one reads back, saves the mode and publishes the profile to `/run/protea/mode-policy`, and rolls every setting back if any step fails. It restores the saved mode at boot (falling back to Desktop) and logs every request to `/var/log/protea-moded.log`. `protea-core mode [name]` uses it when present. Unit-tested with a fake system: all 12 transitions, four kinds of failure each rolled back, a failed restore reported, the protocol and a real socket round trip. On the QEMU image `S48protea-moded` runs the live self-test: all 12 transitions checked against the real `vm.swappiness`, then a forced failure that must roll back (`PROTEA_MODED_TRANSITIONS_OK`). **Confirmed by CI image run 50020695088 (2026-12-17).**

### Roadmap phases 3-8 (merged into `main` 2026-12-17, PR #8)
Libraries and build files, unit-tested on the Windows dev PC with Rust 1.82 (the image's compiler). The image that includes them builds and boots in QEMU (CI image run 50020695088, 2026-12-17), but **apart from the desktop wiring below, none of this is used by the desktop yet**: the shell screens that use it, the compositor and the phone client still need a Linux build machine.
- Phase 3, design tokens (`protea_core::design`): four looks (Solid, Glass Lite, Glass, Glass Pro) chosen from hardware tier, GPU, power saving and the reduce-transparency switch; a user may pick less than the PC can afford, never more. A WCAG contrast report checks every text colour over black and white wallpapers at every level; it found the blurred levels unreadable over bright wallpapers, fixed by dimming the backdrop behind glass to 50%. Tokens can be overridden by file and generate the shell's CSS. **The Smithay compositor (`protea-comp`) is not written**: it cannot be compiled without Linux.
- Phase 4, notification rules (`protea_core::notifications`): per-mode show / hold / drop, held notifications released when the mode allows, per-app mute, bounded history.
- Phase 4, Wi-Fi (`protea_core::network`): parses `nmcli` terse output (escapes, duplicate access points, hidden networks) and builds connect plans that pass the password in a file, never on the command line. NetworkManager is not in the image yet, and the broker request that would run the plan is not added.
- Phase 4, audio (`protea_core::audio`): `wpctl` volume parsing and commands (PipeWire is not in the image yet).
- Phase 4, files (`protea_core::files`): folder listing, name rules, "name (2).ext" copies, and a freedesktop.org Trash with restore.
- Phase 4, database (`protea-store`): one SQLite file per user with append-only migrations in transactions, refusal of newer databases, settings, the Mmino library and a file index with accent-insensitive FTS5 search; search text cannot inject FTS5 syntax. Bundled SQLite has CVE-2026-119375; the fix needs Rust 1.89, so files others could have written are refused instead (threat 19).
- Phase 5, updates (`protea-update`): semantic versions; an Ed25519-signed update feed refused if expired, for another device, not https or not newer; an update policy (never in Gaming mode, not below 40% battery on battery power, ask before metered data; "later" cannot hold back security fixes); the RAUC/GRUB A/B rules, tested by cutting the power after every step of an update; the installer's disk layout. Build: RAUC config, A/B GRUB menu, `protea-install`, `S95protea-confirm`, `build/PC-UPDATES.md`, a release script, and `cargo deny` gates in CI. **No release key exists, so updates are refused (fail closed); `BR2_PACKAGE_GRUB2_TOOLS` and the installer are unverified on an image.**
- Phase 6, validation (`protea_core::usability`): System Usability Scale scoring; `tests/usability/PROTOCOL.md` and `tests/hardware/MATRIX.md`. **The rounds need five people each and three low-end PCs.**
- Phase 7, sync (`protea-sync`): settings and playlists as last-writer-wins registers with hybrid logical clocks, playlist order by fractional positions, delta exchange by version vector. A QR pairing code carries a one-time secret for a Noise `XXpsk3` handshake; later sessions use Noise `KK`. Tested: two devices edit offline and converge; four devices with random edits and random meetings converge (20 seeds); wrong code, unpaired device, tampered and replayed frames are refused. **No network listener, PC screen or phone client yet** (the phone needs the Android NDK).
- Desktop wiring (2026-12-13; **boots in QEMU as of CI image run 50020695088, 2026-12-17, but the boot test does not exercise these features**): the shell draws panels and the taskbar at the glass level `choose_level` picks (GTK cannot blur, so levels differ in opacity and wallpaper dimming until the new compositor exists; with `GSK_RENDERER=cairo` the PC counts as having no GPU, so the image shows Solid); Settings has Look (Automatic/Solid/Glass Lite/Glass/Glass Pro), Reduce transparency, and a load-shedding schedule box that refuses bad lines by number; a once-a-minute watcher files load-shedding advice in the notification centre (once per change; "save your work" shows even in Gaming/Dev mode), measuring battery drain from `/sys/class/power_supply`; Files moves deleted items to the freedesktop Trash, with Restore and Empty Trash. New strings are in the `.po` files untranslated.
- Phase 8 (`protea_core::loadshedding`, `protea_core::tv`, `protea-iot`): load-shedding advice from an outage schedule in SAST (prepare, save power, save work when the battery will not last); TV remote focus model; an MQTT 3.1.1 client with a bounded codec, tested against a local broker, Tasmota-style device state and commands, and staggered switch-on of heavy loads when power returns. **Not done: Matter (needs the C++ SDK), the watch (Zephyr), the on-device assistant, the TV shell UI.**

### PC shell
- GTK4 desktop executable.
- Real local state loading and saving.
- Hardware detection for RAM, root filesystem storage, DRM GPU presence, and battery presence.
- Desktop/Office/Gaming/Dev mode controls, including Dev-only on-screen diagnostics. Phase 2: every switch goes through `protea-moded`; if it fails, the shell says why, keeps the old mode and puts its button back. The taskbar mode chip (accent-coloured per mode) opens a switcher (also Super+M) that previews what each mode changes and offers Undo back to the previous mode. Gaming turns animations off. The QEMU test checks the signed-in session can reach the mode service (`PROTEA_DESKTOP_MODE_OK`). **Not yet compiled or booted; CI will check.**
- ModePolicy's four fields are now genuinely wired into behavior, not just tested data: `prefer_performance`/`prefer_battery` drive the actual power-profile choice (apply_mode_policy reads them from ModePolicy directly instead of a second, separate mapping); `allow_background_sync` throttles the taskbar clock from 1-second to 30-second updates in Gaming mode (the one always-running, non-essential periodic timer in the app); `suppress_nonessential_notifications` suppresses routine "it worked" confirmations (Saved./Copied to X/Recalculated.) across Settings/Notes/Documents/Spreadsheet/Files/Photos in Gaming/Dev mode, while errors and action-required prompts always show regardless of mode.
- In-shell toast notifications: a single overlay toast (slides down from the top, auto-hides after 3 seconds, a newer toast replaces the current one and restarts its timer) shown for routine confirmations (Saved./Copied/Moved/Recalculated/edited copy saved) and mode switches. Toasts follow the same rule as the status labels: suppressed in Gaming/Dev mode, while errors always show in the app's own status line. The standalone `--app <name>` debug windows get a no-op toast sink.
- Notification centre: an "Alerts" taskbar button with an unread count opens a popover listing the last 50 notifications (newest first, app name + time + summary + body). Each entry has a Dismiss button plus any action buttons its sender supplied; Clear all empties it. History is in-memory only - it is cleared when the shell restarts.
- System-wide notification daemon: protea-desktop owns `org.freedesktop.Notifications` on the session D-Bus and implements the Desktop Notifications spec 1.2 methods (Notify, CloseNotification, GetCapabilities, GetServerInformation, NotificationClosed signal), so any app using libnotify/GNotification-style notifications lands in the centre and the toast. Supported: action buttons (ActionInvoked), replaces_id (updates the entry in place), CloseNotification (removes the entry), NotificationClosed with the spec's reasons (dismissed by user / closed by call), the urgency hint, and expire_timeout for the toast (default 3 s, capped at 10 s; the entry itself stays in the centre). In Gaming/Dev mode external notifications are still filed in the centre but only critical-urgency ones show a toast. Body markup (`body-markup` capability): `<b> <i> <u>` are rendered; links and images are flattened to their text, and everything else is escaped. The rebuild into always-valid Pango markup is `protea_core::markup` (unit-tested: nesting repair, entity handling, escaping); toasts use the plain-text form. Images (`icon-static`): the image-data hint (raw pixels, every field bounds-checked before gdk-pixbuf sees it), image-path, and file-path/file:// app icons are shown at 40 px. Themed icon *names* are still not looked up (icon-theme lookups are a known crash path on this image), so an app that only sends a name like `dialog-information` gets no image. The image now builds `dbus` (verified against the pinned tag's Config.in/`.mk`) and S99protea launches the shell under `dbus-run-session`; `--app` processes use GApplication NON_UNIQUE so they still open their own windows now that a session bus exists. Dev Tools has a "Send test notification over D-Bus" button that exercises the full bus round trip. **Unverified**: not yet booted - this is the first time the image runs a session bus at all.
- Power-profile switching through the privilege broker (powerprofilesctl, falling back to the kernel's ACPI platform profile).
- Application discovery from standard .desktop application directories.
- Application launch through discovered desktop entries.
- Taskbar/start surface foundation.
- Screen-size safety: app pages sit in a scrolled area and the pinned taskbar row scrolls sideways, so the shell's minimum size can never exceed the display. The QEMU boot test had been failing since the Office-apps commit with Wayland "Error 71 (Protocol error)" ~0.5 s after sign-in; the evidence (4 pinned buttons passed, 6 failed, test display 1280x800) points to the shell outgrowing the fullscreen size Weston configured, which Weston treats as a protocol violation. In QEMU test mode the shell now also runs with filtered `WAYLAND_DEBUG` so any future protocol error prints the compositor's actual reason in the CI log. **Confirmed by CI image run 49086738385 (2026-12-13).**
- Settings window with local identity/device/mode information.
- Bundled apps: Notes, Calculator, a basic rich-text Documents editor (bold/italic/underline saved to a `.fmt` sidecar next to the plain-text file), and a Spreadsheet whose formulas come from `protea_core::formula` (unit-tested): `+ - * /` with precedence, parentheses, unary minus, SUM/AVERAGE/MIN/MAX/COUNT over ranges, formulas that reference other formulas, cycle detection, and spreadsheet-style error codes. Formulas recalculate on leaving a cell or pressing Enter, stay editable (focusing a cell shows its formula), and are saved to CSV as formulas. Fixes a v1 bug where Recalculate replaced each formula with its result, so formulas were lost and saved as plain numbers - no AbiWord/Gnumeric/LibreOffice package exists for this Buildroot release, so these are native Rust+GTK4 apps rather than a packaged office suite. Office mode surfaces Documents/Spreadsheet as on-screen shortcuts.
- Mmino (local music player): scans `~/Music`, plays via a GStreamer `playbin` element, using protea_core::mmino's existing tested PlaybackQueue/LocalLibrary state machine for play/pause/next/previous/repeat/shuffle. The Buildroot image now builds GStreamer 1.x + ALSA/OGG/Vorbis/Opus/MP3/FLAC/AAC plugins, and the kernel config adds Intel HD Audio + Realtek codec support for real PC hardware. **Unverified**: no QEMU boot or real-hardware test has exercised this audio path yet (QEMU's CI boot test requests no virtual sound device, and this was developed without a build/boot cycle at all) - this is the least-proven subsystem in the repository as of 2026-11-20.
- Files: browse/navigate folders, rename, delete (confirmed), copy and move single files, inline plain-text preview. No desktop-wide default-app handler exists yet, so "open" is an inline read-only preview rather than handing the file to Notes/Documents - those are each hardcoded to their own fixed file, not an arbitrary path. No new OS packages needed (ordinary std::fs operations).
- Dev Tools: device/OS diagnostics (adds kernel version and uptime to the existing hardware readout) plus a persistent shell session (`cd`, variables and functions carry over between commands; output streams in from background reader threads so long commands don't freeze the UI; Enter runs, Restart Shell starts fresh) and a D-Bus test-notification button. The in-page session has no PTY, so for full-screen programs (vi, top) there's an Open Terminal button.
- Terminal: **foot**, a native Wayland terminal (real PTY, colours, full-screen programs), opened from Dev Tools' Open Terminal button or the Start menu, in its own window and listed in the taskbar's running apps. VTE was ruled out because it needs X.org + GTK3 at the pinned tag (`BR2_PACKAGE_VTE depends on BR2_PACKAGE_XORG7`); foot's Config.in at 2025.02.18 selects only Wayland-side libraries (fcft, fontconfig, freetype, libxkbcommon, pixman, wayland). It needs a UTF-8 locale, so the image generates `en_US.UTF-8` and S99protea exports `LANG` for the session. Start-menu entries marked `Terminal=true` now run inside foot instead of being hidden.
- Photos: browse `~/Pictures`, view JPEG/PNG images, rotate 90 degrees at a time, drag on the image to select a region and crop to it, and export an edited copy (`<name>-edited.<ext>`) without overwriting the original. Uses gdk-pixbuf directly (`new_subpixbuf` for crop) (`Pixbuf::rotate_simple`/`savev`), the least-rehearsed GTK-adjacent API used so far after Mmino's GStreamer calls.
- PDF Viewer: lists `~/Documents/*.pdf`, renders one page at a time via poppler-utils' `pdftoppm` to a PNG and displays it the same way Photos does - not poppler-glib bound into Rust directly (a far less-proven dependency than gstreamer-rs already is here). Shows page X of N (pdfinfo), go-to-page, zoom 50-300% (re-rendered at a different DPI in a scrolled view), and Find (pdftotext, case-insensitive, jumps to the next page containing the text, wrapping around). Still one page at a time - no continuous scroll or text selection. The Buildroot image now builds `poppler` + `poppler-utils`, verified against the pinned tag's real Config.in/`.mk` (GLib bindings auto-enable since `libglib2` is already present, no separate toggle needed) - unverified against an actual build, same as Mmino's audio stack.
- Browser: **cog on WPE WebKit** - the full WebKit engine (HTML5, CSS, JavaScript, HTTPS), built for Wayland/EGL without X11 or GTK3. This replaces the 2026-11-20 decision not to build a browser, revisited at the owner's request on 2026-11-21. The earlier research only looked at WebKitGTK (not in Buildroot) and Dillo (needs X.org); Buildroot 2025.02.18 does package `wpewebkit` 2.50.5 and `cog` 0.18.4, and their dependencies (C++, NPTL, gcc >= 11, Mesa GLES + EGL) are all already met by this image. The shell's Browser page (pinned on the taskbar, and in the Start menu) is the browser's chrome: an address bar (typed addresses get `https://`, words become a DuckDuckGo search, logic in `protea_core::web`, unit-tested) plus Back, Forward, Reload, Home and Close, driving cog in its own window through `cogctl` on the session bus. A local start page ships at `/usr/share/protea/browser-home.html`. HTTPS uses glib-networking + gnutls with the `ca-certificates` trust store. Limits: Weston has no taskbar protocol, so the browser window can't be raised from the shell - Super+Tab switches windows; one window, no tabs; no video/audio in pages (WebKit's multimedia option is left off to keep build time and size down); pages render with Mesa's software GL, so heavy sites will be slow on old hardware; wired network only (no Wi-Fi stack). Cost: WebKit is a multi-hour compile, so the image CI job's limit went from 120 to 340 minutes and the build now uses ccache, saved to the Actions cache even on failed/cancelled runs. The rootfs size limit went from 512M to 1200M, and both QEMU boot tests now use 2 GB RAM. The QEMU boot test now starts the real terminal and browser from inside the shell and fails unless both are still running 15 s later (printing each one's log tail). **Confirmed by CI image run 49086738385 (2026-12-13).**
- Calendar: native `gtk::Calendar` for date selection, persisted events keyed by date, and all regular South African public holidays marked on the month grid - the ten fixed dates plus Good Friday and Family Day (from an Easter calculation in `protea_core::holidays`, unit-tested against known Easter dates) and the Public Holidays Act Sunday-to-Monday rule. Once-off proclaimed holidays (e.g. election days) aren't known. Daily reminders: shortly after login and whenever the date rolls over, today's holiday and events are filed in the notification centre with a summary toast. Events are date-only (no times), no time zones (this image has no timezone database - same limitation as the taskbar clock), no import/export format yet.
- Restart and shutdown controls, routed through the privilege broker. (Before Phase 1 the shell ran these commands itself as the unprivileged `protea` user, which cannot restart a PC, so the buttons could not have worked on the image.) A failure now shows a dialog.
- PC image now creates a dedicated unprivileged `protea` desktop account and launches the graphical shell outside the root account.
- Lock screen (Phase 1): the first sign-in asks the user to create a PIN (4-12 digits, the default) or a password (8+ characters), typed twice; every sign-in after that requires it. Wrong attempts show how many are left; after 5, sign-in locks with a live countdown (30 s, doubling to 15 minutes). Hashing runs on a background thread so the UI never freezes. Keyboard-only: the field is focused when the lock screen appears and Enter submits. The credential is held by `protea-authd`, a root service, in `/var/lib/protea/credential` (root only), so the desktop user cannot read, replace or delete it or reset the lock-out; the shell asks the service over `/run/protea/auth.sock`. Settings can change the PIN or password (the current one is required). The boot test also changes the PIN through the service and back. The QEMU boot test creates a test PIN, signs in with it, then checks that a wrong PIN is refused and the right one accepted. **Confirmed by CI image run 49086738385 (2026-12-13).**
- Root login disabled on the image (Buildroot otherwise leaves root with an empty password on the console); `validate-pc-image.sh` fails the build if root is unlocked or any account has an empty password.
- Firewall: nftables loaded by `S35protea-firewall` before networking services and the desktop. Inbound traffic is dropped unless it answers a connection the PC started (plus ping, IPv6 neighbour discovery and DHCP replies); forwarding is dropped; outbound is allowed. The boot test requires `PROTEA_FIREWALL_OK`. **Confirmed by CI image run 49086738385 (2026-12-13).**
- Accessibility (Phase 1 start): a visible keyboard focus ring on every control; screen-reader names on all text fields, the lock screen, the calculator's symbol keys, the B/I/U buttons and spreadsheet cells (e.g. "Cell B3"); Ctrl+Esc or Alt+F1 opens the app launcher from anywhere. Not yet tested with the Orca screen reader, which the image does not include.
- Languages (Phase 1 start): English, Tshivenḓa and isiZulu, chosen in Settings and applied from the next sign-in. Covers the lock screen and the taskbar's main buttons so far; the rest is English. The two translations are **drafts awaiting review by fluent speakers** (`pc/protea-shell/po/README.md`).
- Rendering fix (2026-11-21): the boot test now takes real screenshots of the QEMU display (`screenshots/` in the diagnostics artifact). They showed that the shell had never actually displayed properly under test: GTK's OpenGL path on this image's software-only Mesa stalled its main loop for 9-19 s at a time, so the window appeared ~20 s late, never went fullscreen and never repainted after sign-in - earlier runs passed only because they counted heartbeats. The shell now runs with `GSK_RENDERER=cairo` (CPU rendering into shared-memory buffers, the same path foot uses, which rendered immediately), and the boot test fails if any gap between heartbeats exceeds 8 s. **Confirmed by CI image run 49086738385 (2026-12-13).**
- Wired networking: S20network brings up every wired interface with BusyBox udhcpc (real PCs name the NIC `enp3s0`/`eno1`, not `eth0`, so interfaces are discovered from `/sys/class/net`; wireless ones are skipped). The DHCP client stays running to renew its lease. Settings shows each wired interface's state and address.

### Phone launcher
- Real Android Activity configured as a HOME/launcher application.
- Android API 36 build target in CI (the launcher is designed for newer Android/AOSP integration later).
- Desktop/Office/Gaming/Dev mode selection (Phase 2), with the PC's accent colours, a preview of what each mode changes and Undo. The phone only stores the mode for now; it does not yet change system settings.
- Local mode persistence using Android SharedPreferences.
- Discovery of installed launcher applications through PackageManager.
- Launching installed applications.

### Engineering
- GitHub Actions for core, PC, and phone builds.
- Formatting (`cargo fmt --check`), unit tests, and Clippy (`-D warnings`) enforced in CI for the Rust core and the PC shell.
- Android debug-build automation.
- Buildroot bootstrap/build scripts pinned to a reproducible LTS release.
- PC image CI concurrency control so stale image builds do not occupy the runner queue indefinitely.
- QEMU-first PC validation plan.
- Explicit Protea boot-readiness marker checked by CI.
- The image is built with Buildroot 2025.02's Rust 1.82; core.yml and pc.yml also check with Rust 1.82 so incompatible dependencies fail in minutes, not hours into an image build.
- Image CI survives the free 2-core runner: 12 GB swap, a first pass that stops itself at 125 minutes so the compiler cache is saved, then a resume pass. A cold build (WebKit from scratch) needs two or three runs; a warm one takes about an hour.
- Buildroot package for the Protea GTK4 desktop shell.
- Bootable x86_64 ISO generation path using GRUB 2 and an initramfs.
- Wayland/Weston and Mesa software-rendering integration for the PC image.
- QEMU virtio-GPU and DRM kernel configuration fragment.
- Cross-device contract and architecture documentation.

## Not yet a finished operating system

The repository does **not** yet contain a complete installable Protea OS release.

The following still require implementation and/or real-world validation:

1. Real graphical session use on physical PC hardware (QEMU boot of both the ext2 image and the installation ISO is now verified in CI; physical hardware is not).
2. Real graphical login/session startup beyond the automated readiness marker - interactive use of the desktop has not been observed by a human.
3. Deeper Wayland compositor/window-management integration beyond the current Weston/GTK4 session.
4. Remaining desktop shell pieces: Wi-Fi, system tray, and per-app sandboxing (settings, notifications, wired networking, a file manager and shutdown/reboot controls now exist).
5. Hardware-specific GPU acceleration and graphics testing.
6. Deeper Gaming/Office performance controls beyond power-profile selection.
7. Secure update and rollback system.
8. Recovery environment.
9. Verified boot/signing strategy.
10. Cross-device authenticated synchronization.
11. Real AOSP build and Protea system integration on supported phone hardware.
12. Watch implementation and hardware validation.
13. TV implementation and hardware validation.
14. Full accessibility (Orca, every screen) and full localization (all strings, reviewed translations), telemetry/privacy controls, crash reporting and release QA.
15. Installer/recovery media and release documentation.

## Phase order

### Phase 1 — Foundation
**Status: implemented**

Core contracts, local state, CI, initial PC shell and Android launcher exist.

### Phase 2 — Real PC system
**Status: implemented (QEMU-validated)**

The Buildroot external tree for the Protea Rust core and GTK4 desktop shell, the Weston/Wayland graphics stack, the root filesystem init hook, the QEMU DRM kernel fragment, and the automated QEMU build/boot workflow all exist and are proven by CI: the image builds, the artifact and rootfs content checks pass, and QEMU boots both the ext2/kernel image and the installation ISO through to the `PROTEA_BOOT_OK` readiness marker. This proves the boot chain and automated checks in QEMU specifically - it does not yet prove behavior on physical hardware (see Phase 5) or validate real display/input interaction beyond the readiness marker.

### Phase 3 — PC hardware adaptation
**Status: in progress**

Hardware discovery exists for the PC shell. More detailed CPU/GPU/storage capability detection and real low-spec testing are still required.

### Phase 4 — Phone system integration
**Status: in progress**

The launcher is a real Android component, but it is not yet a complete Protea phone OS. AOSP integration and device testing remain.

### Phase 5 — Cross-device identity and sync
**Status: architecture defined**

The shared contract exists. Secure authenticated synchronization, conflict handling and offline-first replication are not implemented yet.

### Phase 6 — Watch and TV
**Status: planned**

The device architecture is documented. Platform-specific implementations should follow after PC and phone foundations are stable.

### Phase 7 — Security, recovery and updates
**Status: planned**

This must be completed before calling a build a production operating-system release.

## No-budget development strategy

Protea OS should continue using free/open-source development and testing wherever possible:

- Linux as the PC development base.
- QEMU before physical installation.
- Buildroot for controlled PC images.
- Android emulator/Cuttlefish before physical phone hardware.
- Existing Linux/Android graphics and driver stacks instead of writing a new kernel or compositor.
- Existing open-source system components where they reduce maintenance without changing the Protea design.
- Real low-spec hardware only when hardware validation becomes necessary.

## Definition of “done”

Protea OS should only be called a completed release after a release candidate can:

1. Boot from installation media or a supported disk image.
2. Start the Protea session automatically.
3. Persist identity and settings across reboot.
4. Launch applications.
5. Switch between the shell's supported modes and apply documented system policies.
6. Handle networking, audio, display, storage and power correctly on supported hardware.
7. Update and recover safely.
8. Protect local user data and privileged operations.
9. Run the supported phone build on a real device.
10. Pass automated tests plus documented QEMU and physical-hardware validation.

Until then, the repository is a working development foundation toward the full Protea OS.
