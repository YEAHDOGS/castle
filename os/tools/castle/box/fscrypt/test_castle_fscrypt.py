"""Tests for castle-fscrypt.

    python3 -m unittest -v test_castle_fscrypt

The first class runs anywhere. The second needs root on a Linux whose kernel has fscrypt,
and is skipped unless CASTLE_FSCRYPT_TEST_MOUNT=1: it makes small disk images in a
temporary folder, mounts them, and looks at their raw bytes. It touches no other disk.
run-tests-in-vm.sh runs it inside a throwaway virtual machine.
"""

import importlib.machinery
import importlib.util
import os
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(HERE, "castle-fscrypt")
_loader = importlib.machinery.SourceFileLoader("castle_fscrypt", TOOL)
_spec = importlib.util.spec_from_loader("castle_fscrypt", _loader)
cf = importlib.util.module_from_spec(_spec)
_loader.exec_module(cf)

KEY_A = bytes(range(1, 33))
KEY_B = bytes(range(101, 133))
PERSON = 1000  # an account with no powers, as castled's is


class Arithmetic(unittest.TestCase):
    def test_hkdf_matches_openssl(self):
        # openssl kdf -keylen 42 -kdfopt digest:SHA512 -kdfopt hexkey:0b*22
        #   -kdfopt hexsalt:000102030405060708090a0b0c -kdfopt hexinfo:f0f1f2f3f4f5f6f7f8f9 HKDF
        out = cf.hkdf_sha512(bytes([0x0B] * 22), bytes(range(13)), bytes(range(0xF0, 0xFA)), 42)
        self.assertEqual(out.hex(), "832390086cda71fb47625bb5ceb168e4c8e26a1a16ed34d9fc7fe92c1481579338da362cb8d9f925d7cb")

    def test_the_kernel_calls_have_the_numbers_the_kernel_expects(self):
        self.assertEqual(cf.IOC_SET_POLICY, 0x800C6613)
        self.assertEqual(cf.IOC_GET_POLICY_EX, 0xC0096616)
        self.assertEqual(cf.IOC_ADD_KEY, 0xC0506617)
        self.assertEqual(cf.IOC_REMOVE_KEY, 0xC0406618)
        self.assertEqual(cf.IOC_REMOVE_KEY_ALL_USERS, 0xC0406619)
        self.assertEqual(cf.IOC_KEY_STATUS, 0xC080661A)

    def test_the_kernel_never_gets_the_space_key_itself(self):
        master = cf.master_key(KEY_A)
        self.assertEqual(len(master), 64)
        self.assertNotIn(KEY_A, bytes(master))
        self.assertEqual(master, cf.master_key(KEY_A))
        self.assertNotEqual(master, cf.master_key(KEY_B))

    def test_a_key_reads_the_same_as_hex_grouped_hex_and_raw_bytes(self):
        grouped = " ".join(KEY_A.hex()[i : i + 4] for i in range(0, 64, 4)) + "\n"
        for form in (KEY_A, KEY_A.hex().encode(), KEY_A.hex().upper().encode() + b"\r\n", grouped.encode(), grouped.replace(" ", "-").encode()):
            self.assertEqual(bytes(cf.parse_secret(form)), KEY_A)

    def test_what_is_not_a_key_is_refused(self):
        for bad in (b"", b"short", KEY_A[:31], KEY_A.hex().encode()[:-2], b"zz" * 32, bytes(32), b"ab" * 32, bytes([200]) * 40):
            with self.assertRaises(cf.Refused, msg=repr(bad)):
                cf.parse_secret(bad)

    @unittest.skipIf(os.name == "nt", "file modes are a Unix matter")
    def test_a_key_file_others_can_read_is_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = os.path.join(tmp, "key")
            with open(path, "wb") as f:
                f.write(KEY_A)
            os.chmod(path, 0o644)
            with self.assertRaises(cf.Refused):
                cf.read_secret(path)
            os.chmod(path, 0o600)
            self.assertEqual(bytes(cf.read_secret(path)), KEY_A)

    def test_wiping_clears_the_buffer(self):
        secret = bytearray(KEY_A)
        cf.wipe(secret)
        self.assertEqual(secret, bytes(32))


