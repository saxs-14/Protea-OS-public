#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUILD_DIR="${ROOT}/output/pc"
IMAGES="${BUILD_DIR}/images"

fail() { echo "VALIDATION FAILED: $*" >&2; exit 1; }
ok() { echo "VALIDATION OK: $*"; }

for f in "${IMAGES}/bzImage" "${IMAGES}/rootfs.ext2" "${IMAGES}/rootfs.iso9660"; do
  [[ -s "$f" ]] || fail "missing or empty $f"
done
ok "all expected boot artifacts exist"

command -v file >/dev/null || fail "file command is required"
file "${IMAGES}/bzImage" | grep -Eq 'Linux kernel|boot executable' || fail "bzImage is not recognised as a kernel image"
file "${IMAGES}/rootfs.ext2" | grep -qi 'filesystem' || fail "rootfs.ext2 is not recognised as a filesystem"
file "${IMAGES}/rootfs.iso9660" | grep -qi 'ISO 9660' || fail "rootfs.iso9660 is not recognised as an ISO image"
ok "image formats are recognised"

if command -v debugfs >/dev/null; then
  for path in /usr/bin/protea-core /usr/bin/protea-desktop /etc/init.d/S99protea \
    /usr/bin/protea-broker /etc/init.d/S50protea-broker \
    /usr/bin/protea-authd /etc/init.d/S45protea-authd \
    /usr/bin/protea-moded /etc/init.d/S48protea-moded \
    /usr/share/protea/modes/desktop.toml /usr/share/protea/modes/gaming.toml \
    /usr/bin/protea-update /etc/init.d/S95protea-confirm /etc/rauc/system.conf \
    /usr/sbin/protea-install /usr/share/protea/install/grub.cfg /boot/bzImage \
    /usr/sbin/nft /etc/nftables.conf /etc/init.d/S35protea-firewall \
    /usr/bin/foot /usr/bin/cog /usr/bin/cogctl /usr/share/protea/browser-home.html; do
    debugfs -R "stat $path" "${IMAGES}/rootfs.ext2" 2>/dev/null | grep -q 'Inode:' || fail "rootfs.ext2 does not contain $path"
  done
  debugfs -R "cat /etc/passwd" "${IMAGES}/rootfs.ext2" 2>/dev/null | grep -q '^protea:' || fail "rootfs.ext2 does not contain the unprivileged protea account"
  debugfs -R "cat /etc/init.d/S99protea" "${IMAGES}/rootfs.ext2" 2>/dev/null | grep -q 'su -s /bin/sh protea' || fail "graphical session is not configured to drop privileges"
  # Every account must have a locked password field: no empty passwords,
  # so nobody can log in at a console as root or protea.
  shadow=$(debugfs -R "cat /etc/shadow" "${IMAGES}/rootfs.ext2" 2>/dev/null)
  [ -n "$shadow" ] || fail "rootfs.ext2 has no readable /etc/shadow"
  empty=$(printf "%s\n" "$shadow" | awk -F: '$2 == ""' | cut -d: -f1 | tr "\n" " ")
  [ -z "$empty" ] || fail "accounts with an empty password: $empty"
  root_pw=$(printf "%s\n" "$shadow" | awk -F: '$1 == "root" {print $2}')
  case "$root_pw" in
    "*"* | "!"*) ;;
    *) fail "root password is not locked" ;;
  esac
  # Tools protea-install and the A/B updates need; their install directory
  # differs between packages, so look in each.
  for tool in sfdisk mkfs.ext4 grub-install grub-editenv rauc; do
    found=no
    for dir in /sbin /usr/sbin /bin /usr/bin; do
      if debugfs -R "stat $dir/$tool" "${IMAGES}/rootfs.ext2" 2>/dev/null | grep -q "Inode:"; then
        found=yes
        break
      fi
    done
    [ "$found" = yes ] || fail "rootfs.ext2 does not contain $tool (needed by protea-install and updates)"
  done
  ok "core, desktop, boot init and unprivileged session configuration are present in rootfs"
  ok "root login is locked and no account has an empty password"
else
  echo "VALIDATION WARNING: debugfs unavailable; rootfs file-presence validation skipped"
fi

grep -q 'BR2_PACKAGE_PROTEA_CORE_CLI=y' "${BUILD_DIR}/.config" || fail "core package is not enabled"
grep -q 'BR2_PACKAGE_PROTEA_DESKTOP=y' "${BUILD_DIR}/.config" || fail "desktop package is not enabled"
grep -q 'BR2_TOOLCHAIN_EXTERNAL=y' "${BUILD_DIR}/.config" || fail "external toolchain is not enabled"
grep -q 'BR2_TOOLCHAIN_EXTERNAL_BOOTLIN=y' "${BUILD_DIR}/.config" || fail "Bootlin toolchain provider is not enabled"
grep -q 'BR2_TOOLCHAIN_EXTERNAL_BOOTLIN_X86_64_GLIBC_STABLE=y' "${BUILD_DIR}/.config" || fail "pinned x86_64 glibc toolchain profile is not enabled"
grep -q 'BR2_TARGET_ROOTFS_ISO9660=y' "${BUILD_DIR}/.config" || fail "ISO output is not enabled"
grep -q 'BR2_PACKAGE_FOOT=y' "${BUILD_DIR}/.config" || fail "terminal (foot) is not enabled - a dependency was likely unmet"
grep -q 'BR2_PACKAGE_WPEWEBKIT=y' "${BUILD_DIR}/.config" || fail "browser engine (wpewebkit) is not enabled - a dependency was likely unmet"
grep -q 'BR2_PACKAGE_COG=y' "${BUILD_DIR}/.config" || fail "browser (cog) is not enabled - a dependency was likely unmet"
ok "Buildroot configuration contains required Protea targets"

echo "Protea PC artifact validation passed."
