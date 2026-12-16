//! Before a folder is backed up: what is in it, and what compressing it would do, worked out
//! from a sample so nothing has to be compressed whole to find out (backups.rs).
//!
//! The analysis walks the folder: every file and folder, the total size, the files by type,
//! the checksum lists it ships with, and any name the box would not take.
//!
//! The sample is a few slices of the biggest files (where the bytes are) plus a spread of
//! the small ones (where the variety is), at most `SAMPLE_MAX` in all. Each group is
//! compressed with every option, and the whole folder is estimated from the two groups'
//! ratios, each applied to the bytes it stands for. When even the best option saves under
//! `WORTH_IT` (or makes the sample bigger: already-compressed files such as .bin, .mp4,
//! .zip), the answer says so in words and recommends storing the files as they are.
//!
//! The same measure runs on the box for a browser (it sends the sample bytes up, `POST
//! /backups/sample`) and in `castled backup-analyze` for the desktop app, which reads the
//! folder from the disk itself.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::Instant;

use serde::{Deserialize, Serialize};

/// A slice of a big file is at most this long.
pub const SLICE: u64 = 16 * 1024 * 1024;
/// Slices taken from the biggest files, in all.
pub const SLICES: usize = 3;
/// Small files are sampled up to this much in all, at most `SMALL_EACH` from each.
pub const SMALL_BUDGET: u64 = 16 * 1024 * 1024;
pub const SMALL_EACH: u64 = 1024 * 1024;
/// The most a sample holds: what the box accepts in `POST /backups/sample`.
pub const SAMPLE_MAX: u64 = SLICE * SLICES as u64 + SMALL_BUDGET;
/// Compression that saves less than this share is not worth it.
pub const WORTH_IT: f64 = 0.03;
/// Files a walk counts before it stops: a folder bigger than this is not one backup.
pub const MAX_FILES: usize = 500_000;

/// One file in the folder: its path inside it (`/` between parts) and size.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct FileInfo {
    pub path: String,
    pub size: u64,
    /// Last written, ms since 1970: how the sender knows a file did not change since it was hashed.
    #[serde(default)]
    pub modified: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct TypeCount {
    /// The ending, lowercase, without the dot; empty for none.
    pub ext: String,
    pub files: u64,
    pub bytes: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Analysis {
    pub name: String,
    pub files: Vec<FileInfo>,
    /// Every folder inside, empty ones too, parents before children.
    pub folders: Vec<String>,
    pub total: u64,
    pub by_type: Vec<TypeCount>,
    /// Checksum lists found (sums.rs `list_kind`), as paths inside the folder.
    pub lists: Vec<String>,
    /// Names the box will not take (main.rs `valid_name`): the folder cannot go as it is.
    pub bad_names: Vec<String>,
    /// Links inside that were passed over: a backup copies what is there, not where it points.
    pub links_skipped: u64,
    pub millis: u64,
}

pub fn ext_of(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && ext.len() <= 12 => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// Files by type, the most bytes first.
pub fn by_type(files: &[FileInfo]) -> Vec<TypeCount> {
    let mut map: std::collections::BTreeMap<String, TypeCount> = Default::default();
    for f in files {
        let ext = ext_of(&f.path);
        let entry = map.entry(ext.clone()).or_insert(TypeCount { ext, files: 0, bytes: 0 });
        entry.files += 1;
        entry.bytes += f.size;
    }
    let mut out: Vec<TypeCount> = map.into_values().collect();
    out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.ext.cmp(&b.ext)));
    out
}

