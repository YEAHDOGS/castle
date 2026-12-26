//! Signed releases (notes/self-host.md, "Updates" and "Signed releases").
//!
//! A hosting machine installs a server build only when (1) the owner promoted it (a full GitHub
//! release, not a pre-release) and (2) its SHA256SUMS carries a valid Ed25519 signature from the
//! Castle releases key, checked here, on the machine, before anything is put in place. The
//! public key is `release-key.pub`, built into castled (and the desktop app); the private key
//! lives only in GitHub Actions (`CASTLE_RELEASE_KEY`). So castle.dogs.red, which only relays,
//! can never hand a castle a build of its own: it has no way to sign one.
//!
//! - Each signed SHA256SUMS names its own release on a line `tag: <kind>-<N>`
//!   (scripts/sign-release.sh), and a build is installed only under that tag: an old signed build
//!   published again under a newer tag is refused (no rollback to a build with known holes).
//! - `castled verify-release SHA256SUMS SHA256SUMS.sig TAG`: the Linux nightly updater
//!   (scripts/install-castle.sh) asks the castled it already trusts. 0 = signed for TAG, 1 = not,
//!   2 = this build has no key.
//! - `GET /api/v1/updates`: what the box knows (built-in `check` every 6 hours): its own build,
//!   the newest promoted one, whether it is signed, its notes ("what changed"), and whether
//!   updates install by themselves (Castle setup's "Updates").
//! - The Windows service (winservice.rs) installs from the same `newest_promoted` + `verify`.
//! - `POST /api/v1/updates/install`: on a box with the update window's "now" unit
//!   (os/tools/castle/box/castle-update-now.path) an admin asks for the newest promoted build at
//!   once. castled only leaves an empty file for the unit to see; root's own script
//!   (`castle-update --castle`) finds the build, has the castled already installed check its
//!   signature, installs it and puts the old one back if the new one does not answer. Nothing
//!   the app or castled says chooses what is installed.
//! - A build that was installed and turned out bad is left by hand (`castled service rollback`,
//!   winservice.rs). It is then one of the service's `refused` builds: never installed again and
//!   never shown as ready here. `/updates` says which builds those are and whether a build is
//!   saved to go back to.

use std::sync::Mutex;
use std::time::Duration;

use axum::{Extension, Json, extract::State};
use ring::signature::{ED25519, UnparsedPublicKey};

use crate::{ApiResult, Shared};

const KEY_FILE: &str = include_str!("release-key.pub");
/// Who signs: shown on the box next to a ready update.
pub const SIGNER: &str = "Castle releases";
pub const REPO: &str = "YEAHDOGS/castle";
pub const SUMS: &str = "SHA256SUMS";
pub const SIG: &str = "SHA256SUMS.sig";
const RELEASES_API: &str = "https://api.github.com/repos/YEAHDOGS/castle/releases?per_page=50";
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);
const FIRST_CHECK: Duration = Duration::from_secs(120);
const NOTES_MAX: usize = 4000;
/// The unit that watches for `NOW_REQUEST` (os/tools/castle/box/castle-update-now.path): there
/// only on a box whose update window can be asked to install Castle at once.
const NOW_UNIT: &str = "/etc/systemd/system/castle-update-now.path";
/// The empty file that asks. The unit and castle-update name this very path, so it is fixed
/// here too and does not follow CASTLE_STATE_DIR (a test keeps the three the same).
const NOW_REQUEST: &str = "/var/lib/castle/state/update-now";
/// How soon Castle asks again at most. The unit that answers gives up when asked too often
/// (castle-update-now.service, StartLimitBurst), and would then stop watching.
const NOW_AGAIN: Duration = Duration::from_secs(60);
/// The last thing the update window did, as castle-update's `result` writes it.
const WINDOW_RESULT: &str = "/var/lib/castle-update/last-result";
const RESULT_TEXT_MAX: usize = 300;

/// The kind of server build this is: `box-N` on Linux, `windows-N` on Windows.
pub const KIND: &str = if cfg!(windows) { "windows" } else { "box" };

