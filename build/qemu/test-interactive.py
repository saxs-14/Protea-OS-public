#!/usr/bin/env python3
"""Boot the PC image in QEMU and exercise the desktop sign-in flow."""

import argparse
import os
import queue
import re
import shutil
import socket
import struct
import subprocess
import sys
import threading
import time
import zlib
from pathlib import Path

MONITOR_SOCKET = "/tmp/protea-qemu-monitor.sock"
SCREENSHOT_DIR = Path("screenshots")
MAX_HEARTBEAT_GAP = 8.0


def ppm_to_png(ppm_path, png_path):
    """Converts QEMU's binary PPM (P6) screendump to PNG, stdlib only."""
    data = Path(ppm_path).read_bytes()
    fields = []
    pos = 0
    while len(fields) < 4:
        while data[pos:pos + 1].isspace():
            pos += 1
        if data[pos:pos + 1] == b"#":
            pos = data.index(b"\n", pos) + 1
            continue
        start = pos
        while not data[pos:pos + 1].isspace():
            pos += 1
        fields.append(data[start:pos])
    pos += 1
    if fields[0] != b"P6" or int(fields[3]) != 255:
        raise ValueError("unexpected screendump format")
    width, height = int(fields[1]), int(fields[2])
    pixels = data[pos:pos + width * height * 3]
    stride = width * 3
    raw = b"".join(b"\x00" + pixels[y * stride:(y + 1) * stride] for y in range(height))

    def chunk(kind, body):
        return (struct.pack(">I", len(body)) + kind + body
                + struct.pack(">I", zlib.crc32(kind + body) & 0xFFFFFFFF))

    png = (b"\x89PNG\r\n\x1a\n"
           + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
           + chunk(b"IDAT", zlib.compress(raw, 9))
           + chunk(b"IEND", b""))
    Path(png_path).write_bytes(png)


def screenshot(name):
    """Saves the guest display as screenshots/<name>.png. Never fails the test."""
    try:
        SCREENSHOT_DIR.mkdir(exist_ok=True)
        ppm = SCREENSHOT_DIR / f"{name}.ppm"
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as monitor:
            monitor.settimeout(10)
            monitor.connect(MONITOR_SOCKET)
            monitor.sendall(f"screendump {ppm.resolve()}\n".encode())
            time.sleep(2)
        ppm_to_png(ppm, SCREENSHOT_DIR / f"{name}.png")
        ppm.unlink()
        print(f"PROTEA_SCREENSHOT {name}.png", flush=True)
    except (OSError, ValueError) as error:
        print(f"Screenshot {name} failed: {error}", flush=True)


CRASH_PATTERN = re.compile(
    r"reported baselines|g_object_ref: assertion|Unable to create Cairo image surface|"
    r"segfault|Segmentation fault|protea-desktop.*panicked|Failed to open display|"
    r"Kernel panic|VFS: Unable to mount root fs|cannot mount root|Cannot open root device",
    re.IGNORECASE,
)
ANSI_PATTERN = re.compile(r"\x1b\[[0-9;]*m")


