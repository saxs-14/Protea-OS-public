#!/usr/bin/env bash
# Prepares a Protea PC release from a finished image build.
#
#   tools/release.sh <version> <bundle-url> <secret-key-file>
#
# Writes into release/<version>/:
#   SHA256SUMS            checksums of every published file
#   sbom-core.json        dependency list (cargo metadata) for core/
#   sbom-pc.json          dependency list for pc/
#   feed.txt, feed.sig    the update feed and its Ed25519 signature
# The secret key never leaves the release machine; the matching public key
# is build/pc-overlay/usr/share/protea/release-key.pub.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${1:?version, e.g. 0.3.0}"
BUNDLE_URL="${2:?https URL the .raucb bundle will be served from}"
SECRET="${3:?file holding the 64-hex-digit Ed25519 secret key}"
IMAGES="${ROOT}/output/pc/images"
OUT="${ROOT}/release/${VERSION}"
BUNDLE="${IMAGES}/protea-pc-${VERSION}.raucb"

case "$BUNDLE_URL" in https://*) ;; *) echo "bundle URL must be https" >&2; exit 1 ;; esac
[ -f "$BUNDLE" ] || { echo "missing $BUNDLE (build the RAUC bundle first)" >&2; exit 1; }
mkdir -p "$OUT"

for workspace in core pc; do
  (cd "${ROOT}/${workspace}" && cargo metadata --format-version 1 --locked) \
    | jq '{workspace: "'"$workspace"'", packages: [.packages[] | {name, version, license, source}]}' \
    > "${OUT}/sbom-${workspace}.json"
done

cp "${IMAGES}/rootfs.iso9660" "${OUT}/protea-pc-${VERSION}.iso"
cp "$BUNDLE" "$OUT/"

NOW=$(date +%s)
cat > "${OUT}/feed.txt" <<FEED
version = ${VERSION}
compatible = protea-pc-x86_64
bundle = ${BUNDLE_URL}
sha256 = $(sha256sum "$BUNDLE" | cut -d' ' -f1)
size = $(stat -c %s "$BUNDLE")
issued = ${NOW}
expires = $((NOW + 30 * 24 * 60 * 60))
FEED
(cd "${ROOT}/core" && cargo run -q --release -p protea-update -- sign-feed "${OUT}/feed.txt" "$SECRET") > "${OUT}/feed.sig"

(cd "$OUT" && sha256sum -- *.iso *.raucb feed.txt feed.sig sbom-*.json > SHA256SUMS)
echo "Release ${VERSION} prepared in ${OUT}"
