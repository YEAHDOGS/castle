//! Private spaces, encrypted: each person's `People/<id>/` is kept on disk as ciphertext
//! that only their key opens, and the box keeps that key nowhere it could read by itself.
//!
//! The key. Every person gets a random 32-byte space key when their account is made. It is
//! kept twice, each time sealed: once under a key made from their password (Argon2id), and
//! once under a recovery key shown to them once, to write down. Signing in with the password
//! opens it; the box then seals it again for that one device, under a key made from the
//! device's session (which the box keeps only a hash of). So while she is signed in, her
//! device's requests carry what opens her files; the box at rest, the admin, and anyone with
//! root and the disk hold only sealed keys. (Someone with root watching the box's memory
//! while she uses it could still take it: nothing on a machine you do not control can stop
//! that.) Forgetting the password and losing the recovery key loses the files.
//!
//! The files. A file is a header (magic and a random 16-byte file nonce) followed by
//! 64 KiB chunks, each sealed with XChaCha20-Poly1305 under the space key, the nonce being
//! the file nonce and the chunk's number; the last chunk is marked, so a file cut short
//! does not open. Any byte range can be read by opening only the chunks it covers, so a
//! film streams and seeks as before. File names are not encrypted yet.

use std::io::{self, Read, Seek, SeekFrom, Write};

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

pub const MAGIC: &[u8; 6] = b"CSTLE1";
const FILE_NONCE: usize = 16;
pub const HEADER: u64 = (MAGIC.len() + FILE_NONCE) as u64;
pub const CHUNK: usize = 64 * 1024;
const TAG: usize = 16;
const SEALED_CHUNK: u64 = (CHUNK + TAG) as u64;
const LAST: &[u8] = b"last";
pub const KEY_BYTES: usize = 32;

pub type Key = [u8; KEY_BYTES];

pub fn random_key() -> Key {
    let mut key = [0u8; KEY_BYTES];
    getrandom::fill(&mut key).expect("the operating system provides randomness");
    key
}

fn cipher(key: &Key) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new(key.into())
}

fn chunk_nonce(file_nonce: &[u8; FILE_NONCE], index: u64) -> XNonce {
    let mut nonce = [0u8; 24];
    nonce[..FILE_NONCE].copy_from_slice(file_nonce);
    nonce[FILE_NONCE..].copy_from_slice(&index.to_be_bytes());
    nonce.into()
}

/// Seals a small value (a key) under `key`: a random 24-byte nonce, then the ciphertext.
pub fn seal(key: &Key, plain: &[u8]) -> Vec<u8> {
    let mut nonce = [0u8; 24];
    getrandom::fill(&mut nonce).expect("the operating system provides randomness");
    let mut out = nonce.to_vec();
    out.extend(cipher(key).encrypt(&nonce.into(), plain).expect("sealing cannot fail"));
    out
}

pub fn open(key: &Key, sealed: &[u8]) -> Option<Vec<u8>> {
    if sealed.len() < 24 + TAG {
        return None;
    }
    let (nonce, body) = sealed.split_at(24);
    let nonce = XNonce::try_from(nonce).ok()?;
    cipher(key).decrypt(&nonce, body).ok()
}

/// A key from a password: Argon2id over the password and a salt kept beside it.
pub fn key_from_password(password: &str, salt: &[u8]) -> Option<Key> {
    let mut key = [0u8; KEY_BYTES];
    argon2::Argon2::default().hash_password_into(password.as_bytes(), salt, &mut key).ok()?;
    Some(key)
}

/// A key from a device's session secret, for sealing the space key to that device.
pub fn key_from_session(secret: &str) -> Key {
    use sha2::Digest;
    let mut hasher = sha2::Sha256::new();
    hasher.update(b"castle space key for a session\0");
    hasher.update(secret.as_bytes());
    hasher.finalize().into()
}

/// The plain size of an encrypted file of `sealed` bytes (0 for one too short to be one).
pub fn plain_len(sealed: u64) -> u64 {
    if sealed < HEADER + TAG as u64 {
        return 0;
    }
    let body = sealed - HEADER;
    let chunks = body.div_ceil(SEALED_CHUNK);
    body - chunks * TAG as u64
}

/// Whether the file at `path` starts like an encrypted one.
pub fn is_sealed_file(path: &std::path::Path) -> bool {
    let mut head = [0u8; 6];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok() && &head == MAGIC
}

/// Writes plain bytes as an encrypted file, a chunk at a time. Call `finish` at the end:
/// it seals the last chunk (an empty file still has one).
pub struct Sealer<W: Write> {
    out: W,
    cipher: XChaCha20Poly1305,
    file_nonce: [u8; FILE_NONCE],
    index: u64,
    buf: Vec<u8>,
}

