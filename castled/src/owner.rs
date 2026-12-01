//! `castled owner-password`: the Owner's first password, set at the box.
//!
//! The Owner starts with no password, and until now only the box token could give them one.
//! The token is a file on the box, so an owner away from home with no token on their phone
//! had no way in at all. This command runs on the box itself (as root through
//! `castle-owner-password`, or as the castle account), reads the token from the vault and
//! asks the running box to set the password. When the box is not running it writes the
//! password into the vault itself. After that the Owner signs in by name and password from
//! any device that reaches the box.
//!
//! It opens no new door: whoever can run it can already read the token. It never replaces a
//! password that is set. Changing one takes the old one or the recovery key, as in the app.

use std::io::BufRead;
use std::net::SocketAddr;
use std::path::Path;

use crate::people::{People, OWNER};

/// A password is at most a few hundred characters; anything past this is not one.
const MAX_LINE: u64 = 8 * 1024;

const ALREADY: &str = "the Owner already has a password. Change it in the app (Settings, People) with the old one, \
                       or sign in with the recovery key";

/// What the box answered, or what was written: the name to sign in with, and the recovery key.
pub struct Done {
    pub name: String,
    pub recovery: String,
}

/// Reads the new password from the first line of stdin and sets it. Returns the exit code.
pub async fn run(root: &Path, bind: &str) -> i32 {
    let password = match read_password(std::io::stdin().lock()) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("castled owner-password: {e}");
            return 1;
        }
    };
    match set(root, bind, &password).await {
        Ok(done) => {
            println!("The Owner's password is set.");
            println!("Sign in from the app with the name \"{}\" and this password.", done.name);
            println!();
            println!("Recovery key (shown this once, write it down and keep it off this box):");
            println!("  {}", done.recovery);
            println!();
            println!("A forgotten password is set again with this key. Without the password or the key,");
            println!("nobody can open the Owner's private space, the box included.");
            0
        }
        Err(e) => {
            eprintln!("castled owner-password: {e}");
            1
        }
    }
}

/// The first line, without its line ending.
fn read_password(input: impl BufRead) -> Result<String, String> {
    let mut line = String::new();
    input.take(MAX_LINE).read_line(&mut line).map_err(|_| "the password could not be read".to_string())?;
    let password = line.strip_suffix('\n').unwrap_or(&line);
    let password = password.strip_suffix('\r').unwrap_or(password);
    if password.is_empty() {
        return Err("no password given: type it (or pipe it in) and press Enter".into());
    }
    Ok(password.to_string())
}

/// Sets the Owner's first password in the vault at `root`, through the box listening at
/// `bind` when it runs, or straight into the vault when nothing listens there.
pub async fn set(root: &Path, bind: &str, password: &str) -> Result<Done, String> {
    let meta = root.join(crate::META_DIR);
    let token = std::fs::read_to_string(meta.join("token"))
        .map_err(|_| format!("cannot read the box token in {}: run this on the box as root (castle-owner-password) or as the castle account", meta.display()))?
        .trim()
        .to_string();
    // Read only: the running box keeps its own copy and is the one that writes.
    let people = People::open(meta.join("people.json"));
    let owner = people.get(OWNER).ok_or("this vault has no Owner")?;
    if owner.has_password {
        return Err(ALREADY.into());
    }
    let url = format!("http://{}/api/v1/people/password", local_address(bind)?);
    let answer = reqwest::Client::new()
        .post(&url)
        .bearer_auth(&token)
        .json(&serde_json::json!({ "new": password }))
        .send()
        .await;
    let res = match answer {
        Ok(res) => res,
        Err(e) if e.is_connect() => {
            // Nothing listens: the box is stopped, so nothing else is writing the people list.
            let recovery = people.set_password(OWNER, "", password)?.ok_or("no recovery key was made")?;
            if let Ok(security) = crate::security::Security::new(meta.join("security")) {
                security.record("people.password", "owner, set at the box while it was stopped");
            }
            return Ok(Done { name: owner.name, recovery });
        }
        Err(_) => return Err(format!("the box at {url} did not answer")),
    };
    let status = res.status();
    let body: serde_json::Value = res.json().await.unwrap_or_default();
    if !status.is_success() {
        let said = body["error"].as_str().unwrap_or("no reason given");
        // Someone set it in the moment since this command looked.
        if said.contains("current password") {
            return Err(ALREADY.into());
        }
        return Err(format!("the box said no ({status}): {said}"));
    }
    let recovery = body["recovery"].as_str().ok_or("the box set the password but sent no recovery key")?.to_string();
    Ok(Done { name: owner.name, recovery })
}

