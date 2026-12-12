#!/usr/bin/env bash
# Runs the same checks as .github/workflows/core.yml, locally.
# Usage: tests/run-core-checks.sh        (from anywhere in the repo)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT/core"

echo "== cargo fmt --check"
cargo fmt --all -- --check

echo "== cargo test"
cargo test --workspace

echo "== cargo clippy"
cargo clippy --workspace --all-targets -- -D warnings

echo "== state CLI checks"
"$ROOT/tests/state-cli-checks.sh"

echo "All core checks passed."
