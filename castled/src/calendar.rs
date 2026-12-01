//! Calendar: each person's events, kept on the box.
//!
//! An event has a name, a start and an end (or whole days), a place, notes, reminders and
//! a repeat: every day, week, month or year, every so many, until a day or for so many
//! times, with single times taken out. The box works out when a repeating event happens
//! inside the days asked for, so the app only draws what it is given.
//!
//! Times are kept as the house's own clock time ("2026-12-24T19:00"), not as a moment in
//! UTC: a family calendar means "seven in the evening here". Whole-day events keep dates,
//! and their end is the last day they cover.
//!
//! Other calendars come and go as iCalendar files (.ics), the format every phone and
//! calendar app reads. An import adds what is new and updates what came before (the
//! same UID), so importing the same file twice changes nothing. A time written in UTC
//! is turned into the box's clock time; one written for a named time zone is taken as
//! the house's time (the box keeps no time zone tables), and the import says how many.
//!
//! Who sees what: the same as Contacts. The app names the person.

use std::{
    collections::HashSet,
    path::PathBuf,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use chrono::{Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};

use crate::contacts::{self, valid_person, write_json};

pub type CalendarResult<T> = Result<T, String>;

const MAX_EVENTS: usize = 20_000;
const MAX_TEXT: usize = 300;
const MAX_NOTES: usize = 10_000;
const MAX_SKIPS: usize = 500;
const MAX_REMINDERS: usize = 5;
/// A reminder is at most four weeks ahead.
const MAX_REMINDER_MINUTES: u32 = 4 * 7 * 24 * 60;
/// One event lasts at most a year.
const MAX_LENGTH_DAYS: i64 = 366;
/// The most days one look at the calendar covers (a year view and a little more).
const MAX_RANGE_DAYS: i64 = 400;
/// The most times one look returns.
const MAX_OCCURRENCES: usize = 5_000;
const MAX_COUNT: u32 = 5_000;
const EVERY: [&str; 4] = ["day", "week", "month", "year"];

fn now_millis() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Repeat {
    /// "" (it does not repeat), "day", "week", "month" or "year".
    pub every: String,
    /// Every 2 weeks is 2. 0 and 1 both mean every one.
    pub interval: u32,
    /// The last day it can happen ("2027-06-30"); empty when it goes on.
    pub until: String,
    /// How many times in all; 0 when there is no limit.
    pub count: u32,
    /// Single times taken out, by their start ("2026-12-24T19:00", or the date for a
    /// whole-day event).
    pub skip: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Event {
    pub id: String,
    /// The iCalendar UID it came with, so a second import updates it instead of copying.
    pub uid: String,
    pub title: String,
    /// "2026-12-24T19:00", or "2026-12-24" for a whole-day event.
    pub start: String,
    /// Same form as start. For a whole-day event, the last day it covers.
    pub end: String,
    pub all_day: bool,
    pub place: String,
    pub notes: String,
    pub repeat: Repeat,
    /// Minutes before the start to remind, nearest first.
    pub reminders: Vec<u32>,
    /// Where it came from: a file's name, or "Castle" for one made here.
    pub source: String,
    pub added: u64,
    pub modified: u64,
}

/// One time an event happens, inside the days asked for.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Occurrence {
    pub id: String,
    pub title: String,
    pub start: String,
    pub end: String,
    pub all_day: bool,
    pub place: String,
    pub repeats: bool,
    pub reminders: Vec<u32>,
}

#[derive(Serialize, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub added: usize,
    /// Events already here (the same UID), brought up to date.
    pub updated: usize,
    /// Events the file had that could not be read, or that were cancelled.
    pub skipped: usize,
    /// Events whose repeat was more than the box keeps (say "the second Tuesday"), or
    /// single changed times of a repeating event: kept as the plain repeat.
    pub simplified: usize,
    /// Events written for a named time zone, taken as the house's time.
    pub zoned: usize,
}

pub struct Calendar {
    dir: PathBuf,
    /// One change to any calendar at a time.
    lock: Mutex<()>,
}

// ---------------------------------------------------------------------------------------
// Times
// ---------------------------------------------------------------------------------------

/// "2026-12-24" or "2026-12-24T19:00" (seconds allowed and dropped).
pub fn parse_time(text: &str) -> Option<NaiveDateTime> {
    let text = text.trim();
    if text.len() == 10 {
        return NaiveDate::parse_from_str(text, "%Y-%m-%d").ok().map(|d| d.and_time(NaiveTime::MIN));
    }
    let text = text.get(..16)?;
    NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M").ok()
}

fn show(at: NaiveDateTime, all_day: bool) -> String {
    if all_day {
        at.format("%Y-%m-%d").to_string()
    } else {
        at.format("%Y-%m-%dT%H:%M").to_string()
    }
}

/// The start and the moment it is over. A whole-day event is over at midnight after its
/// last day.
fn span(e: &Event) -> Option<(NaiveDateTime, NaiveDateTime)> {
    let start = parse_time(&e.start)?;
    let end = parse_time(&e.end)?;
    Some(if e.all_day { (start, end + Duration::days(1)) } else { (start, end) })
}

/// The n-th step of a repeat from `start`, or None when that day does not exist (the 31st
/// in a short month, February 29th in most years): such a time is left out, as iCalendar
/// does.
fn step(start: NaiveDateTime, every: &str, interval: u32, n: u32) -> Option<NaiveDateTime> {
    let by = n.checked_mul(interval.max(1))?;
    match every {
        "day" => start.checked_add_signed(Duration::days(by as i64)),
        "week" => start.checked_add_signed(Duration::days(by as i64 * 7)),
        "month" => {
            let months = start.month0() as i64 + by as i64;
            let year = start.year() as i64 + months.div_euclid(12);
            let month = months.rem_euclid(12) as u32 + 1;
            NaiveDate::from_ymd_opt(i32::try_from(year).ok()?, month, start.day()).map(|d| d.and_time(start.time()))
        }
        "year" => {
            let year = start.year().checked_add(i32::try_from(by).ok()?)?;
            NaiveDate::from_ymd_opt(year, start.month(), start.day()).map(|d| d.and_time(start.time()))
        }
        _ => None,
    }
}