/// The N of the box-N or windows-N this castled was built as (the GitHub run number), or 0 for
/// a build made by hand.
pub fn built() -> u64 {
    option_env!("GITHUB_RUN_NUMBER").and_then(|n| n.trim().parse().ok()).unwrap_or(0)
}

/// The release key built into this castled, if the owner has made one.
pub fn release_key() -> Option<[u8; 32]> {
    parse_key(KEY_FILE)
}

/// 64 hex characters on a line of their own; lines starting with # are notes.
pub fn parse_key(text: &str) -> Option<[u8; 32]> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#'))?;
    hex(line)?.try_into().ok()
}

pub fn hex(text: &str) -> Option<Vec<u8>> {
    let t = text.trim();
    if t.len() % 2 != 0 || !t.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..t.len()).step_by(2).map(|i| u8::from_str_radix(&t[i..i + 2], 16).ok()).collect()
}

/// A detached signature as `openssl pkeyutl -sign -rawin` writes it (64 bytes), or as 128 hex
/// characters.
pub fn signature_bytes(raw: &[u8]) -> Option<[u8; 64]> {
    if raw.len() == 64 {
        return raw.try_into().ok();
    }
    hex(std::str::from_utf8(raw).ok()?)?.try_into().ok()
}

pub fn verify_with(key: &[u8; 32], message: &[u8], signature: &[u8]) -> bool {
    let Some(sig) = signature_bytes(signature) else { return false };
    UnparsedPublicKey::new(&ED25519, key).verify(message, &sig).is_ok()
}

/// The release a SHA256SUMS says it is: its `tag: <kind>-<N>` line (sign-release.sh).
pub fn sums_tag(sums: &str) -> Option<&str> {
    let mut found = sums.lines().filter_map(|line| line.trim().strip_prefix("tag:")).map(str::trim);
    let tag = found.next()?;
    // Exactly one: two would let a list stand for either release.
    found.next().is_none().then_some(tag).filter(|t| !t.is_empty())
}

/// Signed by `key`, and the list of the release `tag` itself.
pub fn check_for(key: &[u8; 32], message: &[u8], signature: &[u8], tag: &str) -> Result<(), String> {
    if !verify_with(key, message, signature) {
        return Err(format!("not signed by {SIGNER}"));
    }
    match sums_tag(&String::from_utf8_lossy(message)) {
        Some(said) if said == tag => Ok(()),
        Some(said) => Err(format!("its signed list is for {said}, not {tag}")),
        None => Err("its signed list names no release".into()),
    }
}

/// Whether `message` (a SHA256SUMS) is signed by the Castle releases key built in here, for the
/// release `tag`.
pub fn verify_for(message: &[u8], signature: &[u8], tag: &str) -> Result<(), String> {
    let key = release_key().ok_or("this build has no release key, so it installs no updates")?;
    check_for(&key, message, signature, tag)
}

/// The SHA-256 a SHA256SUMS gives `file` (`<hash>  <file>` or `<hash> *<file>`).
pub fn sums_entry(sums: &str, file: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, name) = line.trim().split_once(char::is_whitespace)?;
        let name = name.trim_start().trim_start_matches('*');
        (name == file && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then(|| hash.to_ascii_lowercase())
    })
}

/// A promoted release of one kind, and where its files are.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Promoted {
    pub tag: String,
    pub n: u64,
    pub notes: String,
    pub page: String,
    /// (name, url, size) of SHA256SUMS, SHA256SUMS.sig and every file asked for.
    #[serde(skip)]
    pub files: Vec<(String, String, u64)>,
}

impl Promoted {
    pub fn url(&self, name: &str) -> Option<&str> {
        self.files.iter().find(|(n, _, _)| n == name).map(|(_, u, _)| u.as_str())
    }
}

