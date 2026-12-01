//! Reading the files a bank lets you download: CSV and OFX/QFX.
//!
//! Castle connects to no bank. A person downloads a statement from their bank's website and
//! hands it to the wallet; this file turns it into rows (date, amount, description, memo and
//! the bank's own id when there is one). Nothing here touches the disk or the network.
//!
//! CSV has no standard, so the columns are guessed: from the header's words first (date,
//! description, amount, or separate debit and credit columns), then from what the data looks
//! like. A preamble before the header (account number, date range) is skipped. Dates may be
//! month first or day first: a header that says "DD/MM/YYYY" decides it, then any value whose
//! first part is over 12; otherwise month first, as US banks write them. The guess is shown
//! to the person, who corrects it before anything is imported (`Mapping`).
//!
//! OFX 1 is SGML whose leaf tags are never closed, OFX 2 is XML, and QFX is OFX with a few
//! extra tags. The reader below treats all of them as tag soup: a tag starts a field, its
//! text runs to the next tag, and a new <STMTTRN> ends the one before even when no closing
//! tag came. It takes the date, amount, name, memo and FITID of each transaction, and the
//! ledger balance.
//!
//! Amounts are kept as whole cents in an i64. A sum of US dollars never needs more.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

/// The most rows one import reads.
pub const MAX_ROWS: usize = 50_000;
const MAX_FIELD: usize = 500;
/// How far down a CSV the header may be.
const HEADER_SEARCH: usize = 40;

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub date: NaiveDate,
    /// Cents; money out is negative.
    pub amount: i64,
    pub description: String,
    pub memo: String,
    /// The bank's own id for the transaction (OFX FITID), when it gives one.
    pub bank_id: Option<String>,
}

/// Which CSV column holds what. -1: none.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mapping {
    /// The header's row (0-based), or -1 when the file has no header.
    pub header_row: i64,
    pub date: i64,
    pub description: i64,
    pub amount: i64,
    pub debit: i64,
    pub credit: i64,
    pub memo: i64,
    pub day_first: bool,
    /// Money out is written as a positive number (many credit card exports do this).
    pub negate: bool,
}

impl Default for Mapping {
    fn default() -> Self {
        Self { header_row: -1, date: -1, description: -1, amount: -1, debit: -1, credit: -1, memo: -1, day_first: false, negate: false }
    }
}

fn col(i: i64) -> Option<usize> {
    usize::try_from(i).ok()
}

/// What a file is, by its first bytes.
pub fn is_ofx(text: &str) -> bool {
    let head: String = text.chars().take(4000).collect::<String>().to_ascii_uppercase();
    head.contains("<OFX>") || head.contains("OFXHEADER")
}

// ---------------------------------------------------------------------------------------
// CSV
// ---------------------------------------------------------------------------------------

/// The separator: whichever of , ; and tab splits the first lines most evenly.
fn separator(text: &str) -> char {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).take(30).collect();
    let mut best = (',', 0usize);
    for sep in [',', ';', '\t'] {
        // Lines that split into the same number (more than one) of fields, outside quotes.
        let counts: Vec<usize> = lines.iter().map(|l| split_line_count(l, sep)).collect();
        let most = counts.iter().copied().filter(|&c| c > 1).fold(std::collections::HashMap::new(), |mut m, c| {
            *m.entry(c).or_insert(0usize) += 1;
            m
        });
        let score = most.values().copied().max().unwrap_or(0);
        if score > best.1 {
            best = (sep, score);
        }
    }
    best.0
}

fn split_line_count(line: &str, sep: char) -> usize {
    let mut quoted = false;
    let mut n = 1;
    for c in line.chars() {
        if c == '"' {
            quoted = !quoted;
        } else if c == sep && !quoted {
            n += 1;
        }
    }
    n
}

