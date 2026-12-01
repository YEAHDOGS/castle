//! Downloads: one file, several, or whole folders, saved to the device as they are or in a zip.
//!
//! The app asks for a download link (POST /download) naming what to save. The answer is a
//! link a browser can open by itself: an `<a download>` streams it straight to the disk,
//! never through the page's memory, so a film or a whole folder downloads like any file.
//! The link holds no token. It names a random ticket that opens only what was asked for,
//! for a few minutes, and only while the session that asked for it is still signed in.
//!
//! Several things, or any folder, come as one zip, written as it is sent: nothing is put
//! together on the box first. Zipped files are stored as they are by default (photos and
//! films do not get smaller); `pack` compresses them.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};

/// A link works this long after it was made.
pub const LINK_LIFE: Duration = Duration::from_secs(15 * 60);
const MAX_LINKS: usize = 200;
/// What the zip is filled in, as it is sent.
const CHUNK: usize = 256 * 1024;
const CHUNKS_AHEAD: usize = 8;
/// The most files one zip may hold, so one request cannot walk a whole drive.
pub const MAX_FILES: usize = 100_000;

/// One thing asked for: a file or a folder, and whether it is on the computer outside the vault.
#[derive(Clone)]
pub struct Item {
    pub path: PathBuf,
    pub host: bool,
    /// The key of the encrypted space it is in, if it is in one.
    pub key: Option<crate::space::Key>,
}

pub struct Link {
    pub name: String,
    pub items: Vec<Item>,
    /// A zip, rather than the one file as it is.
    pub zip: bool,
    pub pack: bool,
    /// The session that asked (empty for the box token).
    pub owner: String,
    made: Instant,
}

#[derive(Default)]
pub struct Downloads {
    links: Mutex<HashMap<String, Link>>,
}

impl Downloads {
    /// A new link. Returns its ticket.
    pub fn open(&self, name: String, items: Vec<Item>, zip: bool, pack: bool, owner: &str) -> Option<String> {
        let ticket = crate::random_hex(16);
        let mut links = self.links.lock().ok()?;
        links.retain(|_, l| l.made.elapsed() < LINK_LIFE);
        while links.len() >= MAX_LINKS {
            let oldest = links.iter().min_by_key(|(_, l)| l.made).map(|(k, _)| k.clone())?;
            links.remove(&oldest);
        }
        links.insert(ticket.clone(), Link { name, items, zip, pack, owner: owner.to_string(), made: Instant::now() });
        Some(ticket)
    }

    /// What a ticket opens, if it is still good. The link stays good until it runs out, so a
    /// download that broke off can be started again.
    pub fn get(&self, ticket: &str) -> Option<(String, Vec<Item>, bool, bool, String)> {
        let links = self.links.lock().ok()?;
        let l = links.get(ticket).filter(|l| l.made.elapsed() < LINK_LIFE)?;
        Some((l.name.clone(), l.items.clone(), l.zip, l.pack, l.owner.clone()))
    }

    /// Ends every link a signed-out session asked for.
    pub fn end_links_of(&self, owner: &str) {
        if let Ok(mut links) = self.links.lock() {
            links.retain(|_, l| l.owner != owner);
        }
    }
}

/// Every file to put in the zip, with its name inside it: each item under its own name, a
/// folder with everything in it. Symbolic links are skipped, and so is the vault's own
/// folder. `allowed` says whether a file may be read (the computer's folder types).
pub fn files_of(items: &[Item], meta_dir: &str, allowed: &dyn Fn(&Item) -> bool) -> Vec<(String, PathBuf, u64, Option<crate::space::Key>)> {
    let mut out = Vec::new();
    let mut taken: HashMap<String, usize> = HashMap::new();
    for item in items {
        let base = item.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "files".into());
        let base = unique(&base, &mut taken);
        walk(&item.path, &base, item.host, item.key, meta_dir, allowed, &mut out);
        if out.len() >= MAX_FILES {
            out.truncate(MAX_FILES);
            break;
        }
    }
    out
}

