#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUILD_DIR="${ROOT}/output/pc"
BUILDROOT="$("${ROOT}/build/fetch-buildroot.sh")"

mkdir -p "${BUILD_DIR}"
# PROTEA_BUILD_RESUME=1 continues an interrupted build in place (CI's
# second pass); otherwise always start from a clean tree.
if [ "${PROTEA_BUILD_RESUME:-0}" != "1" ]; then
  rm -rf "${BUILD_DIR}/build" "${BUILD_DIR}/host" "${BUILD_DIR}/target"
fi
"${ROOT}/build/prepare-pc-overlay.sh"

# Pre-vendor Cargo dependencies for offline Buildroot package builds
if command -v cargo >/dev/null 2>&1; then
  echo "Vendoring Cargo dependencies for protea-desktop..."
  (
    cd "${ROOT}/pc"
    mkdir -p .cargo protea-shell/.cargo
    cp -f Cargo.lock protea-shell/Cargo.lock 2>/dev/null || true
    cargo vendor vendor > .cargo/config.toml
    cat > protea-shell/.cargo/config.toml <<'EOF'
[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "../vendor"
EOF
  )

  # The core workspace needs vendoring too since protea-auth (argon2)
  # joined it: Buildroot builds protea-broker and protea-core-cli with
  # --offline, and cargo resolves the whole workspace.
  echo "Vendoring Cargo dependencies for the core workspace..."
  (
    cd "${ROOT}/core"
    mkdir -p .cargo
    cargo vendor vendor > .cargo/config.toml
  )
fi

make -C "${BUILDROOT}" BR2_EXTERNAL="${ROOT}/build/br2-external" O="${BUILD_DIR}" BR2_DL_DIR="${ROOT}/.cache/dl" qemu_x86_64_defconfig

REQUESTED_CONFIG=()
append_config() {
  local key="$1"
  local value="$2"
  # Remove any existing assignment or "is not set" line for this symbol so a
  # stale/conflicting entry from the base defconfig can never shadow the
  # value we are requesting here.
  sed -i -E "/^${key}=|^# ${key} is not set\$/d" "${BUILD_DIR}/.config"
  echo "${key}=${value}" >> "${BUILD_DIR}/.config"
  REQUESTED_CONFIG+=("${key}=${value}")
}

append_config "BR2_TOOLCHAIN_EXTERNAL" "y"
append_config "BR2_TOOLCHAIN_EXTERNAL_BOOTLIN" "y"
append_config "BR2_TOOLCHAIN_EXTERNAL_BOOTLIN_X86_64_GLIBC_STABLE" "y"
append_config "BR2_ROOTFS_DEVICE_CREATION_DYNAMIC_EUDEV" "y"
append_config "BR2_PACKAGE_PROTEA_CORE_CLI" "y"
append_config "BR2_PACKAGE_PROTEA_DESKTOP" "y"
append_config "BR2_PACKAGE_PROTEA_BROKER" "y"
append_config "BR2_PACKAGE_PROTEA_AUTHD" "y"
append_config "BR2_PACKAGE_PROTEA_MODED" "y"
append_config "BR2_PACKAGE_PROTEA_UPDATE" "y"
# A/B updates and the disk installer (build/PC-UPDATES.md): RAUC writes
# update bundles into the idle system slot; sfdisk, mkfs.ext4 and
# grub-editenv are what protea-install and the boot counter use.
append_config "BR2_PACKAGE_RAUC" "y"
append_config "BR2_PACKAGE_UTIL_LINUX" "y"
# "basic set": fdisk, sfdisk, mkfs, lsblk, blkid and friends.
append_config "BR2_PACKAGE_UTIL_LINUX_BINARIES" "y"
append_config "BR2_PACKAGE_E2FSPROGS" "y"
# grub-install and grub-editenv on the target (boot/grub2/Config.in).
append_config "BR2_TARGET_GRUB2_INSTALL_TOOLS" "y"
# protea-install copies the running system to disk, kernel included.
append_config "BR2_LINUX_KERNEL_INSTALL_TARGET" "y"
# nft, the firewall tool (rules: build/pc-overlay/etc/nftables.conf).
append_config "BR2_PACKAGE_NFTABLES" "y"
append_config "BR2_PACKAGE_LIBGTK4" "y"
append_config "BR2_PACKAGE_LIBGTK4_WAYLAND" "y"
append_config "BR2_PACKAGE_WESTON" "y"
append_config "BR2_PACKAGE_WESTON_DEFAULT_DRM" "y"
append_config "BR2_PACKAGE_WESTON_SIMPLE_CLIENTS" "y"
# CORRECTION: an earlier version of this comment claimed
# BR2_PACKAGE_MESA3D_GALLIUM_DRIVER_SWRAST does not exist and tried
# BR2_PACKAGE_MESA3D_GALLIUM_DRIVER_LLVMPIPE instead - that was checked
# against buildroot/buildroot's bleeding-edge "master" branch, not the
# actual pinned release this build uses (see build/fetch-buildroot.sh:
# VERSION="2025.02.18"). Re-verified directly against the real
# buildroot/buildroot tag 2025.02.18 package/mesa3d/Config.in: SWRAST
# does exist there and correctly selects BR2_PACKAGE_MESA3D_GALLIUM_
# DRIVER; LLVMPIPE does not exist at all in this release (only in a
# later one), so that line was itself exactly the kind of silently-
# dropped-by-olddefconfig no-op it was trying to fix - and worse, since
# it left NO Gallium driver selected at all, which is what actually
# broke the build this time (protea-desktop/libgtk4 never got built:
# BR2_PACKAGE_LIBGTK4 depends on BR2_PACKAGE_HAS_LIBEGL, which Mesa only
# provides once a real Gallium driver is selected).
#
# What's still correct and kept: BR2_PACKAGE_MESA3D_OPENGL_ES (verified
# present in 2025.02.18 too) and an explicit BR2_PACKAGE_WAYLAND, since
# Weston's own gl-renderer is only compiled in when Mesa provides
# EGL+GBM+GLES together (weston.mk) - without gl-renderer, Weston's
# drm-backend silently falls back to pixman, which has no dma-buf/GL
# buffer-sharing support at all, so even a working GL client would have
# had nothing to hand buffers to. weston.ini and the weston launch line
# below now force renderer=gl explicitly for the same reason: so any
# future failure here is a loud, diagnosable Weston error instead of a
# silent fallback that looks fine but breaks every GL client.
append_config "BR2_PACKAGE_MESA3D" "y"
append_config "BR2_PACKAGE_MESA3D_GALLIUM_DRIVER_SWRAST" "y"
append_config "BR2_PACKAGE_MESA3D_OPENGL_EGL" "y"
append_config "BR2_PACKAGE_MESA3D_OPENGL_ES" "y"
append_config "BR2_PACKAGE_MESA3D_GBM" "y"
append_config "BR2_PACKAGE_WAYLAND" "y"
append_config "BR2_PACKAGE_CAIRO_PNG" "y"
append_config "BR2_PACKAGE_CAIRO_ZLIB" "y"
# GTK4's CSS "background-image: url(...)" (used for the desktop wallpaper)
# decodes images via gdk-pixbuf, whose JPEG/PNG loaders are each gated
# behind a separate codec package (confirmed in gdk-pixbuf.mk: jpeg support
# is "-Djpeg=enabled" only if BR2_PACKAGE_JPEG=y, same for libpng). Neither
# was enabled, even though most bundled wallpapers are .jpg - a failed/
# garbage image decode in that path is a strong candidate for the "too big"
# Cairo surface crash protea-desktop has been hitting on first paint.
append_config "BR2_PACKAGE_GDK_PIXBUF" "y"
append_config "BR2_PACKAGE_JPEG" "y"
append_config "BR2_PACKAGE_LIBPNG" "y"
# ROOT CAUSE of the protea-desktop segfault, finally resolved via a CI
# diagnostic step that disassembled the real built libcairo.so.2.11804.4
# directly (nm against three independent copies - host sysroot, the
# per-package build dir, and the stripped target copy's dynamic symbol
# table - all agreed): the crash is inside cairo_scaled_font_get_font_
# options(), called by Pango/PangoCairo when laying out TEXT. This image
# had zero font packages at all - no BR2_PACKAGE_DEJAVU, no explicit
# fontconfig - so Pango had no real font to shape text with. That
# explains every observation this session: content-independent (every
# version of the desktop shows some text label), timing-consistent
# (Pango lazily resolves/queries fonts on the first real text layout
# pass, not at window-present time), and unaffected by every renderer/
# wallpaper/decoration change tried, because none of those touch font
# loading at all.
append_config "BR2_PACKAGE_DEJAVU" "y"
append_config "BR2_PACKAGE_FONTCONFIG" "y"
# Mmino's audio stack. Verified against the real buildroot/buildroot tag
# 2025.02.18 package/gstreamer1/*/Config.in (not "master" - see the
# Mesa SWRAST/LLVMPIPE comment above for why that distinction matters
# here too). The BASE/GOOD/BAD menuconfig symbols must each be enabled
# before any of their own sub-options take effect - they gate their
# children behind "if BR2_PACKAGE_GST1_PLUGINS_<SET>" blocks, so a
# sub-option set without its parent is silently dropped by
# olddefconfig. PLUGIN_ALSA is explicitly NOT the default (unlike
# AUDIOCONVERT/PLAYBACK/AUDIORESAMPLE/VOLUME/TYPEFIND, which default y
# once BASE is on) even though its own help text calls it "mandatory
# for audio playback" - it is the actual ALSA output sink, and also
# selects BR2_PACKAGE_ALSA_LIB + _MIXER/_PCM/_SEQ on its own, so no
# separate alsa-lib line is needed here.
append_config "BR2_PACKAGE_GSTREAMER1" "y"
append_config "BR2_PACKAGE_GST1_PLUGINS_BASE" "y"
append_config "BR2_PACKAGE_GST1_PLUGINS_BASE_PLUGIN_ALSA" "y"
append_config "BR2_PACKAGE_GST1_PLUGINS_BASE_PLUGIN_OGG" "y"
append_config "BR2_PACKAGE_GST1_PLUGINS_BASE_PLUGIN_VORBIS" "y"
append_config "BR2_PACKAGE_GST1_PLUGINS_BASE_PLUGIN_OPUS" "y"
append_config "BR2_PACKAGE_GST1_PLUGINS_GOOD" "y"
append_config "BR2_PACKAGE_GST1_PLUGINS_GOOD_PLUGIN_MPG123" "y"
append_config "BR2_PACKAGE_GST1_PLUGINS_GOOD_PLUGIN_FLAC" "y"
append_config "BR2_PACKAGE_GST1_PLUGINS_BAD" "y"
append_config "BR2_PACKAGE_GST1_PLUGINS_BAD_PLUGIN_FAAD" "y"
# PDF Viewer. Verified against the real buildroot/buildroot tag
# 2025.02.18 package/poppler/Config.in and poppler.mk (not "master").
# poppler.mk enables its own GLib bindings automatically whenever
# BR2_PACKAGE_LIBGLIB2=y (already on via GTK4/GStreamer) - there is no
# separate "glib" sub-option to set here, unlike the GStreamer plugin
# sets above. POPPLER_UTILS is the part actually used: the Rust side
# shells out to pdftoppm to rasterise a page to PNG and displays it the
# same way Photos already does, rather than binding libpoppler-glib
# directly from Rust - poppler-rs is a far less-proven dependency in
# this codebase than gstreamer-rs already is, so this sidesteps that
# risk entirely. POPPLER itself depends on BR2_INSTALL_LIBSTDCPP (C++)
# and gcc >= 7, neither explicitly set anywhere in this file before now
# - if either is unmet on this external toolchain, olddefconfig will
# silently drop BR2_PACKAGE_POPPLER along with everything below it.
append_config "BR2_PACKAGE_POPPLER" "y"
append_config "BR2_PACKAGE_POPPLER_UTILS" "y"
# Notification daemon. protea-desktop owns org.freedesktop.Notifications
# on a session bus so other apps can post notifications. Verified against
# the real buildroot/buildroot tag 2025.02.18 package/dbus/Config.in and
# dbus.mk: dbus 1.14.10 (autotools), which installs dbus-daemon,
# dbus-run-session and dbus-uuidgen. Only needs threads + MMU, both met by
# this x86_64 glibc toolchain. Also installs S30dbus-daemon (system bus),
# which is harmless here.
append_config "BR2_PACKAGE_DBUS" "y"
# Terminal: foot, a native Wayland terminal (VTE needs X11 + GTK3, which
# this image doesn't have). Verified against buildroot 2025.02.18
# package/foot/Config.in: needs a glibc/musl toolchain with shared libs
# and selects fcft, fontconfig, freetype, libxkbcommon, pixman, tllist,
# wayland and wayland-protocols - all Wayland-only, no X11. Its help text
# says it needs a UTF-8 locale, hence BR2_GENERATE_LOCALE (S99protea
# exports LANG=en_US.UTF-8 for the session).
append_config "BR2_PACKAGE_FOOT" "y"
append_config "BR2_GENERATE_LOCALE" "\"en_US.UTF-8\""
# Browser: cog on WPE WebKit - the WebKit port built for Wayland/EGL
# without X11 or GTK3 (WebKitGTK and NetSurf's GTK frontend both need
# X11 here; NetSurf's other frontend is SDL 1.2 framebuffer). Verified
# against 2025.02.18: wpewebkit 2.50.5 needs C++, wchar, NPTL, gcc >= 11
# and Mesa's GLES + EGL (both already enabled above); cog 0.18.4 needs
# wpewebkit + dbus. COG_PLATFORM_FDO is cog's Wayland platform; cog
# exposes com.igalia.Cog on the session bus, which cogctl (and the
# shell's Browser page) uses for open/back/forward/reload/quit.
# LIBSOUP3_SSL pulls in glib-networking + gnutls for HTTPS, and
# CA_CERTIFICATES provides the trust store it checks against.
append_config "BR2_PACKAGE_WPEWEBKIT" "y"
append_config "BR2_PACKAGE_COG" "y"
append_config "BR2_PACKAGE_COG_PLATFORM_FDO" "y"
append_config "BR2_PACKAGE_COG_PROGRAMS_HOME_URI" "\"file:///usr/share/protea/browser-home.html\""
append_config "BR2_PACKAGE_LIBSOUP3_SSL" "y"
append_config "BR2_PACKAGE_CA_CERTIFICATES" "y"
# WebKit is by far the longest compile in the image. ccache (restored
# and saved by the CI workflow) keeps rebuilds after the first one fast.
append_config "BR2_CCACHE" "y"
append_config "BR2_CCACHE_DIR" "\"${ROOT}/.ccache\""
append_config "BR2_CCACHE_INITIAL_SETUP" "\"--max-size=6G\""
append_config "BR2_TARGET_ROOTFS_ISO9660" "y"
append_config "BR2_TARGET_ROOTFS_ISO9660_GRUB2" "y"
append_config "BR2_TARGET_ROOTFS_ISO9660_INITRD" "y"
# GTK4 + Weston + Mesa pushed the rootfs past the 60M default (512M was
# enough); WPE WebKit + ICU add roughly another 200M, so leave headroom.
append_config "BR2_TARGET_ROOTFS_EXT2_SIZE" "\"1200M\""
append_config "BR2_TARGET_GRUB2" "y"
append_config "BR2_TARGET_GRUB2_I386_PC" "y"
append_config "BR2_TARGET_GRUB2_BOOT_PARTITION" "\"cd\""
append_config "BR2_TARGET_GRUB2_BUILTIN_MODULES_PC" "\"boot linux iso9660 ext2 fat squash4 part_msdos part_gpt normal biosdisk\""
append_config "BR2_TARGET_ROOTFS_ISO9660_BOOT_MENU" "\"${ROOT}/build/qemu/grub.cfg\""
append_config "BR2_ROOTFS_OVERLAY" "\"${ROOT}/build/pc-overlay\""
append_config "BR2_ROOTFS_USERS_TABLES" "\"${ROOT}/build/protea-users-table.txt\""
# No root login on any console (threat model #5). Buildroot otherwise
# ships root with an EMPTY password and a getty on the console. With root
# login disabled Buildroot writes a locked ("*") root password; init and
# S99protea still run as root and drop to the protea user with su.
append_config "BR2_TARGET_ENABLE_ROOT_LOGIN" "n"
append_config "BR2_LINUX_KERNEL_CONFIG_FRAGMENT_FILES" "\"${ROOT}/build/qemu/protea-linux.fragment\""

make -C "${BUILDROOT}" BR2_EXTERNAL="${ROOT}/build/br2-external" O="${BUILD_DIR}" BR2_DL_DIR="${ROOT}/.cache/dl" olddefconfig

# Kconfig silently drops a symbol that does not exist or whose
# dependencies are not met; that has cost whole multi-hour builds before.
# Fail now, minutes in, naming every request that did not survive.
dropped=()
for line in "${REQUESTED_CONFIG[@]}"; do
  # Kconfig writes an "n" as "# SYMBOL is not set".
  if [[ "$line" == *=n ]]; then
    want="# ${line%=n} is not set"
  else
    want="$line"
  fi
  grep -qxF -- "$want" "${BUILD_DIR}/.config" || dropped+=("$line")
done
if ((${#dropped[@]})); then
  printf "CONFIG DROPPED by olddefconfig: %s\n" "${dropped[@]}" >&2
  exit 1
fi
echo "All ${#REQUESTED_CONFIG[@]} requested config options kept."

echo "Disk usage before full build:"
df -h / "${BUILD_DIR}" 2>/dev/null || true

# The last two CI attempts exhausted the runner's entire disk (145G total,
# 120G free going in) before the build finished, with no clean error - the
# runner process itself was killed by ENOSPC. Sample disk usage per
# directory throughout the build so we can see exactly what is growing and
# when, instead of only knowing the disk was full after the fact.
(
  while true; do
    sleep 90
    echo "=== disk snapshot $(date -u +%H:%M:%S) ==="
    df -h / 2>/dev/null
    free -m 2>/dev/null
    du -sh "${BUILD_DIR}"/build "${BUILD_DIR}"/host "${BUILD_DIR}"/target \
      "${BUILD_DIR}"/images "${ROOT}/.cache" 2>/dev/null
  done
) &
DISK_MONITOR_PID=$!
trap 'kill "${DISK_MONITOR_PID}" 2>/dev/null || true' EXIT

# PROTEA_BUILD_TIME_LIMIT (e.g. 125m) stops the build cleanly after that
# long. CI uses it so the compiler cache is saved while the runner is
# still alive; timeout signals the whole process group (make, ninja and
# compilers), and a later run with PROTEA_BUILD_RESUME=1 carries on.
if [ -n "${PROTEA_BUILD_TIME_LIMIT:-}" ]; then
  timeout -s INT -k 5m "${PROTEA_BUILD_TIME_LIMIT}" \
    make -C "${BUILDROOT}" BR2_EXTERNAL="${ROOT}/build/br2-external" O="${BUILD_DIR}" BR2_DL_DIR="${ROOT}/.cache/dl"
else
  make -C "${BUILDROOT}" BR2_EXTERNAL="${ROOT}/build/br2-external" O="${BUILD_DIR}" BR2_DL_DIR="${ROOT}/.cache/dl"
fi

kill "${DISK_MONITOR_PID}" 2>/dev/null || true
trap - EXIT

echo "Build completed."
echo "Images: ${BUILD_DIR}/images"
