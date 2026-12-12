<p align="center"><img src=".github/assets/banner.svg" width="100%" alt="Protea OS banner"/></p>

# Protea OS

Protea OS is a long-term cross-device operating system project.

The goal is a real operating system and software platform that provides a consistent Protea identity, settings, permissions, and adaptive user experience across PC/laptop, phone, watch, and TV form factors.

This repository is being built as a real engineering project, not a visual mockup. The project will use proven open-source foundations rather than attempting to replace every kernel, driver, bootloader, and hardware stack from scratch.

## Current engineering direction

- **PC/laptop:** Linux foundation + Protea desktop shell
- **Phone:** AOSP foundation + Protea phone shell
- **Future watch:** Zephyr or another suitable low-power foundation
- **Future TV:** Android TV/Linux foundation
- **Shared layer:** Protea identity, settings, permissions, device profile, synchronization

## First real hardware target

The first complete hardware path is the PC/laptop platform.

We will first make the Protea software run reliably on ordinary Linux hardware, then turn that software into a bootable Protea Linux system. Android/AOSP work follows once the shared contracts are stable.

## Design principles

1. Free and open-source tools first.
2. No paid cloud service is required for the core system.
3. Low-end hardware is a first-class requirement.
4. Dependencies must have a clear reason to exist.
5. Security and privacy are designed in from the beginning.
6. Shared contracts must remain stable across device shells.
7. Every major component must be testable independently.
8. No claim of "complete OS" is made until it actually boots, installs, runs, updates, and survives real hardware testing.

## Repository structure

```text
Protea-OS/
├── core/                 # Shared Protea system contracts and services
├── pc/                   # PC/laptop shell and integration
├── phone/                # AOSP integration and phone shell
├── build/                # Reproducible system-image/build definitions
├── assets/               # Wallpapers and visual assets (see assets/wallpapers/CREDITS.md)
├── docs/                 # Architecture, requirements and engineering records
├── tests/                # Test plan and runnable test scripts
├── tools/                # Developer utilities
├── tv/, watch/           # Placeholders for later device classes
```

## Project status

**Working PC prototype, verified in QEMU only.** The Buildroot PC image boots in CI to a GTK4 desktop with sign-in, a taskbar, notifications, four modes (Desktop, Office, Gaming, Dev) and bundled apps: Settings, Notes, Calculator, Documents, Spreadsheet, Files, Calendar, Photos, PDF Viewer, Mmino music, Dev Tools, a terminal and a browser. The phone launcher builds but has not run on a device; watch and TV are not started.

It is not yet an installable or secure OS: there are no updates, recovery, real login security or app sandboxing.

[docs/IMPLEMENTATION-STATUS.md](docs/IMPLEMENTATION-STATUS.md) is the single source of truth for what works, what is unverified and what is missing. Other status documents in `docs/` are historical records.

## Licensing

Proprietary — all rights reserved. See [LICENSE](LICENSE). Third-party material (wallpaper photographs, and open-source components such as the Linux kernel, BusyBox, GTK and Weston built into the image) keeps its own licence.