/// "a.txt", "a.txt" -> "a.txt", "a (2).txt": two things picked with the same name both go in.
fn unique(name: &str, taken: &mut HashMap<String, usize>) -> String {
    let n = taken.entry(name.to_lowercase()).or_insert(0);
    *n += 1;
    if *n == 1 {
        return name.to_string();
    }
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem} ({n}).{ext}"),
        _ => format!("{name} ({n})"),
    }
}

fn walk(path: &Path, name: &str, host: bool, key: Option<crate::space::Key>, meta_dir: &str, allowed: &dyn Fn(&Item) -> bool, out: &mut Vec<(String, PathBuf, u64, Option<crate::space::Key>)>) {
    if out.len() >= MAX_FILES {
        return;
    }
    let Ok(meta) = std::fs::symlink_metadata(path) else { return };
    if meta.file_type().is_symlink() {
        return;
    }
    if meta.is_file() {
        if allowed(&Item { path: path.to_path_buf(), host, key }) {
            out.push((name.to_string(), path.to_path_buf(), meta.len(), key));
        }
        return;
    }
    if !meta.is_dir() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(path) else { return };
    let mut children: Vec<_> = entries.flatten().collect();
    children.sort_by_key(|e| e.file_name());
    for entry in children {
        let child = entry.file_name().to_string_lossy().to_string();
        if child == meta_dir {
            continue;
        }
        walk(&entry.path(), &format!("{name}/{child}"), host, key, meta_dir, allowed, out);
    }
}

/// Sends what `writer` writes as a response body, a chunk at a time.
struct ChunkWriter {
    tx: tokio::sync::mpsc::Sender<Result<Bytes, std::io::Error>>,
    buf: Vec<u8>,
}

impl Write for ChunkWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(data);
        if self.buf.len() >= CHUNK {
            self.flush()?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let chunk = Bytes::from(std::mem::take(&mut self.buf));
        // The other end hung up: the person cancelled the download, so stop reading files.
        self.tx.blocking_send(Ok(chunk)).map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "download cancelled"))
    }
}

/// A zip of `files`, written while it is sent.
pub fn zip_body(files: Vec<(String, PathBuf, u64, Option<crate::space::Key>)>, pack: bool) -> Body {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(CHUNKS_AHEAD);
    tokio::task::spawn_blocking(move || {
        let sink = ChunkWriter { tx: tx.clone(), buf: Vec::with_capacity(CHUNK) };
        if let Err(err) = write_zip(sink, &files, pack) {
            let _ = tx.blocking_send(Err(err));
        }
    });
    let stream = futures_util::stream::poll_fn(move |cx| rx.poll_recv(cx));
    Body::from_stream(stream)
}

fn write_zip<W: Write>(sink: W, files: &[(String, PathBuf, u64, Option<crate::space::Key>)], pack: bool) -> std::io::Result<()> {
    use zip::write::SimpleFileOptions;
    let to_io = |e: zip::result::ZipError| std::io::Error::other(e.to_string());
    let mut zip = zip::ZipWriter::new_stream(sink);
    let method = if pack { zip::CompressionMethod::Deflated } else { zip::CompressionMethod::Stored };
    let mut buf = vec![0u8; CHUNK];
    for (name, path, size, key) in files {
        let Ok(raw) = std::fs::File::open(path) else { continue }; // gone since the list was made
        let mut file: Box<dyn Read> = match key.filter(|_| crate::space::is_sealed_file(path)) {
            Some(key) => match crate::space::Opener::new(raw, &key) {
                Ok(opener) => Box::new(opener),
                Err(_) => continue,
            },
            None => Box::new(raw),
        };
        let options = SimpleFileOptions::default().compression_method(method).large_file(*size >= u32::MAX as u64);
        zip.start_file(name.as_str(), options).map_err(to_io)?;
        loop {
            let read = file.read(&mut buf)?;
            if read == 0 {
                break;
            }
            zip.write_all(&buf[..read])?;
        }
    }
    let mut sink = zip.finish().map_err(to_io)?;
    sink.flush()
}

