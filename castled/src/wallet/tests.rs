//! The wallet's tests: its sealing, its rules, and requests driven through the box's real
//! router (token check, activity record, access log), with made-up people and test card
//! numbers only.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::*;
use crate::{AppState, people};

/// Planted in the wallet; must turn up in no record, no log and nowhere on disk as plain text.
const CARD: &str = "4111111111111111";
const CVC: &str = "737";
/// Three digits turn up by chance in timestamps and ciphertext; as a JSON string they do not.
const CVC_JSON: &str = "\"737\"";
const PASSWORD: &str = "planted-Pw-9f3k2-xq";
const LABEL: &str = "Planted Example Bank card";
const NOTE: &str = "planted note about the safe at the cabin";
const COUPON: &str = "PLANTEDCODE77";

pub(crate) fn scratch() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("castled-wallet-{}", crate::random_hex(6)));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

// ---------------------------------------------------------------------------------------
// Sealing and the plain rules
// ---------------------------------------------------------------------------------------

#[test]
fn a_wallet_goes_in_sealed_and_opens_only_with_its_key() {
    let dir = scratch();
    let key = space::random_key();
    let mut w = Wallet::default();
    w.items.push(Item { id: "a".into(), kind: "card".into(), label: LABEL.into(), number: CARD.into(), cvc: CVC.into(), ..Item::default() });
    save(&dir, &key, &w).unwrap();
    let back = load(&dir, &key).unwrap();
    assert_eq!(back.items[0].number, CARD);
    // Nothing of it is on disk as it was typed.
    let raw = std::fs::read(dir.join(FILE)).unwrap();
    assert!(raw.starts_with(space::MAGIC));
    for planted in [CARD, LABEL, CVC_JSON] {
        assert!(!raw.windows(planted.len()).any(|x| x == planted.as_bytes()), "{planted} is on disk");
    }
    // Another key opens nothing, and the file is left as it was.
    let refused = load(&dir, &space::random_key()).unwrap_err();
    assert_eq!(refused.0, StatusCode::CONFLICT);
    assert_eq!(std::fs::read(dir.join(FILE)).unwrap(), raw);
    // No temporary file is left behind.
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn card_numbers_pass_the_luhn_check_and_name_their_network() {
    for (number, network) in [("4111111111111111", "visa"), ("5555555555554444", "mastercard"), ("2223003122003222", "mastercard"), ("378282246310005", "amex"), ("6011111111111117", "discover"), ("3530111333300000", "jcb"), ("36259600000004", "diners")] {
        assert!(luhn(number), "{number}");
        assert_eq!(network_of(number), network, "{number}");
    }
    for bad in ["4111111111111112", "1234", "41111111111111111111", "4111-1111-1111-1111", ""] {
        assert!(!luhn(bad), "{bad}");
    }
}

#[test]
fn a_save_checks_the_card_and_keeps_secrets_unless_told() {
    let mut item = Item { kind: "card".into(), ..Item::default() };
    let b = |json: Value| serde_json::from_value::<ItemBody>(json).unwrap();
    assert!(apply_item(&mut item, b(json!({ "label": "x", "number": "4111 1111 1111 1112" }))).is_err(), "fails the Luhn check");
    apply_item(&mut item, b(json!({ "label": "Travel", "number": "4111 1111 1111 1111", "cvc": "123", "expiry": "4/2029" }))).unwrap();
    assert_eq!((item.last4.as_str(), item.network.as_str(), item.number.as_str(), item.expiry.as_str()), ("1111", "visa", CARD, "04/29"));
    // No number in the save: it stays. "" removes it, and the last four typed are kept.
    apply_item(&mut item, b(json!({ "label": "Travel" }))).unwrap();
    assert_eq!((item.number.as_str(), item.cvc.as_str()), (CARD, "123"));
    apply_item(&mut item, b(json!({ "label": "Travel", "number": "", "cvc": "", "last4": "1111", "network": "visa" }))).unwrap();
    assert!(item.number.is_empty() && item.cvc.is_empty());
    assert_eq!(item.last4, "1111");
    assert!(apply_item(&mut item, b(json!({ "label": "x", "cvc": "12a" }))).is_err());
    assert!(apply_item(&mut item, b(json!({ "label": "x", "expiry": "13/29" }))).is_err());
}

#[test]
fn lists_carry_hints_never_secrets() {
    let card = Item { id: "c".into(), kind: "card".into(), label: "Card".into(), number: CARD.into(), cvc: CVC.into(), last4: "1111".into(), notes: NOTE.into(), name_on_card: "A. Example".into(), ..Item::default() };
    let login = Item { id: "l".into(), kind: "login".into(), label: "Mail".into(), site: "mail.example".into(), username: "someone@example.com".into(), password: PASSWORD.into(), notes: NOTE.into(), ..Item::default() };
    let listed = serde_json::to_string(&[item_hint(&card), item_hint(&login)]).unwrap();
    for secret in [CARD, CVC_JSON, PASSWORD, NOTE, "someone@example.com", "A. Example"] {
        assert!(!listed.contains(secret), "{secret} is in a list: {listed}");
    }
    assert!(listed.contains("\"last4\":\"1111\"") && listed.contains("\"password\":true"));
    // One item's page has its notes and username, still no secret.
    let page = serde_json::to_string(&item_view(&login)).unwrap();
    assert!(page.contains(NOTE) && page.contains("someone@example.com") && !page.contains(PASSWORD));
}

#[test]
fn importing_the_same_file_twice_adds_nothing_the_second_time() {
    let mut w = Wallet::default();
    w.accounts.push(Account { id: "chk".into(), kind: "checking".into(), ..Account::default() });
    let csv = "Date,Description,Amount\n03/01/2026,Corner Cafe,-4.50\n03/01/2026,Corner Cafe,-4.50\n03/02/2026,Payroll,1000.00\n";
    let rows = read_file(csv, None, false).unwrap().rows;
    assert_eq!(add_rows(&mut w, "chk", &rows).unwrap(), (3, 0), "two coffees on one day are two coffees");
    assert_eq!(add_rows(&mut w, "chk", &rows).unwrap(), (0, 3));
    // A longer statement that overlaps adds only what is new.
    let more = format!("{csv}03/03/2026,Book Shop,-12.00\n");
    assert_eq!(add_rows(&mut w, "chk", &read_file(&more, None, false).unwrap().rows).unwrap(), (1, 3));
    // OFX: the bank's id is the identity, even when the description changes.
    let ofx = |name: &str| format!("<OFX><STMTTRN><DTPOSTED>20260305<TRNAMT>-9.99<FITID>F-1<NAME>{name}\n<STMTTRN><DTPOSTED>20260306<TRNAMT>-1.00<FITID>F-2<NAME>Fee\n</OFX>");
    assert_eq!(add_rows(&mut w, "chk", &read_file(&ofx("Music"), None, false).unwrap().rows).unwrap(), (2, 0));
    assert_eq!(add_rows(&mut w, "chk", &read_file(&ofx("MUSIC STREAM"), None, false).unwrap().rows).unwrap(), (0, 2));
    assert_eq!(w.transactions.len(), 6);
    assert_eq!(w.transactions.iter().find(|t| t.description == "Payroll").unwrap().category, money::INCOME);
}

#[test]
fn a_card_export_with_purchases_positive_is_guessed_flipped() {
    let csv = "Date,Description,Amount\n04/01/2026,Online Store,25.00\n04/02/2026,Grocery Town,40.00\n04/03/2026,Payment Thank You,-65.00\n";
    let read = read_file(csv, None, true).unwrap();
    assert!(read.mapping.negate);
    assert_eq!(read.rows[0].amount, -2500);
    assert!(!read_file(csv, None, false).unwrap().mapping.negate, "a checking account's export is read as it is");
}

#[test]
fn a_corrected_column_is_read_as_given() {
    // The guess takes "Amount"; the person says the money is in Out and In instead.
    let csv = "Date,Description,Amount,Out,In
05/01/2026,Corner Cafe,x,4.50,
05/02/2026,Payroll,x,,1000.00
";
    let guessed = read_file(csv, None, false).unwrap();
    assert_eq!(guessed.mapping.amount, 2);
    assert!(guessed.rows.is_empty() && guessed.missing.is_none(), "the guess reads nothing: {} problems", guessed.problems);
    let fixed = imports::Mapping { amount: -1, debit: 3, credit: 4, ..guessed.mapping.clone() };
    let read = read_file(csv, Some(fixed.clone()), false).unwrap();
    assert_eq!(read.mapping, fixed, "the correction comes back as it was sent");
    assert_eq!(read.rows.iter().map(|r| r.amount).collect::<Vec<_>>(), [-450, 100000]);
    // A column left unchosen says which.
    let none = imports::Mapping { date: -1, ..fixed };
    let read = read_file(csv, Some(none), false).unwrap();
    assert!(read.rows.is_empty());
    assert_eq!(read.missing.as_deref(), Some("choose the date column"));
}

#[test]
fn only_pictures_and_pdfs_are_kept() {
    assert_eq!(sniff(b"\xFF\xD8\xFF\xE0rest"), Some("image/jpeg"));
    assert_eq!(sniff(b"%PDF-1.7\n"), Some("application/pdf"));
    assert_eq!(sniff(b"<svg onload=alert(1)>"), None);
    assert_eq!(sniff(b"<html>"), None);
}

#[test]
fn every_wallet_call_is_a_members_own() {
    for call in CALLS {
        assert!(is_wallet(call) && crate::member_may_call(call), "{call}");
    }
    assert!(!is_wallet("/walletx") && !crate::member_may_call("/walletx"));
}

// ---------------------------------------------------------------------------------------
// Through the box's router
// ---------------------------------------------------------------------------------------

/// A box as main() makes it, in a scratch folder.
pub(crate) fn test_box(root: &Path) -> Shared {
    let meta = root.join(crate::META_DIR);
    std::fs::create_dir_all(meta.join("trash")).unwrap();
    for dir in [crate::PEOPLE_DIR, crate::SHARED_DIR, crate::SPACES_DIR] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    let root = root.canonicalize().unwrap();
    let meta = root.join(crate::META_DIR);
    let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let rules = Arc::new(crate::rules::Rules::open(None, &root));
    let transfers = crate::transfers::Transfers::open(meta.join("security")).unwrap();
    Arc::new(AppState {
        root: root.clone(),
        files: crate::storage::Files::open(meta.join(crate::storage::STATE_FILE), None).unwrap(),
        rules,
        jobs: crate::jobs::Jobs::default(),
        token: RwLock::new("t".repeat(64)),
        security: crate::security::Security::new(meta.join("security")).unwrap(),
        access: Arc::new(crate::access::Access::open(meta.join("security").join("access")).unwrap()),
        global: Arc::new(crate::global::Global::open(meta.join("security")).unwrap()),
        downloader: crate::downloads::Downloads::open(meta.join("downloads"), Arc::new(crate::global::Global::open(meta.join("security")).unwrap()), transfers.clone(), None),
        torrents: crate::torrents::Torrents::open(meta.join("torrents"), Arc::new(crate::global::Global::open(meta.join("security")).unwrap())),
        transfers,
        addons: Arc::new(crate::addons::Addons::new(Arc::new(crate::global::Global::open(meta.join("security")).unwrap()))),
        host_updates: Arc::new(crate::host_updates::HostUpdates::new(Arc::new(crate::global::Global::open(meta.join("security")).unwrap()))),
        sessions: crate::sessions::Sessions::open(meta.join("sessions.json")),
        people: people::People::open(meta.join("people.json")),
        spaces: crate::spaces::Spaces::open(meta.join("spaces.json")).unwrap(),
        master: crate::master::Master::default(),
        lock: Arc::new(crate::lock::Lock::open(&root, None, &meta)),
        fscrypt: crate::fscrypt::Keeper::off(),
        layout: None,
        home_root: None,
        downloads: crate::download::Downloads::default(),
        changes: crate::changes::Changes::open(meta.join("changes")),
        stars: crate::stars::Stars::open(meta.join("stars.json"), BTreeSet::new(), people::OWNER).unwrap(),
        notices: crate::notices::Notices::open(meta.join(crate::notices::FILE)),
        docked_tasks: crate::docked::tasks::Store::new(meta.join("docked-tasks.json")),
        docked_used: crate::docked::used::Used::new(meta.join("docked-used.json")),
        clones: RwLock::new(None),
        arcade: RwLock::new(None),
        network: crate::network::Network::new(),
        system: crate::system::System::new(),
        saves: crate::saves::Saves::new(meta.join("saves")),
        here: crate::arcade_here::Here::new(meta.join("arcade")),
        stream: crate::arcade_stream::Stream::open(),
        game_notes: crate::wiki::Shelf::open(meta.join("arcade").join("about.json")),
        host: None,
        drives: crate::drives::Drives::open(meta.join("drives.json"), &root),
        theater: crate::theater::Theater::open(meta.join("theater")),
        contacts: crate::contacts::Contacts::open(meta.join("contacts")),
        calendar: crate::calendar::Calendar::open(meta.join("calendar")),
        comms: crate::comms::Comms::open(meta.join("comms")),
        links: crate::links::Links::open(meta.join("links")),
        bucket: crate::bucket::Bucket::open(&meta),
        presence: crate::presence::Presence::open(meta.join("presence")),
        steam: Arc::new(crate::steam::SteamCache::open(meta.join("steam"))),
        sites: Arc::new(crate::sites::Sites::open(meta.join("sites.json"), &root, addr)),
        watch: Arc::new(crate::watch::Watch::open(meta.join("watch"))),
        dns: Mutex::new(None),
        ai: crate::ai::Ai::new(addr, &meta),
        phoenix: crate::phoenix::Phoenix::new(&meta),
        deployments: Arc::new(crate::deployments::Deployments::open(meta.join("deployments"))),
        policy: crate::content_policy(addr),
        relays: Arc::new(crate::relay::Relays::new(meta.join("no-console.sock"), meta.join("no-screen.sock"), meta.join("no-torrents.sock"))),
        listen: addr.to_string(),
        loopback: true,
        names: Vec::new(),
        settings: Mutex::new(()),
        places: None,
        missing_place: None,
        stop: tokio::sync::Notify::new(),
        door: None,
        grants: crate::grants::Store::open(meta.join("grants.json")),
        setup: crate::setup::Setup::default(),
        web_dir: None,
        parts: crate::parts::Parts::default(),
        backups: crate::backups::Backups::open(meta.join("security")).unwrap(),
    })
}

pub(crate) struct Answer {
    pub(crate) status: StatusCode,
    pub(crate) cache: String,
    pub(crate) body: Value,
    pub(crate) text: String,
}

pub(crate) async fn call(st: &Shared, method: &str, path: &str, bearer: &str, body: Option<Value>) -> Answer {
    let mut req = Request::builder().method(method).uri(format!("/api/v1{path}")).header(header::HOST, "127.0.0.1");
    if !bearer.is_empty() {
        req = req.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
    }
    let req = match body {
        Some(b) => req.header(header::CONTENT_TYPE, "application/json").body(Body::from(b.to_string())).unwrap(),
        None => req.body(Body::empty()).unwrap(),
    };
    let res = crate::router(st.clone(), None).oneshot(req).await.unwrap();
    let status = res.status();
    let cache = res.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
    let text = String::from_utf8_lossy(&bytes).to_string();
    Answer { status, cache, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null), text }
}

