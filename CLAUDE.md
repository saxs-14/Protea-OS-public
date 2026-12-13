# Protea OS — agent notes

Cross-device OS. Rust cargo workspaces (`core/` protea-core + protea-core-cli + protea-auth + protea-broker + protea-moded; `pc/` GTK4 shell), Android launcher (Gradle, API 36), Buildroot PC image. No Node.js — do not introduce JS tooling.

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
core.yml (fmt --check, test, clippy, CLI smoke) · pc.yml (fmt --check, check, clippy, test) · phone.yml (assembleDebug) · pc-image.yml (Buildroot image + QEMU boot expecting `PROTEA_BOOT_OK`).
CI fails on formatting drift and on any Clippy warning — run `cargo fmt --all` before committing.

## Security
- `docs/THREAT-MODEL.md` lists threats by component; update it when anything gains a privilege, file, socket or listener.
- `protea-core` stays std-only. Crates with external dependencies (e.g. `protea-auth` → `argon2`) live in their own workspace member.
- The PC image builds Rust with Buildroot 2025.02's Rust 1.82: every dependency must support it (no edition 2024). Update lockfiles with `CARGO_RESOLVER_INCOMPATIBLE_RUST_VERSIONS=fallback cargo update ...`; core.yml and pc.yml check with `cargo +1.82`.
- `protea-broker` runs as root: keep it std-only and its request list minimal. New privileged actions go there, never into the shell.
- `protea-authd` (binary in `protea-auth`) runs as root and owns the sign-in credential; the shell only uses `protea_auth::service::Credentials`, never the file directly.
- `protea-moded` runs as root and owns the current mode: the shell switches modes only through it (`protea_moded::send`). Mode files hold values, never commands; new mode settings must be validated in `protea_core::modes` and applied with a snapshot and roll-back in the engine.
- User-facing shell text goes through `tr()` with an entry in `pc/protea-shell/po/*.po` (see its README).

## Status and licence
- `docs/IMPLEMENTATION-STATUS.md` is the single source of truth for status; update it with each feature.
- Proprietary, all rights reserved (`LICENSE`). Do not add open-source licence headers.

## Local environment
Rust (rustup, with rustfmt and clippy) is installed on the Windows dev PC. The MSVC linker is not, so build and test the core workspace with the self-contained GNU toolchain: `cargo +stable-x86_64-pc-windows-gnu test --workspace` (and `clippy`) from `core/`. Unix-only code (sockets, daemons) is tested in CI. PC image/GTK builds need Linux.