/// When an event happens between `from` and `to`: every time that is not over before
/// `from` and starts before `to`.
pub fn occurrences(e: &Event, from: NaiveDateTime, to: NaiveDateTime) -> Vec<(NaiveDateTime, NaiveDateTime)> {
    let Some((start, end)) = span(e) else { return Vec::new() };
    let length = end - start;
    let touches = |s: NaiveDateTime| s < to && (s + length > from || (length.is_zero() && s >= from));
    let r = &e.repeat;
    if !EVERY.contains(&r.every.as_str()) {
        return if touches(start) { vec![(start, end)] } else { Vec::new() };
    }
    let until = NaiveDate::parse_from_str(&r.until, "%Y-%m-%d").ok();
    let skip: HashSet<&str> = r.skip.iter().map(String::as_str).collect();
    let interval = r.interval.max(1);
    // With no count to keep, a daily or weekly repeat can jump to just before `from`.
    let mut n: u32 = 0;
    if r.count == 0 && (r.every == "day" || r.every == "week") {
        let step_days = interval as i64 * if r.every == "week" { 7 } else { 1 };
        let behind = (from - start - length).num_days() / step_days - 1;
        if behind > 0 {
            n = u32::try_from(behind).unwrap_or(u32::MAX);
        }
    }
    let mut out = Vec::new();
    let mut counted: u32 = 0;
    for _ in 0..100_000 {
        let Some(s) = step(start, &r.every, interval, n) else {
            n = match n.checked_add(1) {
                Some(next) => next,
                None => break,
            };
            // A month or year step that does not exist is left out; one past the calendar ends it.
            if r.every == "day" || r.every == "week" || n > 100_000 {
                break;
            }
            continue;
        };
        n = match n.checked_add(1) {
            Some(next) => next,
            None => break,
        };
        if until.is_some_and(|u| s.date() > u) || s >= to {
            break;
        }
        counted += 1;
        if r.count > 0 && counted > r.count {
            break;
        }
        if touches(s) && !skip.contains(show(s, e.all_day).as_str()) {
            out.push((s, s + length));
            if out.len() >= MAX_OCCURRENCES {
                break;
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------
// Keeping events tidy
// ---------------------------------------------------------------------------------------

fn clip(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// An event as the box keeps it, or why it cannot be kept.
fn tidy(mut e: Event) -> CalendarResult<Event> {
    e.title = clip(&e.title, MAX_TEXT);
    e.place = clip(&e.place, MAX_TEXT);
    e.notes = clip(&e.notes, MAX_NOTES);
    e.source = clip(&e.source, MAX_TEXT);
    e.uid = clip(&e.uid, MAX_TEXT);
    if e.title.is_empty() {
        return Err("an event needs a name".into());
    }
    let start = parse_time(&e.start).ok_or("that start is not a date and time")?;
    let start = if e.all_day { start.date().and_time(NaiveTime::MIN) } else { start };
    let end = match parse_time(&e.end) {
        Some(end) if e.all_day => end.date().and_time(NaiveTime::MIN),
        Some(end) => end,
        None if e.end.trim().is_empty() => {
            if e.all_day {
                start
            } else {
                start + Duration::hours(1)
            }
        }
        None => return Err("that end is not a date and time".into()),
    };
    if end < start {
        return Err("it ends before it starts".into());
    }
    if end - start > Duration::days(MAX_LENGTH_DAYS) {
        return Err("an event can last a year at most".into());
    }
    e.start = show(start, e.all_day);
    e.end = show(end, e.all_day);

    let r = &mut e.repeat;
    if !EVERY.contains(&r.every.as_str()) {
        *r = Repeat::default();
    } else {
        r.interval = r.interval.clamp(1, 999);
        r.count = r.count.min(MAX_COUNT);
        r.until = match NaiveDate::parse_from_str(r.until.trim(), "%Y-%m-%d") {
            Ok(day) if day < start.date() => return Err("the repeat ends before the event starts".into()),
            Ok(day) => day.format("%Y-%m-%d").to_string(),
            Err(_) => String::new(),
        };
        let mut seen = HashSet::new();
        let all_day = e.all_day;
        r.skip = r
            .skip
            .iter()
            .filter_map(|s| parse_time(s).map(|t| show(t, all_day)))
            .filter(|s| seen.insert(s.clone()))
            .take(MAX_SKIPS)
            .collect();
        r.skip.sort();
    }
    let mut reminders: Vec<u32> = e.reminders.iter().copied().filter(|m| *m <= MAX_REMINDER_MINUTES).collect();
    reminders.sort_unstable();
    reminders.dedup();
    reminders.truncate(MAX_REMINDERS);
    e.reminders = reminders;
    Ok(e)
}

/// What makes an event the same event: everything but its id and its times kept.
fn same_event(a: &Event, b: &Event) -> bool {
    let strip = |e: &Event| Event { id: String::new(), added: 0, modified: 0, source: String::new(), ..e.clone() };
    strip(a) == strip(b)
}

impl Calendar {
    pub fn open(dir: PathBuf) -> Self {
        Self { dir, lock: Mutex::new(()) }
    }

    fn file(&self, person: &str) -> CalendarResult<PathBuf> {
        if !valid_person(person) {
            return Err("that person is not on this box".into());
        }
        Ok(self.dir.join(person).join("events.json"))
    }

    fn read(&self, person: &str) -> CalendarResult<Vec<Event>> {
        let file = self.file(person)?;
        Ok(std::fs::read(file).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default())
    }

    fn write(&self, person: &str, events: &[Event]) -> CalendarResult<()> {
        let file = self.file(person)?;
        // The calendar as it was is kept beside it, so one bad change can be undone by hand.
        if file.exists() {
            let _ = std::fs::copy(&file, file.with_extension("json.before"));
        }
        write_json(&file, &events)
    }

    /// Every event as it is kept, for editing.
    pub fn events(&self, person: &str) -> CalendarResult<Vec<Event>> {
        let mut events = self.read(person)?;
        events.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.title.cmp(&b.title)));
        Ok(events)
    }

    /// Every time anything happens from the start of day `from` to the end of day `to`.
    pub fn between(&self, person: &str, from: &str, to: &str) -> CalendarResult<Vec<Occurrence>> {
        let day = |s: &str| NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").map_err(|_| format!("{s} is not a day"));
        let (from, to) = (day(from)?, day(to)?);
        if to < from {
            return Err("the last day is before the first".into());
        }
        if (to - from).num_days() > MAX_RANGE_DAYS {
            return Err(format!("one look covers {MAX_RANGE_DAYS} days at most"));
        }
        let (from, to) = (from.and_time(NaiveTime::MIN), (to + Duration::days(1)).and_time(NaiveTime::MIN));
        Ok(self.window(person, from, to)?.into_iter().take(MAX_OCCURRENCES).collect())
    }

    fn window(&self, person: &str, from: NaiveDateTime, to: NaiveDateTime) -> CalendarResult<Vec<Occurrence>> {
        let mut out = Vec::new();
        for e in self.read(person)? {
            for (s, end) in occurrences(&e, from, to) {
                // A whole-day event's end is shown as its last day again.
                let end = if e.all_day { end - Duration::days(1) } else { end };
                out.push(Occurrence {
                    id: e.id.clone(),
                    title: e.title.clone(),
                    start: show(s, e.all_day),
                    end: show(end, e.all_day),
                    all_day: e.all_day,
                    place: e.place.clone(),
                    repeats: !e.repeat.every.is_empty(),
                    reminders: e.reminders.clone(),
                });
            }
        }
        out.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| b.all_day.cmp(&a.all_day)).then_with(|| a.title.cmp(&b.title)));
        Ok(out)
    }

    /// What is on next, for the Home screen: up to `limit` times not yet over, from now
    /// to `days` ahead.
    pub fn upcoming(&self, person: &str, now: NaiveDateTime, days: u32, limit: usize) -> CalendarResult<Vec<Occurrence>> {
        let days = (days.clamp(1, 60)) as i64;
        let to = (now.date() + Duration::days(days + 1)).and_time(NaiveTime::MIN);
        let mut list = self.window(person, now, to)?;
        list.truncate(limit.clamp(1, 50));
        Ok(list)
    }

    /// Adds an event (no id) or replaces one (its id).
    pub fn save(&self, person: &str, event: Event) -> CalendarResult<Event> {
        let _held = self.lock.lock().map_err(|_| "the calendar is unavailable".to_string())?;
        let mut events = self.read(person)?;
        let mut event = tidy(event)?;
        let now = now_millis();
        event.modified = now;
        match events.iter_mut().find(|e| !event.id.is_empty() && e.id == event.id) {
            Some(existing) => {
                event.added = existing.added;
                event.source = existing.source.clone();
                event.uid = existing.uid.clone();
                *existing = event.clone();
            }
            None => {
                if !event.id.is_empty() {
                    return Err("that event is gone".into());
                }
                if events.len() >= MAX_EVENTS {
                    return Err("this calendar is full".into());
                }
                event.id = crate::random_hex(8);
                event.added = now;
                if event.source.is_empty() {
                    event.source = "Castle".into();
                }
                events.push(event.clone());
            }
        }
        self.write(person, &events)?;
        Ok(event)
    }

    pub fn delete(&self, person: &str, ids: &[String]) -> CalendarResult<usize> {
        let _held = self.lock.lock().map_err(|_| "the calendar is unavailable".to_string())?;
        let mut events = self.read(person)?;
        let before = events.len();
        events.retain(|e| !ids.contains(&e.id));
        let gone = before - events.len();
        if gone > 0 {
            self.write(person, &events)?;
        }
        Ok(gone)
    }

    /// Takes one time out of a repeating event ("not this Thursday").
    pub fn skip(&self, person: &str, id: &str, start: &str) -> CalendarResult<Event> {
        let _held = self.lock.lock().map_err(|_| "the calendar is unavailable".to_string())?;
        let mut events = self.read(person)?;
        let event = events.iter_mut().find(|e| e.id == id).ok_or("that event is gone")?;
        if event.repeat.every.is_empty() {
            return Err("that event does not repeat; delete it instead".into());
        }
        let at = parse_time(start).ok_or("that is not one of its times")?;
        let wide = (at - Duration::days(1), at + Duration::days(1));
        if !occurrences(event, wide.0, wide.1).iter().any(|(s, _)| *s == at) {
            return Err("that is not one of its times".into());
        }
        let key = show(at, event.all_day);
        if !event.repeat.skip.contains(&key) {
            if event.repeat.skip.len() >= MAX_SKIPS {
                return Err("too many single times are taken out of this event".into());
            }
            event.repeat.skip.push(key);
            event.repeat.skip.sort();
        }
        event.modified = now_millis();
        let saved = event.clone();
        self.write(person, &events)?;
        Ok(saved)
    }

    /// Reads an .ics file in: new events are added, ones seen before (same UID) updated.
    pub fn import(&self, person: &str, text: &str, source: &str) -> CalendarResult<ImportReport> {
        let _held = self.lock.lock().map_err(|_| "the calendar is unavailable".to_string())?;
        let mut events = self.read(person)?;
        let (found, mut report) = parse_ics(text);
        let now = now_millis();
        let source = clip(source, MAX_TEXT);
        let mut changed = false;
        for e in found {
            let mut e = match tidy(e) {
                Ok(e) => e,
                Err(_) => {
                    report.skipped += 1;
                    continue;
                }
            };
            e.modified = now;
            match events.iter_mut().find(|old| !e.uid.is_empty() && old.uid == e.uid) {
                Some(old) => {
                    if !same_event(old, &e) {
                        e.id = old.id.clone();
                        e.added = old.added;
                        e.source = old.source.clone();
                        *old = e;
                        changed = true;
                    }
                    report.updated += 1;
                }
                None => {
                    if events.len() >= MAX_EVENTS {
                        report.skipped += 1;
                        continue;
                    }
                    e.id = crate::random_hex(8);
                    e.added = now;
                    e.source = source.clone();
                    events.push(e);
                    report.added += 1;
                    changed = true;
                }
            }
        }
        if changed {
            self.write(person, &events)?;
        }
        Ok(report)
    }

    /// The calendar, or the events named, as an .ics file.
    pub fn export(&self, person: &str, ids: Option<&[String]>) -> CalendarResult<String> {
        let events = self.events(person)?;
        let chosen: Vec<&Event> = events.iter().filter(|e| ids.is_none_or(|ids| ids.contains(&e.id))).collect();
        Ok(write_ics(&chosen))
    }
}

// ---------------------------------------------------------------------------------------
// iCalendar (RFC 5545)
// ---------------------------------------------------------------------------------------

/// "20261224", "20261224T190000" or "20261224T010000Z", as the box's clock time. The bool
/// says whether it was a date only.
fn ics_time(value: &str) -> Option<(NaiveDateTime, bool)> {
    let value = value.trim();
    if value.len() == 8 {
        return NaiveDate::parse_from_str(value, "%Y%m%d").ok().map(|d| (d.and_time(NaiveTime::MIN), true));
    }
    let (body, utc) = match value.strip_suffix('Z') {
        Some(body) => (body, true),
        None => (value, false),
    };
    let at = NaiveDateTime::parse_from_str(body.get(..15)?, "%Y%m%dT%H%M%S").ok()?;
    if utc {
        return Some((Utc.from_utc_datetime(&at).with_timezone(&Local).naive_local(), false));
    }
    Some((at, false))
}

/// "PT1H30M", "-PT15M", "P1D", "P2W" as a signed length.
fn ics_duration(value: &str) -> Option<Duration> {
    let value = value.trim();
    let (negative, rest) = match value.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, value.strip_prefix('+').unwrap_or(value)),
    };
    let rest = rest.strip_prefix('P')?;
    let mut total = Duration::zero();
    let mut number = String::new();
    let mut in_time = false;
    for c in rest.chars() {
        match c {
            'T' => in_time = true,
            '0'..='9' => number.push(c),
            _ => {
                let n: i64 = number.parse().ok()?;
                number.clear();
                total += match (c, in_time) {
                    ('W', false) => Duration::weeks(n),
                    ('D', false) => Duration::days(n),
                    ('H', true) => Duration::hours(n),
                    ('M', true) => Duration::minutes(n),
                    ('S', true) => Duration::seconds(n),
                    _ => return None,
                };
            }
        }
    }
    if !number.is_empty() {
        return None;
    }
    Some(if negative { -total } else { total })
}