/// Splits CSV text into records: quoted fields may hold the separator, doubled quotes and
/// line breaks. Blank lines are dropped.
pub fn records(text: &str) -> Vec<Vec<String>> {
    let text = text.trim_start_matches('\u{feff}');
    let sep = separator(text);
    let mut out: Vec<Vec<String>> = Vec::new();
    let mut record: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    let push_record = |record: &mut Vec<String>, out: &mut Vec<Vec<String>>| {
        if record.iter().any(|f| !f.trim().is_empty()) && out.len() <= MAX_ROWS + HEADER_SEARCH {
            out.push(std::mem::take(record));
        } else {
            record.clear();
        }
    };
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    quoted = false;
                }
            } else if field.len() < MAX_FIELD * 4 {
                field.push(c);
            }
        } else if c == '"' {
            quoted = true;
        } else if c == sep {
            record.push(field.trim().to_string());
            field.clear();
        } else if c == '\n' || c == '\r' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            record.push(field.trim().to_string());
            field.clear();
            push_record(&mut record, &mut out);
        } else if field.len() < MAX_FIELD * 4 {
            field.push(c);
        }
    }
    if !field.is_empty() || !record.is_empty() {
        record.push(field.trim().to_string());
        push_record(&mut record, &mut out);
    }
    out
}

/// Cents from the ways banks write money: "$1,234.56", "-12.00", "(12.00)", "12.00-",
/// "12.00 CR", "12.00 DR", "1 234,56" and "1.234,56" (comma decimals). None for anything else.
pub fn parse_money(raw: &str) -> Option<i64> {
    let mut s = raw.trim().to_ascii_uppercase();
    if s.is_empty() {
        return None;
    }
    let mut negative = false;
    if s.ends_with("CR") {
        s.truncate(s.len() - 2);
    } else if s.ends_with("DR") {
        s.truncate(s.len() - 2);
        negative = true;
    }
    let mut s = s.trim().to_string();
    if s.starts_with('(') && s.ends_with(')') {
        negative = !negative;
        s = s[1..s.len() - 1].to_string();
    }
    let s = s.replace(['$', '€', '£', ' ', '\u{a0}'], "").replace("USD", "");
    let (mut s, mut sign) = (s.as_str(), false);
    if let Some(rest) = s.strip_prefix('-') {
        s = rest;
        sign = true;
    } else if let Some(rest) = s.strip_prefix('+') {
        s = rest;
    } else if let Some(rest) = s.strip_suffix('-') {
        s = rest;
        sign = true;
    }
    if let Some(rest) = s.strip_prefix('$') {
        s = rest;
    }
    if s.is_empty() || !s.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ',') || !s.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    // Comma decimals: the last separator is a comma followed by exactly two digits.
    let last_comma = s.rfind(',');
    let last_dot = s.rfind('.');
    let normal: String = match (last_comma, last_dot) {
        (Some(c), d) if d.is_none_or(|d| d < c) && s.len() - c == 3 && (d.is_some() || s.matches(',').count() == 1) => s.replace('.', "").replace(',', "."),
        _ => s.replace(',', ""),
    };
    let (whole, frac) = match normal.split_once('.') {
        Some((w, f)) => (w, f),
        None => (normal.as_str(), ""),
    };
    if frac.contains('.') || frac.len() > 4 || whole.len() > 13 {
        return None;
    }
    let whole: i64 = if whole.is_empty() { 0 } else { whole.parse().ok()? };
    let mut frac2: String = frac.chars().take(2).collect();
    while frac2.len() < 2 {
        frac2.push('0');
    }
    let mut cents = whole * 100 + frac2.parse::<i64>().ok()?;
    // Rounded half up on a third decimal.
    if frac.len() > 2 && frac.as_bytes()[2] >= b'5' {
        cents += 1;
    }
    if negative != sign {
        cents = -cents;
    }
    Some(cents)
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

fn year_of(n: i32) -> i32 {
    if n < 100 { 2000 + n } else { n }
}

