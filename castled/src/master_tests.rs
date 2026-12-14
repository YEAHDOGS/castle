//! Master, through the box's real router: what everyone sees with it off (the Owner
//! included), who may turn it on, what it opens and what it never does, and how it ends.
//! Made-up people in a scratch vault.

use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::wallet::tests::{scratch, sign_in, test_box};
use crate::{MASTER_OFF, Shared, people};

const OWNER_PASSWORD: &str = "owner-password-1";
const MOM_PASSWORD: &str = "mom-password-1";
const DAD_PASSWORD: &str = "dad-password-1";

struct Answer {
    status: StatusCode,
    body: Value,
    text: String,
}

impl Answer {
    fn error(&self) -> &str {
        self.body["error"].as_str().unwrap_or("")
    }

    /// Refused because Master is off, and for no other reason.
    fn master_off(&self) -> bool {
        self.status == StatusCode::FORBIDDEN && self.error() == MASTER_OFF
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.body.as_array().map(|a| a.iter().filter_map(|n| n["name"].as_str().map(str::to_string)).collect()).unwrap_or_default();
        names.sort();
        names
    }
}

async fn ask(st: &Shared, method: &str, path: &str, bearer: &str, body: Option<Value>, headers: &[(&str, &str)]) -> Answer {
    let mut req = Request::builder().method(method).uri(format!("/api/v1{path}")).header(header::HOST, "127.0.0.1");
    if !bearer.is_empty() {
        req = req.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
    }
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let req = match body {
        Some(b) => req.header(header::CONTENT_TYPE, "application/json").body(Body::from(b.to_string())).unwrap(),
        None => req.body(Body::empty()).unwrap(),
    };
    let res = crate::router(st.clone(), None).oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
    Answer { status, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null), text: String::from_utf8_lossy(&bytes).to_string() }
}

async fn get(st: &Shared, path: &str, bearer: &str) -> Answer {
    ask(st, "GET", path, bearer, None, &[]).await
}

async fn post(st: &Shared, path: &str, bearer: &str, body: Value) -> Answer {
    ask(st, "POST", path, bearer, Some(body), &[]).await
}

async fn master_on(st: &Shared, bearer: &str, password: &str) -> Answer {
    post(st, "/master", bearer, json!({ "on": true, "password": password })).await
}