/// The part of an RRULE the box keeps. The bool is true when the rule said more than
/// that (which days of the week, which week of the month).
fn ics_repeat(rule: &str, start: NaiveDateTime) -> (Repeat, bool) {
    let mut r = Repeat { interval: 1, ..Repeat::default() };
    let mut more = false;
    for part in rule.split(';') {
        let Some((key, value)) = part.split_once('=') else { continue };
        match key.trim().to_ascii_uppercase().as_str() {
            "FREQ" => {
                r.every = match value.trim().to_ascii_uppercase().as_str() {
                    "DAILY" => "day",
                    "WEEKLY" => "week",
                    "MONTHLY" => "month",
                    "YEARLY" => "year",
                    _ => {
                        more = true;
                        ""
                    }
                }
                .into()
            }
            "INTERVAL" => r.interval = value.trim().parse().unwrap_or(1),
            "COUNT" => r.count = value.trim().parse().unwrap_or(0),
            "UNTIL" => r.until = ics_time(value).map(|(t, _)| t.format("%Y-%m-%d").to_string()).unwrap_or_default(),
            "WKST" => {}
            "BYDAY" => {
                // A weekly rule on the start's own weekday says nothing more.
                let day = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"][start.weekday().num_days_from_monday() as usize];
                if !value.trim().eq_ignore_ascii_case(day) {
                    more = true;
                }
            }
            "BYMONTHDAY" => {
                if value.trim() != start.day().to_string() {
                    more = true;
                }
            }
            "BYMONTH" => {
                if value.trim() != start.month().to_string() {
                    more = true;
                }
            }
            _ => more = true,
        }
    }
    (r, more)
}

