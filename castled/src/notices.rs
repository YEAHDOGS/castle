//! Notices: what each person is told about as it happens, kept on the box so every device they
//! watch it from (the phone's watcher, the desktop app, a browser) follows the same choice.
//! The global log keeps everything either way: this decides only what the alert stream
//! (`/alerts`) sends to that person.
//!
//! One choice so far: whether to hear what a hosted app does in its own account (Money24
//! writing its own files and running its own programs: `app.wrote` and `app.ran` in the global
//! log, audit.rs). That comes all day and is not a person's doing, so nobody is told of it
//! until they ask, app by app (the Owner, 2026-12-11: "I don't need those notifications").
//! What an app changes on Castle's drives or setup is not one of these: that stays an alert
//! for everyone, as do people's commands and files, and sign-ins.
//!
//! One file in the vault's own folder, `notices.json`:
//!
//! ```json
//! { "people": { "owner": { "apps": ["money24"] } } }
//! ```
//!
//! `apps`: the hosted apps (by account) this person wants to hear about. Not listed: not told.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// The file, in the vault's own folder.
pub const FILE: &str = "notices.json";

/// The apps Castle is set up to host, each under its own account, and their names. The box's
/// update window and its outgoing-connection rules know Money24 by this account too
/// (os/tools/castle/box/castle-update, castle-egress.nft).
const BUILT_IN: [(&str, &str); 1] = [("money24", "Money24")];

/// A hosted app: the account it runs under, and its name.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct HostedApp {
    pub account: String,
    pub title: String,
}

/// Every hosted app: the built-in ones, and each app behind the door (door/apps.rs, given as
/// id and title), which runs under an account named as its id. The door's title wins.
pub fn hosted(registry: &[(String, String)]) -> Vec<HostedApp> {
    let mut apps: Vec<HostedApp> = BUILT_IN.iter().map(|(account, title)| HostedApp { account: account.to_string(), title: title.to_string() }).collect();
    for (id, title) in registry {
        match apps.iter_mut().find(|a| a.account == *id) {
            Some(known) => known.title = title.clone(),
            None => apps.push(HostedApp { account: id.clone(), title: title.clone() }),
        }
    }
    apps
}

/// Whose an app's entry is: its detail begins with the app's account ("money24 made 2 items
/// in …"), as audit.rs writes it for an app acting as itself.
pub fn app_of(detail: &str) -> &str {
    detail.split(' ').next().unwrap_or("")
}

/// One person's choices.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Mine {
    /// The hosted apps (by account) whose own work this person is told of.
    #[serde(default)]
    pub apps: BTreeSet<String>,
}

#[derive(Serialize, Deserialize, Default)]
struct Kept {
    people: BTreeMap<String, Mine>,
}

pub struct Notices {
    file: PathBuf,
    people: Mutex<BTreeMap<String, Mine>>,
}

impl Notices {
    /// Reads `file`. One that cannot be read leaves everyone at the default (apps quiet), so a
    /// damaged file never stops the box; the next change writes a good one.
    pub fn open(file: PathBuf) -> Self {
        let people = match crate::read_optional_json::<Kept>(&file) {
            Ok(kept) => kept.map(|k| k.people).unwrap_or_default(),
            Err(why) => {
                eprintln!("[castled] notice choices unreadable, everyone has the default: {why}");
                BTreeMap::new()
            }
        };
        Self { file, people: Mutex::new(people) }
    }

    /// `person`'s choices.
    pub fn mine(&self, person: &str) -> Mine {
        self.people.lock().ok().and_then(|p| p.get(person).cloned()).unwrap_or_default()
    }

