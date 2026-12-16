//! Checksums for backups (backups.rs, backup_send.rs): SHA-256, MD5 and CRC32 worked out in
//! one read of a file, the checksum lists a folder ships with read and checked, and the
//! SHA256SUMS / MD5SUMS a backup leaves beside its data.
//!
//! MD5 and CRC32 are written here rather than taken from a crate: each is a page of
//! well-known arithmetic, checked below against the published test values, and the box
//! keeps its outside code small (sha2 is already in). MD5 is not for security here, only
//! for agreeing with the `.md5` lists that come with downloads; SHA-256 is what decides.
//!
//! The lists read are the common ones: `*.md5` and `MD5SUMS`, `*.sha256` and `SHA256SUMS`
//! (GNU style `hash  name` or `hash *name`, and BSD style `MD5 (name) = hash`), and `*.sfv`
//! (`name CRC32`). A name in a list is relative to the list's own folder and may climb out
//! of it (`*..\fg-01.bin` in a list kept in `MD5\`), with either slash; one that climbs out
//! of the folder being sent is not followed.

use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};

// ---------------------------------------------------------------------------------------
// MD5 (RFC 1321)
// ---------------------------------------------------------------------------------------

const MD5_SHIFT: [u32; 64] = [
    7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21,
    6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
];

/// floor(abs(sin(i + 1)) * 2^32), as the RFC lists them.
const MD5_K: [u32; 64] = [
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
    0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
    0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
    0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1, 0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
];

/// MD5 worked out a piece at a time.
#[derive(Clone)]
pub struct Md5 {
    state: [u32; 4],
    block: [u8; 64],
    filled: usize,
    length: u64,
}

impl Default for Md5 {
    fn default() -> Self {
        Self { state: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476], block: [0; 64], filled: 0, length: 0 }
    }
}

impl Md5 {
    pub fn update(&mut self, mut bytes: &[u8]) {
        self.length = self.length.wrapping_add(bytes.len() as u64);
        if self.filled > 0 {
            let take = (64 - self.filled).min(bytes.len());
            self.block[self.filled..self.filled + take].copy_from_slice(&bytes[..take]);
            self.filled += take;
            bytes = &bytes[take..];
            if self.filled < 64 {
                return;
            }
            let block = self.block;
            self.compress(&block);
            self.filled = 0;
        }
        let mut chunks = bytes.chunks_exact(64);
        for chunk in &mut chunks {
            self.compress(chunk.try_into().expect("64 bytes"));
        }
        let rest = chunks.remainder();
        self.block[..rest.len()].copy_from_slice(rest);
        self.filled = rest.len();
    }

    pub fn finish(mut self) -> [u8; 16] {
        let bits = self.length.wrapping_mul(8);
        self.update(&[0x80]);
        while self.filled != 56 {
            self.update(&[0]);
        }
        self.update(&bits.to_le_bytes());
        let mut out = [0u8; 16];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut m = [0u32; 16];
        for (i, word) in m.iter_mut().enumerate() {
            *word = u32::from_le_bytes(block[i * 4..i * 4 + 4].try_into().expect("4 bytes"));
        }
        let [mut a, mut b, mut c, mut d] = self.state;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(MD5_K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(MD5_SHIFT[i]));
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
    }
}

// ---------------------------------------------------------------------------------------
// CRC32 (the one zip and .sfv use: IEEE, reflected, 0xEDB88320)
// ---------------------------------------------------------------------------------------

const fn crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}

static CRC_TABLE: [u32; 256] = crc_table();

#[derive(Clone, Default)]
pub struct Crc32 {
    value: u32,
}

impl Crc32 {
    pub fn update(&mut self, bytes: &[u8]) {
        let mut c = !self.value;
        for &b in bytes {
            c = CRC_TABLE[((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
        }
        self.value = !c;
    }

    pub fn finish(&self) -> u32 {
        self.value
    }
}

// ---------------------------------------------------------------------------------------
// All three in one read
// ---------------------------------------------------------------------------------------

/// A file's size and checksums, in lowercase hex (CRC32 as 8 digits).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Hashes {
    pub size: u64,
    pub sha256: String,
    pub md5: String,
    pub crc32: String,
}

#[derive(Default, Clone)]
pub struct Hasher {
    size: u64,
    sha: Sha256,
    md5: Md5,
    crc: Crc32,
}

impl Hasher {
    pub fn update(&mut self, bytes: &[u8]) {
        self.size += bytes.len() as u64;
        self.sha.update(bytes);
        self.md5.update(bytes);
        self.crc.update(bytes);
    }

    pub fn finish(self) -> Hashes {
        Hashes { size: self.size, sha256: hex(&self.sha.finalize()), md5: hex(&self.md5.finish()), crc32: format!("{:08x}", self.crc.finish()) }
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Reads all of `reader`, telling `progress` the bytes of each read as they go by. `stop`
/// is asked between reads; when it says so, the read ends with `Interrupted`.
pub fn hash_reader(mut reader: impl Read, mut progress: impl FnMut(u64), stop: &dyn Fn() -> bool) -> std::io::Result<Hashes> {
    let mut hasher = Hasher::default();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if stop() {
            return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "stopped"));
        }
        let n = match reader.read(&mut buf) {
            Ok(0) => return Ok(hasher.finish()),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        hasher.update(&buf[..n]);
        progress(n as u64);
    }
}

pub fn hash_file(path: &Path, progress: impl FnMut(u64), stop: &dyn Fn() -> bool) -> std::io::Result<Hashes> {
    hash_reader(std::fs::File::open(path)?, progress, stop)
}

// ---------------------------------------------------------------------------------------
// Checksum lists
// ---------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Algo {
    Md5,
    Sha256,
    Crc32,
}

impl Algo {
    pub fn name(self) -> &'static str {
        match self {
            Algo::Md5 => "MD5",
            Algo::Sha256 => "SHA-256",
            Algo::Crc32 => "CRC32",
        }
    }