/// A box with the Owner (an admin), Dad (an admin) and Mom (a member), each on a password of
/// their own, and files in every kind of place: administrative storage, each person's own
/// space, Shared.
fn a_home(root: &Path, with_host: bool) -> Shared {
    let mut st = test_box(root);
    if with_host {
        let rules = st.rules.clone();
        Arc::get_mut(&mut st).unwrap().host = Some(crate::host::Host::new(root, rules));
    }
    st.people.set_password(people::OWNER, "", OWNER_PASSWORD).unwrap();
    st.people.add("Mom", "first-password-1", people::MEMBER).unwrap();
    st.people.set_password("mom", "first-password-1", MOM_PASSWORD).unwrap();
    st.people.add("Dad", "first-password-2", people::ADMIN).unwrap();
    st.people.set_password("dad", "first-password-2", DAD_PASSWORD).unwrap();
    for dir in ["Projects", "People/owner", "People/mom", "People/dad", "Shared", "Spaces"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    std::fs::write(root.join("Projects/plan.txt"), "the secret harbour plan").unwrap();
    std::fs::write(root.join("People/owner/own.txt"), "the owner's own harbour note").unwrap();
    std::fs::write(root.join("Shared/list.txt"), "harbour shopping").unwrap();
    st
}

/// With Master off nobody reaches administrative storage, by any call: not an admin, not a
/// member. The Owner (on any device, or with the box token) always has it.
#[tokio::test(flavor = "multi_thread")]
async fn with_master_off_everyone_has_only_their_own_and_what_is_shared() {
    let root = scratch();
    let st = a_home(&root, true);
    let owner = sign_in(&st, "owner", OWNER_PASSWORD).await;
    let dad = sign_in(&st, "dad", DAD_PASSWORD).await;
    let mom = sign_in(&st, "mom", MOM_PASSWORD).await;
    let token = "t".repeat(64);

    for who in [&owner, &token] {
        assert_eq!(get(&st, "/list?path=Projects", who).await.names(), ["plan.txt"], "the Owner always has full access");
        assert_eq!(get(&st, "/host/drives", who).await.status, StatusCode::OK);
    }
    for (who, own) in [(&dad, "dad"), (&mom, "mom")] {
        // The top shows only the three shared-out places; People shows only their own folder.
        assert_eq!(get(&st, "/list?path=", who).await.names(), ["People", "Shared", "Spaces"], "{own}");
        assert_eq!(get(&st, "/list?path=People", who).await.names(), [own], "{own}");
        // Every way of reading a file in administrative storage.
        for path in [
            "/list?path=Projects",
            "/file?path=Projects%2Fplan.txt",
            "/thumb?path=Projects%2Fplan.txt",
            "/play?path=Projects%2Fplan.txt",
            "/rules?path=Projects",
            "/find/text?path=Projects&q=harbour",
        ] {
            assert!(get(&st, path, who).await.master_off(), "{own} {path}");
        }
        assert_eq!(get(&st, "/stat?path=Projects%2Fplan.txt", who).await.status, StatusCode::BAD_REQUEST, "{own}");
        // The whole tree, and a search of everything: nothing of it is in either.
        let tree = get(&st, "/tree", who).await;
        assert_eq!(tree.status, StatusCode::OK);
        assert!(!tree.text.contains("Projects") && !tree.text.contains("plan.txt"), "{own}: {}", tree.text);
        let found = get(&st, "/find/text?q=harbour", who).await;
        assert_eq!(found.status, StatusCode::OK, "{}", found.text);
        assert!(!found.text.contains("Projects"), "{own}: {}", found.text);
        assert!(found.text.contains("Shared/list.txt"), "{own}: {}", found.text);
        // Every way of copying it out, linking to it or changing it.
        for (path, body) in [
            ("/download", json!({ "ids": ["Projects/plan.txt"] })),
            ("/download", json!({ "host": [root.join("Projects/plan.txt").to_string_lossy()] })),
            ("/copy", json!({ "ids": ["Projects/plan.txt"], "target": "Shared" })),
            ("/copy", json!({ "ids": ["Shared/list.txt"], "target": "" })),
            ("/copy", json!({ "ids": ["Shared/list.txt"], "target": "Projects" })),
            ("/share", json!({ "id": "Projects/plan.txt" })),
            ("/move", json!({ "id": "Projects/plan.txt", "target": "Shared" })),
            ("/move", json!({ "id": "Shared/list.txt", "target": "Projects" })),
            ("/rename", json!({ "id": "Projects/plan.txt", "name": "mine.txt" })),
            ("/star", json!({ "id": "Projects/plan.txt" })),
            ("/trash", json!({ "id": "Projects/plan.txt" })),
            ("/delete", json!({ "id": "Projects/plan.txt" })),
            ("/mkdir", json!({ "parent": "", "name": "Mine" })),
            ("/mkdir", json!({ "parent": "Projects", "name": "Mine" })),
            ("/convert", json!({ "id": "Projects/plan.txt" })),
            ("/convert", json!({ "host": root.join("Projects/plan.txt").to_string_lossy() })),
        ] {
            let a = post(&st, path, who, body.clone()).await;
            assert!(a.master_off(), "{own} {path} {body}: {} {}", a.status, a.text);
        }
        let up = ask(&st, "PUT", "/upload?parent=&name=x.txt", who, None, &[]).await;
        assert!(up.master_off(), "{own}: {}", up.text);
        let up = ask(&st, "PUT", "/upload?parent=Projects&name=x.txt", who, None, &[]).await;
        assert!(up.master_off(), "{own}: {}", up.text);
        // The computer's drives, the bucket and where the vault lives.
        let here = root.to_string_lossy().replace('\\', "%5C").replace(':', "%3A").replace('/', "%2F");
        for path in ["/host/drives".to_string(), format!("/host/list?path={here}"), format!("/host/file?path={here}%2FProjects%2Fplan.txt"), format!("/host/search?path={here}&q=plan"), "/bucket".into(), "/bucket/list".into(), "/storage/places".into(), "/storage/layout".into()] {
            assert!(get(&st, &path, who).await.master_off(), "{own} {path}");
        }
        for (path, body) in [
            ("/host/mkdir", json!({ "parent": root.to_string_lossy(), "name": "Mine" })),
            ("/host/delete", json!({ "path": root.join("Projects/plan.txt").to_string_lossy() })),
            ("/host/copy", json!({ "paths": [root.join("Projects/plan.txt").to_string_lossy()], "target": root.join("Shared").to_string_lossy() })),
            ("/bucket/connect", json!({})),
            ("/storage/place", json!({ "id": "" })),
        ] {
            assert!(post(&st, path, who, body).await.master_off(), "{own} {path}");
        }
    }
    // Pointing another section at a folder is the same power, for the admins who have those sections.
    for who in [&dad] {
        let a = post(&st, "/theater/library/add", who, json!({ "path": root.join("Projects").to_string_lossy(), "kind": "films", "name": "Plans" })).await;
        assert!(a.master_off(), "{}", a.text);
        let a = post(&st, "/sites/save", who, json!({ "name": "Plans", "folder": "Projects" })).await;
        assert!(a.master_off(), "{}", a.text);
        // Through the AI door too: each tool is one of the calls above, checked again.
        let a = post(&st, "/mcp", who, json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "list_drives", "arguments": {} } })).await;
        assert!(a.text.contains("Master is off"), "{}", a.text);
        let a = post(&st, "/mcp", who, json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "list_folder", "arguments": { "path": "Projects" } } })).await;
        assert!(a.text.contains("Master is off"), "{}", a.text);
    }
    // Nothing was changed by any of it.
    assert_eq!(std::fs::read_to_string(root.join("Projects/plan.txt")).unwrap(), "the secret harbour plan");
    assert!(!root.join("Mine").exists() && !root.join("Projects/Mine").exists() && !root.join("Shared/plan.txt").exists());

    // Their own things and Shared work as ever.
    assert_eq!(get(&st, "/file?path=People%2Fowner%2Fown.txt", &owner).await.text, "the owner's own harbour note");
    assert_eq!(get(&st, "/file?path=Shared%2Flist.txt", &mom).await.text, "harbour shopping");
    // The header is the box token's alone: a signed-in device cannot switch itself on with it.
    for who in [&dad, &mom] {
        assert!(ask(&st, "GET", "/list?path=Projects", who, None, &[(crate::master::HEADER, "on")]).await.master_off());
    }
    std::fs::remove_dir_all(root).unwrap();
}