fn ics_event(props: &[contacts::Prop], alarms: &[Vec<contacts::Prop>], report: &mut ImportReport) -> Option<Event> {
    let get = |name: &str| props.iter().find(|p| p.name == name);
    let text = |name: &str| get(name).map(|p| contacts::unescape(&p.value)).unwrap_or_default();
    if text("STATUS").eq_ignore_ascii_case("CANCELLED") {
        return None;
    }
    if get("RECURRENCE-ID").is_some() {
        // One changed time of a repeating event; the repeat itself is kept.
        report.simplified += 1;
        return None;
    }
    let dtstart = get("DTSTART")?;
    let (start, all_day) = ics_time(&dtstart.value)?;
    let all_day = all_day || dtstart.param("VALUE").is_some_and(|v| v.eq_ignore_ascii_case("DATE"));
    if !all_day && dtstart.param("TZID").is_some() {
        report.zoned += 1;
    }
    // iCalendar's end is the moment after; a whole-day event's end is its last day here.
    let end = match (get("DTEND").and_then(|p| ics_time(&p.value)), get("DURATION").and_then(|p| ics_duration(&p.value))) {
        (Some((end, _)), _) => end,
        (None, Some(length)) => start + length,
        (None, None) if all_day => start + Duration::days(1),
        (None, None) => start,
    };
    let end = if all_day { (end - Duration::days(1)).max(start) } else { end };
    let mut repeat = Repeat::default();
    if let Some(rule) = get("RRULE") {
        let (r, more) = ics_repeat(&rule.value, start);
        if more {
            report.simplified += 1;
        }
        repeat = r;
    }
    for ex in props.iter().filter(|p| p.name == "EXDATE") {
        for value in ex.value.split(',') {
            if let Some((at, _)) = ics_time(value) {
                repeat.skip.push(show(at, all_day));
            }
        }
    }
    let mut reminders = Vec::new();
    for alarm in alarms {
        let Some(trigger) = alarm.iter().find(|p| p.name == "TRIGGER") else { continue };
        if trigger.param("VALUE").is_some_and(|v| v.eq_ignore_ascii_case("DATE-TIME")) || trigger.param("RELATED").is_some_and(|v| v.eq_ignore_ascii_case("END")) {
            continue;
        }
        if let Some(before) = ics_duration(&trigger.value).filter(|d| *d <= Duration::zero()) {
            reminders.push((-before.num_minutes()) as u32);
        }
    }
    Some(Event {
        uid: text("UID"),
        title: text("SUMMARY"),
        start: show(start, all_day),
        end: show(end, all_day),
        all_day,
        place: text("LOCATION"),
        notes: text("DESCRIPTION"),
        repeat,
        reminders,
        ..Event::default()
    })
}