/// A date in any of the common bank shapes. `day_first` decides 03/04/2026.
pub fn parse_date(raw: &str, day_first: bool) -> Option<NaiveDate> {
    let s = raw.trim();
    let s = s.split(['T', ' ']).next().filter(|first| first.len() >= 6 && first.chars().any(|c| c == '-' || c == '/' || c == '.')).unwrap_or(s);
    // 20260105
    if s.len() >= 8 && s.as_bytes()[..8].iter().all(u8::is_ascii_digit) {
        return NaiveDate::from_ymd_opt(s[..4].parse().ok()?, s[4..6].parse().ok()?, s[6..8].parse().ok()?);
    }
    let parts: Vec<&str> = s.split(['-', '/', '.', ' ', ',']).filter(|p| !p.is_empty()).collect();
    if parts.len() != 3 {
        return None;
    }
    let num = |p: &str| p.parse::<i32>().ok();
    let month_word = |p: &str| {
        let lower = p.to_ascii_lowercase();
        MONTHS.iter().position(|m| lower.starts_with(m)).map(|i| i as u32 + 1)
    };
    // "Jan 5 2026" / "5 Jan 2026"
    if let Some(m) = month_word(parts[0]) {
        return NaiveDate::from_ymd_opt(year_of(num(parts[2])?), m, num(parts[1])? as u32);
    }
    if let Some(m) = month_word(parts[1]) {
        return NaiveDate::from_ymd_opt(year_of(num(parts[2])?), m, num(parts[0])? as u32);
    }
    let (a, b, c) = (num(parts[0])?, num(parts[1])?, num(parts[2])?);
    if parts[0].len() == 4 {
        return NaiveDate::from_ymd_opt(a, b as u32, c as u32);
    }
    let (day, month) = if day_first { (a, b) } else { (b, a) };
    NaiveDate::from_ymd_opt(year_of(c), month as u32, day as u32)
}

/// Whether a value looks like a date in either order.
fn looks_like_date(s: &str) -> bool {
    parse_date(s, false).is_some() || parse_date(s, true).is_some()
}

fn header_words(cell: &str) -> String {
    cell.to_ascii_lowercase().replace(['_', '.'], " ")
}

/// Index of the first header cell that matches any word, skipping ones already taken.
fn find(header: &[String], words: &[&str], not: &[&str], taken: &[i64]) -> i64 {
    for w in words {
        for (i, h) in header.iter().enumerate() {
            let h = header_words(h);
            if h.contains(w) && !not.iter().any(|n| h.contains(n)) && !taken.contains(&(i as i64)) {
                return i as i64;
            }
        }
    }
    -1
}

const DATE_WORDS: [&str; 5] = ["transaction date", "trans date", "date", "posted", "time"];
const DESCRIPTION_WORDS: [&str; 9] = ["description", "payee", "merchant", "name", "details", "narrative", "particulars", "transaction", "memo"];
const AMOUNT_WORDS: [&str; 2] = ["amount", "value"];
const DEBIT_WORDS: [&str; 7] = ["debit", "withdrawal", "money out", "paid out", "outflow", "spent", "charge"];
const CREDIT_WORDS: [&str; 6] = ["credit", "deposit", "money in", "paid in", "inflow", "received"];

fn is_header(row: &[String]) -> bool {
    let words: Vec<String> = row.iter().map(|c| header_words(c)).collect();
    let has = |list: &[&str]| words.iter().any(|w| list.iter().any(|l| w.contains(l)));
    row.len() >= 2 && has(&["date", "posted"]) && (has(&AMOUNT_WORDS) || has(&DEBIT_WORDS) || has(&CREDIT_WORDS)) && !row.iter().any(|c| parse_money(c).is_some() && c.len() > 2)
}

