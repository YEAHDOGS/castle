//! Where a hash-chained log breaks, and the likeliest reason for each break.
//!
//! The chains are there to catch someone changing a log, above all from another computer while
//! the box is off. A power cut damages a log too, but leaves a different mark: the newest line
//! was in memory and never reached the disk, so it comes back as zero bytes (ext4 keeps the
//! file's new length and loses the data) or cut short. A changed line still reads as an entry,
//! only its fingerprint no longer matches; a removed one leaves the next line pointing at an
//! entry that is not there.
//!
//! So every break is listed, not only the first, each with what it looks like (`kind`), the
//! times of the good entries on either side, and a cause: when a damaged line falls where the
//! box's journal shows it went down without shutting down and came back, that outage is named,
//! with its times. The check goes on past a damaged line from the fingerprint it still carries
//! (the end of the line usually survives), so one power cut is one break, not two.

use serde::Serialize;

/// A line that reads as JSON but no longer matches its fingerprint: written by someone.
pub const CHANGED: &str = "changed";
/// The entry before it is not the one it was written after: entries removed, added or moved.
pub const RELINKED: &str = "relinked";
/// The numbering jumps or goes back.
pub const RENUMBERED: &str = "renumbered";
/// Zero bytes where the line was: what a power cut leaves of a line that never reached the disk.
pub const UNWRITTEN: &str = "unwritten";
/// The line stops part way.
pub const CUT_OFF: &str = "cut-off";
/// Not an entry at all, without the marks of a power cut.
pub const UNREADABLE: &str = "unreadable";

/// The box came back within this long of the next good entry and still counts.
const SLACK_MS: u64 = 5 * 60_000;

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Break {
    /// The entry expected there.
    pub seq: u64,
    pub file: String,
    pub line: usize,
    pub kind: &'static str,
    /// The good entries either side of it (ms since 1970; 0 when there is none).
    pub before: u64,
    pub after: u64,
    /// power, tamper or unknown.
    pub likely: &'static str,
    pub cause: String,
    /// The outage it fell in, when there was one (ms; 0 otherwise).
    pub down: u64,
    pub up: u64,
    /// Entries the numbering skips here.
    pub missing: u64,
    /// Times castled said it could not write this log between the entries either side, and
    /// the first and last of them (ms).
    pub failed_writes: u64,
    pub failed_from: u64,
    pub failed_to: u64,
}

/// A time the box went down without shutting down: the journal's last line, and the next boot's first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Outage {
    pub down: u64,
    pub up: u64,
}

/// What a line that is not an entry looks like.
pub fn damage(raw: &str) -> &'static str {
    let line = raw.trim_end();
    if line.contains('\0') {
        UNWRITTEN
    } else if !line.ends_with('}') {
        CUT_OFF
    } else {
        UNREADABLE
    }
}

/// The fingerprint and number a damaged line still carries at its end, when they survived.
pub fn salvage(raw: &str) -> (Option<u64>, Option<String>) {
    let hash = raw.rfind("\"hash\":\"").and_then(|at| {
        let rest = &raw[at + 8..];
        let hex: String = rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
        (hex.len() == 64 && rest[64..].starts_with('"')).then_some(hex)
    });
    let seq = raw.find("{\"seq\":").and_then(|at| raw[at + 7..].split(|c: char| !c.is_ascii_digit()).next()?.parse().ok());
    (seq, hash)
}

/// A break as found: the cause is filled in later by `explain`.
pub fn found(seq: u64, file: &str, line: usize, kind: &'static str, before: u64) -> Break {
    Break { seq, file: file.to_string(), line, kind, before, ..Break::default() }
}

fn power_like(kind: &str) -> bool {
    matches!(kind, UNWRITTEN | CUT_OFF | UNREADABLE)
}

/// The outage between two good entries: the box came back after the one before and (nearly) by the one after.
fn outage_for(b: &Break, outages: &[Outage]) -> Option<Outage> {
    let after = if b.after == 0 { u64::MAX } else { b.after.saturating_add(SLACK_MS) };
    outages.iter().copied().find(|o| o.up >= b.before && o.up <= after && o.down <= after)
}