    fn hex_len(self) -> usize {
        match self {
            Algo::Md5 => 32,
            Algo::Sha256 => 64,
            Algo::Crc32 => 8,
        }
    }

    /// This algorithm's value among a file's hashes.
    pub fn of(self, h: &Hashes) -> &str {
        match self {
            Algo::Md5 => &h.md5,
            Algo::Sha256 => &h.sha256,
            Algo::Crc32 => &h.crc32,
        }
    }
}

/// The kind of checksum list a file is, by its name; None for any other file.
pub fn list_kind(name: &str) -> Option<Algo> {
    let lower = name.to_ascii_lowercase();
    if lower == "md5sums" || lower.ends_with(".md5") {
        Some(Algo::Md5)
    } else if lower == "sha256sums" || lower.ends_with(".sha256") || lower.ends_with(".sha256sum") {
        Some(Algo::Sha256)
    } else if lower.ends_with(".sfv") {
        Some(Algo::Crc32)
    } else {
        None
    }
}

/// One line of a list: the name as written and the value it should have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub line: usize,
    pub name: String,
    pub want: String,
}

fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Reads a list's lines. Comments (`;` or `#`), blank lines and lines that are not this
/// kind of list are passed over.
pub fn parse_list(algo: Algo, text: &str) -> Vec<Line> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches(['\r', '\n']);
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
            continue;
        }
        let found = match algo {
            Algo::Crc32 => trimmed.trim_end().rsplit_once(|c: char| c.is_whitespace()).and_then(|(name, crc)| is_hex(crc, 8).then(|| (name.trim_end().to_string(), crc.to_string()))),
            _ => gnu_line(algo, trimmed).or_else(|| bsd_line(algo, trimmed)),
        };
        if let Some((name, want)) = found.filter(|(name, _)| !name.is_empty()) {
            out.push(Line { line: i + 1, name, want: want.to_ascii_lowercase() });
        }
    }
    out
}

/// `hash  name` (text mode) or `hash *name` (binary mode).
fn gnu_line(algo: Algo, line: &str) -> Option<(String, String)> {
    let len = algo.hex_len();
    let hash = line.get(..len)?;
    if !is_hex(hash, len) {
        return None;
    }
    let rest = &line[len..];
    let mut chars = rest.chars();
    if chars.next() != Some(' ') {
        return None;
    }
    let name = match chars.as_str().strip_prefix(['*', ' ']) {
        Some(name) => name,
        None => chars.as_str(),
    };
    Some((name.to_string(), hash.to_string()))
}

/// `MD5 (name) = hash`, `SHA256 (name) = hash`.
fn bsd_line(algo: Algo, line: &str) -> Option<(String, String)> {
    let tag = match algo {
        Algo::Md5 => "MD5 (",
        Algo::Sha256 => "SHA256 (",
        Algo::Crc32 => return None,
    };
    let rest = line.strip_prefix(tag)?;
    let (name, hash) = rest.rsplit_once(") = ")?;
    is_hex(hash.trim(), algo.hex_len()).then(|| (name.to_string(), hash.trim().to_string()))
}