/// Guesses which column holds what, from the header and the first rows of data.
pub fn guess(records: &[Vec<String>]) -> Mapping {
    let mut m = Mapping::default();
    let header_at = records.iter().take(HEADER_SEARCH).position(|r| is_header(r));
    // A hint about the date order anywhere above the data ("Dates are DD/MM/YYYY").
    let hint_rows = header_at.map_or(0, |h| h + 1).max(1).min(records.len());
    let hint = records[..hint_rows].iter().flatten().map(|c| c.to_ascii_lowercase()).collect::<Vec<_>>().join(" ");
    if hint.contains("dd/mm") || hint.contains("dd-mm") || hint.contains("dd.mm") || hint.contains("day first") {
        m.day_first = true;
    }
    let data_start = header_at.map_or(0, |h| h + 1);
    let data: Vec<&Vec<String>> = records.iter().skip(data_start).take(200).collect();
    if let Some(h) = header_at {
        m.header_row = h as i64;
        let header = &records[h];
        m.date = find(header, &DATE_WORDS, &["update"], &[]);
        m.debit = find(header, &DEBIT_WORDS, &["credit/debit", "debit/credit", "card"], &[m.date]);
        m.credit = find(header, &CREDIT_WORDS, &["credit/debit", "debit/credit", "card"], &[m.date, m.debit]);
        m.amount = find(header, &AMOUNT_WORDS, &["balance"], &[m.date, m.debit, m.credit]);
        if m.amount >= 0 {
            // One signed column wins over separate ones only when both are not there.
            if m.debit >= 0 && m.credit >= 0 {
                m.amount = -1;
            } else {
                m.debit = -1;
                m.credit = -1;
            }
        } else if (m.debit >= 0) != (m.credit >= 0) {
            // A lone "debit" column is the amount itself.
            m.amount = m.debit.max(m.credit);
            m.debit = -1;
            m.credit = -1;
        }
        let taken = [m.date, m.amount, m.debit, m.credit];
        m.description = find(header, &DESCRIPTION_WORDS[..8], &["date", "type", "id", "number", "category"], &taken);
        m.memo = find(header, &["memo", "notes", "reference", "extended details"], &[], &[m.date, m.amount, m.debit, m.credit, m.description]);
        if m.description < 0 && m.memo >= 0 {
            m.description = m.memo;
            m.memo = -1;
        }
    }
    let width = data.iter().map(|r| r.len()).max().unwrap_or(0);
    let share = |i: usize, test: &dyn Fn(&str) -> bool| {
        let filled: Vec<&String> = data.iter().filter_map(|r| r.get(i)).filter(|c| !c.is_empty()).collect();
        if filled.is_empty() { 0.0 } else { filled.iter().filter(|c| test(c)).count() as f64 / filled.len() as f64 }
    };
    // What the data says, for anything the header did not.
    if m.date < 0 {
        m.date = (0..width).find(|&i| share(i, &looks_like_date) > 0.8).map_or(-1, |i| i as i64);
    }
    if m.amount < 0 && m.debit < 0 && m.credit < 0 {
        m.amount = (0..width)
            .filter(|&i| i as i64 != m.date)
            .find(|&i| share(i, &|c| parse_money(c).is_some() && (c.contains('.') || c.contains(','))) > 0.8)
            .map_or(-1, |i| i as i64);
    }
    if m.description < 0 {
        let taken = [m.date, m.amount, m.debit, m.credit, m.memo];
        m.description = (0..width)
            .filter(|&i| !taken.contains(&(i as i64)))
            .filter(|&i| share(i, &|c| parse_money(c).is_none() && !looks_like_date(c)) > 0.6)
            .max_by_key(|&i| data.iter().filter_map(|r| r.get(i)).map(|c| c.len()).sum::<usize>())
            .map_or(-1, |i| i as i64);
    }
    // The order of the date's parts, from values that can only be read one way.
    if !m.day_first {
        if let Some(d) = col(m.date) {
            let firsts: Vec<i32> = data
                .iter()
                .filter_map(|r| r.get(d))
                .filter_map(|c| {
                    let parts: Vec<&str> = c.split(['/', '-', '.']).collect();
                    (parts.len() == 3 && parts[0].len() <= 2).then(|| parts[0].trim().parse().ok()).flatten()
                })
                .collect();
            if firsts.iter().any(|&f| f > 12) {
                m.day_first = true;
            }
        }
    }
    m
}