    /// Whether `person` is told of the app `account`'s own work, and saves it.
    pub fn set_app(&self, person: &str, account: &str, tell: bool) -> std::io::Result<Mine> {
        let mut people = self.people.lock().map_err(|_| std::io::Error::other("notice choices are unavailable"))?;
        let mine = people.entry(person.to_string()).or_default();
        if tell {
            mine.apps.insert(account.to_string());
        } else {
            mine.apps.remove(account);
        }
        let now = mine.clone();
        let kept = Kept { people: people.iter().filter(|(_, m)| !m.apps.is_empty()).map(|(k, v)| (k.clone(), v.clone())).collect() };
        let tmp = self.file.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(&kept).unwrap_or_default())?;
        std::fs::rename(tmp, &self.file)?;
        Ok(now)
    }

    /// Whether `person` is told of this global log entry as it happens. Everything is, but an
    /// app's own work, which is told only to those who asked for that app.
    pub fn tells(&self, person: &str, action: &str, detail: &str) -> bool {
        if crate::global::group(action) != "app" {
            return true;
        }
        self.mine(person).apps.contains(app_of(detail))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wallet::tests::{call, test_box};
    use axum::{
        body::Body,
        http::{Request, StatusCode, header},
    };
    use futures_util::StreamExt;
    use serde_json::json;
    use tower::ServiceExt;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("castle-notices-{name}-{}", crate::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn apps_are_quiet_until_a_person_asks_and_the_choice_is_kept() {
        let dir = scratch("kept");
        let notices = Notices::open(dir.join("notices.json"));
        let wrote = "money24 made 2 items in /home/money24/money24/.run, with m24d (/home/money24/money24/.run/m24d): a, b.";
        // By default: an app's own work is not told; everything else is.
        assert!(!notices.tells("owner", "app.wrote", wrote));
        assert!(!notices.tells("owner", "app.ran", "money24 ran: git fetch."));
        for (action, detail) in [
            ("person.wrote", "sam made 1 item in /tmp, with scp (/usr/bin/scp): a."),
            ("files.changed", "money24 made 1 item in /srv/castle/drives/data/People/owner, with node (/usr/bin/node): a."),
            ("signin.ssh", "sam signed in over SSH from 192.168.1.129 (publickey)."),
            ("box.config-changed", "root, signed in as sam, wrote to 1 item in /etc/castle, with nano (/usr/bin/nano): folders.json."),
        ] {
            assert!(notices.tells("owner", action, detail), "{action} is always told");
        }
        // The Owner asks for Money24; Sam has not.
        notices.set_app("owner", "money24", true).unwrap();
        assert!(notices.tells("owner", "app.wrote", wrote));
        assert!(!notices.tells("sam", "app.wrote", wrote));
        assert!(!notices.tells("owner", "app.wrote", "notes made 1 item in /home/notes, with notes (/usr/bin/notes): a."), "another app stays quiet");
        // Kept on the box: the same after a restart, and quiet again once turned off.
        let again = Notices::open(dir.join("notices.json"));
        assert!(again.mine("owner").apps.contains("money24"));
        again.set_app("owner", "money24", false).unwrap();
        assert!(!Notices::open(dir.join("notices.json")).tells("owner", "app.wrote", wrote));
        // A damaged file leaves everyone at the default instead of stopping the box.
        std::fs::write(dir.join("notices.json"), b"{not json").unwrap();
        assert_eq!(Notices::open(dir.join("notices.json")).mine("owner"), Mine::default());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn hosted_apps_are_money24_and_the_apps_behind_the_door() {
        assert_eq!(hosted(&[]), vec![HostedApp { account: "money24".into(), title: "Money24".into() }]);
        let both = hosted(&[("money24".into(), "Money 24".into()), ("notes".into(), "Notes".into())]);
        assert_eq!(both.iter().map(|a| (a.account.as_str(), a.title.as_str())).collect::<Vec<_>>(), [("money24", "Money 24"), ("notes", "Notes")]);
    }

    /// The next `entry` the alert stream sends, if one comes within a second.
    async fn next_entry(body: &mut (impl futures_util::Stream<Item = Result<axum::body::Bytes, axum::Error>> + Unpin)) -> Option<serde_json::Value> {
        loop {
            let chunk = tokio::time::timeout(std::time::Duration::from_secs(1), body.next()).await.ok()??.ok()?;
            let text = String::from_utf8_lossy(&chunk).to_string();
            if let Some(data) = text.strip_prefix("event: entry\ndata: ") {
                return serde_json::from_str(data.trim()).ok();
            }
        }
    }

    #[tokio::test]
    async fn a_muted_apps_work_is_in_the_global_log_but_not_in_the_persons_alerts() {
        let root = scratch("stream");
        let st = test_box(&root);
        let token = "t".repeat(64);
        // The setting, as the app reads and changes it: Money24 listed, quiet by default.
        let read = call(&st, "GET", "/me/notices", &token, None).await;
        assert_eq!(read.status, StatusCode::OK, "{}", read.text);
        assert_eq!(read.body["apps"], json!([{ "account": "money24", "title": "Money24", "tell": false }]));
        let refused = call(&st, "PUT", "/me/notices", &token, Some(json!({ "app": "nobody", "tell": true }))).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "only a hosted app can be chosen");

        let open = || {
            let req = Request::builder().uri("/api/v1/alerts").header(header::HOST, "127.0.0.1").header(header::AUTHORIZATION, format!("Bearer {token}")).body(Body::empty()).unwrap();
            crate::router(st.clone(), None).oneshot(req)
        };
        let res = open().await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let mut body = res.into_body().into_data_stream();
        let _hello = body.next().await;
        // Money24 writes, then a person does: the Owner hears only the person.
        st.global.note("app.wrote", "money24 made 1 item in /home/money24/money24/.run, with m24d (/home/money24/money24/.run/m24d): state.json.");
        st.global.note("person.wrote", "sam made 1 item in /tmp, with scp (/usr/bin/scp): notes.txt.");
        assert_eq!(next_entry(&mut body).await.unwrap()["action"], "person.wrote");
        // Both are in the global log.
        let logged: Vec<String> = st.global.entries(10, None).into_iter().map(|e| e.action).collect();
        assert!(logged.contains(&"app.wrote".to_string()) && logged.contains(&"person.wrote".to_string()), "{logged:?}");

        // Turned on, Money24's work is told at once, on the line already open.
        let on = call(&st, "PUT", "/me/notices", &token, Some(json!({ "app": "money24", "tell": true }))).await;
        assert_eq!(on.status, StatusCode::OK, "{}", on.text);
        assert_eq!(on.body["apps"][0]["tell"], true);
        st.global.note("app.ran", "money24 ran: git fetch.");
        assert_eq!(next_entry(&mut body).await.unwrap()["action"], "app.ran");
        let _ = std::fs::remove_dir_all(root);
    }
}