/// Walks `root`. `valid` says whether the box takes a file or folder name.
pub fn analyze(root: &Path, valid: impl Fn(&str) -> bool) -> std::io::Result<Analysis> {
    let started = Instant::now();
    let meta = std::fs::metadata(root)?;
    if !meta.is_dir() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "that is not a folder"));
    }
    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "folder".into());
    let mut out = Analysis { name, ..Analysis::default() };
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, under)) = stack.pop() {
        let mut entries: Vec<_> = std::fs::read_dir(&dir)?.collect::<Result<_, _>>()?;
        entries.sort_by_key(|e| e.file_name());
        let mut subfolders = Vec::new();
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = if under.is_empty() { name.clone() } else { format!("{under}/{name}") };
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                out.links_skipped += 1;
                continue;
            }
            if !valid(&name) {
                out.bad_names.push(path.clone());
            }
            if kind.is_dir() {
                out.folders.push(path.clone());
                subfolders.push((entry.path(), path));
            } else if kind.is_file() {
                let meta = entry.metadata()?;
                if crate::sums::list_kind(&name).is_some() {
                    out.lists.push(path.clone());
                }
                let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
                out.total += meta.len();
                out.files.push(FileInfo { path, size: meta.len(), modified });
                if out.files.len() > MAX_FILES {
                    return Err(std::io::Error::other(format!("the folder has more than {MAX_FILES} files: back up its folders one at a time")));
                }
            }
        }
        // Depth first, in name order.
        stack.extend(subfolders.into_iter().rev());
    }
    out.folders.sort_by(|a, b| a.matches('/').count().cmp(&b.matches('/').count()).then_with(|| a.cmp(b)));
    out.by_type = by_type(&out.files);
    out.millis = started.elapsed().as_millis() as u64;
    Ok(out)
}

// ---------------------------------------------------------------------------------------
// What to sample
// ---------------------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Group {
    /// Slices of the biggest files: they stand for those files' bytes.
    Big,
    /// The spread of the rest: it stands for everything else.
    Rest,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Slice {
    pub path: String,
    pub offset: u64,
    pub len: u64,
    pub group: Group,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub slices: Vec<Slice>,
    /// The bytes of the whole folder each group stands for.
    pub big_total: u64,
    pub rest_total: u64,
}

/// Which slices make the sample. The biggest files (up to `SLICES` of them, the slices
/// shared round them, start, middle and end of each) and every so many of the rest, in
/// path order so the spread reaches across the folder.
pub fn plan(files: &[FileInfo]) -> Plan {
    let mut by_size: Vec<&FileInfo> = files.iter().filter(|f| f.size > 0).collect();
    by_size.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
    // A file is "big" when it is among the biggest few and bigger than a small file's share.
    let big: Vec<&FileInfo> = by_size.iter().take(SLICES).copied().filter(|f| f.size > SMALL_EACH).collect();
    let mut slices = Vec::new();
    if !big.is_empty() {
        let mut each = vec![0usize; big.len()];
        for i in 0..SLICES {
            each[i % big.len()] += 1;
        }
        for (file, count) in big.iter().zip(each) {
            let len = file.size.min(SLICE);
            // A file no bigger than one slice is taken whole, once.
            let count = if file.size <= SLICE { 1 } else { count };
            for j in 0..count {
                let room = file.size - len;
                let offset = if count == 1 { room / 2 } else { room * j as u64 / (count as u64 - 1) };
                slices.push(Slice { path: file.path.clone(), offset, len, group: Group::Big });
            }
        }
    }
    let big_total: u64 = big.iter().map(|f| f.size).sum();
    let mut rest: Vec<&FileInfo> = files.iter().filter(|f| f.size > 0 && !big.iter().any(|b| b.path == f.path)).collect();
    rest.sort_by(|a, b| a.path.cmp(&b.path));
    let rest_total: u64 = rest.iter().map(|f| f.size).sum();
    if !rest.is_empty() {
        // Enough files to fill the budget if each gave its share, spread evenly.
        let average = (rest_total / rest.len() as u64).clamp(1, SMALL_EACH);
        let wanted = (SMALL_BUDGET / average).max(1) as usize;
        let step = rest.len().div_ceil(wanted).max(1);
        let mut used = 0u64;
        for file in rest.iter().step_by(step) {
            let len = file.size.min(SMALL_EACH).min(SMALL_BUDGET - used);
            if len == 0 {
                break;
            }
            slices.push(Slice { path: file.path.clone(), offset: 0, len, group: Group::Rest });
            used += len;
        }
    }
    Plan { slices, big_total, rest_total }
}