/// The rows a mapping reads, and how many lines could not be read.
pub fn csv_rows(records: &[Vec<String>], m: &Mapping) -> Result<(Vec<Row>, usize), String> {
    let date = col(m.date).ok_or("choose the date column")?;
    let description = col(m.description).ok_or("choose the description column")?;
    if col(m.amount).is_none() && col(m.debit).is_none() && col(m.credit).is_none() {
        return Err("choose the amount column, or the debit and credit columns".into());
    }
    let start = usize::try_from(m.header_row + 1).unwrap_or(0);
    let mut rows = Vec::new();
    let mut problems = 0;
    for record in records.iter().skip(start) {
        let get = |i: Option<usize>| i.and_then(|i| record.get(i)).map(String::as_str).unwrap_or("");
        let Some(day) = parse_date(get(Some(date)), m.day_first) else {
            problems += 1;
            continue;
        };
        let amount = match col(m.amount) {
            Some(_) => parse_money(get(col(m.amount))),
            None => {
                let out = parse_money(get(col(m.debit))).map(|v| v.abs());
                let inn = parse_money(get(col(m.credit))).map(|v| v.abs());
                match (out, inn) {
                    (None, None) => None,
                    (o, i) => Some(i.unwrap_or(0) - o.unwrap_or(0)),
                }
            }
        };
        let Some(mut amount) = amount else {
            problems += 1;
            continue;
        };
        if m.negate {
            amount = -amount;
        }
        let text = get(Some(description)).chars().take(MAX_FIELD).collect::<String>();
        let memo = get(col(m.memo).filter(|&i| i != description)).chars().take(MAX_FIELD).collect::<String>();
        rows.push(Row { date: day, amount, description: text, memo, bank_id: None });
        if rows.len() >= MAX_ROWS {
            break;
        }
    }
    Ok((rows, problems))
}

// ---------------------------------------------------------------------------------------
// OFX and QFX
// ---------------------------------------------------------------------------------------

#[derive(Debug, Default, PartialEq)]
pub struct Ofx {
    pub rows: Vec<Row>,
    /// The ledger balance and the day it was as of.
    pub balance: Option<(NaiveDate, i64)>,
    pub problems: usize,
}

/// Decodes the few entities OFX files use.
fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&nbsp;", " ").replace("&amp;", "&")
}

/// Every (tag, text) in the file, in order: "<NAME>Coffee" gives ("NAME", "Coffee");
/// "</STMTTRN>" gives ("/STMTTRN", "").
fn tags(text: &str) -> Vec<(String, String)> {
    let start = text.to_ascii_uppercase().find("<OFX").unwrap_or(0);
    let body = &text[start..];
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(open) = rest.find('<') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('>') else { break };
        let name = after[..close].trim().to_ascii_uppercase();
        let after_tag = &after[close + 1..];
        let next = after_tag.find('<').unwrap_or(after_tag.len());
        let value = unescape(after_tag[..next].trim());
        if !name.starts_with('?') && !name.starts_with('!') {
            out.push((name.split_whitespace().next().unwrap_or("").to_string(), value));
        }
        rest = &after_tag[next..];
        if out.len() > MAX_ROWS * 12 {
            break;
        }
    }
    out
}