/// Where to reach the box from this computer: its own address, or this computer's when it
/// listens on every address.
fn local_address(bind: &str) -> Result<SocketAddr, String> {
    let mut addr: SocketAddr = bind.parse().map_err(|_| format!("bad --bind address: {bind}"))?;
    if addr.ip().is_unspecified() {
        addr.set_ip(if addr.is_ipv4() { [127, 0, 0, 1].into() } else { std::net::Ipv6Addr::LOCALHOST.into() });
    }
    Ok(addr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wallet::tests::{call, scratch, test_box};
    use axum::http::StatusCode;

    #[test]
    fn the_password_is_the_first_line_without_its_ending() {
        assert_eq!(read_password(&b"correct horse\r\nmore"[..]).unwrap(), "correct horse");
        assert_eq!(read_password(&b"  spaces kept  \n"[..]).unwrap(), "  spaces kept  ");
        assert!(read_password(&b"\n"[..]).is_err());
        assert!(read_password(&b""[..]).is_err());
    }

    #[test]
    fn every_address_means_this_computer() {
        assert_eq!(local_address("0.0.0.0:8787").unwrap().to_string(), "127.0.0.1:8787");
        assert_eq!(local_address("[::]:8787").unwrap().to_string(), "[::1]:8787");
        assert_eq!(local_address("127.0.0.1:8787").unwrap().to_string(), "127.0.0.1:8787");
        assert!(local_address("not an address").is_err());
    }

    /// The running box sets it: the Owner then signs in by name, with no token, and a second
    /// run refuses instead of replacing the password.
    #[tokio::test]
    async fn the_running_box_sets_the_owners_first_password_once() {
        let dir = scratch();
        let st = test_box(&dir);
        std::fs::write(st.root.join(crate::META_DIR).join("token"), "t".repeat(64)).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bind = listener.local_addr().unwrap().to_string();
        let app = crate::router(st.clone(), None).into_make_service_with_connect_info::<SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, app).await });

        let refused = call(&st, "POST", "/session/signin", "", Some(serde_json::json!({ "name": "Owner", "password": "away from home 1" }))).await;
        assert_eq!(refused.status, StatusCode::UNAUTHORIZED, "no password yet: nothing signs in as the Owner");

        let done = set(&st.root, &bind, "away from home 1").await.unwrap();
        assert_eq!(done.name, "Owner");
        assert!(!done.recovery.is_empty());
        let signed = call(&st, "POST", "/session/signin", "", Some(serde_json::json!({ "name": "Owner", "password": "away from home 1" }))).await;
        assert_eq!(signed.status, StatusCode::OK, "{}", signed.text);

        let again = set(&st.root, &bind, "someone else 22").await.err().unwrap();
        assert!(again.contains("already has a password"), "{again}");
        let still = call(&st, "POST", "/session/signin", "", Some(serde_json::json!({ "name": "Owner", "password": "away from home 1" }))).await;
        assert_eq!(still.status, StatusCode::OK);
    }

    /// The box is stopped: the password goes into the vault, and the box finds it at start.
    #[tokio::test]
    async fn a_stopped_box_gets_it_in_the_vault() {
        let dir = scratch();
        let meta = dir.join(crate::META_DIR);
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::write(meta.join("token"), "t".repeat(64)).unwrap();
        // A port nothing listens on: bound, then let go.
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
        let done = set(&dir, &free, "away from home 1").await.unwrap();
        assert!(!done.recovery.is_empty());
        let started = People::open(meta.join("people.json"));
        assert!(started.sign_in("Owner", "away from home 1").is_ok());
        assert!(set(&dir, &free, "someone else 22").await.err().unwrap().contains("already has a password"));
    }

    #[tokio::test]
    async fn without_the_token_file_it_says_how_to_run_it() {
        let dir = scratch();
        let e = set(&dir, "127.0.0.1:9", "away from home 1").await.err().unwrap();
        assert!(e.contains("castle-owner-password"), "{e}");
    }
}