/// Reads the planned slices from the folder at `root`: the big group's bytes, then the rest's.
pub fn read_plan(root: &Path, plan: &Plan) -> std::io::Result<(Vec<u8>, Vec<u8>)> {
    let (mut big, mut rest) = (Vec::new(), Vec::new());
    for slice in &plan.slices {
        let mut file = std::fs::File::open(root.join(slice.path.replace('/', std::path::MAIN_SEPARATOR_STR)))?;
        file.seek(SeekFrom::Start(slice.offset))?;
        let into = if slice.group == Group::Big { &mut big } else { &mut rest };
        file.take(slice.len).read_to_end(into)?;
    }
    Ok((big, rest))
}

// ---------------------------------------------------------------------------------------
// Measuring
// ---------------------------------------------------------------------------------------

/// The ways the result could be kept. Phase 1 sends files as they are; the others are
/// measured now so the choice is made with numbers, and packaging on the box comes next.
pub const OPTIONS: [(&str, &str, &str); 5] = [
    ("store", "Store as they are", "Files stay browsable and each can be restored on its own."),
    ("deflate", "ZIP, deflate", "Opens anywhere. Saves little on media and archives."),
    ("zstd-fast", "tar.zst, fast", "zstd level 1: quick, saves most of what can be saved."),
    ("zstd-balanced", "tar.zst, balanced", "zstd level 6: a little smaller, slower."),
    ("zstd-max", "tar.zst, max", "zstd level 15: smallest, much slower."),
];

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Measured {
    pub id: String,
    pub label: String,
    pub about: String,
    /// The sample, in and out.
    pub sample_in: u64,
    pub sample_out: u64,
    /// out / in for the whole folder, estimated.
    pub ratio: f64,
    pub estimate: u64,
    /// Share saved: negative when it would make it bigger.
    pub saved: f64,
    pub sample_millis: u64,
    /// How long the whole folder would take to compress, estimated.
    pub estimate_millis: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SampleResult {
    pub sample_in: u64,
    pub total: u64,
    pub options: Vec<Measured>,
    pub recommended: String,
    /// Said when compressing is not worth it; empty otherwise.
    pub warning: String,
}

/// Counts what is written to it, and keeps nothing.
#[derive(Default)]
struct Count(u64);

impl Write for Count {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 += buf.len() as u64;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// How many bytes `data` comes to with option `id`, and how long that took.
fn squeeze(id: &str, data: &[u8]) -> (u64, u64) {
    if data.is_empty() {
        return (0, 0);
    }
    let started = Instant::now();
    let out = match id {
        "store" => data.len() as u64,
        "deflate" => {
            let mut enc = flate2::write::DeflateEncoder::new(Count::default(), flate2::Compression::new(6));
            enc.write_all(data).and_then(|_| enc.finish()).map(|c| c.0).unwrap_or(data.len() as u64)
        }
        zstd_option => {
            let level = match zstd_option {
                "zstd-fast" => 1,
                "zstd-balanced" => 6,
                _ => 15,
            };
            zstd::stream::write::Encoder::new(Count::default(), level).and_then(|mut enc| enc.write_all(data).and_then(|_| enc.finish())).map(|c| c.0).unwrap_or(data.len() as u64)
        }
    };
    (out, started.elapsed().as_millis() as u64)
}

/// The estimate for the whole folder: each group's ratio applied to the bytes it stands for.
/// A group with no sample borrows the other's ratio; with no sample at all, nothing changes.
pub fn estimate(big: (u64, u64), rest: (u64, u64), big_total: u64, rest_total: u64) -> u64 {
    let ratio = |(i, o): (u64, u64)| (i > 0).then(|| o as f64 / i as f64);
    let (rb, rr) = match (ratio(big), ratio(rest)) {
        (Some(b), Some(r)) => (b, r),
        (Some(b), None) => (b, b),
        (None, Some(r)) => (r, r),
        (None, None) => (1.0, 1.0),
    };
    (big_total as f64 * rb + rest_total as f64 * rr).round() as u64
}

/// The option to recommend, and the warning when compressing is not worth it.
pub fn judge(options: &[Measured], total: u64, top_types: &[TypeCount]) -> (String, String) {
    let best = options.iter().filter(|o| o.id != "store").min_by(|a, b| a.estimate.cmp(&b.estimate).then_with(|| a.estimate_millis.cmp(&b.estimate_millis)));
    let Some(best) = best else { return ("store".into(), String::new()) };
    if total == 0 || best.saved >= WORTH_IT {
        return (best.id.clone(), String::new());
    }
    let examples: Vec<String> = top_types.iter().filter(|t| !t.ext.is_empty()).take(3).map(|t| format!(".{}", t.ext)).collect();
    let examples = if examples.is_empty() { String::new() } else { format!(" (for example {})", examples.join(", ")) };
    let effect = if best.saved < 0.0 {
        format!("Compression made the sample {} bigger", percent(-best.saved))
    } else {
        format!("Compression would save only {}", percent(best.saved))
    };
    let time = if best.estimate_millis >= 1000 { format!(" and would add about {}", duration_words(best.estimate_millis)) } else { String::new() };
    (
        "store".into(),
        format!("These files are already compressed{examples}. {effect}{time}. Store them as they are."),
    )
}

/// A share as people read it: 0.03% , 2.5%, 41%.
pub fn percent(share: f64) -> String {
    let p = share * 100.0;
    if p < 0.1 {
        format!("{p:.2}%")
    } else if p < 10.0 {
        format!("{p:.1}%")
    } else {
        format!("{p:.0}%")
    }
}

/// A size as people read it: 512 B, 3.4 MiB, 147.4 GiB.
pub fn bytes_words(n: u64) -> String {
    const UNITS: [&str; 5] = ["KiB", "MiB", "GiB", "TiB", "PiB"];
    if n < 1024 {
        return format!("{n} B");
    }
    let mut value = n as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

pub fn duration_words(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min", s / 60),
        _ => format!("{} h {} min", s / 3600, (s % 3600) / 60),
    }
}

/// Compresses the two groups with every option (each on its own thread) and works out the
/// estimates, the recommendation and the warning.
pub fn measure(big: &[u8], rest: &[u8], big_total: u64, rest_total: u64, types: &[TypeCount]) -> SampleResult {
    let total = big_total + rest_total;
    let sample_in = (big.len() + rest.len()) as u64;
    let options: Vec<Measured> = std::thread::scope(|s| {
        let handles: Vec<_> = OPTIONS
            .iter()
            .map(|(id, label, about)| {
                s.spawn(move || {
                    let (big_out, big_ms) = squeeze(id, big);
                    let (rest_out, rest_ms) = squeeze(id, rest);
                    let est = estimate((big.len() as u64, big_out), (rest.len() as u64, rest_out), big_total, rest_total);
                    let ms = big_ms + rest_ms;
                    Measured {
                        id: id.to_string(),
                        label: label.to_string(),
                        about: about.to_string(),
                        sample_in,
                        sample_out: big_out + rest_out,
                        ratio: if total > 0 { est as f64 / total as f64 } else { 1.0 },
                        estimate: est,
                        saved: if total > 0 { 1.0 - est as f64 / total as f64 } else { 0.0 },
                        sample_millis: ms,
                        estimate_millis: if sample_in > 0 { (ms as f64 * total as f64 / sample_in as f64) as u64 } else { 0 },
                    }
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("a measure does not panic")).collect()
    });
    let (recommended, warning) = judge(&options, total, types);
    SampleResult { sample_in, total, options, recommended, warning }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(path: &str, size: u64) -> FileInfo {
        FileInfo { path: path.into(), size, modified: 0 }
    }

    fn option(id: &str, estimate: u64, total: u64, ms: u64) -> Measured {
        Measured { id: id.into(), label: id.into(), about: String::new(), sample_in: 0, sample_out: 0, ratio: estimate as f64 / total as f64, estimate, saved: 1.0 - estimate as f64 / total as f64, sample_millis: 0, estimate_millis: ms }
    }

    #[test]
    fn the_sample_is_slices_of_the_biggest_and_a_spread_of_the_rest() {
        const GB: u64 = 1024 * 1024 * 1024;
        // The repack: a few huge .bin files and some small ones.
        let mut files = vec![f("fg-01.bin", 4 * GB), f("fg-02.bin", 4 * GB), f("fg-03.bin", 2 * GB)];
        for i in 0..100 {
            files.push(f(&format!("Redist/{i:03}.dll"), 200 * 1024));
        }
        files.push(f("empty.txt", 0));
        let p = plan(&files);
        let big: Vec<&Slice> = p.slices.iter().filter(|s| s.group == Group::Big).collect();
        assert_eq!(big.len(), 3, "three slices of the three biggest");
        assert!(big.iter().all(|s| s.len == SLICE));
        assert_eq!(big[0].path, "fg-01.bin");
        assert_eq!(big[0].offset, (4 * GB - SLICE) / 2, "one slice per file: its middle");
        assert_eq!(p.big_total, 10 * GB);
        assert_eq!(p.rest_total, 100 * 200 * 1024);
        let rest: Vec<&Slice> = p.slices.iter().filter(|s| s.group == Group::Rest).collect();
        let rest_bytes: u64 = rest.iter().map(|s| s.len).sum();
        assert!(rest_bytes <= SMALL_BUDGET && !rest.is_empty());
        assert!(rest.last().unwrap().path > "Redist/050.dll".to_string(), "the spread reaches across the folder");
        let total: u64 = p.slices.iter().map(|s| s.len).sum();
        assert!(total <= SAMPLE_MAX);

        // One huge file: its start, middle and end.
        let p = plan(&[f("one.iso", 10 * GB)]);
        let offsets: Vec<u64> = p.slices.iter().map(|s| s.offset).collect();
        assert_eq!(offsets, [0, (10 * GB - SLICE) / 2, 10 * GB - SLICE]);
        // Only small files: no big group, the rest is all of it.
        let p = plan(&[f("a.txt", 10), f("b.txt", 20)]);
        assert_eq!((p.big_total, p.rest_total, p.slices.len()), (0, 30, 2));
        assert_eq!(plan(&[]), Plan::default());
    }

    #[test]
    fn the_estimate_weighs_each_group_by_what_it_stands_for() {
        // Big files do not shrink, small ones halve.
        assert_eq!(estimate((100, 100), (100, 50), 1000, 200), 1100);
        // A group with no sample borrows the other's ratio.
        assert_eq!(estimate((100, 80), (0, 0), 1000, 0), 800);
        assert_eq!(estimate((0, 0), (100, 25), 0, 400), 100);
        assert_eq!(estimate((0, 0), (0, 0), 0, 0), 0);
    }

    #[test]
    fn compressing_is_not_recommended_when_it_saves_under_three_percent() {
        let types = vec![TypeCount { ext: "bin".into(), files: 11, bytes: 900 }, TypeCount { ext: "exe".into(), files: 1, bytes: 100 }];
        // It made the sample bigger: store, and say so.
        let grew = [option("store", 1000, 1000, 0), option("deflate", 1003, 1000, 9_000_000), option("zstd-fast", 1001, 1000, 100)];
        let (pick, warning) = judge(&grew, 1000, &types);
        assert_eq!(pick, "store");
        assert!(warning.contains("already compressed (for example .bin, .exe)"), "{warning}");
        assert!(warning.contains("Compression made the sample 0.10% bigger."), "{warning}");
        assert!(warning.ends_with("Store them as they are."), "{warning}");
        // Saves 2%: still not worth it.
        let little = [option("store", 1000, 1000, 0), option("zstd-fast", 980, 1000, 7_200_000)];
        let (pick, warning) = judge(&little, 1000, &types);
        assert_eq!(pick, "store");
        assert!(warning.contains("would save only 2.0%") && warning.contains("about 2 h 0 min"), "{warning}");
        // Saves 3% or more: the smallest result is recommended, no warning.
        let worth = [option("store", 1000, 1000, 0), option("zstd-fast", 970, 1000, 10), option("zstd-max", 600, 1000, 500)];
        assert_eq!(judge(&worth, 1000, &types), ("zstd-max".into(), String::new()));
        assert_eq!(percent(0.0003), "0.03%");
        assert_eq!(percent(0.025), "2.5%");
        assert_eq!(percent(0.41), "41%");
    }

    #[test]
    fn random_bytes_warn_and_text_compresses() {
        // Bytes that do not repeat (an already-compressed file) and plain text.
        let mut x: u64 = 0x2545_F491_4F6C_DD1D;
        let noise: Vec<u8> = (0..400_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect();
        let types = vec![TypeCount { ext: "bin".into(), files: 1, bytes: 4_000_000 }];
        let r = measure(&noise, &[], 4_000_000, 0, &types);
        assert_eq!(r.options.len(), OPTIONS.len());
        assert_eq!(r.recommended, "store");
        assert!(!r.warning.is_empty());
        let store = r.options.iter().find(|o| o.id == "store").unwrap();
        assert_eq!((store.estimate, store.sample_out), (4_000_000, 400_000));
        assert!(r.options.iter().filter(|o| o.id != "store").all(|o| o.saved < WORTH_IT), "{:?}", r.options);

        let text = "the quick brown fox jumps over the lazy dog\n".repeat(10_000).into_bytes();
        let r = measure(&[], &text, 0, 4_400_000, &[]);
        assert_ne!(r.recommended, "store");
        assert!(r.warning.is_empty());
        assert!(r.options.iter().find(|o| o.id == r.recommended).unwrap().saved > 0.9);
    }

    #[test]
    fn a_folder_is_walked_with_its_lists_and_bad_names() {
        let root = std::env::temp_dir().join(format!("castle-sample-{}", crate::random_hex(4)));
        std::fs::create_dir_all(root.join("MD5")).unwrap();
        std::fs::create_dir_all(root.join("empty")).unwrap();
        std::fs::write(root.join("fg-01.bin"), vec![1u8; 3000]).unwrap();
        std::fs::write(root.join("MD5").join("fitgirl-bins.md5"), "x").unwrap();
        std::fs::write(root.join("bad?.txt"), "x").unwrap_or(());
        let a = analyze(&root, |n| !n.contains('?')).unwrap();
        assert_eq!(a.folders, ["MD5", "empty"]);
        assert_eq!(a.lists, ["MD5/fitgirl-bins.md5"]);
        assert!(a.files.iter().any(|f| f.path == "fg-01.bin" && f.size == 3000));
        assert_eq!(a.by_type[0].ext, "bin");
        if root.join("bad?.txt").exists() {
            assert_eq!(a.bad_names, ["bad?.txt"]);
        }
        let p = plan(&a.files);
        let (big, rest) = read_plan(&root, &p).unwrap();
        assert_eq!(big.len() as u64 + rest.len() as u64, p.slices.iter().map(|s| s.len).sum::<u64>());
        std::fs::remove_dir_all(root).unwrap();
    }
}
