"""Security gate #15 (padding oracle): a tampered vault file is refused
with one error, before anything is decrypted.

Run: python3 -m unittest test_vault_lock   (from this folder; needs openssl)
"""

import os
import secrets
import shutil
import tempfile
import unittest

import vault_lock
from vault_lock import VaultLockError

HMAC_ERROR = "HMAC mismatch"
BLOCK = 16


@unittest.skipUnless(shutil.which("openssl"), "needs the openssl command")
class TamperedVaultTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="castle-vault-test-")
        self.src = os.path.join(self.tmp, "vault")
        os.makedirs(os.path.join(self.src, "notes"))
        with open(os.path.join(self.src, "notes", "a.txt"), "wb") as f:
            f.write(b"something worth keeping\n" * 40)
        with open(os.path.join(self.src, "b.bin"), "wb") as f:
            f.write(secrets.token_bytes(777))
        self.key = secrets.token_bytes(32)
        self.header, self.ct = vault_lock._seal_plaintext(self.src, "keyfile", self.key)
        self.decrypts = 0
        real = vault_lock._openssl

        def counting(args, data=None):
            if args[:2] == ["enc", "-d"]:
                self.decrypts += 1
            return real(args, data)

        vault_lock._openssl = counting
        self.addCleanup(setattr, vault_lock, "_openssl", real)

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def open(self, header=None, ct=None, key=None):
        return vault_lock._open_ciphertext(header or self.header, self.ct if ct is None else ct,
                                           "keyfile", key or self.key)

    def assert_refused_before_decrypt(self, **kw):
        with self.assertRaises(VaultLockError) as caught:
            self.open(**kw)
        self.assertIn(HMAC_ERROR, str(caught.exception))
        self.assertEqual(self.decrypts, 0, "a tampered file reached the decryption step")

    def test_untouched_file_opens(self):
        self.assertTrue(self.open())
        self.assertEqual(self.decrypts, 1)

    def test_written_and_read_back_opens(self):
        path = os.path.join(self.tmp, "v.castle")
        vault_lock._write_locked(path, self.header, self.ct)
        header, ct = vault_lock._read_locked(path)
        self.assertEqual(ct, self.ct)
        self.assertTrue(self.open(header=header, ct=ct))

    def test_every_change_to_the_padding_block_gets_the_one_error(self):
        # A padding oracle changes the last two blocks and watches for a
        # different error. Every byte of them, any value: always the same answer.
        for pos in range(len(self.ct) - 2 * BLOCK, len(self.ct)):
            for flip in (0x01, 0x80, 0xFF):
                bad = bytearray(self.ct)
                bad[pos] ^= flip
                self.assert_refused_before_decrypt(ct=bytes(bad))

    def test_cut_short_or_grown_files_get_the_one_error(self):
        for ct in (self.ct[:-1], self.ct[:-BLOCK], self.ct + b"\x00",
                   self.ct + secrets.token_bytes(BLOCK), b""):
            self.assert_refused_before_decrypt(ct=ct)

    def test_wrong_key_gets_the_one_error(self):
        self.assert_refused_before_decrypt(key=secrets.token_bytes(32))

    def test_changed_iv_is_refused_and_returns_nothing(self):
        # The HMAC covers the ciphertext, not the header, so a changed IV is
        # caught one step later by the tarball hash. It cannot act as a padding
        # oracle (the IV only touches the first block, padding is in the last).
        header = dict(self.header)
        iv = bytearray(bytes.fromhex(header["iv"]))
        iv[0] ^= 0x01
        header["iv"] = iv.hex()
        with self.assertRaises(VaultLockError) as caught:
            self.open(header=header)
        self.assertIn("tarball hash mismatch", str(caught.exception))


if __name__ == "__main__":
    unittest.main()
