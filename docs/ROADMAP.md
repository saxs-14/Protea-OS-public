# Protea OS Engineering Roadmap

This roadmap describes the path from an empty repository to a real operating system. It is intentionally staged so the project can be developed with free tools and limited hardware.

Checkboxes here track scope; [IMPLEMENTATION-STATUS.md](IMPLEMENTATION-STATUS.md) holds the detailed, current status and evidence.

## Phase 0 — Repository foundation

- [x] Establish repository structure and engineering principles
- [x] Define shared architecture
- [ ] Add approved production logo assets
- [x] Add project-wide license (proprietary, all rights reserved — see `LICENSE`)
- [x] Establish CI (core, PC shell, phone, PC image; formatting and Clippy enforced on core and PC shell)
- [x] Versioned state format with migration (v2 reads v1 files; unknown modes fall back to Desktop)
- [ ] Split the PC shell into modules
- [ ] Runnable test scripts in `tests/`
- [ ] Establish issue/milestone tracking

## Phase 1 — Shared core

- [x] Define stable identity model
- [x] Define settings model
- [x] Define permission model
- [x] Define device profile
- [x] Implement local persistence
- [x] Add unit/integration tests
- [x] Define versioned core API
- [x] Document compatibility rules

## Phase 2 — Real PC shell

- [x] Linux session bootstrap
- [x] Desktop shell process
- [x] Taskbar
- [x] Application/start surface
- [x] Window/application launching
- [x] Protea settings surface
- [x] Shared-core integration
- [ ] Basic accessibility
- [x] Keyboard and mouse navigation

## Phase 3 — Real operating modes

The shell has four modes: Desktop (default), Office, Gaming and Dev. Each maps to a `ModePolicy` in the core.

### Gaming

- [x] Mode state
- [x] Notification policy (routine confirmations suppressed; only critical notifications pop up)
- [x] Background-work policy (taskbar clock throttled to 30 s)
- [x] Performance profile integration where supported (best effort via `powerprofilesctl`)
- [ ] Safe rollback when a performance change fails

### Office

- [x] Mode state
- [x] Quiet/battery policy
- [x] Productivity shortcuts (Documents and Spreadsheet on the desktop)
- [x] Notification policy

Mode changes must remain safe and reversible.

## Phase 4 — Bootable Protea PC system

- [x] Reproducible Linux image
- [x] Bootloader
- [x] Kernel configuration
- [x] Filesystem
- [x] Display stack
- [ ] Input stack
- [x] Protea session auto-start
- [ ] Recovery environment
- [ ] Installation documentation

Current status: The Buildroot image path and automated QEMU boot checks are verified by the successful 2026-11-01 GitHub Actions run. Interactive desktop use, input behavior, installation, recovery, and physical hardware remain unverified.

## Phase 5 — Low-end hardware validation

At minimum, test on:

- older dual-core PC/laptop
- 2–4 GB RAM machine
- SSD and HDD where available
- integrated graphics
- common USB keyboard/mouse
- wired and Wi-Fi networking where available

Record boot time, idle memory, CPU usage, storage usage, failures and recovery behavior.

## Phase 6 — Phone foundation

- [ ] Select supported AOSP release
- [ ] Establish reproducible AOSP environment
- [ ] Select an affordable/openly documented test device
- [ ] Build unmodified AOSP first
- [ ] Boot stock AOSP build on supported hardware
- [ ] Add Protea launcher
- [ ] Add Protea shared-core integration
- [ ] Add Protea settings integration
- [ ] Validate update and recovery behavior

## Phase 7 — Cross-device identity and sync

- [ ] Device pairing
- [ ] Secure authentication
- [ ] Encrypted synchronization
- [ ] Conflict handling
- [ ] Offline-first behavior
- [ ] Data export/import
- [ ] Account recovery

## Phase 8 — Additional device classes

Only after PC and phone are reliable:

- watch
- TV
- other constrained devices

## Phase 9 — Production engineering

- [ ] Signed release artifacts
- [ ] Reproducible builds where practical
- [ ] Security review
- [ ] Update infrastructure
- [ ] Hardware compatibility matrix
- [ ] Installer/recovery tooling
- [ ] Documentation
- [ ] Public release process

## Budget rule

No stage should assume paid infrastructure.

Prefer:

- Linux
- Git
- GitHub Free
- GitHub Actions within available free limits
- Buildroot
- AOSP
- Rust/C/C++/Python where justified
- local test hardware
- free documentation and open standards

If a later stage requires paid hardware or hosting, document the requirement before spending money.
