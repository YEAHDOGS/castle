//! The sums behind the wallet's money views: categories, net worth over time, spending by
//! month, and charges that come back (subscriptions). Plain functions over the wallet's own
//! lists, so each one is tested on its own; nothing here reads the disk or the clock (the
//! caller passes "today").
//!
//! Signs: a transaction's amount is negative when money goes out. A balance is what the
//! bank shows: for a checking or savings account what is in it, for a credit card or a loan
//! what is owed (a positive number). Net worth is everything in the accounts minus
//! everything owed. Transfers between one's own accounts are neither spending nor income.

use std::collections::{BTreeMap, HashMap};

use chrono::{Datelike, Months, NaiveDate};
use serde::Serialize;

use super::{Account, Balance, Holding, Rule, Txn};

pub const TRANSFERS: &str = "Transfers";
pub const INCOME: &str = "Income";
pub const OTHER: &str = "Other";
/// The most points the net worth chart gets; older ones are dropped first.
const MAX_POINTS: usize = 400;

/// Account kinds whose balance is money owed.
pub fn is_debt(kind: &str) -> bool {
    kind == "credit" || kind == "loan"
}

pub fn date(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()
}

fn month_of(s: &str) -> &str {
    s.get(..7).unwrap_or("")
}

/// "2026-03" -> "2026-02".
pub fn month_before(month: &str) -> String {
    date(&format!("{month}-01")).and_then(|d| d.checked_sub_months(Months::new(1))).map(|d| d.format("%Y-%m").to_string()).unwrap_or_default()
}

/// Lower case, every run of anything but letters and digits made one space.
pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() || c == '&' {
            out.push(c);
        } else if !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out.trim().to_string()
}

/// Words a bank puts around a payee's name that say nothing about who it is.
const NOISE: [&str; 17] = ["pos", "purchase", "debit", "card", "ach", "recurring", "sq", "tst", "www", "com", "inc", "llc", "ltd", "co", "the", "online", "checkcard"];

/// Who was paid, as a key that stays the same from one charge to the next: words with
/// digits in them (dates, store numbers, phone numbers) and noise words are dropped, then
/// the first three words kept. "STREAMFLIX.COM 866-000-0000 CA" and "Streamflix.com 12/03 CA"
/// both give "streamflix ca".
pub fn payee_key(description: &str) -> String {
    let n = normalize(description);
    let words: Vec<&str> = n.split(' ').filter(|w| !w.is_empty() && !w.chars().any(|c| c.is_ascii_digit()) && !NOISE.contains(w) && w.len() > 1).take(3).collect();
    if words.is_empty() { n.split(' ').take(3).collect::<Vec<_>>().join(" ") } else { words.join(" ") }
}

/// A rule's text starts a word of the description (or memo), or is in the payee's key: "rent"
/// matches "RENT PAYMENT", not "Current Gallery".
pub fn rule_matches(rule: &Rule, description: &str, memo: &str) -> bool {
    let needle = normalize(&rule.contains);
    if needle.is_empty() {
        return false;
    }
    let hay = format!(" {} {} ", normalize(description), normalize(memo));
    hay.contains(&format!(" {needle}")) || format!(" {}", payee_key(description)).contains(&format!(" {needle}"))
}

/// The first rule that matches wins. Money in that no rule names is income; money out is Other.
pub fn categorise(rules: &[Rule], description: &str, memo: &str, amount: i64) -> String {
    rules.iter().find(|r| rule_matches(r, description, memo)).map(|r| r.category.clone()).unwrap_or_else(|| if amount > 0 { INCOME.into() } else { OTHER.into() })
}

/// A starter set, which the person edits. More specific words come first ("uber eats" before "uber").
pub fn starter_rules() -> Vec<Rule> {
    let set: [(&str, &[&str]); 11] = [
        (TRANSFERS, &["transfer", "payment thank you", "autopay", "online payment", "zelle to", "xfer"]),
        (INCOME, &["payroll", "salary", "direct dep", "interest paid", "dividend"]),
        ("Dining", &["uber eats", "doordash", "grubhub", "restaurant", "cafe", "coffee", "pizza", "starbucks", "burger", "taco", "bakery"]),
        ("Groceries", &["grocery", "market", "supermarket", "safeway", "kroger", "whole foods", "trader joe", "aldi", "publix"]),
        ("Transport", &["uber", "lyft", "shell", "chevron", "exxon", "fuel", "gas station", "parking", "transit", "metro"]),
        ("Subscriptions", &["netflix", "spotify", "hulu", "disney", "youtube premium", "patreon", "icloud", "google storage", "streaming"]),
        ("Utilities", &["electric", "water bill", "internet", "comcast", "verizon", "t mobile", "power", "utility"]),
        ("Housing", &["rent", "mortgage", "hoa"]),
        ("Health", &["pharmacy", "cvs", "walgreens", "dental", "clinic", "doctor"]),
        ("Shopping", &["amazon", "target", "walmart", "costco", "best buy", "store"]),
        ("Fees", &["service fee", "monthly fee", "late fee", "atm fee", "overdraft", "interest charge"]),
    ];
    set.iter().flat_map(|(category, words)| words.iter().map(|w| Rule { contains: (*w).into(), category: (*category).into() })).collect()
}