impl<W: Write> Sealer<W> {
    pub fn new(mut out: W, key: &Key) -> io::Result<Self> {
        let mut file_nonce = [0u8; FILE_NONCE];
        getrandom::fill(&mut file_nonce).map_err(|_| io::Error::other("no randomness"))?;
        out.write_all(MAGIC)?;
        out.write_all(&file_nonce)?;
        Ok(Self { out, cipher: cipher(key), file_nonce, index: 0, buf: Vec::with_capacity(CHUNK) })
    }

    fn seal_chunk(&mut self, last: bool) -> io::Result<()> {
        let nonce = chunk_nonce(&self.file_nonce, self.index);
        let sealed = self
            .cipher
            .encrypt(&nonce, Payload { msg: &self.buf, aad: if last { LAST } else { b"" } })
            .map_err(|_| io::Error::other("could not encrypt"))?;
        self.out.write_all(&sealed)?;
        self.index += 1;
        self.buf.clear();
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<W> {
        self.seal_chunk(true)?;
        self.out.flush()?;
        Ok(self.out)
    }
}

impl<W: Write> Write for Sealer<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut rest = data;
        while !rest.is_empty() {
            // A full chunk is sealed only once more follows, so the last one is always marked.
            if self.buf.len() == CHUNK {
                self.seal_chunk(false)?;
            }
            let take = (CHUNK - self.buf.len()).min(rest.len());
            self.buf.extend_from_slice(&rest[..take]);
            rest = &rest[take..];
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

/// Reads an encrypted file as plain bytes, seeking anywhere: only the chunks a read covers
/// are opened. A chunk that does not open (changed, cut short, the wrong key) is an error.
pub struct Opener<R: Read + Seek> {
    inner: R,
    cipher: XChaCha20Poly1305,
    file_nonce: [u8; FILE_NONCE],
    chunks: u64,
    len: u64,
    pos: u64,
    /// The chunk opened last: (index, plain bytes).
    cached: Option<(u64, Vec<u8>)>,
}

impl<R: Read + Seek> Opener<R> {
    pub fn new(mut inner: R, key: &Key) -> io::Result<Self> {
        let sealed = inner.seek(SeekFrom::End(0))?;
        inner.seek(SeekFrom::Start(0))?;
        let mut head = [0u8; HEADER as usize];
        inner.read_exact(&mut head).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "not an encrypted file"))?;
        if &head[..MAGIC.len()] != MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not an encrypted file"));
        }
        let mut file_nonce = [0u8; FILE_NONCE];
        file_nonce.copy_from_slice(&head[MAGIC.len()..]);
        let chunks = (sealed - HEADER).div_ceil(SEALED_CHUNK).max(1);
        Ok(Self { inner, cipher: cipher(key), file_nonce, chunks, len: plain_len(sealed), pos: 0, cached: None })
    }

    /// The plain size.
    pub fn len(&self) -> u64 {
        self.len
    }

    fn chunk(&mut self, index: u64) -> io::Result<&[u8]> {
        if self.cached.as_ref().is_none_or(|(i, _)| *i != index) {
            self.inner.seek(SeekFrom::Start(HEADER + index * SEALED_CHUNK))?;
            let mut sealed = Vec::with_capacity(SEALED_CHUNK as usize);
            (&mut self.inner).take(SEALED_CHUNK).read_to_end(&mut sealed)?;
            let last = index + 1 == self.chunks;
            let plain = self
                .cipher
                .decrypt(&chunk_nonce(&self.file_nonce, index), Payload { msg: &sealed, aad: if last { LAST } else { b"" } })
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "this file does not open with this key"))?;
            self.cached = Some((index, plain));
        }
        Ok(&self.cached.as_ref().expect("just filled").1)
    }
}

impl<R: Read + Seek> Read for Opener<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len || out.is_empty() {
            return Ok(0);
        }
        let index = self.pos / CHUNK as u64;
        let offset = (self.pos % CHUNK as u64) as usize;
        let chunk = self.chunk(index)?;
        let take = (chunk.len().saturating_sub(offset)).min(out.len());
        out[..take].copy_from_slice(&chunk[offset..offset + take]);
        self.pos += take as u64;
        Ok(take)
    }
}

