//! Search inside files: which text files hold every word asked for, and the lines they are on.
//!
//! Nothing is indexed and nothing is written: each search reads the files it may, there and
//! then, within limits (how many files, how many bytes, how long), and says when it stopped
//! early so a narrower folder can be asked for. Only files that look like text are read:
//! notes, documents kept as plain text, subtitles, code, lists, logs. Pictures, films, music,
//! archives and anything over `MAX_FILE` are passed over by name and size alone.
//!
//! Who may read what is the caller's business (the vault's own checks, or the host guard):
//! this module only matches.

use std::{
    io::{self, Read},
    time::{Duration, Instant},
};

use serde::Serialize;

/// A file bigger than this is not read.
pub const MAX_FILE: u64 = 2 * 1024 * 1024;
/// One search reads at most this many files...
const MAX_FILES: usize = 4_000;
/// ...and this many bytes in all...
const MAX_BYTES: u64 = 256 * 1024 * 1024;
/// ...for this long at most.
const MAX_TIME: Duration = Duration::from_secs(8);
/// Files listed in an answer.
const MAX_HITS: usize = 50;
/// Lines shown from each file.
const MAX_LINES: usize = 3;
/// Characters shown of a line.
const LINE_CHARS: usize = 160;
/// Words in a search.
const MAX_WORDS: usize = 8;

/// Names whose contents are text, by their ending. Files with no ending are read when their
/// first bytes look like text.
const TEXT_ENDINGS: &[&str] = &[
    "txt", "md", "markdown", "text", "log", "csv", "tsv", "json", "jsonl", "xml", "html", "htm", "yaml", "yml", "toml",
    "ini", "cfg", "conf", "srt", "vtt", "ass", "ssa", "sub", "ics", "vcf", "eml", "rtf", "tex", "org", "rst", "nfo", "cue",
    "m3u", "m3u8", "pls", "rs", "js", "mjs", "ts", "svelte", "py", "sh", "ps1", "bat", "cmd", "c", "h", "cpp", "hpp", "cs",
    "java", "kt", "go", "rb", "php", "lua", "sql", "css", "scss",
];

/// One line of a file that holds a word.
#[derive(Serialize, Debug, PartialEq)]
pub struct Line {
    /// Counted from 1.
    pub line: usize,
    pub text: String,
}

/// A file that holds every word.
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Hit {
    /// How the file is asked for again: a vault id, or a path on the box.
    pub path: String,
    pub name: String,
    /// What kind of file it is, from its name, for the app's icon.
    pub mime: String,
    pub size: u64,
    pub modified: u64,
    pub lines: Vec<Line>,
}

#[derive(Serialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    pub results: Vec<Hit>,
    /// Text files read.
    pub read: usize,
    /// More files matched than are listed.
    pub more: bool,
    /// False when a limit stopped the search before every file was read: ask about a
    /// smaller folder for the rest.
    pub complete: bool,
}

/// A file that might be read.
pub struct Candidate {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub modified: u64,
}

/// The words of a search, in lower case: at most `MAX_WORDS`, each of two letters or more.
pub fn words(query: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in query.split_whitespace().map(str::to_lowercase) {
        if w.chars().count() >= 2 && !out.contains(&w) && out.len() < MAX_WORDS {
            out.push(w);
        }
    }
    out
}

/// Whether a file of this name and size is worth reading.
pub fn may_hold_text(name: &str, size: u64) -> bool {
    if size == 0 || size > MAX_FILE {
        return false;
    }
    match name.rsplit_once('.') {
        Some((stem, ending)) if !stem.is_empty() => TEXT_ENDINGS.contains(&ending.to_ascii_lowercase().as_str()),
        // No ending (or a dot file): judged by what is in it.
        _ => true,
    }
}

/// Reads at most `MAX_FILE` bytes, plus one to tell a file that grew.
pub fn read_capped(from: impl Read) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    from.take(MAX_FILE + 1).read_to_end(&mut out)?;
    Ok(out)
}