/// Reads an OFX, QFX or OFX 2 (XML) statement.
pub fn ofx(text: &str) -> Ofx {
    let mut out = Ofx::default();
    let mut current: Option<Vec<(String, String)>> = None;
    let mut ledger: Option<Vec<(String, String)>> = None;
    let finish = |fields: Vec<(String, String)>, out: &mut Ofx| {
        let get = |k: &str| fields.iter().find(|(t, _)| t == k).map(|(_, v)| v.clone()).unwrap_or_default();
        let date = parse_date(&get("DTPOSTED"), false).or_else(|| parse_date(&get("DTUSER"), false));
        let amount = parse_money(&get("TRNAMT"));
        match (date, amount) {
            (Some(date), Some(amount)) if out.rows.len() < MAX_ROWS => {
                let mut name = get("NAME");
                if name.is_empty() {
                    name = get("PAYEE");
                }
                let memo = get("MEMO");
                if name.is_empty() {
                    name = memo.clone();
                }
                let id = get("FITID");
                out.rows.push(Row {
                    date,
                    amount,
                    description: name.chars().take(MAX_FIELD).collect(),
                    memo: memo.chars().take(MAX_FIELD).collect(),
                    bank_id: (!id.is_empty()).then(|| id.chars().take(120).collect()),
                })
            }
            _ => out.problems += 1,
        }
    };
    for (tag, value) in tags(text) {
        match tag.as_str() {
            "STMTTRN" => {
                if let Some(done) = current.take() {
                    finish(done, &mut out);
                }
                current = Some(Vec::new());
            }
            "/STMTTRN" | "/BANKTRANLIST" | "LEDGERBAL" | "AVAILBAL" | "/STMTRS" | "/CCSTMTRS" => {
                if let Some(done) = current.take() {
                    finish(done, &mut out);
                }
                // The ledger balance's first BALAMT and DTASOF are kept; the available
                // balance after it, which has the same tags, is not.
                if tag == "LEDGERBAL" && ledger.is_none() {
                    ledger = Some(Vec::new());
                }
            }
            "/LEDGERBAL" => {}
            _ => {
                if let Some(fields) = current.as_mut() {
                    if !tag.starts_with('/') {
                        fields.push((tag, value));
                    }
                } else if let Some(fields) = ledger.as_mut() {
                    if (tag == "BALAMT" || tag == "DTASOF") && !fields.iter().any(|(t, _)| *t == tag) {
                        fields.push((tag, value));
                    }
                }
            }
        }
    }
    if let Some(done) = current.take() {
        finish(done, &mut out);
    }
    if let Some(fields) = ledger {
        let get = |k: &str| fields.iter().find(|(t, _)| t == k).map(|(_, v)| v.clone()).unwrap_or_default();
        if let (Some(amount), Some(date)) = (parse_money(&get("BALAMT")), parse_date(&get("DTASOF"), false)) {
            out.balance = Some((date, amount));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn money_in_every_shape_banks_write_it() {
        for (raw, cents) in [
            ("12.34", 1234), ("-12.34", -1234), ("$1,234.56", 123456), ("(45.00)", -4500), ("45.00-", -4500), ("12.5", 1250),
            ("100", 10000), ("12.00 CR", 1200), ("12.00 DR", -1200), ("1.234,56", 123456), ("1 234,56", 123456), ("-$5.00", -500), ("+3.10", 310), ("0.005", 1),
        ] {
            assert_eq!(parse_money(raw), Some(cents), "{raw}");
        }
        for bad in ["", "abc", "12.3.4", "--", "$"] {
            assert_eq!(parse_money(bad), None, "{bad}");
        }
    }

    #[test]
    fn dates_in_both_orders_and_with_words() {
        assert_eq!(parse_date("2026-01-05", false), Some(d("2026-01-05")));
        assert_eq!(parse_date("01/05/2026", false), Some(d("2026-01-05")));
        assert_eq!(parse_date("01/05/2026", true), Some(d("2026-05-01")));
        assert_eq!(parse_date("1/5/26", false), Some(d("2026-01-05")));
        assert_eq!(parse_date("Jan 5, 2026", false), Some(d("2026-01-05")));
        assert_eq!(parse_date("05 Jan 2026", false), Some(d("2026-01-05")));
        assert_eq!(parse_date("20260105120000.000[-5:EST]", false), Some(d("2026-01-05")));
        assert_eq!(parse_date("2026-01-05T10:00:00", false), Some(d("2026-01-05")));
        assert_eq!(parse_date("31/12/2025", false), None, "month 31 does not exist");
        assert_eq!(parse_date("nonsense", false), None);
    }

    /// A bank export, guessed and read; the rows as (date, cents, description).
    fn read(csv: &str) -> (Mapping, Vec<(String, i64, String)>) {
        let recs = records(csv);
        let m = guess(&recs);
        let (rows, _) = csv_rows(&recs, &m).unwrap();
        (m, rows.into_iter().map(|r| (r.date.to_string(), r.amount, r.description)).collect())
    }

    #[test]
    fn a_plain_export_with_quoted_commas() {
        let csv = "Date,Description,Amount,Balance\r\n01/03/2026,\"COFFEE SHOP, MAIN ST\",-4.50,995.50\r\n01/04/2026,\"Payroll \"\"ACME\"\"\",1500.00,2495.50\r\n";
        let (m, rows) = read(csv);
        assert_eq!((m.date, m.description, m.amount, m.header_row), (0, 1, 2, 0));
        assert_eq!(rows[0], ("2026-01-03".into(), -450, "COFFEE SHOP, MAIN ST".into()));
        assert_eq!(rows[1], ("2026-01-04".into(), 150000, "Payroll \"ACME\"".into()));
    }

    #[test]
    fn separate_debit_and_credit_columns() {
        let csv = "Posted Date,Payee,Debit,Credit\n2026-02-01,Grocery Town,52.10,\n2026-02-02,Refund Store,,12.00\n";
        let (m, rows) = read(csv);
        assert_eq!((m.amount, m.debit, m.credit), (-1, 2, 3));
        assert_eq!(rows, vec![("2026-02-01".into(), -5210, "Grocery Town".into()), ("2026-02-02".into(), 1200, "Refund Store".into())]);
    }

    #[test]
    fn day_first_dates_stated_in_the_header() {
        let csv = "Date (DD/MM/YYYY);Narrative;Value\n03/04/2026;Bakery;-3,20\n05/04/2026;Book Shop;-10,00\n";
        let (m, rows) = read(csv);
        assert!(m.day_first);
        assert_eq!(rows[0], ("2026-04-03".into(), -320, "Bakery".into()));
    }

    #[test]
    fn day_first_dates_found_in_the_data() {
        let csv = "Date,Details,Amount\n03/04/2026,Bakery,-3.20\n25/04/2026,Book Shop,-10.00\n";
        let (m, rows) = read(csv);
        assert!(m.day_first, "25 can only be a day");
        assert_eq!(rows[1].0, "2026-04-25");
    }

    #[test]
    fn negatives_in_parentheses() {
        let csv = "Transaction Date,Merchant Name,Amount\n03/01/2026,Streaming Service,(15.99)\n03/02/2026,Paycheck,\"2,000.00\"\n";
        let (_, rows) = read(csv);
        assert_eq!(rows[0].1, -1599);
        assert_eq!(rows[1].1, 200000);
    }

    #[test]
    fn a_preamble_before_the_header() {
        let csv = "Example Bank\nAccount,XXXX1234\nStatement period,01/01/2026 - 01/31/2026\n\nTrans Date,Post Date,Description,Category,Amount\n01/05/2026,01/06/2026,Hardware Depot,Home,-23.45\n01/07/2026,01/07/2026,Gas & Go,Auto,-40.00\n";
        let (m, rows) = read(csv);
        assert_eq!(m.header_row, 3, "counted in records: the blank line is not one");
        assert_eq!((m.date, m.description, m.amount), (0, 2, 4));
        assert_eq!(rows, vec![("2026-01-05".into(), -2345, "Hardware Depot".into()), ("2026-01-07".into(), -4000, "Gas & Go".into())]);
    }

    #[test]
    fn no_header_at_all_is_read_from_the_data() {
        let csv = "2026-03-01,Corner Market,-18.20\n2026-03-02,Parking Garage,-6.00\n2026-03-03,Transfer from savings,100.00\n";
        let (m, rows) = read(csv);
        assert_eq!((m.header_row, m.date, m.description, m.amount), (-1, 0, 1, 2));
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn a_credit_card_export_with_purchases_positive_is_flipped_on_request() {
        let csv = "Date,Description,Amount\n04/01/2026,Online Store,25.00\n04/02/2026,Payment Thank You,-100.00\n";
        let recs = records(csv);
        let mut m = guess(&recs);
        m.negate = true;
        let (rows, _) = csv_rows(&recs, &m).unwrap();
        assert_eq!((rows[0].amount, rows[1].amount), (-2500, 10000));
    }

    #[test]
    fn ofx_sgml_qfx_without_closing_tags() {
        let qfx = "OFXHEADER:100\nDATA:OFXSGML\nVERSION:102\n\n<OFX><SIGNONMSGSRSV1><SONRS><STATUS><CODE>0<SEVERITY>INFO</STATUS></SONRS></SIGNONMSGSRSV1>\n<BANKMSGSRSV1><STMTTRNRS><STMTRS><CURDEF>USD<BANKACCTFROM><BANKID>000000000<ACCTID>0000<ACCTTYPE>CHECKING</BANKACCTFROM>\n<BANKTRANLIST><DTSTART>20260101<DTEND>20260131\n<STMTTRN><TRNTYPE>DEBIT<DTPOSTED>20260105120000[-5:EST]<TRNAMT>-12.50<FITID>A1<NAME>LUNCH PLACE<MEMO>CARD 0000\n<STMTTRN><TRNTYPE>CREDIT<DTPOSTED>20260110<TRNAMT>1000.00<FITID>A2<NAME>PAYROLL &amp; CO\n</BANKTRANLIST><LEDGERBAL><BALAMT>2345.67<DTASOF>20260131</LEDGERBAL></STMTRS></STMTTRNRS></BANKMSGSRSV1></OFX>";
        let read = ofx(qfx);
        assert_eq!(read.rows.len(), 2);
        assert_eq!(read.rows[0], Row { date: d("2026-01-05"), amount: -1250, description: "LUNCH PLACE".into(), memo: "CARD 0000".into(), bank_id: Some("A1".into()) });
        assert_eq!(read.rows[1].description, "PAYROLL & CO");
        assert_eq!(read.balance, Some((d("2026-01-31"), 234567)));
        assert_eq!(read.problems, 0);
    }

    #[test]
    fn ofx_xml_with_closing_tags() {
        let xml = r#"<?xml version="1.0"?><?OFX OFXHEADER="200" VERSION="220"?>
<OFX><CREDITCARDMSGSRSV1><CCSTMTTRNRS><CCSTMTRS><CURDEF>USD</CURDEF>
<BANKTRANLIST>
<STMTTRN><TRNTYPE>DEBIT</TRNTYPE><DTPOSTED>20260201</DTPOSTED><TRNAMT>-9.99</TRNAMT><FITID>X-1</FITID><NAME>Music Stream</NAME></STMTTRN>
<STMTTRN><TRNTYPE>DEBIT</TRNTYPE><DTPOSTED>20260203</DTPOSTED><TRNAMT>-30.00</TRNAMT><FITID>X-2</FITID><PAYEE><NAME>Fuel Stop</NAME></PAYEE></STMTTRN>
</BANKTRANLIST>
<LEDGERBAL><BALAMT>-39.99</BALAMT><DTASOF>20260228</DTASOF></LEDGERBAL>
<AVAILBAL><BALAMT>960.01</BALAMT><DTASOF>20260228</DTASOF></AVAILBAL>
</CCSTMTRS></CCSTMTTRNRS></CREDITCARDMSGSRSV1></OFX>"#;
        assert!(is_ofx(xml));
        let read = ofx(xml);
        assert_eq!(read.rows.iter().map(|r| (r.amount, r.description.as_str(), r.bank_id.as_deref())).collect::<Vec<_>>(), vec![(-999, "Music Stream", Some("X-1")), (-3000, "Fuel Stop", Some("X-2"))]);
        assert_eq!(read.balance, Some((d("2026-02-28"), -3999)), "the ledger balance, not the available one");
    }
}