/// Where a name in the list at `list` (a path inside the folder, `/` between parts) points,
/// as a path inside the folder. None when it climbs out of the folder or is not a plain path.
pub fn resolve(list: &str, name: &str) -> Option<String> {
    let mut parts: Vec<&str> = list.split('/').filter(|p| !p.is_empty()).collect();
    parts.pop(); // the list's own name
    let name = name.replace('\\', "/");
    if name.starts_with('/') || name.contains(':') {
        return None;
    }
    for part in name.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// The text of a SHA256SUMS or MD5SUMS file: `hash  path`, one file a line, `/` between
/// folders, read by `sha256sum -c` and `md5sum -c` as they are.
pub fn sums_text<'a>(entries: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let mut out = String::new();
    for (path, hash) in entries {
        out.push_str(hash);
        out.push_str("  ");
        out.push_str(path);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn md5_hex(bytes: &[u8]) -> String {
        let mut m = Md5::default();
        m.update(bytes);
        hex(&m.finish())
    }

    #[test]
    fn md5_gives_the_published_values() {
        // RFC 1321, appendix A.5.
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"a"), "0cc175b9c0f1b6a831c399e269772661");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(md5_hex(b"message digest"), "f96b697d7cb7938d525a2f31aaf161d0");
        assert_eq!(md5_hex(b"abcdefghijklmnopqrstuvwxyz"), "c3fcd3d76192e4007dfb496cca67e13b");
        assert_eq!(md5_hex(b"12345678901234567890123456789012345678901234567890123456789012345678901234567890"), "57edf4a22be3c955ac49da2e2107b67a");
        // The same bytes fed in odd pieces come out the same.
        let data: Vec<u8> = (0..1000u32).map(|i| (i * 7 % 256) as u8).collect();
        let mut pieces = Md5::default();
        for chunk in data.chunks(37) {
            pieces.update(chunk);
        }
        assert_eq!(hex(&pieces.finish()), md5_hex(&data));
    }

    #[test]
    fn crc32_gives_the_published_value() {
        let mut c = Crc32::default();
        c.update(b"123456789");
        assert_eq!(c.finish(), 0xCBF4_3926);
        let mut h = Hasher::default();
        h.update(b"123");
        h.update(b"456789");
        let all = h.finish();
        assert_eq!((all.size, all.crc32.as_str()), (9, "cbf43926"));
        assert_eq!(all.sha256, "15e2b0d3c33891ebb0f1ef609ec419420c20e320ce94c65fbc8c3312448eb225");
    }

    #[test]
    fn an_md5_list_with_names_above_its_folder_is_read() {
        // The way the GTA VI repack ships its list: in MD5\, pointing one folder up.
        let text = "\u{feff}; Generated by WIN-SFV32 v1 (FitGirl)\r\n\r\nB8E1C0F2D0A4E6B97F2C4E1A3B5D7F90 *..\\fg-01.bin\r\n0cc175b9c0f1b6a831c399e269772661 *..\\Redist\\a.txt\r\nnot a line\r\n";
        let lines = parse_list(Algo::Md5, text);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], Line { line: 3, name: "..\\fg-01.bin".into(), want: "b8e1c0f2d0a4e6b97f2c4e1a3b5d7f90".into() });
        assert_eq!(resolve("MD5/fitgirl-bins.md5", &lines[0].name).as_deref(), Some("fg-01.bin"));
        assert_eq!(resolve("MD5/fitgirl-bins.md5", &lines[1].name).as_deref(), Some("Redist/a.txt"));
        // Out of the folder, or not a plain path: not followed.
        assert_eq!(resolve("fitgirl-bins.md5", "..\\outside.bin"), None);
        assert_eq!(resolve("a.md5", "C:\\Windows\\x"), None);
        assert_eq!(resolve("a.md5", "/etc/passwd"), None);
        assert_eq!(resolve("a.md5", "./sub/x.bin").as_deref(), Some("sub/x.bin"));
    }

    #[test]
    fn sha256sums_in_both_styles_and_sfv_are_read() {
        let sha = format!("{}  film part 1.mkv\n{} *bin/data.bin\nSHA256 (notes (1).txt) = {}\n# comment\n", "a".repeat(64), "B".repeat(64), "c".repeat(64));
        let lines = parse_list(Algo::Sha256, &sha);
        let names: Vec<&str> = lines.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["film part 1.mkv", "bin/data.bin", "notes (1).txt"]);
        assert_eq!(lines[1].want, "b".repeat(64), "kept in lowercase");
        let md5 = "MD5 (x.bin) = 0cc175b9c0f1b6a831c399e269772661\n";
        assert_eq!(parse_list(Algo::Md5, md5)[0].name, "x.bin");

        let sfv = "; sfv\r\nsetup-1.bin CBF43926\r\nsub dir\\two words.bin  0000ffff\r\nbroken\r\n";
        let lines = parse_list(Algo::Crc32, sfv);
        assert_eq!(lines.len(), 2);
        assert_eq!((lines[0].name.as_str(), lines[0].want.as_str()), ("setup-1.bin", "cbf43926"));
        assert_eq!((lines[1].name.as_str(), lines[1].want.as_str()), ("sub dir\\two words.bin", "0000ffff"));
        assert_eq!(resolve("checks/all.sfv", &lines[1].name).as_deref(), Some("checks/sub dir/two words.bin"));
    }

    #[test]
    fn list_names_are_known_by_their_ending() {
        assert_eq!(list_kind("fitgirl-bins.md5"), Some(Algo::Md5));
        assert_eq!(list_kind("MD5SUMS"), Some(Algo::Md5));
        assert_eq!(list_kind("SHA256SUMS"), Some(Algo::Sha256));
        assert_eq!(list_kind("x.SHA256"), Some(Algo::Sha256));
        assert_eq!(list_kind("x.sfv"), Some(Algo::Crc32));
        assert_eq!(list_kind("x.bin"), None);
        assert_eq!(sums_text([("a/b.bin", "00"), ("c", "11")]), "00  a/b.bin\n11  c\n");
    }
}