// ---------------------------------------------------------------------------------------
// Net worth
// ---------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Point {
    pub date: String,
    pub assets: i64,
    pub debts: i64,
    pub net: i64,
}

/// The newest balance of each account: account id -> (date, amount). Later entries win a tie.
pub fn latest_balances<'a>(balances: &'a [Balance], upto: Option<&str>) -> HashMap<&'a str, (&'a str, i64)> {
    let mut out: HashMap<&str, (&str, i64)> = HashMap::new();
    for b in balances {
        if upto.is_some_and(|u| b.date.as_str() > u) {
            continue;
        }
        match out.get(b.account.as_str()) {
            Some((d, _)) if *d > b.date.as_str() => {}
            _ => {
                out.insert(&b.account, (&b.date, b.amount));
            }
        }
    }
    out
}

fn point(accounts: &[Account], latest: &HashMap<&str, (&str, i64)>, date: &str) -> Point {
    let (mut assets, mut debts) = (0i64, 0i64);
    for a in accounts {
        if let Some((_, amount)) = latest.get(a.id.as_str()) {
            if is_debt(&a.kind) {
                debts += amount;
            } else {
                assets += amount;
            }
        }
    }
    Point { date: date.into(), assets, debts, net: assets - debts }
}

/// Net worth on every day a balance was written, each account counted at its newest
/// balance on or before that day.
pub fn series(accounts: &[Account], balances: &[Balance]) -> Vec<Point> {
    let mut dates: Vec<&str> = balances.iter().map(|b| b.date.as_str()).collect();
    dates.sort_unstable();
    dates.dedup();
    let skip = dates.len().saturating_sub(MAX_POINTS);
    // Walked in date order, keeping the newest of each account as it goes.
    let mut sorted: Vec<&Balance> = balances.iter().collect();
    sorted.sort_by(|a, b| a.date.cmp(&b.date));
    let mut latest: HashMap<&str, (&str, i64)> = HashMap::new();
    let mut out = Vec::new();
    let mut i = 0;
    for (n, day) in dates.iter().enumerate() {
        while i < sorted.len() && sorted[i].date.as_str() <= *day {
            latest.insert(&sorted[i].account, (&sorted[i].date, sorted[i].amount));
            i += 1;
        }
        if n >= skip {
            out.push(point(accounts, &latest, day));
        }
    }
    out
}

/// Net worth now: the newest balance of every account.
pub fn now(accounts: &[Account], balances: &[Balance]) -> Point {
    let latest = latest_balances(balances, None);
    let as_of = latest.values().map(|(d, _)| *d).max().unwrap_or("");
    point(accounts, &latest, as_of)
}

// ---------------------------------------------------------------------------------------
// Holdings
// ---------------------------------------------------------------------------------------

/// What a holding is worth at its price: shares times price, to the nearest cent.
pub fn holding_value(h: &Holding) -> i64 {
    (h.shares * h.price as f64).round() as i64
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct HoldingsSum {
    /// What they are all worth.
    pub value: i64,
    /// What was paid, counting only those whose cost is known.
    pub cost: i64,
    /// Worth minus paid, for those same ones.
    pub gain: i64,
}

pub fn holdings_sum(holdings: &[&Holding]) -> HoldingsSum {
    let mut sum = HoldingsSum::default();
    for h in holdings {
        let value = holding_value(h);
        sum.value += value;
        if h.cost > 0 {
            sum.cost += h.cost;
            sum.gain += value - h.cost;
        }
    }
    sum
}

// ---------------------------------------------------------------------------------------
// Spending and income
// ---------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MonthSum {
    pub month: String,
    pub income: i64,
    pub spending: i64,
}

