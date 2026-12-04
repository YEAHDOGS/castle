#!/usr/bin/env python3
"""Runs test_castle_fscrypt.py against a real kernel, inside a throwaway virtual machine.

The tests that matter need root, a mount, and a kernel built with fscrypt. A developer
machine often has none of the three (the WSL kernel has no fscrypt at all), and a Castle
box is not the place to try things. So this packs Python, mkfs.ext4, mount and the tests
from the machine it runs on into a small start-up image (an initramfs); any Linux kernel
with fscrypt, ext4 and loop devices built in starts it, runs the tests in memory, prints
the result on the serial line and switches off. It has no disk and no network.

    run-tests-in-vm.py --kernel /boot/vmlinuz-... --out /tmp/castle-fscrypt-vm [--run]
                       [--castled <castled built for this machine>]

With --castled the daemon itself comes along and test_castled_fscrypt.py runs too: the
daemon with CASTLE_FSCRYPT set, driven over HTTP on the machine's own loopback address.

Without --run it only builds initramfs.gz and prints the QEMU line to use. Ubuntu's
`generic` kernel works as it is (take vmlinuz out of the linux-image package with
`apt-get download` and `dpkg-deb -x`; nothing needs installing).
"""

import argparse
import glob
import gzip
import os
import shutil
import stat
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
PROGRAMS = ["mke2fs", "mount", "umount"]
SKIP_IN_STDLIB = {"__pycache__", "test", "tests", "idlelib", "tkinter", "turtledemo", "ensurepip", "lib2to3", "site-packages", "dist-packages"}

INIT = """#!/usr/bin/python3
import ctypes, os, subprocess, sys
for kind, where in (("proc", "/proc"), ("sysfs", "/sys"), ("devtmpfs", "/dev"), ("tmpfs", "/tmp")):
    subprocess.run(["/usr/sbin/mount", "-t", kind, "none", where])
os.environ.update(CASTLE_FSCRYPT_TEST_MOUNT="1", TMPDIR="/tmp", PATH="/usr/sbin:/usr/bin")
print("kernel", os.uname().release, flush=True)
suites = ["test_castle_fscrypt"] + (["test_castled_fscrypt"] if os.path.exists("/castle/castled") else [])
failed = False
for suite in suites:
    done = subprocess.run([sys.executable, "-m", "unittest", "-v", suite], cwd="/castle", capture_output=True, text=True)
    print(done.stdout + done.stderr, flush=True)
    failed = failed or done.returncode != 0 or "skipped" in done.stderr
print("CASTLE-FSCRYPT-VM-RESULT", "FAIL" if failed else "PASS", "(" + ", ".join(suites) + ")", flush=True)
os.sync()
ctypes.CDLL(None).reboot(0x4321FEDC)
"""


class Cpio:
    """Writes the `newc` archive a kernel unpacks as its first file system."""

    def __init__(self, out):
        self.out, self.inode, self.seen = out, 0, set()

    def add(self, name, mode, data=b"", rdev=(0, 0)):
        name = name.strip("/")
        if name in self.seen:
            return
        self.seen.add(name)
        self.inode += 1
        fields = [self.inode, mode, 0, 0, 1, 0, len(data), 0, 0, rdev[0], rdev[1], len(name) + 1, 0]
        header = b"070701" + b"".join(b"%08X" % f for f in fields) + name.encode() + b"\0"
        self.out.write(header + b"\0" * (-len(header) % 4) + data + b"\0" * (-len(data) % 4))

    def folder(self, name):
        parts = name.strip("/").split("/")
        for i in range(1, len(parts) + 1):
            self.add("/".join(parts[:i]), stat.S_IFDIR | 0o755)

    def file(self, source, name=None, mode=None):
        """A file from this machine. A link is kept as a link and what it points to comes too."""
        if name is None:  # /lib64/x is really /usr/lib64/x: write it where it is
            source = os.path.join(os.path.realpath(os.path.dirname(source)), os.path.basename(source))
            name = source
        self.folder(os.path.dirname(name))
        if os.path.islink(source) and name == source:
            target = os.readlink(source)
            self.add(name, stat.S_IFLNK | 0o777, target.encode())
            self.file(os.path.normpath(os.path.join(os.path.dirname(source), target)))
            return
        with open(source, "rb") as f:
            self.add(name, stat.S_IFREG | (mode or (0o755 if os.access(source, os.X_OK) else 0o644)), f.read())

    def close(self):
        self.add("TRAILER!!!", 0)


