//! The wallet: a person's cards, logins, keys and notes, their bank accounts and what went
//! through them, receipts and coupons. One person's alone, encrypted with their own key.
//!
//! Where it lives. Everything is one JSON document, sealed with the person's private-space
//! key exactly as the files in their space are (space.rs: XChaCha20-Poly1305 in 64 KiB
//! chunks under a fresh random file nonce on every write), at
//! `.castle/wallet/<person>/wallet.cstl`. Receipt and coupon pictures sit beside it in
//! `files/`, each sealed the same way under a random name. The folder is in the box's own
//! hidden folder rather than in `People/<person>/`, on purpose: the vault's routes can copy
//! or zip a whole private folder, and a copy into Shared would come out decrypted. Nothing
//! in `.castle` is reachable through any vault route. Every write goes to a temporary file
//! that is synced and then renamed over the old one, so a crash leaves the old wallet or the
//! new one, never half of each. Sizes are bounded (`MAX_PLAIN`, `MAX_FILE` and the counts).
//!
//! Who opens it. Only a request whose session holds the person's key: a device signed in
//! with their name and password (sessions.rs). The box token carries no person key and is
//! refused; so is a person still on their first password or with no private space yet. No
//! route names a person: every call opens the caller's own wallet, so an admin has no way to
//! ask for someone else's, and their key would not open it if they could.
//!
//! What leaves it. Lists give names, kinds and hints (the last four digits); a secret (a
//! card number, a security code, a password, a key, a note's text, a coupon code) comes back
//! only from `reveal`, one field of one item per call. Request and answer bodies never reach
//! the activity record (main.rs, `checked_call`, records only "wallet.item.save" and the
//! status) nor the access log (access.rs keeps the names of query fields, not their
//! values). Answers are `no-store`, like every protected answer.
//!
//! What this does not protect against, honestly: someone with root on the box while the
//! person uses the wallet can read the box's memory, where the key and the open wallet are;
//! the plain text is not wiped from memory after use. Someone holding the disk sees how big
//! the wallet and each picture are and when they changed, and could put back an older copy
//! of the same person's wallet (it would open, with older contents). The person's own device
//! shows what they reveal, and a copied secret sits on its clipboard until it is cleared.

mod imports;
mod money;

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Extension, Query, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{ApiError, ApiResult, META_DIR, Shared, Who, space};

const FILE: &str = "wallet.cstl";
const FILES_DIR: &str = "files";
/// The wallet as plain JSON may grow to this.
const MAX_PLAIN: usize = 24 * 1024 * 1024;
/// A receipt's or coupon's picture or PDF.
pub const MAX_FILE: usize = 12 * 1024 * 1024;
/// A bank file sent to be imported.
pub const MAX_IMPORT: usize = 8 * 1024 * 1024;
const MAX_ITEMS: usize = 5000;
const MAX_ACCOUNTS: usize = 200;
const MAX_BALANCES: usize = 20_000;
const MAX_HOLDINGS: usize = 2000;
/// The most shares one holding can count, and the most places after the point kept.
const MAX_SHARES: f64 = 1e12;
const SHARE_PLACES: f64 = 1e6;
const MAX_TXNS: usize = 100_000;
const MAX_RECEIPTS: usize = 10_000;
const MAX_COUPONS: usize = 5000;
const MAX_RULES: usize = 500;
const MAX_DISMISSED: usize = 1000;
const MAX_SECRET: usize = 64 * 1024;
const MAX_NOTES: usize = 4000;
/// Largest amount accepted, in cents: ten billion dollars.
const MAX_CENTS: i64 = 1_000_000_000_000;
/// "Ending soon" on the overview: coupons, return windows and warranties; cards a little longer.
const SOON_DAYS: i64 = 30;
const CARD_SOON_DAYS: i64 = 60;

pub const LOCKED: &str = "wallet locked: sign in on this device with your name and password to open your wallet";
pub const NOT_SET_UP: &str = "wallet locked: your private space is not set up yet: choose your own password, then sign in with it";
const DOES_NOT_OPEN: &str = "your wallet does not open with your key";

/// The calls a member may make: their own wallet's, every one of them (main.rs, `member_may_call`).
pub const CALLS: [&str; 30] = [
    "/wallet", "/wallet/items", "/wallet/item", "/wallet/item/save", "/wallet/item/delete", "/wallet/reveal", "/wallet/code",
    "/wallet/money", "/wallet/transactions", "/wallet/account/save", "/wallet/account/delete", "/wallet/balances",
    "/wallet/balance/add", "/wallet/balance/delete", "/wallet/holding/save", "/wallet/holding/delete", "/wallet/import/preview", "/wallet/import", "/wallet/txn/category",
    "/wallet/rules", "/wallet/subscription/dismiss", "/wallet/receipts", "/wallet/receipt/save", "/wallet/receipt/delete",
    "/wallet/receipt/link", "/wallet/coupons", "/wallet/coupon/save", "/wallet/coupon/delete", "/wallet/file",
    "/wallet/file/delete",
];

/// Whether a call (its path without /api/v1) is one of the wallet's: its body and query
/// values are kept out of every record.
pub fn is_wallet(path: &str) -> bool {
    path == "/wallet" || path.starts_with("/wallet/")
}

/// One write at a time, for every wallet on the box (a home box has few people).
static WRITING: Mutex<()> = Mutex::new(());

// ---------------------------------------------------------------------------------------
// What is kept
// ---------------------------------------------------------------------------------------

/// A card, login, key or note. Secret fields: number, cvc, password, totp, secret, text.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Item {
    id: String,
    kind: String,
    label: String,
    colour: String,
    notes: String,
    created: u64,
    updated: u64,
    name_on_card: String,
    last4: String,
    expiry: String,
    postcode: String,
    network: String,
    number: String,
    cvc: String,
    site: String,
    address: String,
    username: String,
    password: String,
    /// A login's authenticator secret (base32, or the whole otpauth:// link): see totp.rs.
    totp: String,
    key_kind: String,
    secret: String,
    text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub institution: String,
    pub last4: String,
    pub currency: String,
    pub created: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Balance {
    pub id: String,
    pub account: String,
    pub date: String,
    pub amount: i64,
    /// "typed", "import", or "holdings" (worked out from the account's holdings).
    pub source: String,
}