def run(*args, user=None, key=None, check=None):
    """Runs the tool as a program, the key on standard input, optionally as the person."""
    who = {"user": user, "group": user} if user is not None else {}
    done = subprocess.run([sys.executable, TOOL, *args], input=key, capture_output=True, **who)
    if check is not None and done.returncode != check:
        raise AssertionError(f"castle-fscrypt {' '.join(args)}: exit {done.returncode}, wanted {check}\n{done.stdout.decode()}{done.stderr.decode()}")
    return done


def sh(*args):
    subprocess.run(args, check=True, capture_output=True)


@unittest.skipUnless(os.environ.get("CASTLE_FSCRYPT_TEST_MOUNT") == "1" and hasattr(os, "geteuid") and os.geteuid() == 0, "needs root, a kernel with fscrypt, and CASTLE_FSCRYPT_TEST_MOUNT=1")
class OnARealKernel(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp(prefix="castle-fscrypt-test.")
        os.chmod(cls.tmp, 0o755)
        cls.image = os.path.join(cls.tmp, "drive.img")
        cls.mount = os.path.join(cls.tmp, "drive")
        os.mkdir(cls.mount)
        with open(cls.image, "wb") as f:
            f.truncate(48 << 20)
        sh("mkfs.ext4", "-q", "-O", "encrypt", cls.image)
        sh("mount", "-o", "loop", cls.image, cls.mount)
        cls.people = os.path.join(cls.mount, "People")
        os.mkdir(cls.people)
        os.chown(cls.people, PERSON, PERSON)  # as the vault belongs to castled's account
        os.chmod(cls.people, 0o755)

    @classmethod
    def tearDownClass(cls):
        subprocess.run(["umount", cls.mount], capture_output=True)
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def person(self, name):
        path = os.path.join(self.people, name)
        os.mkdir(path)
        os.chown(path, PERSON, PERSON)
        os.chmod(path, 0o700)
        return path

    def remount(self):
        """Unmounting is what a restart or a pulled drive does: every key is gone."""
        sh("umount", self.mount)
        with open(self.image, "rb") as f:
            raw = f.read()
        sh("mount", "-o", "loop", self.image, self.mount)
        return raw

    def write_as_person(self, path, data):
        code = "import sys; open(sys.argv[1], 'wb').write(sys.stdin.buffer.read())"
        subprocess.run([sys.executable, "-c", code, path], input=data, check=True, user=PERSON, group=PERSON)

    def test_01_check_says_what_can_and_cannot_be_protected(self):
        self.assertEqual(run("check", self.people).returncode, 0)
        plain_image, plain = os.path.join(self.tmp, "plain.img"), os.path.join(self.tmp, "plain")
        os.mkdir(plain)
        with open(plain_image, "wb") as f:
            f.truncate(16 << 20)
        sh("mkfs.ext4", "-q", "-O", "^encrypt", plain_image)
        sh("mount", "-o", "loop", plain_image, plain)
        try:
            done = run("check", plain, check=1)
            self.assertIn(b"switched off", done.stdout)
            self.assertIn(b"tune2fs -O encrypt", done.stdout)
        finally:
            sh("umount", plain)
        memory = os.path.join(self.tmp, "memory")
        os.mkdir(memory)
        sh("mount", "-t", "tmpfs", "none", memory)
        try:
            self.assertIn(b"cannot be protected", run("check", memory, check=1).stdout)
        finally:
            sh("umount", memory)

    def test_02_a_person_with_no_powers_protects_writes_closes_and_opens(self):
        mom = self.person("mom")
        run("protect", "--key-file", "-", mom, user=PERSON, key=KEY_A.hex().encode(), check=0)
        self.assertIn(b"protected, open", run("status", mom, check=0).stdout)
        # What Castle's own layer writes is bytes like any other: it must come back exact.
        sealed = b"CSTLE1" + os.urandom(70000)
        self.write_as_person(os.path.join(mom, "letter to the bank.txt"), sealed)

        run("lock", mom, user=PERSON, check=0)
        self.assertIn(b"protected, closed", run("status", mom, check=0).stdout)
        names = os.listdir(mom)
        self.assertEqual(len(names), 1)
        self.assertNotIn("letter", names[0])
        with self.assertRaises(OSError):  # root itself cannot read it
            open(os.path.join(mom, names[0]), "rb").read()
        with self.assertRaises(OSError):
            open(os.path.join(mom, "new.txt"), "wb")

        # A wrong key is refused, and the kernel is not given it.
        done = run("unlock", "--key-file", "-", mom, user=PERSON, key=KEY_B)
        self.assertEqual(done.returncode, 4)
        self.assertIn(b"protected, closed", run("status", mom, check=0).stdout)

        run("unlock", "--key-file", "-", mom, user=PERSON, key=KEY_A, check=0)
        with open(os.path.join(mom, "letter to the bank.txt"), "rb") as f:
            self.assertEqual(f.read(), sealed)
        run("lock", mom, user=PERSON, check=0)

    def test_03_the_drive_itself_holds_neither_names_nor_contents(self):
        name_in, name_out = "castle-name-inside-QXJ7", "castle-name-outside-QXJ7"
        text_in, text_out = b"castle-text-inside-ZK4P " * 400, b"castle-text-outside-ZK4P " * 400
        dad = self.person("dad")
        run("protect", "--key-file", "-", dad, user=PERSON, key=KEY_A, check=0)
        self.write_as_person(os.path.join(dad, name_in), text_in)
        os.symlink("castle-link-inside-ZK4P", os.path.join(dad, "a link"))
        open_folder = os.path.join(self.people, "not-protected")
        os.mkdir(open_folder)
        with open(os.path.join(open_folder, name_out), "wb") as f:
            f.write(text_out)

        raw = self.remount()
        # The search works: what was written outside is found.
        self.assertIn(name_out.encode(), raw)
        self.assertIn(text_out[:64], raw)
        # Inside: not the name, not the contents, not where the link points.
        self.assertNotIn(name_in.encode(), raw)
        self.assertNotIn(text_in[:24], raw)
        self.assertNotIn(b"castle-link-inside-ZK4P", raw)
        # After the remount nothing is open until its key comes back.
        self.assertIn(b"protected, closed", run("status", dad, check=0).stdout)
        run("unlock", "--key-file", "-", dad, user=PERSON, key=KEY_A, check=0)
        with open(os.path.join(dad, name_in), "rb") as f:
            self.assertEqual(f.read(), text_in)
        self.assertEqual(os.readlink(os.path.join(dad, "a link")), "castle-link-inside-ZK4P")
        run("lock", dad, user=PERSON, check=0)

    def test_04_one_persons_key_opens_only_their_own_folder(self):
        ana, ben = self.person("ana"), self.person("ben")
        run("protect", "--key-file", "-", ana, user=PERSON, key=KEY_A, check=0)
        run("protect", "--key-file", "-", ben, user=PERSON, key=KEY_B, check=0)
        self.write_as_person(os.path.join(ben, "bens-note"), b"ben")
        run("lock", ana, ben, user=PERSON, check=0)
        self.assertEqual(run("unlock", "--key-file", "-", ben, user=PERSON, key=KEY_A).returncode, 4)
        run("unlock", "--key-file", "-", ana, user=PERSON, key=KEY_A, check=0)
        self.assertNotIn("bens-note", os.listdir(ben))
        self.assertIn(b"protected, closed", run("status", ben, check=0).stdout)
        run("lock", ana, user=PERSON, check=0)

    def test_05_the_kernel_and_the_tool_agree_on_a_keys_name(self):
        eve = self.person("eve")
        run("protect", "--key-file", "-", eve, user=PERSON, key=KEY_B, check=0)
        told = run("key-id", "--key-file", "-", key=KEY_B, check=0).stdout.strip()
        self.assertIn(b"key " + told, run("status", eve, check=0).stdout)
        run("lock", eve, user=PERSON, check=0)

    def test_06_a_folder_with_files_is_never_protected_in_place(self):
        full = self.person("full")
        self.write_as_person(os.path.join(full, "already-here"), b"x")
        done = run("protect", "--key-file", "-", full, user=PERSON, key=KEY_A)
        self.assertEqual(done.returncode, 1)
        self.assertIn(b"not empty", done.stderr)
        self.assertIn(b"not protected", run("status", full, check=0).stdout)
        with open(os.path.join(full, "already-here"), "rb") as f:
            self.assertEqual(f.read(), b"x")

    def test_07_closing_while_a_file_is_open_says_so(self):
        kim = self.person("kim")
        run("protect", "--key-file", "-", kim, user=PERSON, key=KEY_A, check=0)
        self.write_as_person(os.path.join(kim, "film"), b"frames" * 1000)
        with open(os.path.join(kim, "film"), "rb"):
            done = run("lock", kim, user=PERSON)
            self.assertEqual(done.returncode, 3)
            self.assertIn(b"still open", done.stdout)
            self.assertIn(b"closing", run("status", kim, check=0).stdout)
        run("lock", kim, user=PERSON, check=0)
        self.assertIn(b"protected, closed", run("status", kim, check=0).stdout)

    def test_08_migrate_copies_compares_swaps_and_keeps_the_old_folder(self):
        old = self.person("old")
        os.makedirs(os.path.join(old, "Photos", "2019"))
        files = {"note.txt": b"castle-migrate-PLAIN-W8RT " * 100, "Photos/2019/beach.jpg": os.urandom(300000), "Photos/empty": b""}
        for name, data in files.items():
            with open(os.path.join(old, name), "wb") as f:
                f.write(data)
        os.symlink("note.txt", os.path.join(old, "shortcut"))
        os.chmod(os.path.join(old, "note.txt"), 0o640)
        os.utime(os.path.join(old, "note.txt"), ns=(1_500_000_000_000_000_000, 1_500_000_000_000_000_000))
        for root, folders, names in os.walk(old):
            for name in folders + names:
                os.chown(os.path.join(root, name), PERSON, PERSON, follow_symlinks=False)

        done = run("migrate", "--key-file", "-", old, user=PERSON, key=KEY_A, check=0)
        self.assertIn(b"3 files copied and compared", done.stdout)
        self.assertIn(b"protected, open", run("status", old, check=0).stdout)
        for name, data in files.items():
            with open(os.path.join(old, name), "rb") as f:
                self.assertEqual(f.read(), data, name)
        self.assertEqual(os.readlink(os.path.join(old, "shortcut")), "note.txt")
        info = os.stat(os.path.join(old, "note.txt"))
        self.assertEqual((info.st_mode & 0o777, info.st_mtime_ns, info.st_uid), (0o640, 1_500_000_000_000_000_000, PERSON))
        kept = [n for n in os.listdir(self.people) if n.startswith(".castle-fscrypt-old.old.")]
        self.assertEqual(len(kept), 1)
        with open(os.path.join(self.people, kept[0], "note.txt"), "rb") as f:
            self.assertEqual(f.read(), files["note.txt"])
        self.assertFalse(os.path.exists(os.path.join(self.people, ".castle-fscrypt-new.old")))

        # Doing it again is refused, and a closed folder shows nothing.
        self.assertEqual(run("migrate", "--key-file", "-", old, user=PERSON, key=KEY_A).returncode, 1)
        run("lock", old, user=PERSON, check=0)
        self.assertNotIn("note.txt", os.listdir(old))

    def test_09_a_link_in_place_of_a_folder_is_not_followed(self):
        target = self.person("target")
        link = os.path.join(self.people, "link")
        os.symlink(target, link)
        done = run("protect", "--key-file", "-", link, user=PERSON, key=KEY_A)
        self.assertEqual(done.returncode, 1)
        self.assertIn(b"not protected", run("status", target, check=0).stdout)

    def test_10_the_key_is_never_shown(self):
        ivy = self.person("ivy")
        outputs = b""
        for step in (("protect", "--key-file", "-", ivy), ("status", ivy), ("status", "--json", ivy), ("lock", ivy), ("unlock", "--key-file", "-", ivy), ("lock", ivy), ("check", "--json", ivy)):
            done = run(*step, user=PERSON, key=KEY_A.hex().encode())
            outputs += done.stdout + done.stderr
        master = bytes(cf.master_key(KEY_A))
        for secret in (KEY_A, KEY_A.hex().encode(), master, master.hex().encode()):
            self.assertNotIn(secret, outputs)


if __name__ == "__main__":
    unittest.main(verbosity=2)