def libraries(binary):
    """The shared libraries a program needs, by asking the loader."""
    out = subprocess.run(["ldd", binary], capture_output=True, text=True).stdout
    found = []
    for line in out.splitlines():
        for word in line.split():
            if word.startswith("/") and os.path.exists(word):
                found.append(word)
    return found


def build(out_dir, castled=None):
    python = os.path.realpath(sys.executable)
    stdlib = os.path.dirname(os.__file__)
    path = os.path.join(out_dir, "initramfs.gz")
    with gzip.open(path, "wb", compresslevel=3) as out:
        cpio = Cpio(out)
        for folder in ("proc", "sys", "dev", "tmp", "etc", "castle", "usr/bin", "usr/sbin"):
            cpio.folder(folder)
        for link in ("bin", "sbin", "lib", "lib64"):
            if os.path.islink("/" + link):
                cpio.add(link, stat.S_IFLNK | 0o777, os.readlink("/" + link).encode())
        cpio.add("dev/console", stat.S_IFCHR | 0o600, rdev=(5, 1))
        cpio.add("init", stat.S_IFREG | 0o755, INIT.encode())

        binaries = [python]
        cpio.file(python)
        cpio.add("usr/bin/python3", stat.S_IFLNK | 0o777, python.encode())
        for name in PROGRAMS:
            found = shutil.which(name, path="/usr/sbin:/usr/bin:/sbin:/bin")
            if not found:
                sys.exit(f"{name} is not installed here")
            real = os.path.realpath(found)
            cpio.file(real, f"usr/sbin/{name}", 0o755)
            binaries.append(real)
        cpio.add("usr/sbin/mkfs.ext4", stat.S_IFLNK | 0o777, b"mke2fs")
        if os.path.exists("/etc/mke2fs.conf"):
            cpio.file("/etc/mke2fs.conf")

        for root, folders, files in os.walk(stdlib):
            folders[:] = [f for f in folders if f not in SKIP_IN_STDLIB]
            cpio.folder(root)
            for name in files:
                source = os.path.join(root, name)
                if os.path.isfile(source):
                    cpio.file(os.path.realpath(source), source)
                    if name.endswith(".so"):
                        binaries.append(source)
        for extra in glob.glob("/usr/lib/python3/dist-packages/_sysconfigdata*") + glob.glob(os.path.join(stdlib, "_sysconfigdata*")):
            cpio.file(os.path.realpath(extra), extra)

        if castled:
            cpio.file(castled, "castle/castled", 0o755)
            cpio.file(os.path.join(HERE, "test_castled_fscrypt.py"), "castle/test_castled_fscrypt.py", 0o644)
            binaries.append(castled)

        for binary in binaries:
            for library in libraries(binary):
                cpio.file(library)
                cpio.file(os.path.realpath(library))

        for name in ("castle-fscrypt", "test_castle_fscrypt.py"):
            cpio.file(os.path.join(HERE, name), f"castle/{name}", 0o755)
        cpio.close()
    return path


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--kernel", required=True, help="a vmlinuz with fscrypt, ext4 and loop built in")
    parser.add_argument("--out", required=True, help="a folder for initramfs.gz and the serial log")
    parser.add_argument("--run", action="store_true", help="start it with qemu-system-x86_64 here")
    parser.add_argument("--castled", help="the daemon, built for this machine: runs test_castled_fscrypt.py too")
    args = parser.parse_args()
    os.makedirs(args.out, exist_ok=True)
    image = build(args.out, args.castled)
    log = os.path.join(args.out, "serial.log")
    command = ["qemu-system-x86_64", "-m", "3072" if args.castled else "1536", "-display", "none", "-no-reboot", "-nic", "none", "-kernel", args.kernel, "-initrd", image, "-append", "console=ttyS0 panic=-1 quiet", "-serial", f"file:{log}"]
    print(f"built {image} ({os.path.getsize(image) >> 20} MiB)")
    if not args.run:
        print("start it with:\n  " + " ".join(command))
        return 0
    if os.path.exists("/dev/kvm"):
        command[1:1] = ["-accel", "kvm"]
    subprocess.run(command, timeout=7200 if args.castled else 900)
    with open(log) as f:
        text = f.read()
    print(text)
    return 0 if "CASTLE-FSCRYPT-VM-RESULT PASS" in text else 1


if __name__ == "__main__":
    sys.exit(main())