/// Every event in an .ics file, and what had to be counted while reading it.
pub fn parse_ics(text: &str) -> (Vec<Event>, ImportReport) {
    let mut report = ImportReport::default();
    let mut events = Vec::new();
    let mut props: Option<Vec<contacts::Prop>> = None;
    let mut alarms: Vec<Vec<contacts::Prop>> = Vec::new();
    let mut alarm: Option<Vec<contacts::Prop>> = None;
    // Anything else inside an event (a time zone, a nested part) is passed over.
    let mut other_depth = 0usize;
    for line in contacts::unfold(text) {
        let Some(prop) = contacts::parse_prop(&line) else { continue };
        let value = prop.value.trim().to_ascii_uppercase();
        match (prop.name.as_str(), value.as_str()) {
            ("BEGIN", "VEVENT") if props.is_none() => {
                props = Some(Vec::new());
                alarms.clear();
            }
            ("END", "VEVENT") if other_depth == 0 && alarm.is_none() => {
                if let Some(found) = props.take() {
                    match ics_event(&found, &alarms, &mut report) {
                        Some(e) => events.push(e),
                        None if found.iter().any(|p| p.name == "RECURRENCE-ID") => {}
                        None => report.skipped += 1,
                    }
                }
            }
            ("BEGIN", "VALARM") if props.is_some() && alarm.is_none() && other_depth == 0 => alarm = Some(Vec::new()),
            ("END", "VALARM") if alarm.is_some() => alarms.push(alarm.take().unwrap_or_default()),
            ("BEGIN", _) if props.is_some() => other_depth += 1,
            ("END", _) if props.is_some() && other_depth > 0 => other_depth -= 1,
            _ if other_depth > 0 => {}
            _ => {
                if let Some(a) = alarm.as_mut() {
                    a.push(prop);
                } else if let Some(p) = props.as_mut() {
                    p.push(prop);
                }
            }
        }
    }
    (events, report)
}

fn ics_date(at: NaiveDateTime, all_day: bool) -> String {
    if all_day {
        format!("VALUE=DATE:{}", at.format("%Y%m%d"))
    } else {
        // Floating time: each phone shows it as that time where it is, which is what a
        // family calendar means.
        format!(":{}", at.format("%Y%m%dT%H%M%S"))
    }
}