/// The lines of `bytes` that hold the words, when the file is text and holds every one of
/// them somewhere; None otherwise.
pub fn look(bytes: &[u8], words: &[String]) -> Option<Vec<Line>> {
    if words.is_empty() || bytes.len() as u64 > MAX_FILE || bytes.iter().take(8192).any(|b| *b == 0) {
        return None;
    }
    let text = String::from_utf8_lossy(bytes);
    // Mostly not text (a binary file with no zero bytes early on): leave it.
    let odd = text.chars().take(8192).filter(|c| *c == char::REPLACEMENT_CHARACTER).count();
    if odd > 16 {
        return None;
    }
    let lower = text.to_lowercase();
    if !words.iter().all(|w| lower.contains(w.as_str())) {
        return None;
    }
    let mut lines = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let low = line.to_lowercase();
        if let Some(at) = words.iter().filter_map(|w| low.find(w.as_str())).min() {
            lines.push(Line { line: i + 1, text: around(line, &low, at) });
            if lines.len() >= MAX_LINES {
                break;
            }
        }
    }
    Some(lines)
}

/// Up to `LINE_CHARS` characters of a line, from a little before the first word found.
/// `at` is a byte offset in `low`, the line in lower case.
fn around(line: &str, low: &str, at: usize) -> String {
    let line = line.trim_end();
    // Lower case can change byte lengths; count characters, which it keeps for nearly all text.
    let before = low[..at.min(low.len())].chars().count();
    let total = line.chars().count();
    let start = before.saturating_sub(40).min(total);
    let start = if total - start < LINE_CHARS { total.saturating_sub(LINE_CHARS) } else { start };
    let shown: String = line.chars().skip(start).take(LINE_CHARS).collect();
    let shown = shown.trim();
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.push_str(shown);
    if start + LINE_CHARS < total {
        out.push('…');
    }
    out
}