/// The newest release of `kind` (`box`, `windows`) the owner promoted (not a draft, not a
/// pre-release), newer than `after`, not in `skip`, that has SHA256SUMS, its signature and every
/// file in `needs`, each at this repo's own download address.
pub fn newest_promoted(releases: &serde_json::Value, kind: &str, after: u64, skip: &[u64], needs: &[&str]) -> Option<Promoted> {
    let prefix = format!("{kind}-");
    let mut best: Option<Promoted> = None;
    for r in releases.as_array()? {
        if r.get("draft").and_then(|v| v.as_bool()) != Some(false) || r.get("prerelease").and_then(|v| v.as_bool()) != Some(false) {
            continue;
        }
        let Some(tag) = r.get("tag_name").and_then(|v| v.as_str()) else { continue };
        let Some(n) = tag.strip_prefix(&prefix).filter(|n| !n.is_empty() && n.len() <= 9 && n.bytes().all(|b| b.is_ascii_digit())).and_then(|n| n.parse::<u64>().ok()) else { continue };
        if n <= after || skip.contains(&n) || best.as_ref().is_some_and(|b| b.n >= n) {
            continue;
        }
        let assets = r.get("assets").and_then(|a| a.as_array()).cloned().unwrap_or_default();
        let mut files = Vec::new();
        for name in [SUMS, SIG].iter().chain(needs.iter()) {
            let want = format!("https://github.com/{REPO}/releases/download/{tag}/{name}");
            let found = assets.iter().find(|a| {
                a.get("name").and_then(|v| v.as_str()) == Some(name)
                    && a.get("browser_download_url").and_then(|v| v.as_str()) == Some(want.as_str())
                    && a.get("state").and_then(|v| v.as_str()).unwrap_or("uploaded") == "uploaded"
            });
            let Some(asset) = found else { break };
            files.push((name.to_string(), want, asset.get("size").and_then(|v| v.as_u64()).unwrap_or(0)));
        }
        if files.len() != 2 + needs.len() {
            continue;
        }
        let notes: String = r.get("body").and_then(|v| v.as_str()).unwrap_or("").chars().take(NOTES_MAX).collect();
        best = Some(Promoted { tag: tag.to_string(), n, notes, page: format!("https://github.com/{REPO}/releases/tag/{tag}"), files });
    }
    best
}

/// `castled verify-release <SHA256SUMS> <SHA256SUMS.sig> <tag>`.
pub fn verify_cli(mut args: impl Iterator<Item = String>) -> i32 {
    let (Some(sums), Some(sig), Some(tag)) = (args.next(), args.next(), args.next()) else {
        eprintln!("usage: castled verify-release SHA256SUMS SHA256SUMS.sig TAG");
        return 1;
    };
    let (Ok(message), Ok(signature)) = (std::fs::read(&sums), std::fs::read(&sig)) else {
        eprintln!("castled verify-release: cannot read {sums} or {sig}");
        return 1;
    };
    if release_key().is_none() {
        eprintln!("castled verify-release: this build has no release key");
        return 2;
    }
    match verify_for(&message, &signature, &tag) {
        Ok(()) => {
            println!("signed by {SIGNER} for {tag}");
            0
        }
        Err(why) => {
            eprintln!("castled verify-release: {why}");
            1
        }
    }
}

/// What `/updates` says; kept by `check`.
#[derive(Default, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Known {
    /// Seconds since 1970 of the last look, 0 before the first.
    checked: u64,
    ready: Option<Ready>,
    problem: Option<String>,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Ready {
    tag: String,
    signer: &'static str,
    notes: String,
    page: String,
}

static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
/// When an update was last asked for (`install`).
static ASKED: Mutex<Option<std::time::Instant>> = Mutex::new(None);

/// How this box puts a new build in place.
fn installs() -> &'static str {
    if std::env::var_os(crate::winservice::CHILD_ENV).is_some() {
        "service"
    } else if cfg!(target_os = "linux") && std::path::Path::new(NOW_UNIT).exists() {
        "window"
    } else if cfg!(target_os = "linux") && std::path::Path::new("/usr/local/sbin/castle-self-update").exists() {
        "nightly"
    } else {
        "hand"
    }
}

