# Protea OS — agent notes

Cross-device OS. Rust cargo workspaces (`core/` protea-core + protea-core-cli + protea-auth + protea-broker + protea-moded + protea-store (SQLite) + protea-update (A/B updates) + protea-sync (CRDT + Noise) + protea-iot (MQTT); `pc/` GTK4 shell), Android launcher (Gradle, API 36), Buildroot PC image. No Node.js — do not introduce JS tooling.

## Layout
- `core/` shared Rust contracts/services · `pc/` GTK4 shell · `phone/launcher` Android launcher (+ AOSP docs)
- `build/` Buildroot scripts, QEMU, validation · `docs/` · `tests/` (test plan only) · `tv/`, `watch/` placeholders

## Commands
- Core: from `core/` — `cargo fmt --all`, `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`
- CLI smoke: `PROTEA_STATE_FILE=<file> cargo run -q -p protea-core-cli -- status` (from `core/`)
- PC shell: from `pc/` — `cargo check --workspace` (needs GTK4 dev libs; Linux/CI)
- Phone: from `phone/launcher` — `gradle assembleDebug` (JDK 17, Gradle 8.11.1)
- PC image: `./build/build-pc.sh` then `./build/validate-pc-image.sh` (Linux only, long)

## CI (`.github/workflows/`)
core.yml (fmt --check, test, clippy, CLI smoke, cargo deny audit) · pc.yml (fmt --check, check, clippy, test, cargo deny audit) · phone.yml (assembleDebug) · pc-image.yml (Buildroot image + QEMU boot expecting `PROTEA_BOOT_OK`).
CI fails on formatting drift and on any Clippy warning — run `cargo fmt --all` before committing.

## Security
- `docs/THREAT-MODEL.md` lists threats by component; update it when anything gains a privilege, file, socket or listener.
- `protea-core` stays std-only. Crates with external dependencies (e.g. `protea-auth` → `argon2`) live in their own workspace member.
- The PC image builds Rust with Buildroot 2025.02's Rust 1.82: every dependency must support it (no edition 2024). Update lockfiles with `CARGO_RESOLVER_INCOMPATIBLE_RUST_VERSIONS=fallback cargo update ...`; core.yml and pc.yml check with `cargo +1.82`.
- `protea-broker` runs as root: keep it std-only and its request list minimal. New privileged actions go there, never into the shell.
- `protea-authd` (binary in `protea-auth`) runs as root and owns the sign-in credential; the shell only uses `protea_auth::service::Credentials`, never the file directly.
- `protea-moded` runs as root and owns the current mode: the shell switches modes only through it (`protea_moded::send`). Mode files hold values, never commands; new mode settings must be validated in `protea_core::modes` and applied with a snapshot and roll-back in the engine.
- User-facing shell text goes through `tr()` with an entry in `pc/protea-shell/po/*.po` (see its README).
- `cargo deny` (policies `core/deny.toml`, `pc/deny.toml`) blocks RustSec advisories and copyleft licences (the product is proprietary). An ignored advisory needs a written reason in deny.toml and a mitigation.
- Updates fail closed: the feed needs the release key's Ed25519 signature, and the A/B rules in `protea_update::slots` must stay in step with `build/pc-overlay/usr/share/protea/install/grub.cfg`. Never commit a secret key (`*.secret` is ignored).

## Status and licence
- `docs/IMPLEMENTATION-STATUS.md` is the single source of truth for status; update it with each feature.
- Proprietary, all rights reserved (`LICENSE`). Do not add open-source licence headers.

## Local environment
Rust (rustup, with rustfmt and clippy) is installed on the Windows dev PC, plus the `1.82-x86_64-pc-windows-gnu` toolchain (the image's compiler) and `cargo-deny`. The MSVC linker is not, so use the GNU toolchains from `core/`: `cargo +1.82-x86_64-pc-windows-gnu test --workspace`, `cargo +stable-x86_64-pc-windows-gnu clippy --workspace --all-targets -- -D warnings`, `cargo deny check`. `protea-store` compiles SQLite, so put WinLibs GCC on PATH first: `export PATH="$LOCALAPPDATA/Microsoft/WinGet/Packages/BrechtSanders.WinLibs.POSIX.UCRT_Microsoft.Winget.Source_8wekyb3d8bbwe/mingw64/bin:$PATH"`. Unix-only code (sockets, daemons, file-permission checks) is tested in CI. PC image/GTK builds need Linux.