/// The name a download is saved under, made safe to put in a header.
pub fn saved_name(name: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_control() || matches!(c, '"' | '\\' | '/') { '_' } else { c }).collect();
    if clean.trim().is_empty() { "download".into() } else { clean }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("castled-download-{}", crate::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_folder_brings_everything_in_it_but_the_vaults_own_folder() {
        let dir = scratch();
        std::fs::create_dir_all(dir.join("Trip/day 1")).unwrap();
        std::fs::create_dir_all(dir.join("Trip/.castle")).unwrap();
        std::fs::write(dir.join("Trip/a.jpg"), b"a").unwrap();
        std::fs::write(dir.join("Trip/day 1/b.jpg"), b"bb").unwrap();
        std::fs::write(dir.join("Trip/.castle/token"), b"secret").unwrap();
        std::fs::write(dir.join("note.txt"), b"n").unwrap();
        let items = vec![Item { path: dir.join("Trip"), host: false, key: None }, Item { path: dir.join("note.txt"), host: false, key: None }];
        let files = files_of(&items, ".castle", &|_| true);
        let names: Vec<&str> = files.iter().map(|(n, _, _, _)| n.as_str()).collect();
        assert_eq!(names, ["Trip/a.jpg", "Trip/day 1/b.jpg", "note.txt"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn files_the_rules_refuse_stay_out() {
        let dir = scratch();
        std::fs::write(dir.join("ok.txt"), b"1").unwrap();
        std::fs::write(dir.join("secret.txt"), b"2").unwrap();
        let items = vec![Item { path: dir.clone(), host: true, key: None }];
        let files = files_of(&items, ".castle", &|i| !i.path.ends_with("secret.txt"));
        assert_eq!(files.len(), 1);
        assert!(files[0].0.ends_with("/ok.txt"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_zip_reads_back_with_every_file() {
        let dir = scratch();
        std::fs::write(dir.join("a.txt"), b"hello").unwrap();
        std::fs::write(dir.join("b.bin"), vec![7u8; 300_000]).unwrap();
        let files = vec![("x/a.txt".to_string(), dir.join("a.txt"), 5, None), ("x/b.bin".to_string(), dir.join("b.bin"), 300_000, None)];
        for pack in [false, true] {
            let mut out = Vec::new();
            write_zip(&mut out, &files, pack).unwrap();
            let mut zip = zip::ZipArchive::new(std::io::Cursor::new(out)).unwrap();
            assert_eq!(zip.len(), 2);
            let mut text = String::new();
            zip.by_name("x/a.txt").unwrap().read_to_string(&mut text).unwrap();
            assert_eq!(text, "hello");
            assert_eq!(zip.by_name("x/b.bin").unwrap().size(), 300_000);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn two_picks_with_one_name_both_go_in() {
        let mut taken = HashMap::new();
        assert_eq!(unique("a.txt", &mut taken), "a.txt");
        assert_eq!(unique("A.txt", &mut taken), "A (2).txt");
        assert_eq!(unique("Photos", &mut taken), "Photos");
        assert_eq!(unique("Photos", &mut taken), "Photos (2)");
    }

    #[test]
    fn a_link_ends_with_its_session() {
        let d = Downloads::default();
        let t = d.open("x".into(), vec![], true, false, "phone").unwrap();
        let kept = d.open("y".into(), vec![], true, false, "laptop").unwrap();
        assert!(d.get(&t).is_some());
        d.end_links_of("phone");
        assert!(d.get(&t).is_none());
        assert!(d.get(&kept).is_some());
    }

    #[test]
    fn a_saved_name_cannot_break_its_header() {
        assert_eq!(saved_name("a\"b\\c/d\n.zip"), "a_b_c_d_.zip");
        assert_eq!(saved_name("  "), "download");
    }
}