/// Income and spending in each of the last twelve months up to the newest one with money in it.
pub fn months(txns: &[Txn]) -> Vec<MonthSum> {
    let mut by: BTreeMap<&str, (i64, i64)> = BTreeMap::new();
    for t in txns.iter().filter(|t| t.category != TRANSFERS) {
        let e = by.entry(month_of(&t.date)).or_default();
        if t.amount > 0 {
            e.0 += t.amount;
        } else {
            e.1 -= t.amount;
        }
    }
    let Some(last) = by.keys().next_back().map(|m| m.to_string()) else { return Vec::new() };
    let first = by.keys().next().map(|m| m.to_string()).unwrap_or_default();
    let mut list = vec![last.clone()];
    while list.len() < 12 {
        let before = month_before(list.last().expect("never empty"));
        if before.is_empty() || before < first {
            break;
        }
        list.push(before);
    }
    list.reverse();
    list.into_iter().map(|m| {
        let (income, spending) = by.get(m.as_str()).copied().unwrap_or_default();
        MonthSum { month: m, income, spending }
    }).collect()
}

/// Months that have a transaction, newest first.
pub fn months_with_data(txns: &[Txn]) -> Vec<String> {
    let mut list: Vec<String> = txns.iter().map(|t| month_of(&t.date).to_string()).collect();
    list.sort_unstable_by(|a, b| b.cmp(a));
    list.dedup();
    list
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CategorySum {
    pub category: String,
    pub amount: i64,
    pub prev: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Spending {
    pub month: String,
    pub prev: String,
    pub categories: Vec<CategorySum>,
    pub total: i64,
    pub prev_total: i64,
}

/// What went out in `month`, by category, beside the month before.
pub fn spending(txns: &[Txn], month: &str) -> Spending {
    let prev = month_before(month);
    let mut by: HashMap<&str, (i64, i64)> = HashMap::new();
    for t in txns.iter().filter(|t| t.amount < 0 && t.category != TRANSFERS) {
        let m = month_of(&t.date);
        if m == month {
            by.entry(&t.category).or_default().0 -= t.amount;
        } else if m == prev {
            by.entry(&t.category).or_default().1 -= t.amount;
        }
    }
    let mut categories: Vec<CategorySum> = by.into_iter().map(|(c, (a, p))| CategorySum { category: c.into(), amount: a, prev: p }).collect();
    categories.sort_by(|a, b| b.amount.cmp(&a.amount).then(b.prev.cmp(&a.prev)).then(a.category.cmp(&b.category)));
    let total = categories.iter().map(|c| c.amount).sum();
    let prev_total = categories.iter().map(|c| c.prev).sum();
    Spending { month: month.into(), prev, categories, total, prev_total }
}

// ---------------------------------------------------------------------------------------
// Charges that come back
// ---------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Subscription {
    pub key: String,
    pub payee: String,
    pub period: &'static str,
    /// The latest charge, as a positive number of cents.
    pub amount: i64,
    pub yearly: i64,
    pub last: String,
    pub next: String,
    pub count: usize,
    pub account: String,
    pub category: String,
    /// The next charge is not long overdue.
    pub active: bool,
}

struct Period {
    name: &'static str,
    gap: std::ops::RangeInclusive<i64>,
    times: usize,
    months: u32,
    grace: i64,
}

const PERIODS: [Period; 2] = [
    Period { name: "monthly", gap: 25..=35, times: 3, months: 1, grace: 12 },
    Period { name: "yearly", gap: 350..=380, times: 2, months: 12, grace: 45 },
];

/// Two charges are "the same amount" within a fifth, or a dollar for small ones.
fn similar(a: i64, b: i64) -> bool {
    (a - b).abs() <= (b.abs() / 5).max(100)
}

/// Payees charged about a month apart at least three times, or about a year apart at least
/// twice, for a similar amount each time. `dismissed` holds keys the person said are not
/// subscriptions.
pub fn recurring(txns: &[Txn], dismissed: &[String], today: NaiveDate) -> Vec<Subscription> {
    let mut groups: HashMap<String, Vec<&Txn>> = HashMap::new();
    for t in txns.iter().filter(|t| t.amount < 0 && t.category != TRANSFERS) {
        let key = payee_key(&t.description);
        if !key.is_empty() {
            groups.entry(key).or_default().push(t);
        }
    }
    let mut out = Vec::new();
    for (key, mut list) in groups {
        if list.len() < 2 || dismissed.contains(&key) {
            continue;
        }
        list.sort_by(|a, b| a.date.cmp(&b.date));
        let dated: Vec<(NaiveDate, &Txn)> = list.iter().filter_map(|t| date(&t.date).map(|d| (d, *t))).collect();
        for period in &PERIODS {
            let Some(&(last_day, last)) = dated.last() else { break };
            let mut chain = vec![(last_day, last)];
            for &(day, t) in dated.iter().rev().skip(1) {
                let (front_day, front) = chain[chain.len() - 1];
                let gap = (front_day - day).num_days();
                if period.gap.contains(&gap) && similar(t.amount, front.amount) {
                    chain.push((day, t));
                } else if gap > *period.gap.end() {
                    break;
                }
                // A closer charge from the same payee (a one-off) is stepped over.
            }
            if chain.len() < period.times {
                continue;
            }
            let next = last_day.checked_add_months(Months::new(period.months)).unwrap_or(last_day);
            let amount = -last.amount;
            out.push(Subscription {
                key: key.clone(),
                payee: last.description.clone(),
                period: period.name,
                amount,
                yearly: amount * (12 / period.months as i64),
                last: last_day.to_string(),
                next: next.to_string(),
                count: chain.len(),
                account: last.account.clone(),
                category: last.category.clone(),
                active: (today - next).num_days() <= period.grace,
            });
            break;
        }
    }
    out.sort_by(|a, b| b.active.cmp(&a.active).then(a.next.cmp(&b.next)).then(a.key.cmp(&b.key)));
    out
}

/// The day a card stops working: the last day of its expiry month ("MM/YY").
pub fn card_end(expiry: &str) -> Option<NaiveDate> {
    let (m, y) = expiry.split_once('/')?;
    let first = NaiveDate::from_ymd_opt(2000 + y.parse::<i32>().ok()?, m.parse().ok()?, 1)?;
    first.checked_add_months(Months::new(1))?.pred_opt().filter(|d| d.year() >= 2000)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(date: &str, amount: i64, description: &str) -> Txn {
        Txn { id: format!("{date}{amount}"), account: "chk".into(), date: date.into(), amount, description: description.into(), category: OTHER.into(), ..Txn::default() }
    }

    fn day(s: &str) -> NaiveDate {
        date(s).unwrap()
    }

    #[test]
    fn payees_keep_one_key_from_charge_to_charge() {
        assert_eq!(payee_key("STREAMFLIX.COM 866-000-0000 CA"), "streamflix ca");
        assert_eq!(payee_key("Streamflix.com 12/03 CA"), "streamflix ca");
        assert_eq!(payee_key("SQ *CORNER CAFE 0042"), "corner cafe");
        assert_eq!(payee_key("POS PURCHASE Grocery Town #123"), "grocery town");
    }

    #[test]
    fn rules_put_charges_in_categories_and_the_first_match_wins() {
        let rules = starter_rules();
        assert_eq!(categorise(&rules, "UBER EATS 1234", "", -2000), "Dining");
        assert_eq!(categorise(&rules, "UBER TRIP", "", -2000), "Transport");
        assert_eq!(categorise(&rules, "ACME PAYROLL", "", 200000), INCOME);
        assert_eq!(categorise(&rules, "Someone paid me", "", 500), INCOME);
        assert_eq!(categorise(&rules, "Mystery Vendor", "", -500), OTHER);
        assert_eq!(categorise(&rules, "ONLINE TRANSFER TO SAVINGS", "", -10000), TRANSFERS);
        // "rent" is a word, not part of "current".
        assert_eq!(categorise(&rules, "Current Gallery", "", -500), OTHER);
    }

    #[test]
    fn a_monthly_charge_three_times_is_a_subscription() {
        let txns = vec![
            t("2026-01-03", -1599, "STREAMFLIX 0001"), t("2026-02-03", -1599, "STREAMFLIX 0002"), t("2026-03-04", -1599, "STREAMFLIX 0003"),
            // A one-off from the same payee in between is stepped over.
            t("2026-02-14", -500, "STREAMFLIX 0009"),
        ];
        let subs = recurring(&txns, &[], day("2026-03-20"));
        assert_eq!(subs.len(), 1);
        let s = &subs[0];
        assert_eq!((s.period, s.amount, s.yearly, s.count, s.next.as_str(), s.active), ("monthly", 1599, 19188, 3, "2026-04-04", true));
        // Marked "not a subscription", it is not listed.
        assert!(recurring(&txns, &[s.key.clone()], day("2026-03-20")).is_empty());
        // Long overdue: listed, not active.
        assert!(!recurring(&txns, &[], day("2026-06-01"))[0].active);
    }

    #[test]
    fn a_yearly_charge_twice_is_a_subscription() {
        let txns = vec![t("2025-02-10", -9900, "Cloud Backup Annual"), t("2026-02-09", -9900, "CLOUD BACKUP ANNUAL")];
        let subs = recurring(&txns, &[], day("2026-03-01"));
        assert_eq!(subs.len(), 1);
        assert_eq!((subs[0].period, subs[0].yearly, subs[0].next.as_str()), ("yearly", 9900, "2027-02-09"));
    }

    #[test]
    fn near_misses_are_not_subscriptions() {
        // Twice monthly is not enough; irregular gaps; very different amounts.
        let txns = vec![
            t("2026-01-05", -1200, "Gym Club"), t("2026-02-05", -1200, "Gym Club"),
            t("2026-01-01", -3000, "Hardware Depot"), t("2026-01-20", -3000, "Hardware Depot"), t("2026-03-15", -3000, "Hardware Depot"),
            t("2026-01-10", -1000, "Fuel Stop"), t("2026-02-10", -8000, "Fuel Stop"), t("2026-03-10", -1500, "Fuel Stop"),
            // Money in each month is pay, not a subscription.
            t("2026-01-15", 200000, "Payroll"), t("2026-02-15", 200000, "Payroll"), t("2026-03-15", 200000, "Payroll"),
        ];
        assert!(recurring(&txns, &[], day("2026-03-20")).is_empty(), "{:?}", recurring(&txns, &[], day("2026-03-20")));
    }

    #[test]
    fn net_worth_over_time_counts_each_account_at_its_newest_balance() {
        let accounts = vec![
            Account { id: "chk".into(), kind: "checking".into(), ..Account::default() },
            Account { id: "card".into(), kind: "credit".into(), ..Account::default() },
            Account { id: "inv".into(), kind: "brokerage".into(), ..Account::default() },
        ];
        let b = |account: &str, date: &str, amount: i64| Balance { id: String::new(), account: account.into(), date: date.into(), amount, source: String::new() };
        let balances = vec![b("chk", "2026-01-01", 100000), b("card", "2026-01-15", 30000), b("inv", "2026-02-01", 500000), b("chk", "2026-02-01", 120000), b("card", "2026-02-15", 10000)];
        let points = series(&accounts, &balances);
        let nets: Vec<(&str, i64)> = points.iter().map(|p| (p.date.as_str(), p.net)).collect();
        assert_eq!(nets, vec![("2026-01-01", 100000), ("2026-01-15", 70000), ("2026-02-01", 590000), ("2026-02-15", 610000)]);
        let now = now(&accounts, &balances);
        assert_eq!((now.assets, now.debts, now.net, now.date.as_str()), (620000, 10000, 610000, "2026-02-15"));
    }

    #[test]
    fn spending_by_month_leaves_out_transfers_and_compares_with_the_month_before() {
        let mut txns = vec![t("2026-02-03", -5000, "a"), t("2026-03-03", -2000, "b"), t("2026-03-04", -1000, "c"), t("2026-03-05", 300000, "pay"), t("2026-03-06", -40000, "to savings")];
        txns[0].category = "Dining".into();
        txns[1].category = "Dining".into();
        txns[2].category = "Groceries".into();
        txns[3].category = INCOME.into();
        txns[4].category = TRANSFERS.into();
        let s = spending(&txns, "2026-03");
        assert_eq!((s.total, s.prev_total, s.prev.as_str()), (3000, 5000, "2026-02"));
        assert_eq!(s.categories[0], CategorySum { category: "Dining".into(), amount: 2000, prev: 5000 });
        let m = months(&txns);
        assert_eq!(m, vec![MonthSum { month: "2026-02".into(), income: 0, spending: 5000 }, MonthSum { month: "2026-03".into(), income: 300000, spending: 3000 }]);
    }

    #[test]
    fn holdings_are_worth_shares_times_price_and_gain_counts_known_costs_only() {
        let h = |shares: f64, price: i64, cost: i64| Holding { shares, price, cost, ..Holding::default() };
        // 12.345678 shares at $250.01 is $3,086.54 to the cent.
        assert_eq!(holding_value(&h(12.345678, 25001, 0)), 308654);
        let list = [h(10.0, 10000, 80000), h(2.5, 4000, 0), h(1.0, 50000, 60000)];
        let refs: Vec<&Holding> = list.iter().collect();
        assert_eq!(holdings_sum(&refs), HoldingsSum { value: 160000, cost: 140000, gain: 10000 });
        assert_eq!(holdings_sum(&[]), HoldingsSum::default());
    }

    #[test]
    fn a_card_works_to_the_end_of_its_month() {
        assert_eq!(card_end("02/28"), Some(day("2028-02-29")));
        assert_eq!(card_end("12/26"), Some(day("2026-12-31")));
        assert_eq!(card_end("13/26"), None);
    }
}