/// Master is turned on with the person's password, for the one device that asked, and opens
/// administrative storage and nothing that is someone else's.
#[tokio::test(flavor = "multi_thread")]
async fn master_is_turned_on_with_a_password_for_one_device_and_keeps_vaults_apart() {
    let root = scratch();
    let st = a_home(&root, true);
    // Dad, an admin the Owner allowed (the Owner has it always, with no switch).
    let owner = sign_in(&st, "owner", OWNER_PASSWORD).await;
    assert_eq!(post(&st, "/people/master", &owner, json!({ "id": "dad", "on": true })).await.status, StatusCode::OK);
    let laptop = sign_in(&st, "dad", DAD_PASSWORD).await;
    let phone = sign_in(&st, "dad", DAD_PASSWORD).await;
    std::fs::write(root.join("People/mom/letter.txt"), "mom's letter").unwrap();

    let before = get(&st, "/session", &laptop).await;
    assert_eq!((before.body["master"]["may"].as_bool(), before.body["master"]["on"].as_bool(), before.body["master"]["needsPassword"].as_bool()), (Some(true), Some(false), Some(true)));
    // Without the password, or with a wrong one, nothing turns on.
    assert_eq!(post(&st, "/master", &laptop, json!({ "on": true })).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(master_on(&st, &laptop, "not-the-password").await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(master_on(&st, &laptop, MOM_PASSWORD).await.status, StatusCode::UNAUTHORIZED);
    assert!(get(&st, "/list?path=Projects", &laptop).await.master_off());
    // The box token has no device to switch.
    assert_eq!(master_on(&st, &"t".repeat(64), OWNER_PASSWORD).await.status, StatusCode::BAD_REQUEST);

    let on = master_on(&st, &laptop, DAD_PASSWORD).await;
    assert_eq!(on.status, StatusCode::OK, "{}", on.text);
    assert_eq!(on.body["on"].as_bool(), Some(true));
    assert!(on.body["until"].as_u64().is_some());
    assert_eq!(get(&st, "/session", &laptop).await.body["master"]["on"].as_bool(), Some(true));

    // On this device: administrative storage, in the vault and on the computer.
    assert_eq!(get(&st, "/list?path=", &laptop).await.names(), ["People", "Projects", "Shared", "Spaces"]);
    assert_eq!(get(&st, "/file?path=Projects%2Fplan.txt", &laptop).await.text, "the secret harbour plan");
    assert_eq!(get(&st, "/host/drives", &laptop).await.status, StatusCode::OK);
    let here = root.join("Projects").to_string_lossy().replace('\\', "%5C").replace(':', "%3A").replace('/', "%2F");
    let listed = get(&st, &format!("/host/list?path={here}"), &laptop).await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.text);
    assert!(listed.text.contains("plan.txt"));
    // His other device is as it was.
    assert!(get(&st, "/list?path=Projects", &phone).await.master_off());
    assert!(get(&st, "/host/drives", &phone).await.master_off());
    assert_eq!(get(&st, "/session", &phone).await.body["master"]["on"].as_bool(), Some(false));

    // Master never opens someone else's own space: by the vault, or round the back by the disk.
    assert_eq!(get(&st, "/list?path=People", &laptop).await.names(), ["dad", "mom", "owner"], "their folders are listed");
    for path in ["/list?path=People%2Fmom", "/file?path=People%2Fmom%2Fletter.txt", "/play?path=People%2Fmom%2Fletter.txt", "/find/text?path=People%2Fmom&q=letter"] {
        let a = get(&st, path, &laptop).await;
        assert_eq!((a.status, a.error()), (StatusCode::FORBIDDEN, crate::NOT_YOURS), "{path}");
    }
    assert!(!get(&st, "/tree", &laptop).await.text.contains("letter.txt"));
    assert!(!get(&st, "/find/text?q=letter", &laptop).await.text.contains("People/mom"));
    let hers = root.join("People/mom").to_string_lossy().replace('\\', "%5C").replace(':', "%3A").replace('/', "%2F");
    assert_eq!(get(&st, &format!("/host/list?path={hers}"), &laptop).await.status, StatusCode::FORBIDDEN);
    assert_eq!(get(&st, &format!("/host/file?path={hers}%2Fletter.txt"), &laptop).await.status, StatusCode::FORBIDDEN);
    let a = post(&st, "/download", &laptop, json!({ "ids": ["People/mom/letter.txt"] })).await;
    assert_eq!(a.status, StatusCode::FORBIDDEN);
    let a = post(&st, "/copy", &laptop, json!({ "ids": ["People/mom/letter.txt"], "target": "Projects" })).await;
    assert_eq!(a.status, StatusCode::FORBIDDEN);

    // Off again, by asking; and the link it handed out while on stops with it.
    let link = post(&st, "/download", &laptop, json!({ "ids": ["Projects/plan.txt"] })).await;
    assert_eq!(link.status, StatusCode::OK, "{}", link.text);
    let url = link.body["url"].as_str().unwrap().trim_start_matches("/api/v1").to_string();
    assert_eq!(get(&st, &url, "").await.text, "the secret harbour plan");
    let off = post(&st, "/master", &laptop, json!({ "on": false })).await;
    assert_eq!((off.status, off.body["on"].as_bool()), (StatusCode::OK, Some(false)));
    assert!(get(&st, "/list?path=Projects", &laptop).await.master_off());
    assert_eq!(get(&st, &url, "").await.status, StatusCode::NOT_FOUND);

    // A new password asks for Master again.
    assert_eq!(master_on(&st, &laptop, DAD_PASSWORD).await.status, StatusCode::OK);
    assert_eq!(post(&st, "/people/password", &laptop, json!({ "old": DAD_PASSWORD, "new": "dad-password-2" })).await.status, StatusCode::OK);
    assert!(get(&st, "/list?path=Projects", &laptop).await.master_off());
    std::fs::remove_dir_all(root).unwrap();
}

/// Only the Owner says who may have Master. A grant is used with the person's own password,
/// cannot be passed on, and taking it back closes everything at once.
#[tokio::test(flavor = "multi_thread")]
async fn only_the_owner_grants_master_and_taking_it_back_closes_it_at_once() {
    let root = scratch();
    let st = a_home(&root, true);
    let owner = sign_in(&st, "owner", OWNER_PASSWORD).await;
    let dad = sign_in(&st, "dad", DAD_PASSWORD).await;
    let mom = sign_in(&st, "mom", MOM_PASSWORD).await;
    let moms_phone = sign_in(&st, "mom", MOM_PASSWORD).await;

    // Nobody has it but the Owner, whatever their role: an admin's right password turns nothing on.
    for (who, password) in [(&dad, DAD_PASSWORD), (&mom, MOM_PASSWORD)] {
        assert_eq!(get(&st, "/session", who).await.body["master"]["may"].as_bool(), Some(false));
        assert_eq!(master_on(&st, who, password).await.status, StatusCode::FORBIDDEN);
        assert!(get(&st, "/list?path=Projects", who).await.master_off());
    }
    // Nobody gives it to themselves or to anyone else: not a member, not an admin.
    for who in [&dad, &mom] {
        for id in ["mom", "dad", "owner"] {
            assert_eq!(post(&st, "/people/master", who, json!({ "id": id, "on": true })).await.status, StatusCode::FORBIDDEN);
        }
    }
    assert!(st.people.list().iter().all(|p| p.master == (p.id == people::OWNER)));

    // The Owner allows Mom, a member. Dad, an admin, is still without it.
    let granted = post(&st, "/people/master", &owner, json!({ "id": "mom", "on": true })).await;
    assert_eq!((granted.status, granted.body["master"].as_bool()), (StatusCode::OK, Some(true)), "{}", granted.text);
    assert_eq!(post(&st, "/people/master", &owner, json!({ "id": "nobody", "on": true })).await.status, StatusCode::CONFLICT);
    // Being allowed is not having it on: she turns it on herself, with her own password.
    assert!(get(&st, "/list?path=Projects", &mom).await.master_off());
    assert_eq!(get(&st, "/session", &mom).await.body["master"]["may"].as_bool(), Some(true));
    assert_eq!(master_on(&st, &mom, OWNER_PASSWORD).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(master_on(&st, &mom, MOM_PASSWORD).await.status, StatusCode::OK);
    assert_eq!(get(&st, "/file?path=Projects%2Fplan.txt", &mom).await.text, "the secret harbour plan");
    assert_eq!(get(&st, "/host/drives", &mom).await.status, StatusCode::OK);
    assert!(get(&st, "/list?path=Projects", &moms_phone).await.master_off(), "her other device did not turn it on");
    assert_eq!(master_on(&st, &dad, DAD_PASSWORD).await.status, StatusCode::FORBIDDEN);

    // With it on she still cannot pass it on, open the Owner's space, or do what admins do.
    assert_eq!(post(&st, "/people/master", &mom, json!({ "id": "dad", "on": true })).await.status, StatusCode::FORBIDDEN);
    assert_eq!(post(&st, "/people/master", &mom, json!({ "id": "mom", "on": true })).await.status, StatusCode::FORBIDDEN);
    assert_eq!(get(&st, "/file?path=People%2Fowner%2Fown.txt", &mom).await.status, StatusCode::FORBIDDEN);
    for admins in ["/security", "/settings", "/sessions", "/theater/scan", "/host/console"] {
        let a = get(&st, admins, &mom).await;
        assert_eq!((a.status, a.error()), (StatusCode::FORBIDDEN, crate::ADMINS_ONLY), "{admins}");
    }
    // Theater is the Owner's to give, section by section: Master does not bring it.
    let theater = get(&st, "/theater", &mom).await;
    assert_eq!((theater.status, theater.error()), (StatusCode::FORBIDDEN, crate::NOT_GRANTED));
    assert_eq!(post(&st, "/people/add", &mom, json!({ "name": "Kid", "password": "first-password-9" })).await.status, StatusCode::FORBIDDEN);
    // Who else may have Master is the Owner's to see; she sees only her own.
    let seen = get(&st, "/people", &mom).await;
    let flags = |a: &Answer| -> Vec<(String, bool)> { a.body["people"].as_array().unwrap().iter().map(|p| (p["id"].as_str().unwrap().to_string(), p["master"].as_bool().unwrap())).collect() };
    assert_eq!(flags(&seen), [("owner".to_string(), false), ("mom".to_string(), true), ("dad".to_string(), false)]);
    assert_eq!(flags(&get(&st, "/people", &owner).await), [("owner".to_string(), true), ("mom".to_string(), true), ("dad".to_string(), false)]);

    // Things she opened with it: a download link and a share link into administrative storage.
    let link = post(&st, "/download", &mom, json!({ "ids": ["Projects/plan.txt"] })).await;
    let url = link.body["url"].as_str().unwrap().trim_start_matches("/api/v1").to_string();
    let share = post(&st, "/share", &mom, json!({ "id": "Projects/plan.txt" })).await;
    assert_eq!(share.status, StatusCode::OK, "{}", share.text);
    let shared = share.body["url"].as_str().unwrap().trim_start_matches("/api/v1").to_string();
    assert_eq!(get(&st, &url, "").await.status, StatusCode::OK);
    assert_eq!(get(&st, &shared, "").await.text, "the secret harbour plan");

    // The Owner takes it back: her very next call is refused, on every path, and what she
    // opened with it is closed. Her own things are untouched.
    let revoked = post(&st, "/people/master", &owner, json!({ "id": "mom", "on": false })).await;
    assert_eq!((revoked.status, revoked.body["master"].as_bool()), (StatusCode::OK, Some(false)), "{}", revoked.text);
    assert!(get(&st, "/list?path=Projects", &mom).await.master_off());
    assert!(get(&st, "/file?path=Projects%2Fplan.txt", &mom).await.master_off());
    assert!(get(&st, "/host/drives", &mom).await.master_off());
    assert_eq!(get(&st, &url, "").await.status, StatusCode::NOT_FOUND);
    assert_eq!(get(&st, &shared, "").await.status, StatusCode::NOT_FOUND);
    let now = get(&st, "/session", &mom).await;
    assert_eq!((now.body["master"]["may"].as_bool(), now.body["master"]["on"].as_bool()), (Some(false), Some(false)));
    assert_eq!(master_on(&st, &mom, MOM_PASSWORD).await.status, StatusCode::FORBIDDEN);
    assert_eq!(get(&st, "/list?path=People%2Fmom", &mom).await.status, StatusCode::OK);
    // Allowed again later, it does not come back on by itself.
    assert_eq!(post(&st, "/people/master", &owner, json!({ "id": "mom", "on": true })).await.status, StatusCode::OK);
    assert!(get(&st, "/list?path=Projects", &mom).await.master_off());
    assert_eq!(get(&st, "/session", &mom).await.body["master"]["on"].as_bool(), Some(false));

    // The Owner's own cannot be taken away, by the Owner, the box token or the people file.
    for who in [&owner, &"t".repeat(64)] {
        let a = post(&st, "/people/master", who, json!({ "id": "owner", "on": false })).await;
        assert_eq!(a.status, StatusCode::CONFLICT, "{}", a.text);
    }
    assert!(st.people.set_master(people::OWNER, false).is_err());
    assert!(st.people.get(people::OWNER).unwrap().master);
    let file = root.join(crate::META_DIR).join("people.json");
    let kept = std::fs::read_to_string(&file).unwrap().replace("\"master\": true", "\"master\": false");
    assert!(!kept.contains("\"master\": true"));
    std::fs::write(&file, kept).unwrap();
    let read_again = people::People::open(file);
    assert!(read_again.get(people::OWNER).unwrap().master, "the Owner may, whatever the file says");
    assert!(!read_again.get("mom").unwrap().master && !read_again.get("dad").unwrap().master);
    assert_eq!(master_on(&st, &owner, OWNER_PASSWORD).await.status, StatusCode::OK);
    std::fs::remove_dir_all(root).unwrap();
}

/// Master belongs to one person's session. Another account on the same device starts
/// without it, a signed-out session opens nothing, and a person taken off the box and added
/// again has no grant.
#[tokio::test(flavor = "multi_thread")]
async fn master_does_not_carry_over_to_another_account_on_the_device() {
    let root = scratch();
    let st = a_home(&root, false);
    let owner = sign_in(&st, "owner", OWNER_PASSWORD).await;
    assert_eq!(master_on(&st, &owner, OWNER_PASSWORD).await.status, StatusCode::OK);
    assert_eq!(get(&st, "/list?path=Projects", &owner).await.status, StatusCode::OK);

    // The Owner signs out; Mom signs in on the same device. Her session starts with Master
    // off and she is not one who may turn it on.
    assert_eq!(post(&st, "/session/end", &owner, json!({})).await.status, StatusCode::NO_CONTENT);
    assert_eq!(get(&st, "/list?path=Projects", &owner).await.status, StatusCode::UNAUTHORIZED, "the old session opens nothing");
    let mom = sign_in(&st, "mom", MOM_PASSWORD).await;
    let hers = get(&st, "/session", &mom).await;
    assert_eq!((hers.body["master"]["may"].as_bool(), hers.body["master"]["on"].as_bool()), (Some(false), Some(false)));
    assert!(get(&st, "/list?path=Projects", &mom).await.master_off());
    assert_eq!(get(&st, "/list?path=", &mom).await.names(), ["People", "Shared", "Spaces"]);
    assert_eq!(master_on(&st, &mom, MOM_PASSWORD).await.status, StatusCode::FORBIDDEN);
    assert_eq!(master_on(&st, &mom, OWNER_PASSWORD).await.status, StatusCode::FORBIDDEN, "the Owner's password in her session turns nothing on");

    // The Owner signs in again on that device: the Owner always has it.
    let owner = sign_in(&st, "owner", OWNER_PASSWORD).await;
    assert_eq!(get(&st, "/list?path=Projects", &owner).await.status, StatusCode::OK);
    assert_eq!(get(&st, "/session", &owner).await.body["master"]["on"].as_bool(), Some(true));
    assert!(get(&st, "/list?path=Projects", &mom).await.master_off(), "and Mom's session is still as it was");

    // Signed out from Security while it is on: the switch goes with the session.
    assert_eq!(master_on(&st, &owner, OWNER_PASSWORD).await.status, StatusCode::OK);
    let other = sign_in(&st, "owner", OWNER_PASSWORD).await;
    assert_eq!(post(&st, "/sessions/end", &other, json!({ "others": true })).await.status, StatusCode::OK);
    assert_eq!(get(&st, "/list?path=Projects", &owner).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(get(&st, "/list?path=Projects", &other).await.status, StatusCode::OK, "the Owner's other session still has it");

    // Dad is allowed, turns it on, and is taken off the box. Someone added under his name
    // later starts with nothing.
    assert_eq!(post(&st, "/people/master", &other, json!({ "id": "dad", "on": true })).await.status, StatusCode::OK);
    let dad = sign_in(&st, "dad", DAD_PASSWORD).await;
    assert_eq!(master_on(&st, &dad, DAD_PASSWORD).await.status, StatusCode::OK);
    assert_eq!(get(&st, "/list?path=Projects", &dad).await.status, StatusCode::OK);
    assert_eq!(post(&st, "/people/remove", &other, json!({ "id": "dad" })).await.status, StatusCode::NO_CONTENT);
    assert_eq!(get(&st, "/list?path=Projects", &dad).await.status, StatusCode::UNAUTHORIZED);
    let again = post(&st, "/people/add", &other, json!({ "name": "Dad", "password": "first-password-3", "role": "admin" })).await;
    assert_eq!((again.status, again.body["person"]["master"].as_bool()), (StatusCode::OK, Some(false)), "{}", again.text);
    let dad = sign_in(&st, "dad", "first-password-3").await;
    assert!(get(&st, "/list?path=Projects", &dad).await.master_off());
    assert_eq!(master_on(&st, &dad, "first-password-3").await.status, StatusCode::FORBIDDEN);
    std::fs::remove_dir_all(root).unwrap();
}

/// An Owner with no password yet turns Master on only at a box that listens on its own
/// computer alone; one reached over the network asks for a password first.
#[tokio::test(flavor = "multi_thread")]
async fn an_owner_without_a_password_turns_master_on_only_at_a_local_box() {
    let root = scratch();
    let st = test_box(&root.join("local"));
    let mut far = test_box(&root.join("far"));
    Arc::get_mut(&mut far).unwrap().loopback = false;
    for vault in ["local", "far"] {
        std::fs::create_dir_all(root.join(vault).join("Projects")).unwrap();
    }
    let token = "t".repeat(64);
    let session = |st: &Shared| {
        let st = st.clone();
        let token = token.clone();
        async move { post(&st, "/session/start", &token, json!({ "device": "desk" })).await.body["session"].as_str().unwrap().to_string() }
    };
    let desk = session(&st).await;
    assert_eq!(get(&st, "/list?path=Projects", &desk).await.status, StatusCode::OK, "the Owner always has it");
    assert_eq!(get(&st, "/session", &desk).await.body["master"]["needsPassword"].as_bool(), Some(false));
    assert_eq!(post(&st, "/master", &desk, json!({ "on": true })).await.status, StatusCode::OK);
    assert_eq!(get(&st, "/list?path=Projects", &desk).await.status, StatusCode::OK);

    let st = far;
    let away = session(&st).await;
    let a = post(&st, "/master", &away, json!({ "on": true })).await;
    assert_eq!(a.status, StatusCode::FORBIDDEN, "{}", a.text);
    assert_eq!(get(&st, "/list?path=Projects", &away).await.status, StatusCode::OK, "and has it anyway");
    std::fs::remove_dir_all(root).unwrap();
}

/// A box with the storage layout: people's vaults and the box's secrets stay closed from the
/// computer's view even with Master on, and a site is a folder in the public sites folder,
/// never one in the vault.
#[tokio::test(flavor = "multi_thread")]
async fn the_layouts_private_folders_stay_closed_and_sites_stay_public() {
    let root = scratch();
    let top = root.join("box");
    for dir in ["var/lib", "opt"] {
        std::fs::create_dir_all(top.join(dir)).unwrap();
    }
    let top = crate::plain_path(&top.canonicalize().unwrap());
    let layout = crate::layout::Layout::new(top.join("castle"), top.join("var/lib/castle"), top.join("opt/castle"));
    let vault = root.join("vault");
    std::fs::create_dir_all(&vault).unwrap();
    let mut st = test_box(&vault);
    {
        let rules = st.rules.clone();
        let addr: std::net::SocketAddr = "127.0.0.1:8787".parse().unwrap();
        let state = Arc::get_mut(&mut st).unwrap();
        state.host = Some(crate::host::Host::new(&vault, rules).with_layout(Some(layout.clone())));
        state.sites = Arc::new(crate::sites::Sites::open(vault.join(crate::META_DIR).join("sites.json"), &vault, addr).with_public(Some(layout.clone())));
        state.layout = Some(layout.clone());
    }
    st.people.set_password(people::OWNER, "", OWNER_PASSWORD).unwrap();
    assert!(layout.provision(&["owner".to_string()], false).problems.is_empty());
    let owner = sign_in(&st, "owner", OWNER_PASSWORD).await;
    assert_eq!(master_on(&st, &owner, OWNER_PASSWORD).await.status, StatusCode::OK);

    // A person added through the box gets their vault in the layout.
    let added = post(&st, "/people/add", &owner, json!({ "name": "Mom", "password": "first-password-1" })).await;
    assert_eq!(added.status, StatusCode::OK, "{}", added.text);
    for dir in ["files", "files/Documents", "files/Devices", "mail", "backups/gmail", "backups/devices", "wallet/ledger"] {
        assert!(layout.castle.join("mom").join(dir).is_dir(), "{dir}");
    }
    std::fs::write(layout.castle.join("mom/files/letter.txt"), "hers").unwrap();
    std::fs::write(layout.var.join("secrets/key"), "the box's").unwrap();
    std::fs::create_dir_all(layout.sites().join("recipes")).unwrap();
    std::fs::write(layout.sites().join("recipes/index.html"), "<h1>Soup</h1>").unwrap();

    let coded = |p: &Path| p.to_string_lossy().replace('\\', "%5C").replace(':', "%3A").replace('/', "%2F");
    // The public trees open from the computer's view; the private ones never do.
    assert_eq!(get(&st, &format!("/host/list?path={}", coded(&layout.sites())), &owner).await.status, StatusCode::OK);
    for closed in [layout.castle.join("mom"), layout.castle.join("mom/files"), layout.castle.join("owner"), layout.var.join("secrets"), layout.var.join("identity")] {
        assert_eq!(get(&st, &format!("/host/list?path={}", coded(&closed)), &owner).await.status, StatusCode::FORBIDDEN, "{}", closed.display());
    }
    for file in [layout.castle.join("mom/files/letter.txt"), layout.var.join("secrets/key")] {
        assert_eq!(get(&st, &format!("/host/file?path={}", coded(&file)), &owner).await.status, StatusCode::FORBIDDEN, "{}", file.display());
        assert_eq!(post(&st, "/download", &owner, json!({ "host": [file.to_string_lossy()] })).await.status, StatusCode::FORBIDDEN);
    }
    let looked = get(&st, "/storage/layout", &owner).await;
    assert_eq!(looked.status, StatusCode::OK, "{}", looked.text);
    assert_eq!((looked.body["configured"].as_bool(), looked.body["missing"].as_array().map(Vec::len), looked.body["problems"].as_array().map(Vec::len)), (Some(true), Some(0), Some(0)), "{}", looked.text);

    // A site: a folder in the sites folder. Nothing in the vault, nothing private, no way out.
    std::fs::create_dir_all(vault.join("Shared/web")).unwrap();
    for bad in ["Shared/web", "../mom/files", "..", "", "People/mom"] {
        let a = post(&st, "/sites/save", &owner, json!({ "name": "Bad", "folder": bad, "on": false })).await;
        assert_eq!(a.status, StatusCode::CONFLICT, "{bad:?}: {}", a.text);
    }
    let saved = post(&st, "/sites/save", &owner, json!({ "name": "Recipes", "folder": "recipes", "on": false })).await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text);
    assert_eq!((saved.body["folder"].as_str(), saved.body["place"].as_str()), (Some("recipes"), Some("sites")));
    std::fs::remove_dir_all(root).unwrap();
}
