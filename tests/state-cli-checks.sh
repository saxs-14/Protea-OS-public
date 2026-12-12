#!/usr/bin/env bash
# End-to-end checks of the saved-state file through protea-core-cli:
#   1. a missing file is created and a mode change persists
#   2. a v1 file is read and rewritten as v2 on the next save
#   3. an unknown mode falls back to Desktop
#   4. an unreadable file is kept as <file>.unreadable, never overwritten
# Run from anywhere; needs cargo. Used by CI (core.yml) and run-core-checks.sh.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT/core"
cargo build -q -p protea-core-cli
CLI="$ROOT/core/target/debug/protea-core"   # [[bin]] name of protea-core-cli
[ -x "$CLI" ] || CLI="$CLI.exe"
[ -x "$CLI" ] || { echo "FAIL: CLI binary not found at $CLI" >&2; exit 1; }

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }
cli() { PROTEA_STATE_FILE="$STATE" "$CLI" "$@" | tr -d '\r'; }
mode_of() { cli status | grep '^mode:'; }

V1='format=1
device_class=Pc
hardware_tier=Minimum
memory_mb=2048
storage_mb=32000
has_gpu=false
has_battery=true
mode=MODE
identity=user-1|Protea User
setting=theme|coral
permission=Network'

# 1. Missing file -> created; mode change persists.
STATE="$TMP/new.state"
[ "$(mode_of)" = "mode: Desktop" ] || fail "new state should start in Desktop"
cli gaming >/dev/null
[ "$(mode_of)" = "mode: Gaming" ] || fail "mode change did not persist"
grep -qx 'format=2' "$STATE" || fail "new file should be format 2"
echo "ok  missing file is created; mode persists"

# 2. v1 file is read, then rewritten as v2 on save.
STATE="$TMP/v1.state"
printf '%s\n' "${V1/MODE/Office}" > "$STATE"
[ "$(mode_of)" = "mode: Office" ] || fail "v1 Office not read"
grep -qx 'format=1' "$STATE" || fail "reading alone must not rewrite the file"
cli dev >/dev/null
grep -qx 'format=2' "$STATE" || fail "save should rewrite v1 as v2"
grep -qx 'setting=theme|coral' "$STATE" || fail "settings lost in migration"
[ "$(cli status | grep '^identity:')" = "identity: Protea User" ] || fail "identity lost in migration"
echo "ok  v1 file migrates to v2 without losing data"

# 3. Unknown mode falls back to Desktop.
STATE="$TMP/unknown.state"
printf '%s\n' "${V1/MODE/Cinema}" | sed 's/^format=1$/format=2/' > "$STATE"
[ "$(mode_of)" = "mode: Desktop" ] || fail "unknown mode should fall back to Desktop"
echo "ok  unknown mode falls back to Desktop"

# 4. Unreadable file is preserved, not overwritten.
STATE="$TMP/future.state"
printf '%s\n' "${V1/MODE/Desktop}" | sed 's/^format=1$/format=9/' > "$STATE"
cp "$STATE" "$TMP/original"
cli status >/dev/null 2>"$TMP/stderr"
[ -f "$STATE.unreadable" ] || fail "unreadable file was not kept"
cmp -s "$STATE.unreadable" "$TMP/original" || fail "kept file differs from original"
grep -q 'could not be read' "$TMP/stderr" || fail "no warning printed"
echo "ok  unreadable file kept as .unreadable"

echo "State CLI checks passed."