/// A line of castle-update's `last-result`: `2026-12-26 10:04<tab>ok<tab>Castle is box-412`.
/// `result` is ok, failed, rolled-back or offline.
pub fn window_result(line: &str) -> Option<serde_json::Value> {
    let mut parts = line.trim_end().splitn(3, '\t');
    let (at, result, text) = (parts.next()?, parts.next()?, parts.next()?);
    if at.is_empty() || result.is_empty() || !result.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') {
        return None;
    }
    Some(serde_json::json!({ "at": at, "result": result, "text": text.chars().take(RESULT_TEXT_MAX).collect::<String>() }))
}

/// A release's name: `windows-48`.
pub fn tag_of(kind: &str, n: u64) -> String {
    format!("{kind}-{n}")
}

/// What `/updates` says about going back a build, when the Windows service keeps one
/// (`saved`: winservice::saved_build). `to` is the build it would go back to, null when its
/// number was never written down; `command` is what an administrator runs on the box.
pub fn rollback_offer(saved: Option<Option<u64>>) -> Option<serde_json::Value> {
    let build = saved?;
    Some(serde_json::json!({
        "to": build.filter(|n| *n > 0).map(|n| tag_of("windows", n)),
        "command": "castled service rollback",
    }))
}

/// The service's folder when a Windows service runs this box, and what its service.json says.
fn service_here() -> Option<(std::path::PathBuf, Option<crate::winservice::ServiceConfig>)> {
    (installs() == "service").then(|| {
        let dir = crate::winservice::install_dir();
        let cfg = crate::winservice::read_config(&dir);
        (dir, cfg)
    })
}

/// The builds this box installed and left (they did not answer, or were rolled back from):
/// never installed again, so never shown as ready.
fn refused_here() -> Vec<u64> {
    service_here().and_then(|(_, cfg)| cfg).map(|cfg| cfg.refused).unwrap_or_default()
}

/// `GET /api/v1/updates` (admins).
pub async fn status(State(st): State<Shared>, Extension(who): Extension<crate::Who>) -> ApiResult<Json<serde_json::Value>> {
    crate::door::owner_only(&who)?;
    let known = KNOWN.lock().ok().and_then(|k| k.clone()).unwrap_or_default();
    let n = built();
    let (refused, rollback) = tokio::task::spawn_blocking(|| {
        let service = service_here();
        let rollback = rollback_offer(service.as_ref().and_then(|(dir, _)| crate::winservice::saved_build(dir)));
        (service.and_then(|(_, cfg)| cfg).map(|cfg| cfg.refused).unwrap_or_default(), rollback)
    })
    .await
    .unwrap_or_default();
    Ok(Json(serde_json::json!({
        "kind": KIND,
        "current": (n > 0).then(|| tag_of(KIND, n)),
        "key": release_key().is_some(),
        "auto": st.setup.updates,
        "installs": installs(),
        // What the update window last did, on a box that has one: { at, result, text }.
        "last": std::fs::read_to_string(WINDOW_RESULT).ok().and_then(|line| window_result(&line)),
        "checked": known.checked,
        "ready": known.ready,
        "problem": known.problem,
        // Builds this box installed and left, by number: never installed again.
        "refused": refused,
        // A build saved to go back to (`castled service rollback`), when the service keeps one.
        "rollback": rollback,
        // The Windows service's PATH folders others can change, which it does not use.
        "droppedPath": crate::service_paths::dropped_path(),
    })))
}

/// `POST /api/v1/updates/install` (admins): asks the box's update window for the newest promoted
/// build now. Answers at once; `/updates` says how it went (`last`, `current`).
pub async fn install(Extension(who): Extension<crate::Who>) -> ApiResult<Json<serde_json::Value>> {
    use axum::http::StatusCode;
    crate::door::owner_only(&who)?;
    if installs() != "window" {
        return Err(crate::ApiError(StatusCode::CONFLICT, "this box does not install updates when asked".into()));
    }
    let mut asked = ASKED.lock().unwrap_or_else(|dead| dead.into_inner());
    if asked.is_some_and(|at| at.elapsed() < NOW_AGAIN) || std::path::Path::new(NOW_REQUEST).exists() {
        return Err(crate::ApiError(StatusCode::CONFLICT, "an update was asked for a moment ago: give it a minute".into()));
    }
    std::fs::write(NOW_REQUEST, b"").map_err(|e| crate::ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("the update could not be asked for: {e}")))?;
    *asked = Some(std::time::Instant::now());
    Ok(Json(serde_json::json!({ "asked": true })))
}