/// Something a brokerage or retirement account holds: a fund, a share, or the cash in it
/// (a holding named Cash, one share at the amount). Prices are typed in: Castle asks no
/// market for them.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Holding {
    pub id: String,
    pub account: String,
    /// The ticker, like VTI; may be empty when there is a name.
    pub symbol: String,
    pub name: String,
    /// How many; a fraction is kept to six places.
    pub shares: f64,
    /// One share's price, in cents.
    pub price: i64,
    /// The day that price is from.
    pub price_date: String,
    /// What was paid for all of them, in cents; 0 when not known.
    pub cost: i64,
    pub updated: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Txn {
    pub id: String,
    pub account: String,
    pub date: String,
    pub amount: i64,
    pub description: String,
    pub memo: String,
    pub bank_id: String,
    pub category: String,
    /// The person chose this category for this one transaction: rules leave it alone.
    pub manual: bool,
    /// The receipt linked to it.
    pub receipt: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Rule {
    pub contains: String,
    pub category: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct FileRef {
    /// Its name in `files/`: random hex.
    name: String,
    mime: String,
    size: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Receipt {
    id: String,
    store: String,
    date: String,
    total: i64,
    /// A card in the vault or an account, by id.
    paid_with: String,
    return_by: String,
    warranty_until: String,
    notes: String,
    file: Option<FileRef>,
    txn: String,
    created: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Coupon {
    id: String,
    store: String,
    offer: String,
    code: String,
    expires: String,
    used: bool,
    notes: String,
    file: Option<FileRef>,
    created: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Wallet {
    version: u32,
    items: Vec<Item>,
    accounts: Vec<Account>,
    balances: Vec<Balance>,
    holdings: Vec<Holding>,
    transactions: Vec<Txn>,
    rules: Vec<Rule>,
    /// Payee keys the person said are not subscriptions.
    dismissed: Vec<String>,
    receipts: Vec<Receipt>,
    coupons: Vec<Coupon>,
}

impl Default for Wallet {
    fn default() -> Self {
        Self { version: 1, items: Vec::new(), accounts: Vec::new(), balances: Vec::new(), holdings: Vec::new(), transactions: Vec::new(), rules: money::starter_rules(), dismissed: Vec::new(), receipts: Vec::new(), coupons: Vec::new() }
    }
}

// ---------------------------------------------------------------------------------------
// Opening and keeping it
// ---------------------------------------------------------------------------------------

fn bad(msg: &str) -> ApiError {
    ApiError::bad(msg)
}

fn storage_error() -> ApiError {
    ApiError(StatusCode::INTERNAL_SERVER_ERROR, "your wallet could not be saved".into())
}

/// The key that opens the caller's wallet, or why there is none.
fn key_of(who: &Who) -> ApiResult<space::Key> {
    if who.first || !who.sealed {
        return Err(ApiError(StatusCode::FORBIDDEN, NOT_SET_UP.into()));
    }
    who.space.ok_or_else(|| ApiError(StatusCode::FORBIDDEN, LOCKED.into()))
}

fn dir_of(root: &Path, person: &str) -> ApiResult<PathBuf> {
    if !crate::valid_name(person) {
        return Err(ApiError(StatusCode::FORBIDDEN, LOCKED.into()));
    }
    Ok(root.join(META_DIR).join("wallet").join(person))
}

/// Reads a sealed file whole, refusing one bigger than `max` plain bytes.
fn read_sealed(path: &Path, key: &space::Key, max: usize) -> ApiResult<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let mut opener = space::Opener::new(file, key).map_err(|_| ApiError(StatusCode::CONFLICT, DOES_NOT_OPEN.into()))?;
    if opener.len() > max as u64 {
        return Err(ApiError(StatusCode::CONFLICT, "your wallet is larger than the box will open".into()));
    }
    let mut plain = Vec::with_capacity(opener.len() as usize);
    opener.read_to_end(&mut plain).map_err(|_| ApiError(StatusCode::CONFLICT, DOES_NOT_OPEN.into()))?;
    Ok(plain)
}

/// Writes `plain` sealed to `path`, through a synced temporary file in the same folder.
fn write_sealed(path: &Path, key: &space::Key, plain: &[u8]) -> ApiResult<()> {
    let dir = path.parent().ok_or_else(storage_error)?;
    std::fs::create_dir_all(dir).map_err(|_| storage_error())?;
    let tmp = dir.join(format!(".tmp-{}", crate::random_hex(8)));
    let written = (|| -> std::io::Result<()> {
        let mut sealer = space::Sealer::new(std::io::BufWriter::new(std::fs::File::create(&tmp)?), key)?;
        sealer.write_all(plain)?;
        sealer.finish()?.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return Err(storage_error());
    }
    Ok(())
}

fn load(dir: &Path, key: &space::Key) -> ApiResult<Wallet> {
    let path = dir.join(FILE);
    if !path.exists() {
        return Ok(Wallet::default());
    }
    let plain = read_sealed(&path, key, MAX_PLAIN)?;
    serde_json::from_slice(&plain).map_err(|_| ApiError(StatusCode::CONFLICT, "your wallet could not be read".into()))
}

fn save(dir: &Path, key: &space::Key, wallet: &Wallet) -> ApiResult<()> {
    let plain = serde_json::to_vec(wallet).map_err(|_| storage_error())?;
    if plain.len() > MAX_PLAIN {
        return Err(ApiError(StatusCode::PAYLOAD_TOO_LARGE, "your wallet is full".into()));
    }
    write_sealed(&dir.join(FILE), key, &plain)
}

/// What a handler is given besides the wallet.
struct Ctx {
    dir: PathBuf,
    key: space::Key,
    today: NaiveDate,
}

/// Opens the caller's wallet, runs `f` on it and, when `write`, keeps what it changed.
async fn with_wallet<T, F>(st: &Shared, who: &Who, write: bool, f: F) -> ApiResult<T>
where
    T: Send + 'static,
    F: FnOnce(&mut Wallet, &Ctx) -> ApiResult<T> + Send + 'static,
{
    let key = key_of(who)?;
    let dir = dir_of(&st.root, &who.person)?;
    tokio::task::spawn_blocking(move || {
        let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
        let ctx = Ctx { dir, key, today: chrono::Local::now().date_naive() };
        let mut wallet = load(&ctx.dir, &ctx.key)?;
        let out = f(&mut wallet, &ctx)?;
        if write {
            save(&ctx.dir, &ctx.key, &wallet)?;
        }
        Ok(out)
    })
    .await
    .map_err(|_| storage_error())?
}

/// A request body, read here rather than by axum so that no part of it can come back in an
/// error message.
fn body<T: DeserializeOwned>(bytes: &[u8]) -> ApiResult<T> {
    serde_json::from_slice(bytes).map_err(|_| bad("that is not something the wallet understands"))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn new_id() -> String {
    crate::random_hex(8)
}

// ---------------------------------------------------------------------------------------
// Checking what is typed
// ---------------------------------------------------------------------------------------

fn text(value: &str, max: usize, what: &str) -> ApiResult<String> {
    let t = value.trim();
    if t.chars().count() > max || t.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
        return Err(bad(&format!("{what} is too long or has characters it cannot hold")));
    }
    Ok(t.to_string())
}

/// A secret is kept exactly as typed (a password may start with a space), up to a size.
fn secret(value: &str, max: usize, what: &str) -> ApiResult<String> {
    if value.len() > max || value.contains('\0') {
        return Err(bad(&format!("{what} is too long")));
    }
    Ok(value.to_string())
}

fn day(value: &str, what: &str) -> ApiResult<String> {
    let t = value.trim();
    if t.is_empty() {
        return Ok(String::new());
    }
    money::date(t).map(|d| d.to_string()).ok_or_else(|| bad(&format!("{what} is not a date (year-month-day)")))
}

fn cents(value: i64) -> ApiResult<i64> {
    if value.abs() > MAX_CENTS { Err(bad("that amount is too large")) } else { Ok(value) }
}

fn four_digits(value: &str) -> ApiResult<String> {
    let t = value.trim();
    if t.is_empty() || (t.len() == 4 && t.bytes().all(|b| b.is_ascii_digit())) { Ok(t.to_string()) } else { Err(bad("the last four are four digits")) }
}

/// The Luhn check every card number passes.
pub fn luhn(digits: &str) -> bool {
    if digits.len() < 12 || digits.len() > 19 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let sum: u32 = digits
        .bytes()
        .rev()
        .enumerate()
        .map(|(i, b)| {
            let d = (b - b'0') as u32;
            if i % 2 == 1 {
                let x = d * 2;
                if x > 9 { x - 9 } else { x }
            } else {
                d
            }
        })
        .sum();
    sum % 10 == 0
}

/// The card's network, from the first digits of its number.
pub fn network_of(digits: &str) -> &'static str {
    let n = |len: usize| digits.get(..len).and_then(|p| p.parse::<u32>().ok()).unwrap_or(0);
    match () {
        _ if digits.starts_with('4') => "visa",
        _ if (51..=55).contains(&n(2)) || (2221..=2720).contains(&n(4)) => "mastercard",
        _ if n(2) == 34 || n(2) == 37 => "amex",
        _ if n(4) == 6011 || n(2) == 65 || (644..=649).contains(&n(3)) => "discover",
        _ if (3528..=3589).contains(&n(4)) => "jcb",
        _ if n(2) == 36 || n(2) == 38 || (300..=305).contains(&n(3)) => "diners",
        _ if n(2) == 62 => "unionpay",
        _ => "",
    }
}

const NETWORKS: [&str; 8] = ["", "visa", "mastercard", "amex", "discover", "diners", "jcb", "unionpay"];
const KINDS: [&str; 4] = ["card", "login", "key", "note"];
const KEY_KINDS: [&str; 7] = ["", "api", "ssh", "recovery", "licence", "wifi", "other"];
const ACCOUNT_KINDS: [&str; 8] = ["checking", "savings", "credit", "brokerage", "retirement", "cash", "loan", "other"];
/// The kinds of account that hold shares.
const HOLDING_KINDS: [&str; 2] = ["brokerage", "retirement"];

/// "4/27", "04/2027" -> "04/27".
fn expiry(value: &str) -> ApiResult<String> {
    let t = value.trim().replace(' ', "");
    if t.is_empty() {
        return Ok(String::new());
    }
    let (m, y) = t.split_once('/').ok_or_else(|| bad("the expiry is month/year, like 04/29"))?;
    let month: u32 = m.parse().map_err(|_| bad("the expiry is month/year, like 04/29"))?;
    let year: u32 = y.parse().map_err(|_| bad("the expiry is month/year, like 04/29"))?;
    let year = if y.len() == 4 { year.checked_sub(2000).ok_or_else(|| bad("the expiry year is not right"))? } else { year };
    if !(1..=12).contains(&month) || year > 99 || y.len() != 2 && y.len() != 4 {
        return Err(bad("the expiry is month/year, like 04/29"));
    }
    Ok(format!("{month:02}/{year:02}"))
}

fn colour(value: &str) -> ApiResult<String> {
    let t = value.trim();
    let hex = t.len() == 7 && t.starts_with('#') && t[1..].bytes().all(|b| b.is_ascii_hexdigit());
    let word = t.len() <= 20 && t.bytes().all(|b| b.is_ascii_lowercase());
    if hex || word { Ok(t.to_string()) } else { Err(bad("that colour is not one the wallet knows")) }
}

// ---------------------------------------------------------------------------------------
// The vault: cards, logins, keys and notes
// ---------------------------------------------------------------------------------------

/// What a list shows of an item: no secret, no notes, no username.
fn item_hint(i: &Item) -> Value {
    json!({
        "id": i.id, "kind": i.kind, "label": i.label, "colour": i.colour, "network": i.network, "last4": i.last4, "expiry": i.expiry,
        "site": i.site, "keyKind": i.key_kind, "updated": i.updated,
        "has": { "number": !i.number.is_empty(), "cvc": !i.cvc.is_empty(), "password": !i.password.is_empty(), "totp": !i.totp.is_empty(), "secret": !i.secret.is_empty(), "text": !i.text.is_empty() },
    })
}

/// One item as its page shows it: everything but the secrets.
fn item_view(i: &Item) -> Value {
    let mut v = item_hint(i);
    if let Value::Object(map) = &mut v {
        for (k, val) in [("nameOnCard", &i.name_on_card), ("postcode", &i.postcode), ("address", &i.address), ("username", &i.username), ("notes", &i.notes)] {
            map.insert(k.into(), json!(val));
        }
        map.insert("created".into(), json!(i.created));
    }
    v
}

/// A save: secret fields that are absent (or null) stay as they were; "" removes one.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct ItemBody {
    id: String,
    kind: String,
    label: String,
    colour: String,
    notes: String,
    name_on_card: String,
    last4: String,
    expiry: String,
    postcode: String,
    network: String,
    site: String,
    address: String,
    username: String,
    key_kind: String,
    number: Option<String>,
    cvc: Option<String>,
    password: Option<String>,
    totp: Option<String>,
    secret: Option<String>,
    text: Option<String>,
}

fn apply_item(item: &mut Item, b: ItemBody) -> ApiResult<()> {
    item.label = text(&b.label, 120, "the name")?;
    item.colour = colour(&b.colour)?;
    item.notes = text(&b.notes, MAX_NOTES, "the notes")?;
    match item.kind.as_str() {
        "card" => {
            if let Some(number) = b.number {
                if number.trim().is_empty() {
                    item.number.clear();
                } else {
                    if number.chars().any(|c| !(c.is_ascii_digit() || c == ' ' || c == '-')) {
                        return Err(bad("a card number is digits only"));
                    }
                    let digits: String = number.chars().filter(char::is_ascii_digit).collect();
                    if !luhn(&digits) {
                        return Err(bad("that card number does not pass the check every card number passes: look at it again"));
                    }
                    item.last4 = digits[digits.len() - 4..].to_string();
                    item.network = network_of(&digits).to_string();
                    item.number = digits;
                }
            }
            if item.number.is_empty() {
                item.last4 = four_digits(&b.last4)?;
                if !NETWORKS.contains(&b.network.as_str()) {
                    return Err(bad("that card network is not one the wallet knows"));
                }
                item.network = b.network;
            }
            if let Some(cvc) = b.cvc {
                let cvc = cvc.trim().to_string();
                if !cvc.is_empty() && !(cvc.len() == 3 || cvc.len() == 4) || !cvc.bytes().all(|c| c.is_ascii_digit()) {
                    return Err(bad("a security code is 3 or 4 digits"));
                }
                item.cvc = cvc;
            }
            item.expiry = expiry(&b.expiry)?;
            item.name_on_card = text(&b.name_on_card, 80, "the name on the card")?;
            item.postcode = text(&b.postcode, 12, "the billing postcode")?;
        }
        "login" => {
            item.site = text(&b.site, 120, "the site")?;
            item.address = text(&b.address, 500, "the address")?;
            item.username = text(&b.username, 200, "the username")?;
            if let Some(password) = b.password {
                item.password = secret(&password, 1000, "the password")?;
            }
            if let Some(code) = b.totp {
                let code = secret(code.trim(), 1000, "the authenticator secret")?;
                if !code.is_empty() && crate::totp::parse(&code).is_none() {
                    return Err(bad("that is not an authenticator secret: paste the letters under the site's QR code, or its otpauth:// link"));
                }
                item.totp = code;
            }
        }
        "key" => {
            if !KEY_KINDS.contains(&b.key_kind.as_str()) {
                return Err(bad("that kind of key is not one the wallet knows"));
            }
            item.key_kind = b.key_kind;
            if let Some(s) = b.secret {
                item.secret = secret(&s, MAX_SECRET, "the key")?;
            }
        }
        _ => {
            if let Some(t) = b.text {
                item.text = secret(&t, MAX_SECRET, "the note")?;
            }
        }
    }
    if item.label.is_empty() {
        item.label = match item.kind.as_str() {
            "card" if !item.last4.is_empty() => format!("Card {}", item.last4),
            "login" if !item.site.is_empty() => item.site.clone(),
            _ => return Err(bad("give it a name")),
        };
    }
    Ok(())
}

async fn items(State(st): State<Shared>, Extension(who): Extension<Who>) -> ApiResult<Json<Value>> {
    with_wallet(&st, &who, false, |w, _| {
        let mut list: Vec<&Item> = w.items.iter().collect();
        list.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()));
        Ok(Json(Value::Array(list.into_iter().map(item_hint).collect())))
    })
    .await
}

#[derive(Deserialize)]
struct IdQuery {
    #[serde(default)]
    id: String,
}

async fn item(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<IdQuery>) -> ApiResult<Json<Value>> {
    with_wallet(&st, &who, false, move |w, _| w.items.iter().find(|i| i.id == q.id).map(|i| Json(item_view(i))).ok_or_else(ApiError::not_found)).await
}

async fn item_save(State(st): State<Shared>, Extension(who): Extension<Who>, raw: Bytes) -> ApiResult<Json<Value>> {
    let b: ItemBody = body(&raw)?;
    with_wallet(&st, &who, true, move |w, _| {
        let now = now_ms();
        if b.id.is_empty() {
            if !KINDS.contains(&b.kind.as_str()) {
                return Err(bad("an item is a card, a login, a key or a note"));
            }
            if w.items.len() >= MAX_ITEMS {
                return Err(bad("the vault is full"));
            }
            let mut item = Item { id: new_id(), kind: b.kind.clone(), created: now, updated: now, ..Item::default() };
            apply_item(&mut item, b)?;
            let shown = item_hint(&item);
            w.items.push(item);
            Ok(Json(shown))
        } else {
            let item = w.items.iter_mut().find(|i| i.id == b.id).ok_or_else(ApiError::not_found)?;
            // A kind stays what it was made as.
            let mut changed = item.clone();
            apply_item(&mut changed, b)?;
            changed.updated = now;
            *item = changed;
            Ok(Json(item_hint(item)))
        }
    })
    .await
}

#[derive(Deserialize)]
struct IdBody {
    #[serde(default)]
    id: String,
}

async fn item_delete(State(st): State<Shared>, Extension(who): Extension<Who>, raw: Bytes) -> ApiResult<StatusCode> {
    let b: IdBody = body(&raw)?;
    with_wallet(&st, &who, true, move |w, _| {
        let before = w.items.len();
        w.items.retain(|i| i.id != b.id);
        if w.items.len() == before {
            return Err(ApiError::not_found());
        }
        for r in w.receipts.iter_mut().filter(|r| r.paid_with == b.id) {
            r.paid_with.clear();
        }
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

#[derive(Deserialize)]
struct RevealBody {
    #[serde(default)]
    id: String,
    #[serde(default)]
    field: String,
}

/// One secret of one item, asked for on purpose. The call is recorded as "wallet.reveal";
/// what it revealed is not.
async fn reveal(State(st): State<Shared>, Extension(who): Extension<Who>, raw: Bytes) -> ApiResult<Json<Value>> {
    let b: RevealBody = body(&raw)?;
    with_wallet(&st, &who, false, move |w, _| {
        let value = if let Some(i) = w.items.iter().find(|i| i.id == b.id) {
            match (i.kind.as_str(), b.field.as_str()) {
                ("card", "number") => &i.number,
                ("card", "cvc") => &i.cvc,
                ("login", "password") => &i.password,
                ("login", "totp") => &i.totp,
                ("key", "secret") => &i.secret,
                ("note", "text") => &i.text,
                _ => return Err(bad("that item has no such secret")),
            }
        } else if let Some(c) = w.coupons.iter().find(|c| c.id == b.id) {
            if b.field != "code" {
                return Err(bad("that coupon has no such secret"));
            }
            &c.code
        } else {
            return Err(ApiError::not_found());
        };
        if value.is_empty() {
            return Err(ApiError(StatusCode::NOT_FOUND, "nothing is stored there".into()));
        }
        Ok(Json(json!({ "value": value })))
    })
    .await
}

/// A login's one-time code right now, worked out on the box from its saved secret (the
/// secret stays here), with how many seconds it has left.
async fn code(State(st): State<Shared>, Extension(who): Extension<Who>, raw: Bytes) -> ApiResult<Json<Value>> {
    let b: IdBody = body(&raw)?;
    with_wallet(&st, &who, false, move |w, _| {
        let i = w.items.iter().find(|i| i.id == b.id).ok_or_else(ApiError::not_found)?;
        if i.totp.is_empty() {
            return Err(ApiError(StatusCode::NOT_FOUND, "this login has no authenticator secret".into()));
        }
        let secret = crate::totp::parse(&i.totp).ok_or_else(|| bad("the saved authenticator secret cannot be read"))?;
        let (code, left) = crate::totp::code(&secret, now_ms() / 1000);
        Ok(Json(json!({ "code": code, "secondsLeft": left, "period": secret.period })))
    })
    .await
}

// ---------------------------------------------------------------------------------------
// Money: accounts, balances, transactions
// ---------------------------------------------------------------------------------------

fn account_view(a: &Account, w: &Wallet) -> Value {
    let latest = money::latest_balances(&w.balances, None);
    let (balance, date) = latest.get(a.id.as_str()).map_or((Value::Null, Value::Null), |(d, amt)| (json!(amt), json!(d)));
    let mut txns: Vec<&Txn> = w.transactions.iter().filter(|t| t.account == a.id).collect();
    let count = txns.len();
    txns.sort_by(|x, y| y.date.cmp(&x.date));
    let recent: Vec<Value> = txns.iter().take(3).map(|t| json!({ "date": t.date, "description": t.description, "amount": t.amount })).collect();
    let mut held: Vec<&Holding> = w.holdings.iter().filter(|h| h.account == a.id).collect();
    held.sort_by(|x, y| money::holding_value(y).cmp(&money::holding_value(x)).then(x.symbol.cmp(&y.symbol)).then(x.name.cmp(&y.name)));
    let sum = money::holdings_sum(&held);
    json!({
        "id": a.id, "name": a.name, "kind": a.kind, "institution": a.institution, "last4": a.last4, "currency": a.currency,
        "debt": money::is_debt(&a.kind), "balance": balance, "balanceDate": date, "latest": recent, "transactions": count,
        "holds": HOLDING_KINDS.contains(&a.kind.as_str()),
        "holdings": held.iter().map(|h| holding_view(h)).collect::<Vec<_>>(),
        "holdingsValue": sum.value, "holdingsCost": sum.cost, "holdingsGain": sum.gain,
    })
}

fn holding_view(h: &Holding) -> Value {
    json!({
        "id": h.id, "account": h.account, "symbol": h.symbol, "name": h.name, "shares": h.shares, "price": h.price,
        "priceDate": h.price_date, "cost": h.cost, "value": money::holding_value(h),
        "gain": if h.cost > 0 { Value::from(money::holding_value(h) - h.cost) } else { Value::Null },
    })
}

fn txn_view(t: &Txn) -> Value {
    json!({ "id": t.id, "account": t.account, "date": t.date, "amount": t.amount, "description": t.description, "memo": t.memo, "category": t.category, "manual": t.manual, "receipt": t.receipt })
}

fn net_worth(w: &Wallet) -> Value {
    let p = money::now(&w.accounts, &w.balances);
    json!({ "assets": p.assets, "debts": p.debts, "net": p.net, "asOf": p.date })
}

fn subscriptions(w: &Wallet, today: NaiveDate) -> Vec<money::Subscription> {
    money::recurring(&w.transactions, &w.dismissed, today)
}

#[derive(Deserialize)]
struct MonthQuery {
    #[serde(default)]
    month: String,
    #[serde(default)]
    account: String,
}

fn valid_month(m: &str) -> bool {
    money::date(&format!("{m}-01")).is_some() && m.len() == 7
}

async fn money_view(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<MonthQuery>) -> ApiResult<Json<Value>> {
    with_wallet(&st, &who, false, move |w, ctx| {
        let with_data = money::months_with_data(&w.transactions);
        let month = if valid_month(&q.month) { q.month.clone() } else { with_data.first().cloned().unwrap_or_else(|| ctx.today.format("%Y-%m").to_string()) };
        let mut categories: Vec<String> = w.rules.iter().map(|r| r.category.clone()).chain(w.transactions.iter().map(|t| t.category.clone())).chain([money::OTHER.to_string(), money::INCOME.to_string(), money::TRANSFERS.to_string()]).collect();
        categories.sort();
        categories.dedup();
        let dismissed: Vec<Value> = w
            .dismissed
            .iter()
            .map(|k| json!({ "key": k, "payee": w.transactions.iter().rev().find(|t| money::payee_key(&t.description) == *k).map(|t| t.description.clone()).unwrap_or_else(|| k.clone()) }))
            .collect();
        Ok(Json(json!({
            "accounts": w.accounts.iter().map(|a| account_view(a, w)).collect::<Vec<_>>(),
            "netWorth": net_worth(w),
            "series": money::series(&w.accounts, &w.balances),
            "months": money::months(&w.transactions),
            "spending": money::spending(&w.transactions, &month),
            "monthsWithData": with_data,
            "categories": categories,
            "subscriptions": subscriptions(w, ctx.today),
            "dismissed": dismissed,
        })))
    })
    .await
}

async fn transactions(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<MonthQuery>) -> ApiResult<Json<Value>> {
    with_wallet(&st, &who, false, move |w, _| {
        let mut list: Vec<&Txn> = w.transactions.iter().filter(|t| (q.account.is_empty() || t.account == q.account) && (q.month.is_empty() || t.date.starts_with(&q.month))).collect();
        list.sort_by(|a, b| b.date.cmp(&a.date));
        Ok(Json(Value::Array(list.into_iter().take(5000).map(txn_view).collect())))
    })
    .await
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct AccountBody {
    id: String,
    name: String,
    kind: String,
    institution: String,
    last4: String,
    currency: String,
}

async fn account_save(State(st): State<Shared>, Extension(who): Extension<Who>, raw: Bytes) -> ApiResult<Json<Value>> {
    let b: AccountBody = body(&raw)?;
    with_wallet(&st, &who, true, move |w, _| {
        let name = text(&b.name, 80, "the account's name")?;
        if name.is_empty() {
            return Err(bad("give the account a name"));
        }
        if !ACCOUNT_KINDS.contains(&b.kind.as_str()) {
            return Err(bad("that kind of account is not one the wallet knows"));
        }
        let currency = if b.currency.trim().is_empty() { "USD".to_string() } else { b.currency.trim().to_ascii_uppercase() };
        if currency.len() != 3 || !currency.bytes().all(|c| c.is_ascii_uppercase()) {
            return Err(bad("a currency is three letters, like USD"));
        }
        let fields = Account { id: String::new(), name, kind: b.kind, institution: text(&b.institution, 80, "the bank's name")?, last4: four_digits(&b.last4)?, currency, created: 0 };
        let id = if b.id.is_empty() {
            if w.accounts.len() >= MAX_ACCOUNTS {
                return Err(bad("there are too many accounts"));
            }
            let account = Account { id: new_id(), created: now_ms(), ..fields };
            let id = account.id.clone();
            w.accounts.push(account);
            id
        } else {
            if !HOLDING_KINDS.contains(&fields.kind.as_str()) && w.holdings.iter().any(|h| h.account == b.id) {
                return Err(bad("this account holds shares: remove them before making it another kind of account"));
            }
            let a = w.accounts.iter_mut().find(|a| a.id == b.id).ok_or_else(ApiError::not_found)?;
            *a = Account { id: a.id.clone(), created: a.created, ..fields };
            a.id.clone()
        };
        let a = w.accounts.iter().find(|a| a.id == id).expect("just saved");
        Ok(Json(account_view(a, w)))
    })
    .await
}

async fn account_delete(State(st): State<Shared>, Extension(who): Extension<Who>, raw: Bytes) -> ApiResult<StatusCode> {
    let b: IdBody = body(&raw)?;
    with_wallet(&st, &who, true, move |w, _| {
        let before = w.accounts.len();
        w.accounts.retain(|a| a.id != b.id);
        if before == w.accounts.len() {
            return Err(ApiError::not_found());
        }
        w.balances.retain(|x| x.account != b.id);
        w.holdings.retain(|h| h.account != b.id);
        let gone: Vec<String> = w.transactions.iter().filter(|t| t.account == b.id).map(|t| t.id.clone()).collect();
        w.transactions.retain(|t| t.account != b.id);
        for r in &mut w.receipts {
            if gone.contains(&r.txn) {
                r.txn.clear();
            }
            if r.paid_with == b.id {
                r.paid_with.clear();
            }
        }
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

async fn balances(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<MonthQuery>) -> ApiResult<Json<Value>> {
    with_wallet(&st, &who, false, move |w, _| {
        let mut list: Vec<&Balance> = w.balances.iter().filter(|b| q.account.is_empty() || b.account == q.account).collect();
        list.sort_by(|a, b| b.date.cmp(&a.date));
        Ok(Json(json!(list)))
    })
    .await
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct BalanceBody {
    account: String,
    date: String,
    amount: i64,
}

async fn balance_add(State(st): State<Shared>, Extension(who): Extension<Who>, raw: Bytes) -> ApiResult<Json<Value>> {
    let b: BalanceBody = body(&raw)?;
    with_wallet(&st, &who, true, move |w, ctx| {
        if !w.accounts.iter().any(|a| a.id == b.account) {
            return Err(ApiError::not_found());
        }
        if w.balances.len() >= MAX_BALANCES {
            return Err(bad("there are too many balances"));
        }
        let date = day(&b.date, "the date")?;
        let date = if date.is_empty() { ctx.today.to_string() } else { date };
        let id = new_id();
        w.balances.push(Balance { id: id.clone(), account: b.account, date, amount: cents(b.amount)?, source: "typed".into() });
        Ok(Json(json!({ "id": id })))
    })
    .await
}

async fn balance_delete(State(st): State<Shared>, Extension(who): Extension<Who>, raw: Bytes) -> ApiResult<StatusCode> {
    let b: IdBody = body(&raw)?;
    with_wallet(&st, &who, true, move |w, _| {
        let before = w.balances.len();
        w.balances.retain(|x| x.id != b.id);
        if before == w.balances.len() { Err(ApiError::not_found()) } else { Ok(StatusCode::NO_CONTENT) }
    })
    .await
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct HoldingBody {
    id: String,
    account: String,
    symbol: String,
    name: String,
    shares: f64,
    price: i64,
    price_date: String,
    cost: i64,
}

/// A ticker: letters and digits with a dot or a dash, up to twelve, in capitals.
fn symbol(value: &str) -> ApiResult<String> {
    let t = value.trim().to_ascii_uppercase();
    if t.len() > 12 || !t.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-') {
        return Err(bad("a symbol is letters and digits, like VTI or BRK.B"));
    }
    Ok(t)
}

/// The account's balance follows its holdings: today's balance is their total, written over
/// one worked out earlier today. An account with no holdings keeps the balances it has.
fn follow_holdings(w: &mut Wallet, account: &str, today: &str) -> ApiResult<()> {
    let held: Vec<&Holding> = w.holdings.iter().filter(|h| h.account == account).collect();
    if held.is_empty() {
        return Ok(());
    }
    let total = money::holdings_sum(&held).value;
    w.balances.retain(|b| !(b.account == account && b.date == today && b.source == "holdings"));
    if w.balances.len() >= MAX_BALANCES {
        return Err(bad("there are too many balances"));
    }
    w.balances.push(Balance { id: new_id(), account: account.into(), date: today.into(), amount: total, source: "holdings".into() });
    Ok(())
}

async fn holding_save(State(st): State<Shared>, Extension(who): Extension<Who>, raw: Bytes) -> ApiResult<Json<Value>> {
    let b: HoldingBody = body(&raw)?;
    with_wallet(&st, &who, true, move |w, ctx| {
        let today = ctx.today.to_string();
        let account = if b.id.is_empty() { b.account.clone() } else { w.holdings.iter().find(|h| h.id == b.id).map(|h| h.account.clone()).ok_or_else(ApiError::not_found)? };
        let kind = w.accounts.iter().find(|a| a.id == account).map(|a| a.kind.clone()).ok_or_else(ApiError::not_found)?;
        if !HOLDING_KINDS.contains(&kind.as_str()) {
            return Err(bad("only a brokerage or retirement account holds shares"));
        }
        let symbol = symbol(&b.symbol)?;
        let name = text(&b.name, 80, "the name")?;
        if symbol.is_empty() && name.is_empty() {
            return Err(bad("give it a symbol or a name"));
        }
        if !b.shares.is_finite() || b.shares <= 0.0 || b.shares > MAX_SHARES {
            return Err(bad("the number of shares is more than nothing, like 12.5"));
        }
        let shares = (b.shares * SHARE_PLACES).round() / SHARE_PLACES;
        if b.price < 0 || b.cost < 0 {
            return Err(bad("a price or a cost is not below nothing"));
        }
        let (price, cost) = (cents(b.price)?, cents(b.cost)?);
        let price_date = day(&b.price_date, "the price's date")?;
        let price_date = if price_date.is_empty() { today.clone() } else { price_date };
        if price_date > today {
            return Err(bad("the price's date is still to come"));
        }
        let fields = Holding { id: String::new(), account: account.clone(), symbol, name, shares, price, price_date, cost, updated: now_ms() };
        if money::holding_value(&fields).abs() > MAX_CENTS {
            return Err(bad("that amount is too large"));
        }
        if b.id.is_empty() {
            if w.holdings.len() >= MAX_HOLDINGS {
                return Err(bad("there are too many holdings"));
            }
            w.holdings.push(Holding { id: new_id(), ..fields });
        } else {
            let h = w.holdings.iter_mut().find(|h| h.id == b.id).ok_or_else(ApiError::not_found)?;
            *h = Holding { id: h.id.clone(), ..fields };
        }
        follow_holdings(w, &account, &today)?;
        let a = w.accounts.iter().find(|a| a.id == account).expect("checked above");
        Ok(Json(account_view(a, w)))
    })
    .await
}

async fn holding_delete(State(st): State<Shared>, Extension(who): Extension<Who>, raw: Bytes) -> ApiResult<Json<Value>> {
    let b: IdBody = body(&raw)?;
    with_wallet(&st, &who, true, move |w, ctx| {
        let account = w.holdings.iter().find(|h| h.id == b.id).map(|h| h.account.clone()).ok_or_else(ApiError::not_found)?;
        w.holdings.retain(|h| h.id != b.id);
        follow_holdings(w, &account, &ctx.today.to_string())?;
        let a = w.accounts.iter().find(|a| a.id == account).ok_or_else(ApiError::not_found)?;
        Ok(Json(account_view(a, w)))
    })
    .await
}

// ---------------------------------------------------------------------------------------
// Imports: CSV, OFX and QFX files downloaded from a bank
// ---------------------------------------------------------------------------------------

#[derive(Deserialize, Default)]
#[serde(default)]
struct ImportBody {
    account: String,
    text: String,
    mapping: Option<imports::Mapping>,
}

/// What makes two transactions the same one: the bank's id when it gives one, otherwise
/// the account, day, amount and description.
fn identity(account: &str, date: &str, amount: i64, description: &str, bank_id: &str) -> String {
    if bank_id.is_empty() { format!("t\u{1}{account}\u{1}{date}\u{1}{amount}\u{1}{}", money::normalize(description)) } else { format!("i\u{1}{account}\u{1}{bank_id}") }
}

/// The rows a file holds, as `mapping` (or the guess) reads them; and the guess, the CSV's
/// header and first rows, the ledger balance, and how many lines could not be read.
struct FileRead {
    format: &'static str,
    rows: Vec<imports::Row>,
    mapping: imports::Mapping,
    columns: Vec<String>,
    sample: Vec<Vec<String>>,
    balance: Option<(NaiveDate, i64)>,
    problems: usize,
    /// Why no row could be read with these columns (a column left unchosen), if so.
    missing: Option<String>,
}

fn read_file(text: &str, mapping: Option<imports::Mapping>, debt: bool) -> ApiResult<FileRead> {
    if text.trim().is_empty() {
        return Err(bad("that file is empty"));
    }
    if imports::is_ofx(text) {
        let ofx = imports::ofx(text);
        return Ok(FileRead { format: "ofx", rows: ofx.rows, mapping: imports::Mapping::default(), columns: Vec::new(), sample: Vec::new(), balance: ofx.balance, problems: ofx.problems, missing: None });
    }
    let records = imports::records(text);
    let guessed = mapping.is_none();
    let mut m = mapping.unwrap_or_else(|| imports::guess(&records));
    let mut missing = None;
    let (mut rows, mut problems) = imports::csv_rows(&records, &m).unwrap_or_else(|why| {
        missing = Some(why);
        (Vec::new(), records.len())
    });
    // A card's export that writes purchases as positive numbers: flipped, as a guess the person sees.
    if guessed && debt && rows.len() >= 2 && rows.iter().filter(|r| r.amount > 0).count() * 10 > rows.len() * 6 {
        m.negate = true;
        (rows, problems) = imports::csv_rows(&records, &m).unwrap_or((Vec::new(), records.len()));
    }
    let width = records.iter().map(Vec::len).max().unwrap_or(0);
    let header = usize::try_from(m.header_row).ok().and_then(|h| records.get(h));
    let columns: Vec<String> = (0..width).map(|i| header.and_then(|h| h.get(i)).filter(|c| !c.is_empty()).cloned().unwrap_or_else(|| format!("Column {}", i + 1))).collect();
    let start = usize::try_from(m.header_row + 1).unwrap_or(0);
    let sample = records.iter().skip(start).take(8).cloned().collect();
    Ok(FileRead { format: "csv", rows, mapping: m, columns, sample, balance: None, problems, missing })
}

fn row_view(r: &imports::Row) -> Value {
    json!({ "date": r.date.to_string(), "description": r.description, "amount": r.amount })
}

async fn import_preview(State(st): State<Shared>, Extension(who): Extension<Who>, raw: Bytes) -> ApiResult<Json<Value>> {
    let b: ImportBody = body(&raw)?;
    with_wallet(&st, &who, false, move |w, _| {
        let account = w.accounts.iter().find(|a| a.id == b.account).ok_or_else(|| bad("choose the account this file is from"))?;
        let read = read_file(&b.text, b.mapping, money::is_debt(&account.kind))?;
        let mut existing: HashMap<String, usize> = HashMap::new();
        for t in w.transactions.iter().filter(|t| t.account == account.id) {
            *existing.entry(identity(&t.account, &t.date, t.amount, &t.description, &t.bank_id)).or_default() += 1;
        }
        let mut used: HashMap<String, usize> = HashMap::new();
        let fresh = read
            .rows
            .iter()
            .filter(|r| {
                let key = identity(&account.id, &r.date.to_string(), r.amount, &r.description, r.bank_id.as_deref().unwrap_or(""));
                let n = used.entry(key.clone()).or_default();
                *n += 1;
                *n > existing.get(&key).copied().unwrap_or(0)
            })
            .count();
        Ok(Json(json!({
            "format": read.format, "columns": read.columns, "rows": read.sample, "guess": read.mapping,
            "parsed": read.rows.iter().take(8).map(row_view).collect::<Vec<_>>(), "count": read.rows.len(), "new": fresh,
            "problems": read.problems, "missing": read.missing, "balance": read.balance.map(|(d, a)| json!({ "date": d.to_string(), "amount": a })),
        })))
    })
    .await
}

/// Adds what is new in `rows` to `account`: returns (added, skipped as already there).
fn add_rows(w: &mut Wallet, account: &str, rows: &[imports::Row]) -> ApiResult<(usize, usize)> {
    let mut existing: HashMap<String, usize> = HashMap::new();
    for t in w.transactions.iter().filter(|t| t.account == account) {
        *existing.entry(identity(&t.account, &t.date, t.amount, &t.description, &t.bank_id)).or_default() += 1;
    }
    let mut used: HashMap<String, usize> = HashMap::new();
    let (mut added, mut skipped) = (0, 0);
    for r in rows {
        let date = r.date.to_string();
        let bank_id = r.bank_id.clone().unwrap_or_default();
        let key = identity(account, &date, r.amount, &r.description, &bank_id);
        let n = used.entry(key.clone()).or_default();
        *n += 1;
        // The same row twice in one file is two purchases; once already kept is the same one.
        if *n <= existing.get(&key).copied().unwrap_or(0) {
            skipped += 1;
            continue;
        }
        if w.transactions.len() >= MAX_TXNS {
            return Err(bad("the wallet holds as many transactions as it can"));
        }
        let category = money::categorise(&w.rules, &r.description, &r.memo, r.amount);
        w.transactions.push(Txn { id: new_id(), account: account.into(), date, amount: cents(r.amount)?, description: r.description.clone(), memo: r.memo.clone(), bank_id, category, manual: false, receipt: String::new() });
        added += 1;
    }
    Ok((added, skipped))
}

async fn import(State(st): State<Shared>, Extension(who): Extension<Who>, raw: Bytes) -> ApiResult<Json<Value>> {
    let b: ImportBody = body(&raw)?;
    with_wallet(&st, &who, true, move |w, _| {
        let account = w.accounts.iter().find(|a| a.id == b.account).cloned().ok_or_else(|| bad("choose the account this file is from"))?;
        let debt = money::is_debt(&account.kind);
        let read = read_file(&b.text, b.mapping, debt)?;
        if read.rows.is_empty() {
            return Err(bad("no transactions could be read from that file: check the columns"));
        }
        let (added, skipped) = add_rows(w, &account.id, &read.rows)?;
        // The ledger balance, as owed for a card or loan (OFX writes a debt as negative).
        let mut balance = false;
        if let Some((date, amount)) = read.balance {
            let amount = if debt { -amount } else { amount };
            let date = date.to_string();
            if !w.balances.iter().any(|x| x.account == account.id && x.date == date && x.amount == amount) && w.balances.len() < MAX_BALANCES {
                w.balances.push(Balance { id: new_id(), account: account.id.clone(), date, amount: cents(amount)?, source: "import".into() });
                balance = true;
            }
        }
        Ok(Json(json!({ "added": added, "skipped": skipped, "problems": read.problems, "balance": balance })))
    })
    .await
}

// ---------------------------------------------------------------------------------------
// Categories and subscriptions
// ---------------------------------------------------------------------------------------

#[derive(Deserialize, Default)]
#[serde(default)]
struct CategoryBody {
    id: String,
    category: String,
    /// Every transaction from the same payee, now and in later imports (a rule is added).
    all: bool,
}

async fn txn_category(State(st): State<Shared>, Extension(who): Extension<Who>, raw: Bytes) -> ApiResult<Json<Value>> {
    let b: CategoryBody = body(&raw)?;
    with_wallet(&st, &who, true, move |w, _| {
        let category = text(&b.category, 40, "the category")?;
        if category.is_empty() {
            return Err(bad("choose a category"));
        }
        let description = w.transactions.iter().find(|t| t.id == b.id).map(|t| t.description.clone()).ok_or_else(ApiError::not_found)?;
        if !b.all {
            let t = w.transactions.iter_mut().find(|t| t.id == b.id).expect("just found");
            t.category = category;
            t.manual = true;
            return Ok(Json(json!({ "changed": 1 })));
        }
        let key = money::payee_key(&description);
        if key.is_empty() {
            return Err(bad("that payee has no name to match"));
        }
        w.rules.retain(|r| money::normalize(&r.contains) != key);
        if w.rules.len() >= MAX_RULES {
            return Err(bad("there are too many rules"));
        }
        w.rules.insert(0, Rule { contains: key.clone(), category: category.clone() });
        let mut changed = 0;
        for t in w.transactions.iter_mut().filter(|t| money::payee_key(&t.description) == key) {
            t.category = category.clone();
            t.manual = false;
            changed += 1;
        }
        Ok(Json(json!({ "changed": changed })))
    })
    .await
}

async fn rules(State(st): State<Shared>, Extension(who): Extension<Who>) -> ApiResult<Json<Value>> {
    with_wallet(&st, &who, false, |w, _| Ok(Json(json!(w.rules)))).await
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RulesBody {
    rules: Vec<Rule>,
}

/// Replaces the rules, and sorts again every transaction the person did not sort by hand.
async fn rules_save(State(st): State<Shared>, Extension(who): Extension<Who>, raw: Bytes) -> ApiResult<Json<Value>> {
    let b: RulesBody = body(&raw)?;
    with_wallet(&st, &who, true, move |w, _| {
        if b.rules.len() > MAX_RULES {
            return Err(bad("there are too many rules"));
        }
        let mut rules = Vec::new();
        for r in b.rules {
            let contains = text(&r.contains, 60, "a rule's words")?;
            let category = text(&r.category, 40, "a rule's category")?;
            if !contains.is_empty() && !category.is_empty() {
                rules.push(Rule { contains, category });
            }
        }
        w.rules = rules;
        let mut changed = 0;
        for t in w.transactions.iter_mut().filter(|t| !t.manual) {
            let category = money::categorise(&w.rules, &t.description, &t.memo, t.amount);
            if category != t.category {
                t.category = category;
                changed += 1;
            }
        }
        Ok(Json(json!({ "changed": changed })))
    })
    .await
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct DismissBody {
    key: String,
    undo: bool,
}

async fn subscription_dismiss(State(st): State<Shared>, Extension(who): Extension<Who>, raw: Bytes) -> ApiResult<StatusCode> {
    let b: DismissBody = body(&raw)?;
    with_wallet(&st, &who, true, move |w, _| {
        let key = text(&b.key, 120, "the payee")?;
        w.dismissed.retain(|k| *k != key);
        if !b.undo {
            if w.dismissed.len() >= MAX_DISMISSED {
                return Err(bad("there are too many of those"));
            }
            w.dismissed.push(key);
        }
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

// ---------------------------------------------------------------------------------------
// Receipts and coupons
// ---------------------------------------------------------------------------------------

fn file_view(f: &Option<FileRef>) -> Value {
    f.as_ref().map_or(Value::Null, |f| json!({ "mime": f.mime, "size": f.size }))
}

fn paid_with_label(w: &Wallet, id: &str) -> String {
    if id.is_empty() {
        return String::new();
    }
    let ending = |last4: &str| if last4.is_empty() { String::new() } else { format!(" ending {last4}") };
    if let Some(i) = w.items.iter().find(|i| i.id == id) {
        return format!("{}{}", i.label, ending(&i.last4));
    }
    w.accounts.iter().find(|a| a.id == id).map(|a| format!("{}{}", a.name, ending(&a.last4))).unwrap_or_default()
}

fn receipt_view(r: &Receipt, w: &Wallet) -> Value {
    // An imported transaction on the same day for the same amount, not linked to another receipt.
    let suggest = (r.txn.is_empty() && r.total > 0)
        .then(|| w.transactions.iter().find(|t| t.date == r.date && t.amount == -r.total && t.receipt.is_empty()))
        .flatten()
        .map_or(Value::Null, |t| json!({ "id": t.id, "date": t.date, "description": t.description, "amount": t.amount }));
    json!({
        "id": r.id, "store": r.store, "date": r.date, "total": r.total, "paidWith": r.paid_with, "paidWithLabel": paid_with_label(w, &r.paid_with),
        "returnBy": r.return_by, "warrantyUntil": r.warranty_until, "notes": r.notes, "file": file_view(&r.file), "txn": r.txn, "suggest": suggest,
    })
}

async fn receipts(State(st): State<Shared>, Extension(who): Extension<Who>) -> ApiResult<Json<Value>> {
    with_wallet(&st, &who, false, |w, ctx| {
        let mut list: Vec<&Receipt> = w.receipts.iter().collect();
        list.sort_by(|a, b| b.date.cmp(&a.date).then(b.created.cmp(&a.created)));
        let mut months: Vec<(String, i64, usize)> = Vec::new();
        for r in &list {
            let m = r.date.get(..7).unwrap_or("").to_string();
            match months.iter_mut().find(|(x, _, _)| *x == m) {
                Some(e) => {
                    e.1 += r.total;
                    e.2 += 1;
                }
                None => months.push((m, r.total, 1)),
            }
        }
        let today = ctx.today.to_string();
        let ending = |pick: fn(&Receipt) -> &str| {
            let mut v: Vec<&Receipt> = w.receipts.iter().filter(|r| !pick(r).is_empty() && pick(r) >= today.as_str()).collect();
            v.sort_by(|a, b| pick(a).cmp(pick(b)));
            v.into_iter().map(|r| r.id.clone()).collect::<Vec<_>>()
        };
        Ok(Json(json!({
            "receipts": list.iter().map(|r| receipt_view(r, w)).collect::<Vec<_>>(),
            "months": months.into_iter().map(|(month, total, count)| json!({ "month": month, "total": total, "count": count })).collect::<Vec<_>>(),
            "returnable": ending(|r| &r.return_by),
            "warranty": ending(|r| &r.warranty_until),
        })))
    })
    .await
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct ReceiptBody {
    id: String,
    store: String,
    date: String,
    total: i64,
    paid_with: String,
    return_by: String,
    warranty_until: String,
    notes: String,
}

async fn receipt_save(State(st): State<Shared>, Extension(who): Extension<Who>, raw: Bytes) -> ApiResult<Json<Value>> {
    let b: ReceiptBody = body(&raw)?;
    with_wallet(&st, &who, true, move |w, ctx| {
        let store = text(&b.store, 80, "the store")?;
        let date = day(&b.date, "the date")?;
        let total = cents(b.total)?;
        if total < 0 {
            return Err(bad("a receipt's total is not below zero"));
        }
        if store.is_empty() && total == 0 {
            return Err(bad("a receipt needs a store or a total"));
        }
        let paid_with = b.paid_with.trim().to_string();
        if !paid_with.is_empty() && !w.items.iter().any(|i| i.id == paid_with) && !w.accounts.iter().any(|a| a.id == paid_with) {
            return Err(bad("that card or account is not in your wallet"));
        }
        let fields = Receipt {
            store,
            date: if date.is_empty() { ctx.today.to_string() } else { date },
            total,
            paid_with,
            return_by: day(&b.return_by, "the return date")?,
            warranty_until: day(&b.warranty_until, "the warranty date")?,
            notes: text(&b.notes, MAX_NOTES, "the notes")?,
            ..Receipt::default()
        };
        let id = if b.id.is_empty() {
            if w.receipts.len() >= MAX_RECEIPTS {
                return Err(bad("there are too many receipts"));
            }
            let r = Receipt { id: new_id(), created: now_ms(), ..fields };
            let id = r.id.clone();
            w.receipts.push(r);
            id
        } else {
            let r = w.receipts.iter_mut().find(|r| r.id == b.id).ok_or_else(ApiError::not_found)?;
            *r = Receipt { id: r.id.clone(), created: r.created, file: r.file.take(), txn: std::mem::take(&mut r.txn), ..fields };
            r.id.clone()
        };
        let r = w.receipts.iter().find(|r| r.id == id).expect("just saved");
        Ok(Json(receipt_view(r, w)))
    })
    .await
}

fn remove_file(ctx: &Ctx, file: &Option<FileRef>) {
    if let Some(f) = file {
        if f.name.bytes().all(|b| b.is_ascii_hexdigit()) && !f.name.is_empty() {
            let _ = std::fs::remove_file(ctx.dir.join(FILES_DIR).join(&f.name));
        }
    }
}

async fn receipt_delete(State(st): State<Shared>, Extension(who): Extension<Who>, raw: Bytes) -> ApiResult<StatusCode> {
    let b: IdBody = body(&raw)?;
    with_wallet(&st, &who, true, move |w, ctx| {
        let at = w.receipts.iter().position(|r| r.id == b.id).ok_or_else(ApiError::not_found)?;
        let gone = w.receipts.remove(at);
        for t in w.transactions.iter_mut().filter(|t| t.receipt == gone.id) {
            t.receipt.clear();
        }
        remove_file(ctx, &gone.file);
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct LinkBody {
    id: String,
    /// "" to unlink.
    txn: String,
}

async fn receipt_link(State(st): State<Shared>, Extension(who): Extension<Who>, raw: Bytes) -> ApiResult<Json<Value>> {
    let b: LinkBody = body(&raw)?;
    with_wallet(&st, &who, true, move |w, _| {
        if !w.receipts.iter().any(|r| r.id == b.id) {
            return Err(ApiError::not_found());
        }
        if !b.txn.is_empty() && !w.transactions.iter().any(|t| t.id == b.txn) {
            return Err(bad("that transaction is not in your wallet"));
        }
        for t in w.transactions.iter_mut() {
            if t.receipt == b.id {
                t.receipt.clear();
            }
            if t.id == b.txn {
                // A transaction has one receipt: one linked before lets go of it.
                let before = std::mem::replace(&mut t.receipt, b.id.clone());
                if !before.is_empty() {
                    if let Some(r) = w.receipts.iter_mut().find(|r| r.id == before) {
                        r.txn.clear();
                    }
                }
            }
        }
        let r = w.receipts.iter_mut().find(|r| r.id == b.id).expect("just found");
        r.txn = b.txn;
        let r = w.receipts.iter().find(|r| r.id == b.id).expect("just found");
        Ok(Json(receipt_view(r, w)))
    })
    .await
}

fn coupon_view(c: &Coupon, today: NaiveDate) -> Value {
    let days = money::date(&c.expires).map(|d| (d - today).num_days());
    json!({ "id": c.id, "store": c.store, "offer": c.offer, "expires": if c.expires.is_empty() { Value::Null } else { json!(c.expires) }, "used": c.used, "notes": c.notes, "hasCode": !c.code.is_empty(), "file": file_view(&c.file), "days": days })
}

async fn coupons(State(st): State<Shared>, Extension(who): Extension<Who>) -> ApiResult<Json<Value>> {
    with_wallet(&st, &who, false, |w, ctx| {
        let today = ctx.today.to_string();
        let mut active: Vec<&Coupon> = w.coupons.iter().filter(|c| !c.used && (c.expires.is_empty() || c.expires >= today)).collect();
        // Soonest to end first; those that never end last.
        active.sort_by(|a, b| (a.expires.is_empty(), &a.expires, &a.store).cmp(&(b.expires.is_empty(), &b.expires, &b.store)));
        let mut expired: Vec<&Coupon> = w.coupons.iter().filter(|c| !c.used && !c.expires.is_empty() && c.expires < today).collect();
        expired.sort_by(|a, b| b.expires.cmp(&a.expires));
        let used: Vec<&Coupon> = w.coupons.iter().filter(|c| c.used).collect();
        let view = |list: Vec<&Coupon>| list.into_iter().map(|c| coupon_view(c, ctx.today)).collect::<Vec<_>>();
        Ok(Json(json!({ "active": view(active), "expired": view(expired), "used": view(used) })))
    })
    .await
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CouponBody {
    id: String,
    store: String,
    offer: String,
    expires: String,
    used: bool,
    notes: String,
    code: Option<String>,
}

async fn coupon_save(State(st): State<Shared>, Extension(who): Extension<Who>, raw: Bytes) -> ApiResult<Json<Value>> {
    let b: CouponBody = body(&raw)?;
    with_wallet(&st, &who, true, move |w, ctx| {
        let store = text(&b.store, 80, "the store")?;
        let offer = text(&b.offer, 200, "what it gives")?;
        if store.is_empty() && offer.is_empty() {
            return Err(bad("a coupon needs a store or what it gives"));
        }
        let fields = Coupon { store, offer, expires: day(&b.expires, "the expiry")?, used: b.used, notes: text(&b.notes, MAX_NOTES, "the notes")?, ..Coupon::default() };
        let code = b.code.map(|c| secret(c.trim(), 200, "the code")).transpose()?;
        let at = if b.id.is_empty() {
            if w.coupons.len() >= MAX_COUPONS {
                return Err(bad("there are too many coupons"));
            }
            w.coupons.push(Coupon { id: new_id(), created: now_ms(), code: code.unwrap_or_default(), ..fields });
            w.coupons.len() - 1
        } else {
            let at = w.coupons.iter().position(|c| c.id == b.id).ok_or_else(ApiError::not_found)?;
            let c = &mut w.coupons[at];
            *c = Coupon { id: c.id.clone(), created: c.created, file: c.file.take(), code: code.unwrap_or_else(|| std::mem::take(&mut c.code)), ..fields };
            at
        };
        Ok(Json(coupon_view(&w.coupons[at], ctx.today)))
    })
    .await
}

async fn coupon_delete(State(st): State<Shared>, Extension(who): Extension<Who>, raw: Bytes) -> ApiResult<StatusCode> {
    let b: IdBody = body(&raw)?;
    with_wallet(&st, &who, true, move |w, ctx| {
        let at = w.coupons.iter().position(|c| c.id == b.id).ok_or_else(ApiError::not_found)?;
        let gone = w.coupons.remove(at);
        remove_file(ctx, &gone.file);
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

// ---------------------------------------------------------------------------------------
// Pictures and PDFs of receipts and coupons
// ---------------------------------------------------------------------------------------

/// What a file is, from its first bytes; whatever the request said it was. Only pictures a
/// browser shows without running anything, and PDFs.
fn sniff(bytes: &[u8]) -> Option<&'static str> {
    let starts = |magic: &[u8]| bytes.starts_with(magic);
    if starts(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if starts(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if starts(b"GIF87a") || starts(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.len() > 12 && &bytes[4..8] == b"ftyp" && [b"heic", b"heix", b"mif1", b"heif"].iter().any(|b| &bytes[8..12] == *b) {
        Some("image/heic")
    } else if starts(b"%PDF-") {
        Some("application/pdf")
    } else {
        None
    }
}

#[derive(Deserialize)]
struct ForQuery {
    #[serde(default, rename = "for")]
    owner: String,
}

/// The receipt or coupon `id` has a picture slot: a mutable reference to it.
fn slot<'a>(w: &'a mut Wallet, id: &str) -> Option<&'a mut Option<FileRef>> {
    if let Some(r) = w.receipts.iter_mut().find(|r| r.id == id) {
        return Some(&mut r.file);
    }
    w.coupons.iter_mut().find(|c| c.id == id).map(|c| &mut c.file)
}

async fn file_put(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<ForQuery>, raw: Bytes) -> ApiResult<Json<Value>> {
    if raw.is_empty() || raw.len() > MAX_FILE {
        return Err(bad("a picture or PDF of up to 12 MB"));
    }
    let mime = sniff(&raw).ok_or_else(|| bad("only a picture (JPEG, PNG, WebP, GIF, HEIC) or a PDF"))?;
    with_wallet(&st, &who, true, move |w, ctx| {
        let Some(slot) = slot(w, &q.owner) else { return Err(ApiError::not_found()) };
        let name = crate::random_hex(16);
        write_sealed(&ctx.dir.join(FILES_DIR).join(&name), &ctx.key, &raw)?;
        let before = slot.replace(FileRef { name, mime: mime.into(), size: raw.len() as u64 });
        // The old picture goes once the wallet is saved; a failed save leaves one stray file.
        remove_file(ctx, &before);
        Ok(Json(json!({ "mime": mime, "size": raw.len() })))
    })
    .await
}

async fn file_get(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<ForQuery>) -> ApiResult<Response> {
    let (mime, bytes) = with_wallet(&st, &who, false, move |w, ctx| {
        let f = slot(w, &q.owner).and_then(|s| s.clone()).ok_or_else(ApiError::not_found)?;
        if f.name.is_empty() || !f.name.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ApiError::not_found());
        }
        let bytes = read_sealed(&ctx.dir.join(FILES_DIR).join(&f.name), &ctx.key, MAX_FILE)?;
        Ok((f.mime, bytes))
    })
    .await?;
    let mut res = (StatusCode::OK, bytes).into_response();
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_str(&mime).unwrap_or(HeaderValue::from_static("application/octet-stream")));
    headers.insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("inline"));
    Ok(res)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ForBody {
    #[serde(rename = "for")]
    owner: String,
}

async fn file_delete(State(st): State<Shared>, Extension(who): Extension<Who>, raw: Bytes) -> ApiResult<StatusCode> {
    let b: ForBody = body(&raw)?;
    with_wallet(&st, &who, true, move |w, ctx| {
        let slot = slot(w, &b.owner).ok_or_else(ApiError::not_found)?;
        let before = slot.take();
        remove_file(ctx, &before);
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

// ---------------------------------------------------------------------------------------
// The overview
// ---------------------------------------------------------------------------------------

async fn overview(State(st): State<Shared>, Extension(who): Extension<Who>) -> ApiResult<Json<Value>> {
    with_wallet(&st, &who, false, |w, ctx| {
        let today = ctx.today;
        let count = |kind: &str| w.items.iter().filter(|i| i.kind == kind).count();
        let mut attention: Vec<(i64, Value)> = Vec::new();
        let mut note = |kind: &str, id: &str, title: &str, detail: String, date: NaiveDate, within: i64| {
            let days = (date - today).num_days();
            if (0..=within).contains(&days) {
                attention.push((days, json!({ "kind": kind, "id": id, "title": title, "detail": detail, "date": date.to_string(), "days": days })));
            }
        };
        for c in w.coupons.iter().filter(|c| !c.used) {
            if let Some(d) = money::date(&c.expires) {
                note("coupon", &c.id, &c.store, c.offer.clone(), d, SOON_DAYS);
            }
        }
        for r in &w.receipts {
            if let Some(d) = money::date(&r.return_by) {
                note("return", &r.id, &r.store, "Return window ends".into(), d, SOON_DAYS);
            }
            if let Some(d) = money::date(&r.warranty_until) {
                note("warranty", &r.id, &r.store, "Warranty ends".into(), d, SOON_DAYS);
            }
        }
        for i in w.items.iter().filter(|i| i.kind == "card") {
            if let Some(d) = money::card_end(&i.expiry) {
                note("card", &i.id, &i.label, format!("Expires {}", i.expiry), d, CARD_SOON_DAYS);
            }
        }
        attention.sort_by_key(|(days, _)| *days);
        let horizon = today + chrono::Duration::days(SOON_DAYS);
        let upcoming: Vec<money::Subscription> = subscriptions(w, today).into_iter().filter(|s| s.active && money::date(&s.next).is_some_and(|n| n <= horizon)).collect();
        Ok(Json(json!({
            "counts": { "cards": count("card"), "logins": count("login"), "keys": count("key"), "notes": count("note"), "accounts": w.accounts.len(), "receipts": w.receipts.len(), "coupons": w.coupons.iter().filter(|c| !c.used).count() },
            "netWorth": net_worth(w),
            "attention": attention.into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
            "upcoming": upcoming,
        })))
    })
    .await
}

/// The wallet's routes, all behind the token check (main.rs merges them into the protected ones).
pub fn routes() -> crate::Calls {
    crate::Calls::new()
        .route("/wallet", get(overview))
        .route("/wallet/items", get(items))
        .route("/wallet/item", get(item))
        .route("/wallet/item/save", post(item_save))
        .route("/wallet/item/delete", post(item_delete))
        .route("/wallet/reveal", post(reveal))
        .route("/wallet/code", post(code))
        .route("/wallet/money", get(money_view))
        .route("/wallet/transactions", get(transactions))
        .route("/wallet/account/save", post(account_save))
        .route("/wallet/account/delete", post(account_delete))
        .route("/wallet/balances", get(balances))
        .route("/wallet/balance/add", post(balance_add))
        .route("/wallet/balance/delete", post(balance_delete))
        .route("/wallet/holding/save", post(holding_save))
        .route("/wallet/holding/delete", post(holding_delete))
        .route("/wallet/import/preview", post(import_preview).layer(DefaultBodyLimit::max(MAX_IMPORT + 64 * 1024)))
        .route("/wallet/import", post(import).layer(DefaultBodyLimit::max(MAX_IMPORT + 64 * 1024)))
        .route("/wallet/txn/category", post(txn_category))
        .route("/wallet/rules", get(rules).post(rules_save))
        .route("/wallet/subscription/dismiss", post(subscription_dismiss))
        .route("/wallet/receipts", get(receipts))
        .route("/wallet/receipt/save", post(receipt_save))
        .route("/wallet/receipt/delete", post(receipt_delete))
        .route("/wallet/receipt/link", post(receipt_link))
        .route("/wallet/coupons", get(coupons))
        .route("/wallet/coupon/save", post(coupon_save))
        .route("/wallet/coupon/delete", post(coupon_delete))
        .route("/wallet/file", get(file_get).put(file_put).layer(DefaultBodyLimit::max(MAX_FILE + 1)))
        .route("/wallet/file/delete", post(file_delete))
}

#[cfg(test)]
pub(crate) mod tests;