pub(crate) async fn sign_in(st: &Shared, name: &str, password: &str) -> String {
    let a = call(st, "POST", "/session/signin", "", Some(json!({ "name": name, "password": password, "device": "test" }))).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.text);
    a.body["session"].as_str().unwrap().to_string()
}

/// Every file under `dir`, read as bytes.
fn all_files(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            all_files(&path, out);
        } else if let Ok(bytes) = std::fs::read(&path) {
            out.push((path, bytes));
        }
    }
}

fn holds(bytes: &[u8], needle: &str) -> bool {
    bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wallet_opens_for_its_person_alone_and_nothing_of_it_reaches_a_record() {
    let root = scratch();
    let st = test_box(&root);
    // The owner (an admin) and Mom (a member), each with a password of their own; a kid still
    // on the first password an admin gave.
    st.people.set_password(people::OWNER, "", "owner-password-1").unwrap();
    st.people.add("Mom", "first-password-1", people::MEMBER).unwrap();
    st.people.set_password("mom", "first-password-1", "mom-password-1").unwrap();
    st.people.add("Kid", "first-password-2", people::MEMBER).unwrap();
    let owner = sign_in(&st, "owner", "owner-password-1").await;
    let mom = sign_in(&st, "mom", "mom-password-1").await;
    let kid = sign_in(&st, "kid", "first-password-2").await;
    let token = "t".repeat(64);

    // The box token holds no person's key: refused, and the app is told why.
    let refused = call(&st, "GET", "/wallet/items", &token, None).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert!(refused.body["error"].as_str().unwrap().starts_with("wallet locked:"), "{}", refused.text);
    let refused = call(&st, "POST", "/wallet/item/save", &token, Some(json!({ "kind": "note", "label": "x", "text": "y" }))).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    // Nor a person whose space is not set up yet.
    let refused = call(&st, "GET", "/wallet", &kid, None).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert!(refused.text.contains("not set up"));
    // Nobody signed in at all.
    assert_eq!(call(&st, "GET", "/wallet", "", None).await.status, StatusCode::UNAUTHORIZED);

    // Mom fills her wallet.
    let saved = call(&st, "POST", "/wallet/item/save", &mom, Some(json!({ "kind": "card", "label": LABEL, "number": CARD, "cvc": CVC, "expiry": "04/29", "notes": NOTE }))).await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);
    assert_eq!(saved.cache, "no-store");
    let card_id = saved.body["id"].as_str().unwrap().to_string();
    assert_eq!(saved.body["last4"], "1111");
    let login = call(&st, "POST", "/wallet/item/save", &mom, Some(json!({ "kind": "login", "label": "Example Mail", "site": "mail.example", "username": "mom@example.com", "password": PASSWORD }))).await;
    let login_id = login.body["id"].as_str().unwrap().to_string();
    let coupon = call(&st, "POST", "/wallet/coupon/save", &mom, Some(json!({ "store": "Example Grocer", "offer": "$5 off", "code": COUPON, "expires": "2099-01-01" }))).await;
    assert_eq!(coupon.status, StatusCode::OK, "{}", coupon.text);
    let coupon_id = coupon.body["id"].as_str().unwrap().to_string();
    let account = call(&st, "POST", "/wallet/account/save", &mom, Some(json!({ "name": "Example Bank checking", "kind": "checking", "institution": "Example Bank", "last4": "0000" }))).await;
    let account_id = account.body["id"].as_str().unwrap().to_string();
    let imported = call(&st, "POST", "/wallet/import", &mom, Some(json!({ "account": account_id, "text": "Date,Description,Amount\n03/01/2026,PLANTED PAYEE,-4.50\n" }))).await;
    assert_eq!(imported.body["added"], 1, "{}", imported.text);
    let again = call(&st, "POST", "/wallet/import", &mom, Some(json!({ "account": account_id, "text": "Date,Description,Amount\n03/01/2026,PLANTED PAYEE,-4.50\n" }))).await;
    assert_eq!((again.body["added"].as_u64(), again.body["skipped"].as_u64()), (Some(0), Some(1)));

    // Her list carries hints, not secrets; a secret comes one at a time, on purpose.
    let list = call(&st, "GET", "/wallet/items", &mom, None).await;
    assert_eq!(list.status, StatusCode::OK);
    assert_eq!(list.cache, "no-store");
    assert_eq!(list.body.as_array().unwrap().len(), 2);
    for secret in [CARD, CVC_JSON, PASSWORD, NOTE, "mom@example.com"] {
        assert!(!list.text.contains(secret), "{secret} in the list");
    }
    let coupons = call(&st, "GET", "/wallet/coupons", &mom, None).await;
    assert!(!coupons.text.contains(COUPON) && coupons.body["active"][0]["hasCode"] == true);
    let shown = call(&st, "POST", "/wallet/reveal", &mom, Some(json!({ "id": card_id, "field": "number" }))).await;
    assert_eq!(shown.body["value"], CARD);
    assert_eq!(shown.cache, "no-store");
    let shown = call(&st, "POST", "/wallet/reveal", &mom, Some(json!({ "id": login_id, "field": "password" }))).await;
    assert_eq!(shown.body["value"], PASSWORD);
    assert_eq!(call(&st, "POST", "/wallet/reveal", &mom, Some(json!({ "id": coupon_id, "field": "code" }))).await.body["value"], COUPON);
    assert_eq!(call(&st, "POST", "/wallet/reveal", &mom, Some(json!({ "id": card_id, "field": "password" }))).await.status, StatusCode::BAD_REQUEST);

    // The admin, signed in with her own password, has her own (empty) wallet and no way into Mom's.
    let theirs = call(&st, "GET", "/wallet/items", &owner, None).await;
    assert_eq!(theirs.status, StatusCode::OK);
    assert_eq!(theirs.body, json!([]));
    let poke = call(&st, "POST", "/wallet/reveal", &owner, Some(json!({ "id": card_id, "field": "number" }))).await;
    assert_eq!(poke.status, StatusCode::NOT_FOUND);
    assert!(!poke.text.contains(CARD));
    assert_eq!(call(&st, "GET", &format!("/wallet/item?id={card_id}"), &owner, None).await.status, StatusCode::NOT_FOUND);
    // A query naming someone else changes nothing: no wallet call takes a person.
    assert_eq!(call(&st, "GET", "/wallet/items?person=mom", &owner, None).await.body, json!([]));
    // And the owner's key does not open Mom's file on disk.
    let mom_dir = dir_of(&st.root, "mom").unwrap();
    let owner_key = st.people.sign_in("owner", "owner-password-1").map(|(_, k)| k.unwrap()).ok().unwrap();
    assert_eq!(load(&mom_dir, &owner_key).unwrap_err().0, StatusCode::CONFLICT);

    // Mom deletes the login; the record says that a wallet item was deleted, nothing more.
    assert_eq!(call(&st, "POST", "/wallet/item/delete", &mom, Some(json!({ "id": login_id }))).await.status, StatusCode::NO_CONTENT);

    // Nothing planted reached the activity record, the access log, or any file in plain text.
    st.access.flush();
    let mut files = Vec::new();
    all_files(&st.root, &mut files);
    let record = std::fs::read_to_string(st.root.join(crate::META_DIR).join("security").join("activity.log")).unwrap();
    assert!(record.contains("wallet.item.save") && record.contains("wallet.reveal") && record.contains("wallet.item.delete"), "{record}");
    let access: Vec<&(PathBuf, Vec<u8>)> = files.iter().filter(|(p, _)| p.components().any(|c| c.as_os_str() == "access")).collect();
    assert!(access.iter().any(|(_, b)| holds(b, "/wallet/reveal")), "the access log saw the calls");
    for (path, bytes) in &files {
        for planted in [CARD, CVC_JSON, PASSWORD, LABEL, NOTE, COUPON, "PLANTED PAYEE", "mom@example.com", "Example Grocer"] {
            assert!(!holds(bytes, planted), "{planted} is in {} as plain text", path.display());
        }
    }
    // The ids in queries are not kept either: only the names of the fields.
    assert!(!access.iter().any(|(_, b)| holds(b, &card_id)), "an item's id is in the access log");
    assert!(!record.contains(&card_id), "an item's id is in the activity record");
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn receipts_link_to_the_matching_transaction_and_keep_their_picture_sealed() {
    let root = scratch();
    let st = test_box(&root);
    st.people.set_password(people::OWNER, "", "owner-password-1").unwrap();
    let me = sign_in(&st, "owner", "owner-password-1").await;
    let account = call(&st, "POST", "/wallet/account/save", &me, Some(json!({ "name": "Example Card", "kind": "credit" }))).await.body["id"].as_str().unwrap().to_string();
    let csv = "Date,Description,Amount\n2026-05-02,Hardware Depot,-23.45\n";
    call(&st, "POST", "/wallet/import", &me, Some(json!({ "account": account, "text": csv, "mapping": { "headerRow": 0, "date": 0, "description": 1, "amount": 2, "debit": -1, "credit": -1, "memo": -1, "dayFirst": false, "negate": false } }))).await;
    let receipt = call(&st, "POST", "/wallet/receipt/save", &me, Some(json!({ "store": "Hardware Depot", "date": "2026-05-02", "total": 2345, "paidWith": account, "returnBy": "2099-06-01" }))).await;
    assert_eq!(receipt.status, StatusCode::OK, "{}", receipt.text);
    let id = receipt.body["id"].as_str().unwrap().to_string();
    let txn = receipt.body["suggest"]["id"].as_str().expect("the matching transaction is suggested").to_string();
    assert_eq!(receipt.body["paidWithLabel"], "Example Card");
    let linked = call(&st, "POST", "/wallet/receipt/link", &me, Some(json!({ "id": id, "txn": txn }))).await;
    assert_eq!((linked.body["txn"].as_str(), &linked.body["suggest"]), (Some(txn.as_str()), &Value::Null));
    let list = call(&st, "GET", "/wallet/receipts", &me, None).await;
    assert_eq!(list.body["returnable"], json!([id]));
    assert_eq!(list.body["months"][0], json!({ "month": "2026-05", "total": 2345, "count": 1 }));

    // A picture goes in sealed and comes back as it was; a page that is not a picture does not go in.
    let picture = [b"\x89PNG\r\n\x1a\n".as_slice(), b"PLANTED-PIXELS"].concat();
    let put = Request::builder().method("PUT").uri(format!("/api/v1/wallet/file?for={id}")).header(header::HOST, "127.0.0.1").header(header::AUTHORIZATION, format!("Bearer {me}")).body(Body::from(picture.clone())).unwrap();
    let res = crate::router(st.clone(), None).oneshot(put).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let got = Request::builder().uri(format!("/api/v1/wallet/file?for={id}")).header(header::HOST, "127.0.0.1").header(header::AUTHORIZATION, format!("Bearer {me}")).body(Body::empty()).unwrap();
    let res = crate::router(st.clone(), None).oneshot(got).await.unwrap();
    assert_eq!((res.headers()[header::CONTENT_TYPE].to_str().unwrap(), res.headers()[header::CACHE_CONTROL].to_str().unwrap()), ("image/png", "no-store"));
    assert_eq!(axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec(), picture);
    let html = Request::builder().method("PUT").uri(format!("/api/v1/wallet/file?for={id}")).header(header::HOST, "127.0.0.1").header(header::AUTHORIZATION, format!("Bearer {me}")).body(Body::from("<html><script>")).unwrap();
    assert_eq!(crate::router(st.clone(), None).oneshot(html).await.unwrap().status(), StatusCode::BAD_REQUEST);
    let mut files = Vec::new();
    all_files(&st.root, &mut files);
    assert!(!files.iter().any(|(_, b)| holds(b, "PLANTED-PIXELS")));
    // Deleting the receipt takes its picture with it.
    call(&st, "POST", "/wallet/receipt/delete", &me, Some(json!({ "id": id }))).await;
    assert_eq!(std::fs::read_dir(dir_of(&st.root, "owner").unwrap().join(FILES_DIR)).unwrap().count(), 0);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_gives_its_one_time_code_and_its_secret_stays_sealed() {
    const SECRET: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
    let root = scratch();
    let st = test_box(&root);
    st.people.set_password(people::OWNER, "", "owner-password-1").unwrap();
    let me = sign_in(&st, "owner", "owner-password-1").await;
    // Something that is not a secret is refused when saved.
    let bad = call(&st, "POST", "/wallet/item/save", &me, Some(json!({ "kind": "login", "label": "Example Bank", "totp": "hunter2!" }))).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    let login = call(&st, "POST", "/wallet/item/save", &me, Some(json!({ "kind": "login", "label": "Example Bank", "totp": format!("otpauth://totp/Example:me?secret={SECRET}&issuer=Example") }))).await;
    assert_eq!(login.status, StatusCode::OK, "{}", login.text);
    assert_eq!(login.body["has"]["totp"], true);
    let id = login.body["id"].as_str().unwrap().to_string();

    // The code is what any authenticator app shows now.
    let got = call(&st, "POST", "/wallet/code", &me, Some(json!({ "id": id }))).await;
    assert_eq!(got.status, StatusCode::OK, "{}", got.text);
    assert_eq!(got.cache, "no-store");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let secret = crate::totp::parse(SECRET).unwrap();
    let code = got.body["code"].as_str().unwrap();
    // The 30-second step may turn between the call and this line: either side is right.
    assert!([crate::totp::code(&secret, now).0, crate::totp::code(&secret, now - 1).0].contains(&code.to_string()), "{code}");
    assert_eq!(code.len(), 6);
    let left = got.body["secondsLeft"].as_u64().unwrap();
    assert!((1..=30).contains(&left));
    assert!(!got.text.contains(SECRET));

    // The secret itself comes out only when asked for on purpose, and is never on disk as text.
    assert!(call(&st, "POST", "/wallet/reveal", &me, Some(json!({ "id": id, "field": "totp" }))).await.body["value"].as_str().unwrap().contains(SECRET));
    let mut files = Vec::new();
    all_files(&st.root, &mut files);
    assert!(!files.iter().any(|(_, b)| holds(b, SECRET)), "the secret is on disk as plain text");

    // A login with no secret, and removing one.
    let plain = call(&st, "POST", "/wallet/item/save", &me, Some(json!({ "kind": "login", "label": "Example Shop" }))).await.body["id"].as_str().unwrap().to_string();
    assert_eq!(call(&st, "POST", "/wallet/code", &me, Some(json!({ "id": plain }))).await.status, StatusCode::NOT_FOUND);
    call(&st, "POST", "/wallet/item/save", &me, Some(json!({ "id": id, "kind": "login", "label": "Example Bank", "totp": "" }))).await;
    assert_eq!(call(&st, "POST", "/wallet/code", &me, Some(json!({ "id": id }))).await.status, StatusCode::NOT_FOUND);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn holdings_add_up_and_the_balance_follows_them() {
    let root = scratch();
    let st = test_box(&root);
    st.people.set_password(people::OWNER, "", "owner-password-1").unwrap();
    let me = sign_in(&st, "owner", "owner-password-1").await;
    let brk = call(&st, "POST", "/wallet/account/save", &me, Some(json!({ "name": "Example Brokerage", "kind": "brokerage" }))).await.body["id"].as_str().unwrap().to_string();
    let chk = call(&st, "POST", "/wallet/account/save", &me, Some(json!({ "name": "Example checking", "kind": "checking" }))).await.body["id"].as_str().unwrap().to_string();

    // A checking account holds no shares; nonsense is refused.
    let refused = call(&st, "POST", "/wallet/holding/save", &me, Some(json!({ "account": chk, "symbol": "VTI", "shares": 1, "price": 100 }))).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    for bad in [json!({ "symbol": "", "name": "", "shares": 1, "price": 1 }), json!({ "symbol": "V T I", "shares": 1, "price": 1 }), json!({ "symbol": "VTI", "shares": 0, "price": 1 }), json!({ "symbol": "VTI", "shares": -2, "price": 1 }), json!({ "symbol": "VTI", "shares": 1, "price": -1 }), json!({ "symbol": "VTI", "shares": 1, "price": 1, "priceDate": "2999-01-01" })] {
        let mut b = bad.clone();
        b["account"] = json!(brk);
        assert_eq!(call(&st, "POST", "/wallet/holding/save", &me, Some(b)).await.status, StatusCode::BAD_REQUEST, "{bad}");
    }

    // Two holdings: the account's value and today's balance are their total.
    let one = call(&st, "POST", "/wallet/holding/save", &me, Some(json!({ "account": brk, "symbol": "vti", "name": "Total market fund", "shares": 10.1234567, "price": 25000, "cost": 200000 }))).await;
    assert_eq!(one.status, StatusCode::OK, "{}", one.text);
    let two = call(&st, "POST", "/wallet/holding/save", &me, Some(json!({ "account": brk, "name": "Cash", "shares": 1, "price": 5000 }))).await.body;
    assert_eq!(two["holdings"][0]["symbol"], "VTI");
    assert_eq!(two["holdings"][0]["shares"], 10.123457);
    assert_eq!(two["holdingsValue"], 253086 + 5000);
    assert_eq!((two["holdingsCost"].as_i64(), two["holdingsGain"].as_i64()), (Some(200000), Some(53086)));
    assert_eq!((two["balance"].as_i64(), two["holds"].as_bool()), (Some(258086), Some(true)));
    let money = call(&st, "GET", "/wallet/money", &me, None).await.body;
    assert_eq!(money["netWorth"]["net"], 258086);
    // Changing one writes over today's balance rather than adding another.
    let vti = two["holdings"][0]["id"].as_str().unwrap().to_string();
    call(&st, "POST", "/wallet/holding/save", &me, Some(json!({ "id": vti, "symbol": "VTI", "shares": 10, "price": 26000, "cost": 200000 }))).await;
    let list = call(&st, "GET", &format!("/wallet/balances?account={brk}"), &me, None).await.body;
    assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
    assert_eq!((list[0]["amount"].as_i64(), list[0]["source"].as_str()), (Some(265000), Some("holdings")));

    // While it holds shares it stays an account that can.
    assert_eq!(call(&st, "POST", "/wallet/account/save", &me, Some(json!({ "id": brk, "name": "Example Brokerage", "kind": "checking" }))).await.status, StatusCode::BAD_REQUEST);
    // Removing one leaves the other's worth as the balance.
    let left = call(&st, "POST", "/wallet/holding/delete", &me, Some(json!({ "id": vti }))).await.body;
    assert_eq!((left["holdingsValue"].as_i64(), left["balance"].as_i64()), (Some(5000), Some(5000)));
    // The ticker is sealed with the rest of the wallet.
    let mut files = Vec::new();
    all_files(&st.root, &mut files);
    assert!(!files.iter().any(|(_, b)| holds(b, "Total market fund")));
    // Deleting the account takes its holdings with it.
    call(&st, "POST", "/wallet/account/delete", &me, Some(json!({ "id": brk }))).await;
    let cash = left["holdings"][0]["id"].as_str().unwrap();
    assert_eq!(call(&st, "POST", "/wallet/holding/delete", &me, Some(json!({ "id": cash }))).await.status, StatusCode::NOT_FOUND);
    std::fs::remove_dir_all(root).unwrap();
}