/// Looks for a newer promoted, signed build now and then, for `/updates`. Installing is the
/// Windows service's or the Linux updater's job, never this one's.
pub async fn watch() {
    tokio::time::sleep(FIRST_CHECK).await;
    let client = reqwest::Client::builder().user_agent("castle-box").timeout(Duration::from_secs(60)).build().unwrap_or_default();
    loop {
        let known = look(&client).await;
        if let Ok(mut k) = KNOWN.lock() {
            *k = Some(known);
        }
        tokio::time::sleep(CHECK_EVERY).await;
    }
}

async fn look(client: &reqwest::Client) -> Known {
    let checked = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let fail = |why: String| Known { checked, ready: None, problem: Some(why) };
    let releases: serde_json::Value = match client.get(RELEASES_API).header("Accept", "application/vnd.github+json").send().await {
        Ok(r) if r.status().is_success() => r.json().await.unwrap_or_default(),
        _ => return fail("GitHub could not be reached".into()),
    };
    let needs: &[&str] = if cfg!(windows) { &[crate::winservice::RELEASE_FILE] } else { &["castled", "web.tgz"] };
    let refused = tokio::task::spawn_blocking(refused_here).await.unwrap_or_default();
    let Some(found) = newest_promoted(&releases, KIND, built(), &refused, needs) else { return Known { checked, ready: None, problem: None } };
    let get = |name: &str| {
        let url = found.url(name).unwrap_or_default().to_string();
        async move { client.get(url).send().await.ok().filter(|r| r.status().is_success())?.bytes().await.ok() }
    };
    let (Some(sums), Some(sig)) = (get(SUMS).await, get(SIG).await) else { return fail(format!("{} could not be fetched", found.tag)) };
    if let Err(why) = verify_for(&sums, &sig, &found.tag) {
        return fail(format!("{}: {why}. It will not be installed.", found.tag));
    }
    Known { checked, ready: Some(Ready { tag: found.tag, signer: SIGNER, notes: found.notes, page: found.page }), problem: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    fn pair() -> Ed25519KeyPair {
        Ed25519KeyPair::from_seed_unchecked(&[7u8; 32]).unwrap()
    }

    #[test]
    fn the_update_windows_last_result_is_read_as_when_what_and_why() {
        let read = window_result("2026-12-26 10:04\trolled-back\tCastle: box-412 did not answer; box-411 is back\n").unwrap();
        assert_eq!((read["at"].as_str(), read["result"].as_str()), (Some("2026-12-26 10:04"), Some("rolled-back")));
        assert_eq!(read["text"], "Castle: box-412 did not answer; box-411 is back");
        assert_eq!(window_result("2026-12-26 10:04\tok\tupdated\twith a tab").unwrap()["text"], "updated\twith a tab");
        assert!(window_result("").is_none());
        assert!(window_result("2026-12-26 10:04\tok").is_none());
        assert!(window_result("2026-12-26 10:04\t<b>\ttext").is_none());
        assert!(window_result("2026-12-26 10:04\t\ttext").is_none());
        let long = format!("2026-12-26 10:04\tfailed\t{}", "x".repeat(RESULT_TEXT_MAX * 2));
        assert_eq!(window_result(&long).unwrap()["text"].as_str().unwrap().len(), RESULT_TEXT_MAX);
    }

    /// The unit that watches for the request and castled must name the same file.
    #[test]
    fn the_now_unit_watches_the_file_castled_leaves() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../os/tools/castle/box");
        let Ok(unit) = std::fs::read_to_string(dir.join("castle-update-now.path")) else { return }; // a castled-only copy
        assert!(unit.lines().any(|l| l.trim() == format!("PathExists={NOW_REQUEST}")), "castle-update-now.path does not watch {NOW_REQUEST}");
        assert_eq!(NOW_UNIT, "/etc/systemd/system/castle-update-now.path");
        let script = std::fs::read_to_string(dir.join("castle-update")).unwrap();
        assert!(script.lines().any(|l| l.trim() == format!("REQUEST={NOW_REQUEST}")), "castle-update does not clear {NOW_REQUEST}");
    }

    #[test]
    fn only_the_release_key_signs_a_release() {
        let keys = pair();
        let public: [u8; 32] = keys.public_key().as_ref().try_into().unwrap();
        let sums = b"ab  castled\n";
        let sig = keys.sign(sums);
        assert!(verify_with(&public, sums, sig.as_ref()), "raw 64-byte signature");
        let hexed: String = sig.as_ref().iter().map(|b| format!("{b:02x}")).collect();
        assert!(verify_with(&public, sums, format!("{hexed}\n").as_bytes()), "hex signature");
        assert!(!verify_with(&public, b"ab  castled-evil\n", sig.as_ref()), "another file list");
        let other = Ed25519KeyPair::from_seed_unchecked(&[8u8; 32]).unwrap();
        assert!(!verify_with(&public, sums, other.sign(sums).as_ref()), "another key");
        assert!(!verify_with(&public, sums, b"short"));
    }

    /// A first install checks the release with the key written into install-castle.sh: always
    /// the one built in here (empty while release-key.pub is the placeholder).
    #[test]
    fn the_installer_carries_the_same_key() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/install-castle.sh");
        let Ok(script) = std::fs::read_to_string(&path) else { return }; // a castled-only copy
        let written = script.lines().find_map(|l| l.trim().strip_prefix("RELEASE_KEY=\"")?.strip_suffix('"')).expect("RELEASE_KEY in install-castle.sh");
        let built: String = release_key().map(|k| k.iter().map(|b| format!("{b:02x}")).collect()).unwrap_or_default();
        assert_eq!(written, built, "install-castle.sh's RELEASE_KEY is not castled/src/release-key.pub");
    }

    #[test]
    fn a_signed_list_is_only_good_for_its_own_release() {
        let keys = pair();
        let public: [u8; 32] = keys.public_key().as_ref().try_into().unwrap();
        let sums = "ab  castled\ntag: box-12\n";
        let sig = keys.sign(sums.as_bytes());
        assert_eq!(sums_tag(sums), Some("box-12"));
        check_for(&public, sums.as_bytes(), sig.as_ref(), "box-12").unwrap();
        // An old signed build published again under a newer tag: refused.
        assert!(check_for(&public, sums.as_bytes(), sig.as_ref(), "box-30").unwrap_err().contains("box-12"));
        // A list that names no release, or two.
        let bare = b"ab  castled\n";
        assert!(check_for(&public, bare, keys.sign(bare).as_ref(), "box-12").is_err());
        let two = b"ab  castled\ntag: box-12\ntag: box-30\n";
        assert!(check_for(&public, two, keys.sign(two).as_ref(), "box-30").is_err());
        // The tag line is no file.
        assert_eq!(sums_entry(sums, "tag:"), None);
        assert_eq!(sums_entry(sums, "castled"), None, "ab is no SHA-256");
    }

    /// What scripts/sign-release.sh made with openssl (a throwaway key, 2026-12-14): the CI's
    /// signatures are the ones ring checks.
    #[test]
    fn an_openssl_signature_from_the_release_script_verifies() {
        let key = parse_key("0a0939884e17b0ce8543b701452fe612f511d15505aa03effbe03ac729b993ac").unwrap();
        let sig = hex("364ae165c154625f046d03754ea68c247fd5aac5d1178a09484e822e9cd9a0dfa7cad62cd944cb01f3e01331fdac57d8c643e5fcb83629a90b0efedc5f173b07").unwrap();
        assert!(verify_with(&key, b"aa  castled\n", &sig));
        assert!(!verify_with(&key, b"aa  castled\r\n", &sig));
    }

    #[test]
    fn a_saved_build_is_offered_to_go_back_to() {
        assert_eq!(tag_of("windows", 48), "windows-48");
        assert_eq!(rollback_offer(None), None, "nothing saved: nothing offered");
        let known = rollback_offer(Some(Some(48))).unwrap();
        assert_eq!(known["to"], "windows-48");
        assert_eq!(known["command"], "castled service rollback");
        // Saved by a service from before the number was written down: offered, not named.
        assert!(rollback_offer(Some(None)).unwrap()["to"].is_null());
        assert!(rollback_offer(Some(Some(0))).unwrap()["to"].is_null());
    }

    /// A build that was rolled back from is refused: it is not the newest ready one any more.
    #[test]
    fn a_refused_build_is_never_ready_again() {
        let all = ["SHA256SUMS", "SHA256SUMS.sig", "castled-windows.exe"];
        let list = serde_json::json!([release("windows-48", false, &all), release("windows-50", false, &all), release("windows-51", false, &all)]);
        let needs = &["castled-windows.exe"];
        assert_eq!(newest_promoted(&list, "windows", 48, &[], needs).unwrap().tag, "windows-51");
        assert_eq!(newest_promoted(&list, "windows", 48, &[51], needs).unwrap().tag, "windows-50");
        assert!(newest_promoted(&list, "windows", 48, &[50, 51], needs).is_none(), "both left: nothing is ready");
    }

    #[test]
    fn the_key_file_is_hex_with_notes() {
        let hexkey = "11".repeat(32);
        assert_eq!(parse_key(&format!("# note\n\n{hexkey}\n")), Some([0x11; 32]));
        assert_eq!(parse_key("# only notes\n"), None);
        assert_eq!(parse_key("zz"), None);
        // The file in the repo is notes until the owner makes the key.
        let _ = release_key();
    }

    #[test]
    fn sums_lines_are_read() {
        let a = "a".repeat(64);
        let sums = format!("{a}  castled\n{}  web.tgz\n{} *castled-windows.exe\n", "b".repeat(64), "C".repeat(64));
        assert_eq!(sums_entry(&sums, "castled").as_deref(), Some(a.as_str()));
        assert_eq!(sums_entry(&sums, "castled-windows.exe"), Some("c".repeat(64)));
        assert_eq!(sums_entry(&sums, "castle"), None);
    }

    fn release(tag: &str, prerelease: bool, files: &[&str]) -> serde_json::Value {
        serde_json::json!({
            "tag_name": tag, "draft": false, "prerelease": prerelease, "body": format!("notes for {tag}"),
            "assets": files.iter().map(|f| serde_json::json!({ "name": f, "size": 10, "state": "uploaded", "browser_download_url": format!("https://github.com/{REPO}/releases/download/{tag}/{f}") })).collect::<Vec<_>>(),
        })
    }

    #[test]
    fn only_promoted_signed_builds_of_the_kind_are_picked() {
        let all = ["SHA256SUMS", "SHA256SUMS.sig", "castled", "web.tgz"];
        let list = serde_json::json!([
            release("box-9", false, &all),
            release("box-12", true, &all),
            release("box-11", false, &all),
            release("box-10", false, &["SHA256SUMS", "castled", "web.tgz"]),
            release("windows-40", false, &all),
            release("android-50", false, &all),
        ]);
        let found = newest_promoted(&list, "box", 0, &[], &["castled", "web.tgz"]).unwrap();
        assert_eq!(found.tag, "box-11", "box-12 is not promoted, box-10 has no signature");
        assert_eq!(found.notes, "notes for box-11");
        assert!(found.url(SIG).unwrap().ends_with("/box-11/SHA256SUMS.sig"));
        assert!(newest_promoted(&list, "box", 11, &[], &["castled"]).is_none(), "nothing newer");
        assert_eq!(newest_promoted(&list, "box", 0, &[11], &["castled"]).unwrap().tag, "box-9", "a refused build is skipped");
        let mut moved = release("box-13", false, &all);
        moved["assets"][2]["browser_download_url"] = "https://evil.example/castled".into();
        assert!(newest_promoted(&serde_json::json!([moved]), "box", 0, &[], &["castled"]).is_none(), "a file elsewhere");
    }
}
