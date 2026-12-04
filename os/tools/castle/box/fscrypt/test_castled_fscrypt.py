"""The daemon itself against a real kernel: castled with CASTLE_FSCRYPT set, driven over HTTP.

Runs inside the throwaway virtual machine (run-tests-in-vm.py --castled <the built daemon>),
as root, with the daemon started as an account with no powers on small disk images made in
memory. It looks at what the kernel says from outside the daemon, with castle-fscrypt (the
Python tool), so each side checks the other.

Covered: a box not set up stays as it was; a new space is protected or not made; a folder
opens with its person's first call and closes with their last device; two devices; a file
still open; a restart of the daemon with and without a live session; a restart of the
computer; the recovery key; `required` against a folder that had files; a file system with
the feature off; a setting that is not one; and core dumps where crashes go to a program.
"""

import http.client
import json
import os
import resource
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.error
import urllib.parse
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(HERE, "castle-fscrypt")
CASTLED = os.environ.get("CASTLED", os.path.join(HERE, "castled"))
ACCOUNT = 1000  # an account with no powers, as castled's is on a box
PORT = 8787
BASE = f"http://127.0.0.1:{PORT}/api/v1"
NAME_IN, NAME_OUT = "castle-name-inside-QXJ7.txt", "castle-name-outside-QXJ7.txt"
MEMORY_MARK = b"castle-memory-mark-P9WD-" * 8


def sh(*args):
    subprocess.run(args, check=True, capture_output=True)


def loopback_up():
    """`ip link set lo up`, without ip."""
    import fcntl

    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        flags = struct.unpack("16sH", fcntl.ioctl(s, 0x8913, struct.pack("16sH", b"lo", 0)))[1]
        fcntl.ioctl(s, 0x8914, struct.pack("16sH", b"lo", flags | 1))
    finally:
        s.close()


def tool(*args):
    """castle-fscrypt as root, from outside the daemon."""
    return subprocess.run([sys.executable, TOOL, *args], capture_output=True)


def state_of(folder):
    """open, closing, closed or plain: what the kernel says about a folder."""
    s = json.loads(tool("status", "--json", folder).stdout)
    if not s["protected"]:
        return "plain"
    return "open" if s["open"] else "closing" if s["half_closed"] else "closed"


class Refused(Exception):
    def __init__(self, code, text):
        super().__init__(f"{code} {text}")
        self.code, self.text = code, text


def call(method, path, auth=None, body=None, raw=None, query=None):
    url = BASE + path + ("?" + urllib.parse.urlencode(query) if query else "")
    data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
    req = urllib.request.Request(url, data=data, method=method)
    if body is not None:
        req.add_header("Content-Type", "application/json")
    if auth:
        req.add_header("Authorization", f"Bearer {auth}")
    try:
        with urllib.request.urlopen(req, timeout=120) as res:
            out = res.read()
    except urllib.error.HTTPError as e:
        raise Refused(e.code, e.read().decode(errors="replace")) from None
    if not out:
        return None
    try:
        return json.loads(out)
    except ValueError:
        return out


class Daemon:
    """castled on a vault, as the account with no powers."""

    def __init__(self, vault, mode, log):
        self.vault, self.mode, self.log = vault, mode, log
        self.process = None

    def start(self, wait=True):
        env = {"PATH": "/usr/sbin:/usr/bin", "HOME": "/tmp/castle-home", "CASTLE_FSCRYPT_SWEEP_SECS": "1", "TMPDIR": "/tmp"}
        if self.mode is not None:
            env["CASTLE_FSCRYPT"] = self.mode
        os.makedirs("/tmp/castle-home", exist_ok=True)
        os.chown("/tmp/castle-home", ACCOUNT, ACCOUNT)

        def unlimited_core():
            # The worst case for the core dump test: nothing but the daemon's own request
            # to the kernel stands between a crash and a dump.
            resource.setrlimit(resource.RLIMIT_CORE, (resource.RLIM_INFINITY, resource.RLIM_INFINITY))

        out = open(self.log, "ab")
        self.process = subprocess.Popen(
            [CASTLED, "--data", self.vault, "--bind", f"127.0.0.1:{PORT}"], env=env, stdout=out, stderr=out, user=ACCOUNT, group=ACCOUNT, cwd="/tmp", preexec_fn=unlimited_core
        )
        out.close()
        if wait:
            self.wait_up()
        return self

    def wait_up(self):
        for _ in range(600):
            if self.process.poll() is not None:
                raise AssertionError(f"castled stopped at start (exit {self.process.returncode}):\n{self.read_log()}")
            try:
                call("GET", "/hello")
                return
            except (OSError, Refused):
                time.sleep(0.1)
        raise AssertionError(f"castled did not answer:\n{self.read_log()}")

    def read_log(self):
        with open(self.log, errors="replace") as f:
            return f.read()[-6000:]

    def token(self):
        with open(os.path.join(self.vault, ".castle", "token")) as f:
            return f.read().strip()

    def stop(self, sig=signal.SIGTERM):
        if self.process and self.process.poll() is None:
            self.process.send_signal(sig)
            try:
                self.process.wait(timeout=30)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()
        self.process = None
        # The port is free again before the next one starts.
        for _ in range(100):
            with socket.socket() as s:
                if s.connect_ex(("127.0.0.1", PORT)) != 0:
                    return
            time.sleep(0.1)


