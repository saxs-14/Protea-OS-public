# Protea Tests

## Runnable now

| Script | What it checks | Runs in CI |
|---|---|---|
| `run-core-checks.sh` | Everything `core.yml` checks: formatting, unit tests, Clippy, then the state checks below | — (wraps the CI steps for local use) |
| `state-cli-checks.sh` | The saved-state file end to end through `protea-core-cli`: new file created, v1 migrated to v2 without data loss, unknown mode falls back to Desktop, unreadable file kept as `.unreadable` | `core.yml` |

Both need `cargo` and a Bash shell (Linux, WSL or Git Bash). Unit tests live next to the code (`#[cfg(test)]` modules in `core/`). The PC image boot test is `build/qemu/test-interactive.py`, run by `pc-image.yml`. The full plan is in `TEST-PLAN.md`.

## Test categories

Tests are divided into:

- core unit tests
- service integration tests
- shell tests
- build/image tests
- hardware validation

Hardware results should record:

- machine model
- CPU
- RAM
- storage
- graphics
- Linux/kernel version
- boot time
- idle memory
- idle CPU
- failures
- recovery behavior

This information will form the Protea hardware compatibility matrix.