/// Fills in each break's likely cause from the times the box went down. `clock` turns ms into
/// the box's local time for the sentences.
pub fn explain(breaks: &mut [Break], outages: &[Outage], journal_from: u64, clock: &dyn Fn(u64) -> String) {
    for b in breaks.iter_mut() {
        if b.failed_writes > 0 && !power_like(b.kind) {
            let span = if b.missing > 0 { format!("the {} entries in between ({} to {})", b.missing, b.seq, b.seq + b.missing - 1) } else { "the entries in between".to_string() };
            b.likely = "lost";
            b.cause = format!(
                "Never written: castled could not write this log {} times between {} and {} (its folder was gone, as when the drive it is on drops off), and {span} never reached the disk. Castle kept counting them then; it no longer does. Nothing was changed.",
                b.failed_writes,
                clock(b.failed_from),
                clock(b.failed_to)
            );
            continue;
        }
        let outage = outage_for(b, outages);
        if let Some(o) = outage {
            b.down = o.down;
            b.up = o.up;
        }
        let window = match outage {
            Some(o) => format!("the box went down without shutting down after {} and started again at {}", clock(o.down), clock(o.up)),
            None => String::new(),
        };
        (b.likely, b.cause) = match (power_like(b.kind), outage) {
            (true, Some(_)) => (
                "power",
                format!(
                    "A power cut or freeze: {window}. {} This is what a line left in memory looks like when the power goes; nothing was changed.",
                    match b.kind {
                        UNWRITTEN => "The line is zero bytes where the entry was being written.",
                        CUT_OFF => "The line stops part way.",
                        _ => "The line is not a whole entry.",
                    }
                ),
            ),
            (true, None) if b.before != 0 && b.before < journal_from => (
                "unknown",
                "Damaged the way a power cut leaves a line, from before the box's journal begins, so it cannot be matched to an outage.".to_string(),
            ),
            (true, None) => (
                "unknown",
                "Damaged the way a power cut leaves a line, but the box's journal shows no unclean stop then. Treat it as suspect.".to_string(),
            ),
            (false, outage) => {
                let what = match b.kind {
                    CHANGED => "This entry was changed after it was written: it reads as an entry, but its fingerprint no longer matches what it says.",
                    RELINKED => "The entry before this one is not the one it was written after: entries were removed, added or moved here.",
                    _ => "The numbering jumps here: entries are missing or were renumbered.",
                };
                let when = match outage {
                    Some(_) => format!(" A power cut does not do this. It falls where {window}: while the box is off, its drive can be read and written by another computer."),
                    None => " A power cut does not do this.".to_string(),
                };
                ("tamper", format!("{what}{when}"))
            }
        };
    }
}

/// Only the boots around the breaks are asked about: each costs a journal read.
pub fn outages_near(breaks: &[Break]) -> (Vec<Outage>, u64) {
    if breaks.is_empty() {
        return (Vec::new(), 0);
    }
    let Some(boots) = crate::global::journal_boots() else { return (Vec::new(), 0) };
    let journal_from = boots.first().map(|b| b.first_entry / 1000).unwrap_or(0);
    let mut outages = Vec::new();
    for pair in boots.windows(2) {
        let up = pair[1].first_entry / 1000;
        let near = breaks.iter().any(|b| up >= b.before && (b.after == 0 || up <= b.after.saturating_add(SLACK_MS)));
        if near && crate::global::ended_cleanly(&pair[0].boot_id) == Some(false) {
            outages.push(Outage { down: pair[0].last_entry / 1000, up });
        }
    }
    (outages, journal_from)
}

/// The box's local time, for the sentences.
pub fn local_clock(ms: u64) -> String {
    use chrono::TimeZone;
    match chrono::Local.timestamp_millis_opt(ms as i64).single() {
        Some(t) => t.format("%-I:%M:%S %p on %b %-d").to_string(),
        None => ms.to_string(),
    }
}

/// How many times castled said `marker` between two times (ms), and the first and last.
fn failed_writes(marker: &str, from: u64, to: u64) -> (u64, u64, u64) {
    let mut cmd = crate::access::quiet("journalctl");
    cmd.args(["-t", "castled", "-o", "json", "--no-pager", "--output-fields=MESSAGE", &format!("--since=@{}", from / 1000), &format!("--until=@{}", to / 1000 + 60)]);
    let Ok((out, _)) = crate::access::run_bounded(cmd) else { return (0, 0, 0) };
    let mut found = (0, 0, 0);
    for line in out.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        if !v.get("MESSAGE").and_then(|m| m.as_str()).is_some_and(|m| m.contains(marker)) {
            continue;
        }
        let at = v.get("__REALTIME_TIMESTAMP").and_then(|t| t.as_str()).and_then(|t| t.parse::<u64>().ok()).map(|us| us / 1000).unwrap_or(0);
        found.0 += 1;
        found.1 = if found.1 == 0 { at } else { found.1.min(at) };
        found.2 = found.2.max(at);
    }
    found
}