impl<R: Read + Seek> Seek for Opener<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let next = match to {
            SeekFrom::Start(n) => n as i128,
            SeekFrom::End(d) => self.len as i128 + d as i128,
            SeekFrom::Current(d) => self.pos as i128 + d as i128,
        };
        if next < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"));
        }
        self.pos = next as u64;
        Ok(self.pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sealed(key: &Key, plain: &[u8]) -> Vec<u8> {
        let mut sealer = Sealer::new(Vec::new(), key).unwrap();
        sealer.write_all(plain).unwrap();
        sealer.finish().unwrap()
    }

    #[test]
    fn what_goes_in_comes_out_at_every_size_and_from_anywhere() {
        let key = random_key();
        for size in [0usize, 1, CHUNK - 1, CHUNK, CHUNK + 1, 3 * CHUNK + 777] {
            let plain: Vec<u8> = (0..size).map(|i| (i * 31 % 251) as u8).collect();
            let file = sealed(&key, &plain);
            assert_eq!(plain_len(file.len() as u64), size as u64, "size {size}");
            let mut opener = Opener::new(io::Cursor::new(&file), &key).unwrap();
            let mut back = Vec::new();
            opener.read_to_end(&mut back).unwrap();
            assert_eq!(back, plain, "size {size}");
            if size > 10 {
                // A range from the middle, as a player asks for it.
                let start = size / 3;
                opener.seek(SeekFrom::Start(start as u64)).unwrap();
                let mut part = vec![0u8; (size - start).min(5000)];
                opener.read_exact(&mut part).unwrap();
                assert_eq!(part, plain[start..start + part.len()]);
            }
        }
    }

    #[test]
    fn the_wrong_key_a_changed_byte_or_a_cut_opens_nothing() {
        let key = random_key();
        let plain = vec![7u8; 2 * CHUNK + 5];
        let file = sealed(&key, &plain);
        let read_all = |bytes: &[u8], key: &Key| -> io::Result<Vec<u8>> {
            let mut out = Vec::new();
            Opener::new(io::Cursor::new(bytes), key)?.read_to_end(&mut out)?;
            Ok(out)
        };
        assert!(read_all(&file, &random_key()).is_err());
        let mut changed = file.clone();
        changed[HEADER as usize + 10] ^= 1;
        assert!(read_all(&changed, &key).is_err());
        // Cut after the first whole chunk: the one left is not marked last.
        let cut = &file[..(HEADER + SEALED_CHUNK) as usize];
        assert!(read_all(cut, &key).is_err());
        assert!(!file.windows(16).any(|w| w == &plain[..16]), "nothing of the plain bytes is on disk");
    }

    #[test]
    fn a_key_sealed_under_a_password_opens_with_it_alone() {
        let space = random_key();
        let salt = [9u8; 16];
        let by_password = seal(&key_from_password("family pictures", &salt).unwrap(), &space);
        assert_eq!(open(&key_from_password("family pictures", &salt).unwrap(), &by_password).unwrap(), space);
        assert!(open(&key_from_password("wrong", &salt).unwrap(), &by_password).is_none());
        let by_session = seal(&key_from_session("abc"), &space);
        assert_eq!(open(&key_from_session("abc"), &by_session).unwrap(), space);
        assert!(open(&key_from_session("abd"), &by_session).is_none());
    }

    /// What Castle 0.1.0 wrote (argon2 0.5, chacha20poly1305 0.10) must open for good: a
    /// newer release of either crate that made another key or read a chunk differently would
    /// shut everyone out of their own files. The values below came from those versions.
    #[test]
    fn what_an_older_castle_sealed_still_opens() {
        let unhex = |text: &str| -> Vec<u8> { (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect() };
        let salt: Vec<u8> = (1u8..=16).collect();
        let from_password = key_from_password("correct horse battery", &salt).unwrap();
        assert_eq!(from_password.to_vec(), unhex("a903209fd0415c69b5146e616e054b4c1fdce3da6ca3860429031baba8361793"));

        let key: Key = std::array::from_fn(|i| (i as u8) * 3 + 1);
        let kept = unhex("c8c7c6c5c4c3c2c1c0bfbebdbcbbbab9b8b7b6b5b4b3b2b12aaf8e011ddbedcc3357f0ce9209191aa1250e6c6ae6f882e56c37a523768aa237");
        assert_eq!(open(&key, &kept).unwrap(), b"a key kept sealed");

        // A whole file of one chunk: the header, then the chunk marked last.
        let mut file = MAGIC.to_vec();
        file.extend((0..FILE_NONCE).map(|i| 100 + i as u8));
        file.extend(unhex("9497434038ddc0897f96a2df8b47cce3b1d1226b20c8dfc7bd9f0be2ee8cde8cc4fd45cecf0df316"));
        let mut back = Vec::new();
        Opener::new(io::Cursor::new(&file), &key).unwrap().read_to_end(&mut back).unwrap();
        assert_eq!(back, b"the last chunk of a file");
    }
}