pub fn write_ics(events: &[&Event]) -> String {
    let mut out = String::new();
    let mut line = |text: String| contacts::fold(&text, &mut out);
    line("BEGIN:VCALENDAR".into());
    line("VERSION:2.0".into());
    line("PRODID:-//Castle//Calendar//EN".into());
    line("CALSCALE:GREGORIAN".into());
    for e in events {
        let Some((start, end)) = span(e) else { continue };
        let sep = |all_day: bool| if all_day { ";" } else { "" };
        line("BEGIN:VEVENT".into());
        let uid = if e.uid.is_empty() { format!("{}@castle", e.id) } else { e.uid.clone() };
        line(format!("UID:{}", contacts::escape(&uid)));
        let stamp = Utc.timestamp_millis_opt(e.modified as i64).single().unwrap_or_else(Utc::now);
        line(format!("DTSTAMP:{}", stamp.format("%Y%m%dT%H%M%SZ")));
        line(format!("DTSTART{}{}", sep(e.all_day), ics_date(start, e.all_day)));
        line(format!("DTEND{}{}", sep(e.all_day), ics_date(end, e.all_day)));
        line(format!("SUMMARY:{}", contacts::escape(&e.title)));
        if !e.place.is_empty() {
            line(format!("LOCATION:{}", contacts::escape(&e.place)));
        }
        if !e.notes.is_empty() {
            line(format!("DESCRIPTION:{}", contacts::escape(&e.notes)));
        }
        let r = &e.repeat;
        if let Some(freq) = match r.every.as_str() {
            "day" => Some("DAILY"),
            "week" => Some("WEEKLY"),
            "month" => Some("MONTHLY"),
            "year" => Some("YEARLY"),
            _ => None,
        } {
            let mut rule = format!("RRULE:FREQ={freq}");
            if r.interval > 1 {
                rule.push_str(&format!(";INTERVAL={}", r.interval));
            }
            if r.count > 0 {
                rule.push_str(&format!(";COUNT={}", r.count));
            } else if let Ok(until) = NaiveDate::parse_from_str(&r.until, "%Y-%m-%d") {
                // UNTIL takes the same form as DTSTART; the end of that day keeps it in.
                let last = if e.all_day { until.format("%Y%m%d").to_string() } else { until.and_hms_opt(23, 59, 59).map(|t| t.format("%Y%m%dT%H%M%S").to_string()).unwrap_or_default() };
                rule.push_str(&format!(";UNTIL={last}"));
            }
            line(rule);
            for skip in &r.skip {
                if let Some(at) = parse_time(skip) {
                    line(format!("EXDATE{}{}", sep(e.all_day), ics_date(at, e.all_day)));
                }
            }
        }
        for minutes in &e.reminders {
            line("BEGIN:VALARM".into());
            line("ACTION:DISPLAY".into());
            line(format!("DESCRIPTION:{}", contacts::escape(&e.title)));
            line(format!("TRIGGER:-PT{minutes}M"));
            line("END:VALARM".into());
        }
        line("END:VEVENT".into());
    }
    line("END:VCALENDAR".into());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> NaiveDateTime {
        parse_time(s).unwrap()
    }

    fn event(title: &str, start: &str, end: &str) -> Event {
        Event { title: title.into(), start: start.into(), end: end.into(), ..Event::default() }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("castle-calendar-{name}-{}", crate::random_hex(4)));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn an_event_is_tidied_and_checked() {
        let e = tidy(event("  Dinner  ", "2026-12-24T19:00:30", "")).unwrap();
        assert_eq!((e.title.as_str(), e.start.as_str(), e.end.as_str()), ("Dinner", "2026-12-24T19:00", "2026-12-24T20:00"));
        let day = tidy(Event { all_day: true, ..event("Trip", "2026-12-24T10:00", "2026-12-26") }).unwrap();
        assert_eq!((day.start.as_str(), day.end.as_str()), ("2026-12-24", "2026-12-26"));
        assert!(tidy(event("", "2026-12-24T19:00", "")).is_err());
        assert!(tidy(event("Backwards", "2026-12-24T19:00", "2026-12-24T18:00")).is_err());
        assert!(tidy(event("Never", "Christmas", "")).is_err());
        let mut odd = event("Odd repeat", "2026-12-24T19:00", "");
        odd.repeat.every = "fortnight".into();
        odd.reminders = vec![30, 10, 10, 99_999];
        let odd = tidy(odd).unwrap();
        assert_eq!(odd.repeat, Repeat::default());
        assert_eq!(odd.reminders, vec![10, 30]);
    }

    #[test]
    fn repeats_land_where_they_should() {
        let mut weekly = tidy(event("Trash out", "2026-12-03T19:00", "2026-12-03T19:15")).unwrap();
        weekly.repeat = Repeat { every: "week".into(), interval: 2, skip: vec!["2026-12-17T19:00".into()], ..Repeat::default() };
        let got: Vec<String> = occurrences(&weekly, at("2026-12-01"), at("2027-01-15")).iter().map(|(s, _)| show(*s, false)).collect();
        assert_eq!(got, ["2026-12-03T19:00", "2026-12-31T19:00", "2027-01-14T19:00"]);

        // A far later look jumps ahead instead of walking every week since.
        let later = occurrences(&weekly, at("2036-06-01"), at("2036-06-15"));
        assert_eq!(later.len(), 1);

        // The 31st is left out of months that do not have one, and still counted right.
        let mut monthly = tidy(event("Rent", "2027-01-31T09:00", "")).unwrap();
        monthly.repeat = Repeat { every: "month".into(), count: 3, ..Repeat::default() };
        let got: Vec<String> = occurrences(&monthly, at("2027-01-01"), at("2028-01-01")).iter().map(|(s, _)| show(*s, false)).collect();
        assert_eq!(got, ["2027-01-31T09:00", "2027-03-31T09:00", "2027-05-31T09:00"]);

        // February 29th, every year, until 2036: only leap years.
        let mut leap = tidy(Event { all_day: true, ..event("Leap day", "2028-02-29", "") }).unwrap();
        leap.repeat = Repeat { every: "year".into(), until: "2036-12-31".into(), ..Repeat::default() };
        let got: Vec<String> = occurrences(&leap, at("2028-01-01"), at("2040-01-01")).iter().map(|(s, _)| show(*s, true)).collect();
        assert_eq!(got, ["2028-02-29", "2032-02-29", "2036-02-29"]);

        // An event already going when the look starts is in it.
        let trip = tidy(Event { all_day: true, ..event("Trip", "2026-12-20", "2026-12-28") }).unwrap();
        assert_eq!(occurrences(&trip, at("2026-12-25"), at("2026-12-26")).len(), 1);
        assert!(occurrences(&trip, at("2026-12-29"), at("2026-12-30")).is_empty());
    }

    #[test]
    fn the_store_saves_lists_skips_and_deletes() {
        let cal = Calendar::open(scratch("store"));
        assert!(cal.events("../etc").is_err());
        let mut e = event("Piano", "2026-12-02T16:00", "2026-12-02T17:00");
        e.repeat.every = "week".into();
        let saved = cal.save("owner", e).unwrap();
        assert_eq!(saved.source, "Castle");
        let month = cal.between("owner", "2026-12-01", "2026-12-31").unwrap();
        assert_eq!(month.len(), 5);
        assert!(month.iter().all(|o| o.repeats && o.id == saved.id));
        cal.skip("owner", &saved.id, "2026-12-23T16:00").unwrap();
        assert!(cal.skip("owner", &saved.id, "2026-12-24T16:00").is_err());
        assert_eq!(cal.between("owner", "2026-12-01", "2026-12-31").unwrap().len(), 4);
        let next = cal.upcoming("owner", at("2026-12-02T16:30"), 7, 5).unwrap();
        assert_eq!(next.first().map(|o| o.start.as_str()), Some("2026-12-02T16:00"));
        assert!(cal.between("owner", "2026-01-01", "2027-12-31").is_err());
        assert!(cal.events("mom").unwrap().is_empty());
        assert_eq!(cal.delete("owner", &[saved.id.clone()]).unwrap(), 1);
        assert!(cal.events("owner").unwrap().is_empty());
    }

    // The routes, end to end: save, look, take one out, export.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_routes_save_look_skip_and_export() {
        use crate::wallet::tests::{call, scratch, test_box};
        use axum::http::StatusCode;
        use serde_json::json;
        let root = scratch();
        let st = test_box(&root);
        let token = "t".repeat(64);
        let body = json!({ "person": "owner", "event": { "title": "Book club", "start": "2026-12-07T19:00", "repeat": { "every": "month" }, "reminders": [60] } });
        let saved = call(&st, "POST", "/calendar/save", &token, Some(body)).await;
        assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);
        let id = saved.body["id"].as_str().unwrap().to_string();
        assert_eq!(saved.body["end"], "2026-12-07T20:00");
        let year = call(&st, "GET", "/calendar?person=owner&from=2026-12-01&to=2027-03-31", &token, None).await;
        assert_eq!(year.body.as_array().map(Vec::len), Some(4), "{}", year.text);
        let skip = call(&st, "POST", "/calendar/skip", &token, Some(json!({ "person": "owner", "id": id, "start": "2027-01-07T19:00" }))).await;
        assert_eq!(skip.status, StatusCode::OK, "{}", skip.text);
        let year = call(&st, "GET", "/calendar?person=owner&from=2026-12-01&to=2027-03-31", &token, None).await;
        assert_eq!(year.body.as_array().map(Vec::len), Some(3));
        let bad = call(&st, "POST", "/calendar/save", &token, Some(json!({ "event": { "title": "", "start": "2026-12-07T19:00" } }))).await;
        assert_ne!(bad.status, StatusCode::OK);
        let ics = call(&st, "GET", "/calendar/export?person=owner", &token, None).await;
        assert!(ics.text.contains("SUMMARY:Book club") && ics.text.contains("RRULE:FREQ=MONTHLY") && ics.text.contains("EXDATE:20270107T190000"), "{}", ics.text);
        assert_eq!(call(&st, "GET", "/calendar/events", "", None).await.status, StatusCode::UNAUTHORIZED);
    }

    // Members use the calendar too, and each person reaches only their own, whoever the app
    // names: Mom cannot read or change the owner's, and the owner (an admin) cannot read hers.
    #[tokio::test(flavor = "multi_thread")]
    async fn each_person_reaches_only_their_own_calendar() {
        use crate::people;
        use crate::wallet::tests::{call, scratch, sign_in, test_box};
        use axum::http::StatusCode;
        use serde_json::json;
        let root = scratch();
        let st = test_box(&root);
        st.people.set_password(people::OWNER, "", "owner-password-1").unwrap();
        st.people.add("Mom", "first-password-1", people::MEMBER).unwrap();
        st.people.set_password("mom", "first-password-1", "mom-password-1").unwrap();
        let owner = sign_in(&st, "owner", "owner-password-1").await;
        let mom = sign_in(&st, "mom", "mom-password-1").await;
        let token = "t".repeat(64);

        let mine = call(&st, "POST", "/calendar/save", &owner, Some(json!({ "event": { "title": "Owner dentist", "start": "2026-12-08T09:00" } }))).await;
        assert_eq!(mine.status, StatusCode::OK, "{}", mine.text);
        let owner_id = mine.body["id"].as_str().unwrap().to_string();
        // Mom names the owner on purpose: it still lands in her own calendar.
        let hers = call(&st, "POST", "/calendar/save", &mom, Some(json!({ "person": "owner", "event": { "title": "Mom book club", "start": "2026-12-09T19:00" } }))).await;
        assert_eq!(hers.status, StatusCode::OK, "{}", hers.text);
        let mom_id = hers.body["id"].as_str().unwrap().to_string();

        let titles = |a: &crate::wallet::tests::Answer| a.body.as_array().unwrap().iter().map(|e| e["title"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(titles(&call(&st, "GET", "/calendar/events?person=owner", &mom, None).await), ["Mom book club"]);
        assert_eq!(titles(&call(&st, "GET", "/calendar?person=owner&from=2026-12-01&to=2026-12-31", &mom, None).await), ["Mom book club"]);
        assert_eq!(titles(&call(&st, "GET", "/calendar/events?person=mom", &owner, None).await), ["Owner dentist"]);
        assert_eq!(titles(&call(&st, "GET", "/calendar/events", &token, None).await), ["Owner dentist"], "the box token is the owner");
        let ics = call(&st, "GET", "/calendar/export?person=owner", &mom, None).await;
        assert!(ics.text.contains("Mom book club") && !ics.text.contains("Owner dentist"), "{}", ics.text);

        // Mom cannot take out or delete the owner's event by its id, nor the owner hers.
        let gone = call(&st, "POST", "/calendar/delete", &mom, Some(json!({ "person": "owner", "ids": [owner_id] }))).await;
        assert_eq!(gone.body["deleted"], 0, "{}", gone.text);
        assert_ne!(call(&st, "POST", "/calendar/skip", &mom, Some(json!({ "person": "owner", "id": owner_id, "start": "2026-12-08T09:00" }))).await.status, StatusCode::OK);
        assert_eq!(call(&st, "POST", "/calendar/delete", &owner, Some(json!({ "person": "mom", "ids": [mom_id] }))).await.body["deleted"], 0);
        assert_eq!(titles(&call(&st, "GET", "/calendar/events", &owner, None).await), ["Owner dentist"]);
        assert_eq!(titles(&call(&st, "GET", "/calendar/events", &mom, None).await), ["Mom book club"]);
        assert_eq!(call(&st, "GET", "/calendar/upcoming", &mom, None).await.status, StatusCode::OK);
        std::fs::remove_dir_all(root).ok();
    }

    const PHONE: &str ="BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Apple Inc.//iPhone OS 18.0//EN\r\nBEGIN:VTIMEZONE\r\nTZID:America/Chicago\r\nBEGIN:STANDARD\r\nDTSTART:19701101T020000\r\nTZOFFSETFROM:-0500\r\nTZOFFSETTO:-0600\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:piano-1@example.com\r\nDTSTART;TZID=America/Chicago:20261202T160000\r\nDURATION:PT45M\r\nSUMMARY:Piano\\, with Ana\r\nLOCATION:12 Oak St\r\nDESCRIPTION:Bring the\\nbook\r\nRRULE:FREQ=WEEKLY;BYDAY=WE;UNTIL=20270301T000000Z\r\nEXDATE;TZID=America/Chicago:20261223T160000\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:bday@example.com\r\nDTSTART;VALUE=DATE:20270719\r\nDTEND;VALUE=DATE:20270720\r\nSUMMARY:Dad's birthday\r\nRRULE:FREQ=YEARLY\r\nBEGIN:VALARM\r\nTRIGGER:-P1D\r\nEND:VALARM\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:piano-1@example.com\r\nRECURRENCE-ID;TZID=America/Chicago:20261209T160000\r\nDTSTART;TZID=America/Chicago:20261209T170000\r\nSUMMARY:Piano (late)\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:x@example.com\r\nSUMMARY:No start\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:gone@example.com\r\nDTSTART:20261205T100000Z\r\nSTATUS:CANCELLED\r\nSUMMARY:Called off\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:tue@example.com\r\nDTSTART:20261201T180000\r\nSUMMARY:Second Tuesday club\r\nRRULE:FREQ=MONTHLY;BYDAY=2TU\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    #[test]
    fn a_phone_calendar_is_read_with_its_repeats_and_reminders() {
        let (events, report) = parse_ics(PHONE);
        assert_eq!(events.len(), 3);
        assert_eq!(report, ImportReport { skipped: 2, simplified: 2, zoned: 1, ..ImportReport::default() });
        let piano = &events[0];
        assert_eq!((piano.title.as_str(), piano.place.as_str(), piano.notes.as_str()), ("Piano, with Ana", "12 Oak St", "Bring the\nbook"));
        assert_eq!((piano.start.as_str(), piano.end.as_str()), ("2026-12-02T16:00", "2026-12-02T16:45"));
        assert_eq!(piano.repeat.every, "week");
        assert_eq!(piano.repeat.skip, ["2026-12-23T16:00"]);
        assert_eq!(piano.reminders, [15]);
        let bday = &events[1];
        assert!(bday.all_day);
        assert_eq!((bday.start.as_str(), bday.end.as_str()), ("2027-07-19", "2027-07-19"));
        assert_eq!(bday.reminders, [24 * 60]);
        assert_eq!(ics_duration("P1W2DT3H"), Some(Duration::days(9) + Duration::hours(3)));
        assert_eq!(ics_duration("PT"), Some(Duration::zero()));
        assert_eq!(ics_duration("1H"), None);
    }

    #[test]
    fn importing_twice_changes_nothing_and_export_reads_back() {
        let cal = Calendar::open(scratch("ics"));
        let first = cal.import("owner", PHONE, "phone.ics").unwrap();
        assert_eq!((first.added, first.updated), (3, 0));
        let again = cal.import("owner", PHONE, "phone.ics").unwrap();
        assert_eq!((again.added, again.updated), (0, 3));
        let kept = cal.events("owner").unwrap();
        assert_eq!(kept.len(), 3);
        assert!(kept.iter().all(|e| e.source == "phone.ics"));

        let text = cal.export("owner", None).unwrap();
        assert!(text.lines().all(|l| l.len() <= 76), "lines are folded");
        let (back, report) = parse_ics(&text);
        assert_eq!(report, ImportReport::default());
        let strip = |e: &Event| Event { id: String::new(), source: String::new(), added: 0, modified: 0, ..e.clone() };
        let mut back: Vec<Event> = back.iter().map(strip).collect();
        let mut kept: Vec<Event> = kept.iter().map(strip).collect();
        back.sort_by(|a, b| a.uid.cmp(&b.uid));
        kept.sort_by(|a, b| a.uid.cmp(&b.uid));
        assert_eq!(back, kept);
    }
}