/// Every break explained, as the logs' verify calls give it. `marker` is what castled prints when
/// it cannot write this log, for the breaks where entries were never written.
pub fn explain_from_journal(breaks: &mut [Break], marker: Option<&str>) {
    if breaks.is_empty() {
        return;
    }
    if let Some(marker) = marker {
        for b in breaks.iter_mut().filter(|b| matches!(b.kind, RELINKED | RENUMBERED) && b.before > 0) {
            let to = if b.after == 0 { b.before } else { b.after };
            (b.failed_writes, b.failed_from, b.failed_to) = failed_writes(marker, b.before, to);
        }
    }
    let (outages, journal_from) = outages_near(breaks);
    explain(breaks, &outages, journal_from, &local_clock);
}

/// A short line for a check: "2 breaks, both from power cuts" and the like.
pub fn summary(breaks: &[Break]) -> String {
    let power = breaks.iter().filter(|b| b.likely == "power").count();
    let lost = breaks.iter().filter(|b| b.likely == "lost").count();
    let tamper = breaks.iter().filter(|b| b.likely == "tamper").count();
    let n = breaks.len();
    let s = if n == 1 { "" } else { "s" };
    if power == n {
        format!("{n} break{s}, {}; the chain holds everywhere else", if n == 1 { "from a power cut" } else { "all from power cuts" })
    } else if power + lost == n {
        format!("{n} break{s}: {power} from power cuts, {lost} where entries were never written; nothing changed, the chain holds everywhere else")
    } else if tamper > 0 {
        format!("{n} break{s}, {tamper} not from a power cut: an entry was changed, removed or added")
    } else {
        format!("{n} break{s}, {} not matched to a power cut", n - power)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "23ab7d5016ef6cca4ccacd5cf977ca3ef717e91e773a6c4d5a20994fc77b1101";

    #[test]
    fn a_line_left_in_memory_is_told_from_one_cut_short() {
        let zeros = format!("{}d179\",\"hash\":\"{HASH}\"}}", "\0".repeat(40));
        assert_eq!(damage(&zeros), UNWRITTEN);
        assert_eq!(damage("{\"seq\":5,\"at\":1,\"pa"), CUT_OFF);
        assert_eq!(damage("{\"seq\":5 nonsense}"), UNREADABLE);
        assert_eq!(salvage(&zeros), (None, Some(HASH.to_string())));
        assert_eq!(salvage(&format!("{{\"seq\":1166,\"at\":1,\"hash\":\"{HASH}\"}}")), (Some(1166), Some(HASH.to_string())));
        assert_eq!(salvage("{\"seq\":5,\"hash\":\"abc"), (Some(5), None));
    }

    #[test]
    fn a_break_in_an_outage_is_a_power_cut_and_a_changed_line_never_is() {
        let clock = |ms: u64| format!("t{}", ms / 1000);
        // Dec 1: last good entry 18:10:01, journal ends 18:09:38, back 18:11:33, next entry 18:12:04.
        let outages = [Outage { down: 1_000_000, up: 1_115_000 }];
        let mut breaks = vec![
            Break { after: 1_146_000, ..found(1166, "access-2026-12-02.jsonl", 306, UNWRITTEN, 1_023_000) },
            Break { after: 1_146_000, ..found(1167, "access-2026-12-02.jsonl", 307, CHANGED, 1_023_000) },
            Break { after: 9_000_000, ..found(2000, "access-2026-12-05.jsonl", 3, UNWRITTEN, 8_000_000) },
        ];
        explain(&mut breaks, &outages, 0, &clock);
        assert_eq!(breaks[0].likely, "power");
        assert!(breaks[0].cause.contains("after t1000") && breaks[0].cause.contains("at t1115"), "{}", breaks[0].cause);
        assert_eq!((breaks[0].down, breaks[0].up), (1_000_000, 1_115_000));
        assert_eq!(breaks[1].likely, "tamper", "a line that reads but does not match was written by someone");
        assert!(breaks[1].cause.contains("another computer"), "{}", breaks[1].cause);
        assert_eq!(breaks[2].likely, "unknown", "power-cut damage with no outage then is suspect");
        assert_eq!(summary(&breaks[..1]), "1 break, from a power cut; the chain holds everywhere else");
        // The log's drive gone: castled said it could not write, so the skipped entries were lost, not removed.
        let mut lost = vec![Break { after: 9_000_000, missing: 166, failed_writes: 8, failed_from: 8_100_000, failed_to: 8_900_000, ..found(5810, "access-2026-12-03.jsonl", 4548, RELINKED, 8_000_000) }];
        explain(&mut lost, &outages, 0, &clock);
        assert_eq!(lost[0].likely, "lost");
        assert!(lost[0].cause.contains("8 times") && lost[0].cause.contains("166 entries in between (5810 to 5975)"), "{}", lost[0].cause);
        let both = [breaks[0].clone(), lost[0].clone()];
        assert!(summary(&both).contains("1 from power cuts, 1 where entries were never written"), "{}", summary(&both));
        assert!(summary(&breaks).contains("1 not from a power cut"));
    }
}