def sign_in(name, password, device="test"):
    return call("POST", "/session/signin", body={"name": name, "password": password, "device": device})["session"]


def new_person(owner, name, own_password):
    """Added by the Owner, then they choose their own password (which makes their space).
    Returns the recovery key."""
    first = f"first-{name}-password"
    call("POST", "/people/add", auth=owner, body={"name": name, "password": first})
    session = sign_in(name, first)
    try:
        return call("POST", "/people/password", auth=session, body={"old": first, "new": own_password})["recovery"]
    finally:
        call("POST", "/session/end", auth=session)


def upload(session, person, name, data):
    return call("PUT", "/upload", auth=session, raw=data, query={"parent": f"People/{person}", "name": name})


def names(session, person):
    return sorted(node["name"] for node in call("GET", "/list", auth=session, query={"path": f"People/{person}"}))


def download(session, person, name):
    return call("GET", "/file", auth=session, query={"path": f"People/{person}/{name}"})


def wait_for(what, seconds=15):
    end = time.time() + seconds
    while time.time() < end:
        if what():
            return True
        time.sleep(0.2)
    return what()


@unittest.skipUnless(os.environ.get("CASTLE_FSCRYPT_TEST_MOUNT") == "1" and hasattr(os, "geteuid") and os.geteuid() == 0 and os.path.exists(CASTLED), "needs root, a kernel with fscrypt, the built daemon, and CASTLE_FSCRYPT_TEST_MOUNT=1")
class TheDaemonOnARealKernel(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        loopback_up()
        cls.tmp = tempfile.mkdtemp(prefix="castled-fscrypt-test.")
        os.chmod(cls.tmp, 0o755)
        cls.image = os.path.join(cls.tmp, "drive.img")
        cls.mount = os.path.join(cls.tmp, "drive")
        os.mkdir(cls.mount)
        with open(cls.image, "wb") as f:
            f.truncate(192 << 20)
        sh("mkfs.ext4", "-q", "-O", "encrypt", cls.image)
        sh("mount", "-o", "loop", cls.image, cls.mount)
        cls.vault = os.path.join(cls.mount, "vault")
        os.mkdir(cls.vault)
        os.chown(cls.vault, ACCOUNT, ACCOUNT)
        cls.people = os.path.join(cls.vault, "People")
        cls.log = os.path.join(cls.tmp, "castled.log")
        cls.daemon = None
        cls.kept = {}

    @classmethod
    def tearDownClass(cls):
        if cls.daemon:
            cls.daemon.stop()
        subprocess.run(["umount", cls.mount], capture_output=True)
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def run_daemon(self, mode, vault=None):
        cls = type(self)
        if cls.daemon:
            cls.daemon.stop()
        cls.daemon = Daemon(vault or cls.vault, mode, cls.log).start()
        return cls.daemon

    def folder(self, person):
        return os.path.join(self.people, person)

    def tearDown(self):
        if self._outcome and not self._outcome.success and type(self).daemon:
            print("---- castled.log ----\n" + type(self).daemon.read_log(), flush=True)

    def test_01_a_box_not_set_up_for_it_is_as_it_always_was(self):
        daemon = self.run_daemon(None)
        owner = daemon.token()
        new_person(owner, "dad", "dad-password-1")
        dad = sign_in("dad", "dad-password-1")
        upload(dad, "dad", NAME_OUT, b"castle-text-outside-ZK4P " * 400)
        self.assertEqual(names(dad, "dad"), [NAME_OUT])
        self.assertEqual(state_of(self.folder("dad")), "plain")
        self.assertIn(NAME_OUT, os.listdir(self.folder("dad")))
        self.assertNotIn("kernel encryption", daemon.read_log())

    def test_02_a_new_space_is_protected_and_closed_until_its_person_signs_in(self):
        daemon = self.run_daemon("on")
        self.assertIn("kernel encryption: On; 0 protected, 1 not", daemon.read_log())
        owner = daemon.token()
        self.kept["recovery"] = new_person(owner, "mom", "mom-password-1")
        self.assertEqual(state_of(self.folder("mom")), "closed")
        # Dad's folder had a file before: it stays as it is, and keeps working.
        dad = sign_in("dad", "dad-password-1")
        self.assertEqual(names(dad, "dad"), [NAME_OUT])
        self.assertEqual(state_of(self.folder("dad")), "plain")
        call("POST", "/session/end", auth=dad)

    def test_03_her_devices_open_it_and_the_last_to_leave_closes_it(self):
        text = b"castle-text-inside-ZK4P " * 400
        phone = sign_in("mom", "mom-password-1", "phone")
        upload(phone, "mom", NAME_IN, text)
        self.assertEqual(state_of(self.folder("mom")), "open")
        self.assertEqual(names(phone, "mom"), [NAME_IN])
        self.assertEqual(download(phone, "mom", NAME_IN), text)
        laptop = sign_in("mom", "mom-password-1", "laptop")
        self.assertEqual(download(laptop, "mom", NAME_IN), text)
        # The phone signs out: the laptop still has it open.
        call("POST", "/session/end", auth=phone)
        self.assertEqual(state_of(self.folder("mom")), "open")
        self.assertEqual(download(laptop, "mom", NAME_IN), text)
        with self.assertRaises(Refused) as refused:
            names(phone, "mom")
        self.assertEqual(refused.exception.code, 401)
        # The laptop too: closed at once, to root and the daemon alike.
        call("POST", "/session/end", auth=laptop)
        self.assertEqual(state_of(self.folder("mom")), "closed")
        listed = os.listdir(self.folder("mom"))
        self.assertEqual(len(listed), 1)
        self.assertNotIn("castle-name", listed[0])
        with self.assertRaises(OSError):
            open(os.path.join(self.folder("mom"), listed[0]), "rb").read()
        with self.assertRaises(OSError):
            open(os.path.join(self.folder("mom"), "new.txt"), "wb")
        # Dad, signed in, cannot open it either: his key is not hers, and it is not his folder.
        dad = sign_in("dad", "dad-password-1")
        with self.assertRaises(Refused):
            names(dad, "mom")
        self.assertEqual(state_of(self.folder("mom")), "closed")
        call("POST", "/session/end", auth=dad)

    def test_04_where_her_file_names_are_on_the_drive_and_where_they_are_not(self):
        os.sync()
        # Her folder, closed: no file in it or beside it can be read to find the name.
        found = []
        for root, _, files in os.walk(self.vault):
            for name in files:
                path = os.path.join(root, name)
                try:
                    with open(path, "rb") as f:
                        if NAME_IN.encode() in f.read():
                            found.append(os.path.relpath(path, self.vault))
                except OSError:
                    pass
        print("the daemon's own records that hold her file's name:", sorted(found) or "none", flush=True)
        self.assertFalse([path for path in found if not path.startswith(".castle" + os.sep)], "outside the daemon's own records nothing readable holds it")
        with open(self.image, "rb") as f:
            raw = f.read()
        self.assertIn(NAME_OUT.encode(), raw, "the search works: dad's unprotected name is found")
        # The kernel layer covers People/mom, not what the daemon writes about it in .castle/.
        type(self).kept["records"] = sorted(found)
        if not found:
            self.assertNotIn(NAME_IN.encode(), raw)

    def test_05_a_file_still_open_keeps_it_closing_until_the_file_is_let_go(self):
        big = os.urandom(1 << 20) * 24
        session = sign_in("mom", "mom-password-1")
        upload(session, "mom", "film.bin", big)
        # A download that has only just begun: the daemon has the file open and waits to send.
        conn = http.client.HTTPConnection("127.0.0.1", PORT, timeout=120)
        conn.request("GET", "/api/v1/file?" + urllib.parse.urlencode({"path": "People/mom/film.bin"}), headers={"Authorization": f"Bearer {session}"})
        res = conn.getresponse()
        self.assertEqual(res.status, 200)
        got = res.read(65536)
        call("POST", "/session/end", auth=session)
        # The key is out. Only the file that was open is still readable, and only through it.
        self.assertEqual(state_of(self.folder("mom")), "closing")
        with self.assertRaises(OSError):
            open(os.path.join(self.folder("mom"), "new.txt"), "wb")
        got += res.read()
        conn.close()
        self.assertEqual(got, big, "the stream that was running finished whole")
        # The daemon asks again by itself and finishes closing.
        self.assertTrue(wait_for(lambda: state_of(self.folder("mom")) == "closed"), state_of(self.folder("mom")))
        # Signing in again while it is still closing opens it whole.
        session = sign_in("mom", "mom-password-1")
        conn = http.client.HTTPConnection("127.0.0.1", PORT, timeout=120)
        conn.request("GET", "/api/v1/file?" + urllib.parse.urlencode({"path": "People/mom/film.bin"}), headers={"Authorization": f"Bearer {session}"})
        res = conn.getresponse()
        res.read(65536)
        call("POST", "/session/end", auth=session)
        self.assertEqual(state_of(self.folder("mom")), "closing")
        session = sign_in("mom", "mom-password-1")
        self.assertEqual(names(session, "mom"), [NAME_IN, "film.bin"])
        self.assertEqual(state_of(self.folder("mom")), "open")
        res.read()
        conn.close()
        time.sleep(3)  # sweeps pass: she is signed in, so it stays open
        self.assertEqual(state_of(self.folder("mom")), "open")
        call("POST", "/session/end", auth=session)
        self.assertEqual(state_of(self.folder("mom")), "closed")

    def test_06_a_restart_of_the_daemon_keeps_a_signed_in_device_and_closes_the_rest(self):
        session = sign_in("mom", "mom-password-1")
        self.assertEqual(names(session, "mom"), [NAME_IN, "film.bin"])
        # The daemon is killed outright: the key is still in the kernel.
        self.daemon.stop(signal.SIGKILL)
        self.assertEqual(state_of(self.folder("mom")), "open")
        daemon = self.run_daemon("on")
        # Her device is still signed in (sessions are kept): nothing was closed, and it
        # goes on without signing in again.
        time.sleep(3)
        self.assertEqual(state_of(self.folder("mom")), "open")
        self.assertEqual(names(session, "mom"), [NAME_IN, "film.bin"])
        # Killed again, and this time her session is gone when it comes back (it ran out).
        self.daemon.stop(signal.SIGKILL)
        self.assertEqual(state_of(self.folder("mom")), "open")
        os.remove(os.path.join(self.vault, ".castle", "sessions.json"))
        daemon = self.run_daemon("on")
        self.assertTrue(wait_for(lambda: state_of(self.folder("mom")) == "closed"))
        self.assertIn("1 left open by an earlier run and closed now", daemon.read_log())
        with self.assertRaises(Refused):
            names(session, "mom")

    def test_07_a_restart_of_the_computer_and_a_device_still_signed_in(self):
        session = sign_in("mom", "mom-password-1")
        self.assertEqual(download(session, "mom", NAME_IN), b"castle-text-inside-ZK4P " * 400)
        self.daemon.stop()
        # Unmounting is what a restart of the computer does to the kernel's keys.
        sh("umount", self.mount)
        sh("mount", "-o", "loop", self.image, self.mount)
        self.assertEqual(state_of(self.folder("mom")), "closed")
        self.run_daemon("on")
        self.assertEqual(state_of(self.folder("mom")), "closed", "nothing opens until her device asks")
        self.assertEqual(download(session, "mom", NAME_IN), b"castle-text-inside-ZK4P " * 400)
        self.assertEqual(state_of(self.folder("mom")), "open")
        call("POST", "/session/end", auth=session)
        self.assertEqual(state_of(self.folder("mom")), "closed")

    def test_08_the_recovery_key_sets_a_new_password_and_opens_the_same_folder(self):
        with self.assertRaises(Refused):
            call("POST", "/people/recover", body={"name": "mom", "recovery": "0000-" * 15 + "0000", "password": "mom-password-2"})
        call("POST", "/people/recover", body={"name": "mom", "recovery": self.kept["recovery"], "password": "mom-password-2"})
        self.assertEqual(state_of(self.folder("mom")), "closed", "recovering signs no device in")
        with self.assertRaises(Refused):
            sign_in("mom", "mom-password-1")
        session = sign_in("mom", "mom-password-2")
        self.assertEqual(download(session, "mom", NAME_IN), b"castle-text-inside-ZK4P " * 400)
        self.assertEqual(state_of(self.folder("mom")), "open")
        # Changing the password with the old one: still the same folder, still open.
        call("POST", "/people/password", auth=session, body={"old": "mom-password-2", "new": "mom-password-1"})
        self.assertEqual(names(session, "mom"), [NAME_IN, "film.bin"])
        self.kept["mom"] = session

    def test_09_a_crash_of_the_daemon_is_not_dumped_where_crashes_go_to_a_program(self):
        cores = os.path.join(self.tmp, "cores")
        os.mkdir(cores)
        os.chmod(cores, 0o777)
        catcher = os.path.join(self.tmp, "catcher")
        with open(catcher, "w") as f:
            f.write(f"#!{sys.executable}\nimport sys\nopen({cores!r} + '/' + sys.argv[1] + '.core', 'wb').write(sys.stdin.buffer.read())\n")
        os.chmod(catcher, 0o755)
        with open("/proc/sys/kernel/core_pattern") as f:
            before = f.read()
        with open("/proc/sys/kernel/core_pattern", "w") as f:
            f.write(f"|{catcher} %p")
        try:
            # A program holding a secret, with a core limit of 0 and nothing else, as
            # LimitCORE=0 alone would leave the daemon: the kernel hands its memory over.
            crash = f"import os, resource\nresource.setrlimit(resource.RLIMIT_CORE, (0, 0))\nsecret = {MEMORY_MARK!r} + b'-live'\nos.abort()\n"
            limited = subprocess.Popen([sys.executable, "-c", crash], user=ACCOUNT, group=ACCOUNT)
            limited.wait()
            core = os.path.join(cores, f"{limited.pid}.core")
            self.assertTrue(wait_for(lambda: os.path.exists(core) and os.path.getsize(core) > 0), "the kernel did not hand a limit-0 crash to the program")
            time.sleep(1)
            with open(core, "rb") as f:
                self.assertIn(MEMORY_MARK + b"-live", f.read(), "and what it handed over holds the secret")

            # The same, with every kind of memory left out of dumps (coredump_filter 0, what
            # systemd's CoredumpFilter= sets): a dump is still handed over, without the secret.
            crash = f"import os\nopen('/proc/self/coredump_filter', 'w').write('0')\nsecret = {MEMORY_MARK!r} + b'-live'\nos.abort()\n"
            filtered = subprocess.Popen([sys.executable, "-c", crash], user=ACCOUNT, group=ACCOUNT)
            filtered.wait()
            core = os.path.join(cores, f"{filtered.pid}.core")
            self.assertTrue(wait_for(lambda: os.path.exists(core)))
            time.sleep(1)
            with open(core, "rb") as f:
                self.assertNotIn(MEMORY_MARK + b"-live", f.read())
            os.remove(core)

            # The daemon, with mom signed in (her space key is in its memory), no core limit.
            session = self.kept["mom"]
            self.assertEqual(names(session, "mom"), [NAME_IN, "film.bin"])
            pid = self.daemon.process.pid
            with open(f"/proc/{pid}/limits") as f:
                limit = [line for line in f if line.startswith("Max core file size")][0].split()
            self.assertEqual(limit[4], "unlimited", "nothing but the daemon's own request stands in the way here")
            # What the kernel shows of a process it will not dump: its /proc files are root's.
            # (An ordinary program of the same account keeps its own.)
            ordinary = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"], user=ACCOUNT, group=ACCOUNT)
            try:
                time.sleep(0.5)
                self.assertEqual(os.stat(f"/proc/{ordinary.pid}/environ").st_uid, ACCOUNT)
                self.assertEqual(os.stat(f"/proc/{pid}/environ").st_uid, 0)
            finally:
                ordinary.kill()
                ordinary.wait()
            os.kill(pid, signal.SIGABRT)
            self.daemon.process.wait(timeout=30)
            self.assertEqual(self.daemon.process.returncode, -signal.SIGABRT)
            time.sleep(3)
            self.assertEqual(os.listdir(cores), [f"{limited.pid}.core"], "the daemon's memory went nowhere")

            # A program it started is its own process and may be dumped: it holds no keys.
            child = subprocess.Popen([sys.executable, "-c", "import os; os.abort()"], user=ACCOUNT, group=ACCOUNT)
            child.wait()
            self.assertTrue(wait_for(lambda: os.path.exists(os.path.join(cores, f"{child.pid}.core"))))
        finally:
            with open("/proc/sys/kernel/core_pattern", "w") as f:
                f.write(before)
        # The crash left the key in the kernel; the next start closes it or keeps it for her.
        self.run_daemon("on")
        self.assertEqual(names(session, "mom"), [NAME_IN, "film.bin"])
        call("POST", "/session/end", auth=session)
        self.assertEqual(state_of(self.folder("mom")), "closed")

    def test_10_required_shuts_a_folder_that_is_not_protected_and_nothing_else(self):
        daemon = self.run_daemon("required")
        owner = daemon.token()
        dad = sign_in("dad", "dad-password-1")
        with self.assertRaises(Refused) as refused:
            download(dad, "dad", NAME_OUT)
        self.assertEqual(refused.exception.code, 403)
        self.assertIn("shut", refused.exception.text)
        with self.assertRaises(Refused):
            upload(dad, "dad", "more.txt", b"x")
        # Everything else of his still works, and mom's folder opens as before.
        self.assertTrue(call("GET", "/session", auth=dad))
        mom = sign_in("mom", "mom-password-1")
        self.assertEqual(names(mom, "mom"), [NAME_IN, "film.bin"])
        # Someone new gets a protected space.
        new_person(owner, "ana", "ana-password-1")
        self.assertEqual(state_of(self.folder("ana")), "closed")
        ana = sign_in("ana", "ana-password-1")
        upload(ana, "ana", "hers.txt", b"hers")
        self.assertEqual(download(ana, "ana", "hers.txt"), b"hers")
        for session in (dad, mom, ana):
            call("POST", "/session/end", auth=session)
        self.assertEqual(state_of(self.folder("mom")), "closed")
        self.assertEqual(state_of(self.folder("ana")), "closed")
        self.assertEqual(state_of(self.folder("dad")), "plain")

    def test_11_a_file_system_with_the_feature_off_makes_no_new_space(self):
        image, mount = os.path.join(self.tmp, "plain.img"), os.path.join(self.tmp, "plain")
        os.mkdir(mount)
        with open(image, "wb") as f:
            f.truncate(48 << 20)
        sh("mkfs.ext4", "-q", "-O", "^encrypt", image)
        sh("mount", "-o", "loop", image, mount)
        try:
            vault = os.path.join(mount, "vault")
            os.mkdir(vault)
            os.chown(vault, ACCOUNT, ACCOUNT)
            for mode in ("on", "required"):
                daemon = self.run_daemon(mode, vault)
                self.assertTrue(wait_for(lambda: "nothing can be protected here as things are" in daemon.read_log()))
                owner = daemon.token()
                name = f"leo-{mode}"
                first = f"first-{name}-password"
                call("POST", "/people/add", auth=owner, body={"name": name, "password": first})
                session = sign_in(name, first)
                with self.assertRaises(Refused) as refused:
                    call("POST", "/people/password", auth=session, body={"old": first, "new": "leo-password-1"})
                self.assertIn("was not made", refused.exception.text)
                # Nothing was half done: the first password still signs in, the new one does not.
                sign_in(name, first)
                with self.assertRaises(Refused):
                    sign_in(name, "leo-password-1")
                self.assertEqual(os.listdir(os.path.join(vault, "People", name)), [])
            self.daemon.stop()
            # The same box not set up for it: the space is made as it always was.
            daemon = self.run_daemon(None, vault)
            session = sign_in("leo-on", "first-leo-on-password")
            self.assertTrue(call("POST", "/people/password", auth=session, body={"old": "first-leo-on-password", "new": "leo-password-1"})["recovery"])
            self.daemon.stop()
        finally:
            type(self).daemon = None
            sh("umount", mount)

    def test_12_a_setting_that_is_not_one_stops_the_daemon(self):
        daemon = Daemon(self.vault, "requried", self.log).start(wait=False)
        self.assertEqual(daemon.process.wait(timeout=30), 2)
        self.assertIn("is not a setting", daemon.read_log())


if __name__ == "__main__":
    unittest.main()
