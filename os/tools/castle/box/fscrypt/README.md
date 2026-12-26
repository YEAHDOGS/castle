# Kernel file encryption under each person's space

Castle seals the contents of every file in a person's private space itself
(`castled/src/space.rs`, XChaCha20-Poly1305 under the person's space key). That layer
stays exactly as it is. This folder adds the layer under it, done by the Linux kernel
(fscrypt, version 2 policies), and the checks for what on a Castle Host could leak a key.

Nothing here is installed or switched on anywhere yet. See "Rollout" and "What is not done".

| File | Goes to | Does |
|---|---|---|
| `castle-fscrypt` | `/opt/castle/bin/` | Protects, opens and closes a folder with the kernel's file encryption, moves a folder that already has files into a protected one, and checks a host. Python only, no package: it makes the kernel calls itself. |
| `castle-no-coredump.conf` | `/etc/systemd/system/castle.service.d/` | The kernel writes no core dump for `castled`, so a crash cannot put the keys in its memory on disk. |
| `test_castle_fscrypt.py` | | The tests. |
| `run-tests-in-vm.py` | | Runs the tests against a real kernel in a throwaway virtual machine with no disk and no network. |

## What each layer covers

For a person's folder `People/<id>/` on a drive that is switched off, unplugged, or in
someone else's computer:

| | Castle's own layer (today) | With the kernel layer under it |
|---|---|---|
| File contents | sealed | sealed, then encrypted again (AES-256-XTS) |
| File and folder names | readable | encrypted (AES-256-CTS, padded to 32 bytes) |
| Where a link points | readable | encrypted |
| How many files, their sizes, dates, owners, the shape of the folder tree | readable | readable |
| The person's id (the name of `People/<id>` itself) | readable | readable |

And while the Castle Host is running:

- Closed (nobody signed in as that person, or after a restart): the folder is ciphertext to
  every account, root and `castled` included. Names list as scrambled text; opening,
  reading or adding a file is refused by the kernel.
- Open (their key is in the kernel): any program that the file permissions let in sees the
  names. The contents it reads are still Castle's sealed files, which need the person's
  space key again to open. The kernel layer is not a wall between accounts on a running
  Castle Host; file permissions and `castle.service`'s sandbox are.

The key the kernel gets is made from the person's existing space key, so nothing new has
to be remembered, written down or backed up:

```text
password ──Argon2id──┐
                     ├─ opens ─> space key (32 random bytes, people.rs)   <- unchanged
recovery key ────────┘                │
                                      ├─> seals file contents (space.rs)  <- unchanged
                                      └─ HKDF-SHA512 ─> 64-byte key ─> kernel (this folder)
```

Signing in with the password, or resetting it with the recovery key, opens the same space
key, so both open the kernel layer too. Changing a password changes nothing on disk.
Losing both the password and the recovery key loses the files, as before.

## What it does not cover

- Anything outside `People/<id>/`: shared spaces, the Open folder, torrents, and the vault's
  own records in `.castle/` (accounts, sessions, logs, contacts, messages). Those are
  needed with nobody signed in, so no person's key can cover them; that takes a key of the
  Castle Host's own (see "What is not done").
- The storage drive with NTFS. The kernel has no file encryption for it, and it stays
  read-only.
- A Castle Host that is running with the person signed in, against someone with root on it. Nothing
  on the machine can stop that; `space.rs` says the same.
- Sizes, counts and dates, listed above.
- Blocks a file used before it was protected. `migrate` keeps the old folder, and even after
  a person removes it, its blocks stay on the drive until something writes over them. For a
  person's space those blocks hold names and already-sealed contents, not readable files.

### About quantum computers

No claim is made that this is "quantum-proof". What can be said: the kernel layer uses no
public-key cryptography at all, only AES-256, HMAC-SHA512 and a 256-bit random key, and the
known quantum attack on those (Grover's search) leaves a 256-bit key with the work of a
128-bit one. Nobody has certified this setup against anything.

## What was tested, and where

`run-tests-in-vm.py` on Ubuntu's 7.0.0-44 `generic` kernel under QEMU, 17 tests, all
passing, the kernel ones run as an account with no powers (as `castled` is):

- protect, write, close, open; a file written by Castle's own layer comes back byte for byte
- after closing, root itself cannot list real names, read a file or add one
- the raw bytes of the drive hold neither a file's name, its contents, nor where a link
  points, while a file written beside the protected folder is found by the same search
- after unmounting (what a restart or a pulled drive does) nothing is open
- a wrong key is refused before the kernel is given it; one person's key does not open
  another's folder
- the key's identifier worked out here is the one the kernel works out
- a folder with files is never protected in place; `migrate` copies, compares every file by
  SHA-256, swaps, keeps the old folder, and keeps modes, owners, dates and links
- closing while a file is still open says so (exit 3) and finishes once it is closed
- a link in place of a folder is not followed; no output of any command contains the key
- the key derivation (HKDF-SHA512) matches OpenSSL's

Also done: `castle-fscrypt check` run on the first Castle Host, read-only, from an account with no
powers; and `castle-no-coredump.conf` tried on a throwaway unit under systemd (the core
limit reads 0).

Not tested: the Castle Host's own kernel (7.3, Arch) running the write tests; f2fs; `castled`
calling any of this (it does not yet); the calls from inside `castle.service`'s sandbox;
running out of disk in the middle of `migrate`.

## What the first Castle Host says today

From `castle-fscrypt check`, changing nothing:

- Kernel: has fscrypt for ext4. Good as it is.
- The data drive (ext4, where the vault is): can do it, but the file system's `encrypt`
  feature is off. One command as root switches it on (below).
- The NTFS storage drive: cannot be protected, stays as it is.
- **Swap is a plain partition.** Keys and opened files in memory can be written to it
  readable. This weakens Castle's existing layer too, today.
- **Core dumps of `castled` are kept** (limit unlimited, collected by systemd-coredump). A
  crash would save its memory, keys included, to the system disk.
- Hibernation is masked, so memory is not written out that way. No TPM is seen.

## Rollout

Each step is a change on a real Castle Host and waits for the owner to say so. Steps 1 and 2 help
today's encryption and need nothing else.

1. **Core dumps** (safe, undone by deleting the file):

   ```sh
   install -D -m 644 castle-no-coredump.conf /etc/systemd/system/castle.service.d/castle-no-coredump.conf
   systemctl daemon-reload && systemctl restart castle
   ls /var/lib/systemd/coredump/     # old dumps of castled, if any: look, then remove them
   ```

2. **Swap.** Simplest is none, if the Castle Host has the memory: `swapoff -a` and take the line out
   of `/etc/fstab`. To keep it, encrypt it with a new random key each start
   (`/etc/crypttab`). That line overwrites whatever partition it names at every start, so it
   must name the partition by `PARTUUID`, never by `/dev/sdX`: drive letters on this Castle Host
   have already moved once, and the wrong letter would be the storage drive.

3. **Install the tool** and look: `install -m 755 castle-fscrypt /opt/castle/bin/`, then
   `castle-fscrypt check <vault>/People`.

4. **Switch the feature on** for the vault's file system, once, as root, with a backup of
   the vault first: `tune2fs -O encrypt <device>` (the device `check` names). It works on a
   mounted drive and changes no existing file. It cannot simply be switched off again, and
   a computer whose kernel has no fscrypt (or e2fsprogs older than 1.43) will no longer
   mount that drive. Do not do it to a file system that holds `/boot` without checking the
   boot loader first; the vault's drive does not.

5. **Try it for real** on the Castle Host before any person's folder: an empty test folder beside
   `People`, `protect`, write, `lock`, `status`, `unlock` with a made-up key, then remove
   the test folder.

6. **castled does the rest** (not written yet, see below): protect a person's folder when
   their space is made, open it when they sign in, close it when their last session ends,
   and `migrate` the people who already have files.

Going back: `migrate` leaves each old folder beside the new one until a person removes it,
and a protected folder can always be copied out to a plain one while it is open.

## For whoever wires this into castled

The tool needs no root: version 2 keys can be added by an ordinary account for folders it
owns, and the tests run it that way. It is meant to be run by `castled` as the `castle`
account, with the key on standard input (inside `castle.service`'s sandbox is not tried yet):

```sh
castle-fscrypt protect --key-file - People/<id>     # the folder must be empty
castle-fscrypt unlock  --key-file - People/<id>     # exit 4: not this folder's key
castle-fscrypt lock    People/<id>                  # exit 3: files still open, close them and call again
castle-fscrypt status  --json People/<id>
```

The input is the person's 32-byte space key (64 hex digits or raw). To make the same calls
from Rust instead, the three kernel calls and their layouts are at the top of
`castle-fscrypt`, and the key is:

```text
kernel key = HKDF-SHA512(key = space key, salt = "castle-fscrypt-v1",
                         info = "person-space master key", 64 bytes)
check:  space key 0102…1f20 (the bytes 1 to 32)  ->  key identifier 076431f6972f212f570672df8c3c330a
```

Things the daemon has to live with:

- A closed folder cannot be listed, read, copied or checksummed by anyone. Backups and
  `castle-checksums` see a person's files only while that person is signed in, or must skip
  them. Sizes can still be counted, and a closed folder can still be deleted.
- `People/` itself and the vault root must stay unprotected: the kernel does not allow a
  folder under one key inside a folder under another.
- Hard links and moves between a protected folder and anywhere else are refused by the
  kernel (a move becomes copy and delete, which castled already does into and out of a
  sealed space).
- `lock` only finishes when no file in the folder is open. A film still playing keeps it
  readable until the stream ends.
- After a restart of `castled` alone, keys stay in the kernel. On start it should close
  every protected folder that has no live session.
- Each open folder counts against the account's kernel key limit
  (`/proc/sys/kernel/keys/maxkeys`, 200 by default).
- Python cannot promise a key is wiped from its memory; it is overwritten where it can be.
  A Rust version should zero it properly.

## What is not done

- `castled` does not call any of this. Until it does, no person's folder is protected, on
  any Castle Host. That change belongs with the storage work in `castled/src`.
- No key of the Castle Host's own for `.castle/` and the shared folders. The same tool can protect
  and open such a folder, but the key has to come from somewhere other than the drive it
  protects. The first Castle Host has no TPM visible, so today that would be a file on the system
  disk, which protects the data drive when it is carried off alone and nothing more. Not
  built, not tested.
- Whole-drive encryption (LUKS) hides sizes and the folder tree too, but an existing drive
  has to be emptied and made again for it. Worth doing for a new drive, before data goes on.
- Nothing above has been done on the Castle Host: no feature switched, no file installed.

## Running the tests

```sh
python3 -m unittest -v test_castle_fscrypt            # the arithmetic; runs anywhere
python3 run-tests-in-vm.py --kernel <vmlinuz> --out <folder> --run     # the kernel tests
```

As root on a spare Linux machine with fscrypt, `CASTLE_FSCRYPT_TEST_MOUNT=1` runs the kernel
tests directly; they make and mount small disk images in a temporary folder and touch no
other disk. Not on a Castle Host.
