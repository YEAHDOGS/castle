//! Where a file sent to a folder on the box waits before it is added. It lands whole in the
//! box's own holding folder (on the SSD, beside the vault), its size and SHA-256 worked out
//! as it arrives. If the sender said what to expect, a file that differs is refused there.
//! Then it is copied into its folder under a hidden name, the copy is read back and hashed,
//! and only a copy that matches is given its real name. Nothing half written or damaged
//! ever shows up in the folder.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// What arrived: how many bytes and their SHA-256, in lowercase hex.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landed {
    pub size: u64,
    pub sha256: String,
}

/// Size and hash worked out a piece at a time, as the bytes go by.
#[derive(Default)]
pub struct Counter {
    size: u64,
    hash: Sha256,
}

impl Counter {
    pub fn add(&mut self, bytes: &[u8]) {
        self.size += bytes.len() as u64;
        self.hash.update(bytes);
    }

    pub fn finish(self) -> Landed {
        Landed { size: self.size, sha256: hex(&self.hash.finalize()) }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A file's size and hash, read from the disk.
pub fn measure(path: &Path) -> std::io::Result<Landed> {
    let mut file = std::fs::File::open(path)?;
    let mut counter = Counter::default();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(counter.finish());
        }
        counter.add(&buf[..n]);
    }
}

/// Whether what arrived is what the sender said it sent. Either may be left out.
pub fn check(landed: &Landed, size: Option<u64>, sha256: Option<&str>) -> Result<(), String> {
    if let Some(size) = size {
        if size != landed.size {
            return Err(format!("the file arrived with {} bytes, not {size}; send it again", landed.size));
        }
    }
    if let Some(want) = sha256.map(str::trim).filter(|s| !s.is_empty()) {
        if !want.eq_ignore_ascii_case(&landed.sha256) {
            return Err("the file arrived damaged (its SHA-256 does not match); send it again".into());
        }
    }
    Ok(())
}

/// Copies a landed file into `dir` under `part` (a hidden name), reads the copy back, and
/// renames it to `name` only when it matches what landed. The landed file is removed once the
/// copy is in place. On any failure the partial copy is removed and nothing is added.
pub fn commit(staged: &Path, landed: &Landed, dir: &Path, part: &str, name: &str) -> std::io::Result<PathBuf> {
    let part_path = dir.join(part);
    let done = (|| {
        {
            let mut from = std::fs::File::open(staged)?;
            let mut to = std::fs::File::create(&part_path)?;
            std::io::copy(&mut from, &mut to)?;
            to.flush()?;
            to.sync_all()?;
        }
        let copy = measure(&part_path)?;
        if &copy != landed {
            return Err(std::io::Error::other("the copy on the drive did not match what arrived; nothing was added"));
        }
        let final_path = dir.join(name);
        std::fs::rename(&part_path, &final_path)?;
        Ok(final_path)
    })();
    match done {
        Ok(path) => {
            let _ = std::fs::remove_file(staged);
            Ok(path)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&part_path);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("castle-landing-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn counts_and_hashes_as_the_bytes_go_by() {
        let mut c = Counter::default();
        c.add(b"ab");
        c.add(b"c");
        let landed = c.finish();
        assert_eq!(landed.size, 3);
        assert_eq!(landed.sha256, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn refuses_a_file_that_is_not_what_the_sender_said() {
        let landed = Landed { size: 3, sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into() };
        assert!(check(&landed, None, None).is_ok());
        assert!(check(&landed, Some(3), Some("BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD")).is_ok());
        assert!(check(&landed, Some(4), None).unwrap_err().contains("3 bytes"));
        assert!(check(&landed, None, Some("00")).unwrap_err().contains("damaged"));
    }

    #[test]
    fn a_matching_copy_gets_its_name_and_the_landed_file_goes() {
        let dir = scratch("ok");
        let staged = dir.join("staged");
        std::fs::write(&staged, b"photo bytes").unwrap();
        let landed = measure(&staged).unwrap();
        let folder = dir.join("Photos");
        std::fs::create_dir_all(&folder).unwrap();
        let path = commit(&staged, &landed, &folder, ".castle-upload-x.part", "beach.jpg").unwrap();
        assert_eq!(path, folder.join("beach.jpg"));
        assert_eq!(std::fs::read(&path).unwrap(), b"photo bytes");
        assert!(!staged.exists());
        assert!(!folder.join(".castle-upload-x.part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_copy_that_does_not_match_adds_nothing() {
        let dir = scratch("bad");
        let staged = dir.join("staged");
        std::fs::write(&staged, b"photo bytes").unwrap();
        // What "arrived" differs from what is on the disk, as a copy damaged on the way would.
        let landed = Landed { size: 11, sha256: "0".repeat(64) };
        let folder = dir.join("Photos");
        std::fs::create_dir_all(&folder).unwrap();
        let err = commit(&staged, &landed, &folder, ".castle-upload-y.part", "beach.jpg").unwrap_err();
        assert!(err.to_string().contains("did not match"));
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0, "nothing shows up in the folder");
        assert!(staged.exists(), "the landed file stays until the caller clears it");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