/// Reads each candidate in turn with `read` and keeps the ones that hold every word,
/// stopping at the limits. A file that cannot be read is passed over.
pub fn search(candidates: impl IntoIterator<Item = Candidate>, words: &[String], mut read: impl FnMut(&Candidate) -> io::Result<Vec<u8>>) -> Answer {
    let started = Instant::now();
    let mut answer = Answer { complete: true, ..Answer::default() };
    let mut bytes = 0u64;
    for c in candidates {
        // The clock is checked for every file, read or not: a drive of films and photos
        // has few text files and would otherwise be walked to the end.
        if started.elapsed() > MAX_TIME {
            answer.complete = false;
            break;
        }
        if !may_hold_text(&c.name, c.size) {
            continue;
        }
        if answer.read >= MAX_FILES || bytes + c.size > MAX_BYTES {
            answer.complete = false;
            break;
        }
        let Ok(content) = read(&c) else { continue };
        answer.read += 1;
        bytes += content.len() as u64;
        let Some(lines) = look(&content, words) else { continue };
        if answer.results.len() >= MAX_HITS {
            answer.more = true;
            continue;
        }
        let mime = mime_guess::from_path(&c.name).first_or_octet_stream().to_string();
        answer.results.push(Hit { path: c.path, name: c.name, mime, size: c.size, modified: c.modified, lines });
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(q: &str) -> Vec<String> {
        words(q)
    }

    #[test]
    fn words_are_lower_case_unique_and_not_single_letters() {
        assert_eq!(w("  Tax  RETURN tax a 2025 "), vec!["tax", "return", "2025"]);
        assert_eq!(w("a b c"), Vec::<String>::new());
        assert_eq!(w("one two three four five six seven eight nine ten").len(), MAX_WORDS);
    }

    #[test]
    fn only_text_files_of_a_sensible_size_are_read() {
        assert!(may_hold_text("Notes.md", 10));
        assert!(may_hold_text("film.EN.SRT", 10));
        assert!(may_hold_text("README", 10));
        assert!(may_hold_text(".bashrc", 10));
        assert!(!may_hold_text("photo.jpg", 10));
        assert!(!may_hold_text("film.mkv", 10));
        assert!(!may_hold_text("Notes.md", 0));
        assert!(!may_hold_text("Notes.md", MAX_FILE + 1));
    }

    #[test]
    fn a_file_matches_when_it_holds_every_word_anywhere() {
        let text = b"Shopping list\nmilk and Bread\n\nCall the plumber on Tuesday\n";
        let lines = look(text, &w("bread plumber")).unwrap();
        assert_eq!(lines, vec![Line { line: 2, text: "milk and Bread".into() }, Line { line: 4, text: "Call the plumber on Tuesday".into() }]);
        assert!(look(text, &w("bread electrician")).is_none());
        assert!(look(text, &[]).is_none());
    }

    #[test]
    fn binary_files_are_left_alone() {
        let mut bytes = b"bread".to_vec();
        bytes.push(0);
        assert!(look(&bytes, &w("bread")).is_none());
        let noise: Vec<u8> = (0..400).map(|i| 0x80 + (i % 60) as u8).chain(b" bread".iter().copied()).collect();
        assert!(look(&noise, &w("bread")).is_none());
    }

    #[test]
    fn long_lines_are_cut_around_the_word() {
        let line = format!("{}needle{}", "x".repeat(300), "y".repeat(300));
        let lines = look(line.as_bytes(), &w("needle")).unwrap();
        let shown = &lines[0].text;
        assert!(shown.starts_with('…') && shown.ends_with('…'), "{shown}");
        assert!(shown.contains("needle"));
        assert!(shown.chars().count() <= LINE_CHARS + 2);
        // Near the end of a line, the window slides back to stay full.
        let tail = format!("{}needle", "x".repeat(300));
        let shown = &look(tail.as_bytes(), &w("needle")).unwrap()[0].text;
        assert!(shown.starts_with('…') && shown.ends_with("needle") && shown.chars().count() == LINE_CHARS + 1, "{shown}");
    }

    #[test]
    fn at_most_three_lines_per_file() {
        let text = "tax\n".repeat(10);
        assert_eq!(look(text.as_bytes(), &w("tax")).unwrap().len(), MAX_LINES);
    }

    #[test]
    fn search_keeps_matches_skips_unreadable_and_says_when_it_stopped() {
        let files = [("a.txt", "the cat sat"), ("b.jpg", "cat"), ("c.txt", "a dog"), ("d.md", "CAT nap")];
        let candidates = || files.iter().map(|(n, t)| Candidate { path: format!("Shared/{n}"), name: n.to_string(), size: t.len() as u64, modified: 0 });
        let answer = search(candidates(), &w("cat"), |c| files.iter().find(|(n, _)| *n == c.name).map(|(_, t)| t.as_bytes().to_vec()).ok_or_else(|| io::Error::other("gone")));
        assert!(answer.complete && !answer.more);
        assert_eq!(answer.read, 3, "the picture is not read");
        assert_eq!(answer.results.iter().map(|h| h.path.as_str()).collect::<Vec<_>>(), vec!["Shared/a.txt", "Shared/d.md"]);

        let answer = search(candidates(), &w("cat"), |c| if c.name == "a.txt" { Err(io::Error::other("locked")) } else { Ok(b"cat".to_vec()) });
        assert_eq!(answer.results.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(), vec!["c.txt", "d.md"], "a file that cannot be read is passed over");
        assert_eq!(answer.read, 2);

        let many = (0..MAX_FILES + 5).map(|i| Candidate { path: format!("{i}.txt"), name: format!("{i}.txt"), size: 3, modified: 0 });
        let answer = search(many, &w("cat"), |_| Ok(b"cat".to_vec()));
        assert!(!answer.complete && answer.more);
        assert_eq!((answer.read, answer.results.len()), (MAX_FILES, MAX_HITS));
    }

    #[test]
    fn the_clock_stops_a_walk_through_files_that_are_never_read() {
        // Films only: nothing is read, but the time limit still ends the search.
        let started = Instant::now();
        let films = (0..).map(|i| {
            if i == 3 {
                std::thread::sleep(MAX_TIME + Duration::from_millis(50));
            }
            Candidate { path: format!("{i}.mkv"), name: format!("{i}.mkv"), size: 3, modified: 0 }
        });
        let answer = search(films, &w("cat"), |_| Ok(b"cat".to_vec()));
        assert!(!answer.complete);
        assert_eq!(answer.read, 0);
        assert!(started.elapsed() < MAX_TIME + Duration::from_secs(2));
    }
}