class BootLog:
    def __init__(self, process):
        self.process = process
        self.started = time.monotonic()
        self.lines = queue.Queue()
        self.history = []
        self.reader = threading.Thread(target=self._read_output, daemon=True)
        self.reader.start()

    def _read_output(self):
        for line in self.process.stdout:
            self.lines.put(line)
        self.lines.put(None)

    def next_line(self, timeout):
        try:
            line = self.lines.get(timeout=timeout)
        except queue.Empty:
            if self.process.poll() is not None:
                raise RuntimeError(
                    f"QEMU exited early with status {self.process.returncode}"
                )
            return ""
        if line is None:
            raise RuntimeError(
                f"QEMU output closed with status {self.process.poll()}"
            )
        self.history.append(line)
        if "PROTEA_" in line:
            print(f"[host +{time.monotonic() - self.started:6.1f}s] ", end="")
        print(line, end="", flush=True)
        if CRASH_PATTERN.search(ANSI_PATTERN.sub("", line)):
            raise RuntimeError(f"Guest reported a crash or boot failure: {line.strip()}")
        return line

    def wait_for(self, marker, timeout):
        if any(marker in line for line in self.history):
            return
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            line = self.next_line(min(0.25, deadline - time.monotonic()))
            if marker in line:
                return
        raise TimeoutError(f"Timed out waiting for {marker}")

    def drain(self, seconds):
        """Keeps reading (and crash-checking) guest output for a while."""
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            self.next_line(min(0.25, deadline - time.monotonic()))

    def wait_for_result(self, prefix, timeout):
        """Waits for <prefix>_OK; fails at once on <prefix>_FAILED."""
        ok, failed = f"{prefix}_OK", f"{prefix}_FAILED"
        for line in self.history:
            if failed in line:
                raise RuntimeError(line.strip())
            if ok in line:
                return
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            line = self.next_line(min(0.25, deadline - time.monotonic()))
            if failed in line:
                raise RuntimeError(line.strip())
            if ok in line:
                return
        raise TimeoutError(f"Timed out waiting for {ok}")

    def wait_for_count(self, marker, count, timeout):
        deadline = time.monotonic() + timeout
        found = sum(marker in line for line in self.history)
        while found < count and time.monotonic() < deadline:
            line = self.next_line(min(0.25, deadline - time.monotonic()))
            found += marker in line
        if found < count:
            raise TimeoutError(f"Received {found}/{count} {marker} markers")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kernel", required=True, type=Path)
    parser.add_argument("--rootfs", required=True, type=Path)
    parser.add_argument(
        "--qemu", default=shutil.which("qemu-system-x86_64"), help="QEMU executable"
    )
    args = parser.parse_args()

    if not args.qemu:
        parser.error("qemu-system-x86_64 was not found; pass --qemu")
    for image in (args.kernel, args.rootfs):
        if not image.is_file():
            parser.error(f"image does not exist: {image}")

    command = [
        args.qemu,
        "-m",
        "2048",
        "-smp",
        "2",
    ]
    if os.access("/dev/kvm", os.W_OK):
        command.extend(["-enable-kvm", "-cpu", "host"])
    command.extend(
        [
            "-kernel",
            str(args.kernel.resolve()),
            "-drive",
            f"file={args.rootfs.resolve()},format=raw,if=virtio",
            "-device",
            "virtio-gpu-pci",
            "-netdev",
            "user,id=net0",
            "-device",
            "virtio-net-pci,netdev=net0",
            "-monitor",
            f"unix:{MONITOR_SOCKET},server,nowait",
            "-append",
            "root=/dev/vda console=ttyS0 protea.qemu_test=1",
            "-nographic",
        ]
    )

    process = subprocess.Popen(
        command,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        bufsize=1,
    )
    try:
        log = BootLog(process)
        log.wait_for("PROTEA_BOOT_OK", 60)
        log.wait_for_result("PROTEA_FIREWALL", 5)
        log.wait_for_result("PROTEA_AUTHD", 5)
        log.wait_for_result("PROTEA_MODED", 5)
        log.wait_for_result("PROTEA_MODED_TRANSITIONS", 60)
        log.wait_for_result("PROTEA_BROKER", 5)
        log.wait_for("PROTEA_GRAPHICS_OK", 15)
        log.wait_for("PROTEA_DESKTOP_WINDOW_PRESENTED", 30)
        log.wait_for("PROTEA_DESKTOP_TEST_MODE", 10)
        log.wait_for("PROTEA_DESKTOP_LOCK_MODE", 10)
        log.wait_for("PROTEA_DESKTOP_LOCK_READY", 10)
        log.drain(1)
        screenshot("0-lock-screen")
        log.wait_for("PROTEA_DESKTOP_TEST_SIGN_IN_ACTIVATING", 5)
        # Argon2id hashing of the test PIN; slow without KVM.
        log.wait_for("PROTEA_DESKTOP_SIGNED_IN", 60)
        log.wait_for_count("PROTEA_DESKTOP_HEARTBEAT", 2, 10)
        log.drain(3)
        screenshot("1-desktop")
        # The shell starts the real terminal (foot) and browser (cog / WPE
        # WebKit) in test mode and reports whether each stays running.
        log.wait_for("PROTEA_BROWSER_STARTED", 30)
        log.drain(5)
        screenshot("2-apps-starting")
        log.drain(6)
        screenshot("3-terminal-and-browser")
        log.wait_for_result("PROTEA_DESKTOP_PIN_CHECK", 60)
        log.wait_for_result("PROTEA_DESKTOP_BROKER", 30)
        log.wait_for_result("PROTEA_DESKTOP_LOOK", 30)
        log.wait_for_result("PROTEA_DESKTOP_TRASH", 30)
        log.wait_for_result("PROTEA_DESKTOP_LOADSHEDDING", 30)
        log.wait_for_result("PROTEA_TERMINAL", 60)
        log.wait_for_result("PROTEA_BROWSER", 60)
        # ...and that the desktop itself is still alive afterwards.
        seen = sum("PROTEA_DESKTOP_HEARTBEAT" in line for line in log.history)
        try:
            log.wait_for_count("PROTEA_DESKTOP_HEARTBEAT", seen + 1, 20)
        finally:
            log.drain(3)
            screenshot("4-after-apps-closed")

        # Responsiveness: the shell heartbeats every 2 s with the guest's
        # uptime. A long gap means its main loop was stalled (e.g. blocked
        # in rendering) even if it eventually caught up.
        uptimes = []
        for line in log.history:
            match = re.search(r"PROTEA_DESKTOP_HEARTBEAT uptime=([0-9.]+)", line)
            if match:
                uptimes.append(float(match.group(1)))
        gaps = [later - earlier for earlier, later in zip(uptimes, uptimes[1:])]
        worst = max(gaps, default=0.0)
        print(f"PROTEA_HEARTBEAT_MAX_GAP {worst:.1f}s over {len(uptimes)} heartbeats", flush=True)
        if worst > MAX_HEARTBEAT_GAP:
            raise RuntimeError(
                f"desktop main loop stalled for {worst:.1f}s (limit {MAX_HEARTBEAT_GAP}s)"
            )

        if process.poll() is not None:
            raise RuntimeError(f"QEMU exited after sign-in ({process.returncode})")
        print("PROTEA_QEMU_INTERACTIVE_TEST_OK")
        return 0
    except (RuntimeError, TimeoutError) as error:
        print(f"Interactive QEMU test failed: {error}", file=sys.stderr)
        return 1
    finally:
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


if __name__ == "__main__":
    sys.exit(main())
