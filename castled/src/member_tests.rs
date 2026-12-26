//! A member who came in by an invite, through the public door's real router: what they land
//! in (a folder of their own, with nothing asked of them first), and everything they must
//! never reach: the Owner's files, other members' folders, shared spaces they are not in,
//! the box's own storage and every section that is the box's. Made-up people in a scratch
//! vault.

use std::path::Path;

use axum::body::Body;
use axum::http::{StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::door::devices::tests::Client;
use crate::tests::{edge_req, test_box_with_door};
use crate::{Shared, door, grants, people};

const ALEX_PASSWORD: &str = "alex-password-1";

pub(crate) struct Answer {
    pub(crate) status: StatusCode,
    pub(crate) body: Value,
    pub(crate) text: String,
}

impl Answer {
    pub(crate) fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.body.as_array().map(|a| a.iter().filter_map(|n| n["name"].as_str().map(str::to_string)).collect()).unwrap_or_default();
        names.sort();
        names
    }
}

/// The device each door session here signed in on, by its session: every call is signed by it.
static DEVICES: std::sync::Mutex<Vec<(String, std::sync::Arc<Client>)>> = std::sync::Mutex::new(Vec::new());

/// `Castle-Proof` for a call, from the device the session signed in on ("" for a session
/// that never had one: the door refuses it).
fn proof(st: &Shared, bearer: &str, method: &str, uri: &str, body: &str) -> String {
    let device = DEVICES.lock().unwrap().iter().find(|(session, _)| session == bearer).map(|(_, device)| device.clone());
    let id = st.sessions.inspect_door(bearer).map(|s| s.id).unwrap_or_default();
    device.map(|device| device.proof(&id, method, uri, body)).unwrap_or_default()
}

/// One call at the door, as castle.dogs.red forwards it, with a door session.
pub(crate) async fn ask(st: &Shared, key: &[u8], method: &str, path: &str, bearer: &str, body: Option<Value>) -> Answer {
    let uri = format!("/home/api/v1{path}");
    let sent = body.as_ref().map(|b| b.to_string()).unwrap_or_default();
    let mut req = edge_req(key, method, &uri).header(header::AUTHORIZATION, format!("Bearer {bearer}")).header("castle-proof", proof(st, bearer, method, &uri, &sent));
    let req = match body {
        Some(b) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            req.body(Body::from(b.to_string())).unwrap()
        }
        None => req.body(Body::empty()).unwrap(),
    };
    let res = door::router(st.clone()).oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
    Answer { status, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null), text: String::from_utf8_lossy(&bytes).to_string() }
}

pub(crate) async fn get(st: &Shared, key: &[u8], path: &str, bearer: &str) -> Answer {
    ask(st, key, "GET", path, bearer, None).await
}

pub(crate) async fn post(st: &Shared, key: &[u8], path: &str, bearer: &str, body: Value) -> Answer {
    ask(st, key, "POST", path, bearer, Some(body)).await
}

pub(crate) async fn put_file(st: &Shared, key: &[u8], path: &str, bearer: &str, bytes: &'static str) -> Answer {
    let uri = format!("/home/api/v1{path}");
    let req = edge_req(key, "PUT", &uri)
        .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
        .header("castle-proof", proof(st, bearer, "PUT", &uri, bytes))
        .header(header::CONTENT_LENGTH, bytes.len().to_string())
        .body(Body::from(bytes))
        .unwrap();
    let res = door::router(st.clone()).oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
    Answer { status, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null), text: String::from_utf8_lossy(&bytes).to_string() }
}

/// Signs a castle.dogs.red person in at the door, as the Castle app does on a device the
/// Owner allowed; answers the session.
pub(crate) async fn enter(st: &Shared, key: &[u8], cloud: &str) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let ticket = door::mint_test_ticket(key, "home", cloud, &crate::random_hex(8), now + 60, true);
    let device = std::sync::Arc::new(Client::new());
    device.trust(st, &st.door.as_ref().unwrap().member(cloud).expect("the door knows them"));
    let res = device.enter(st, key, "app", &ticket).await;
    assert_eq!(res.status(), StatusCode::OK, "{cloud} enters");
    let session = door::devices::tests::body(res).await["session"].as_str().unwrap().to_string();
    DEVICES.lock().unwrap().push((session.clone(), device));
    session
}

/// The door lets `name` in, as `POST /door/decide` does on Approve: a person, their folder,
/// their grants, and the castle.dogs.red account that is them. Answers their id here.
pub(crate) fn approve(st: &Shared, cloud: &str, name: &str, grants: grants::Grants) -> String {
    let id = door::add_member(st, name).unwrap();
    st.grants.set(&id, grants).unwrap();
    st.door.as_ref().unwrap().remember(cloud, Some(&id)).unwrap();
    id
}

/// A castle with its Owner, Alex (a member added at home, on a password of their own) and
/// files in every kind of place. Sam is not in it yet.
fn a_castle(root: &Path) -> (Shared, Vec<u8>) {
    std::fs::create_dir_all(root).unwrap();
    // The door's "cloud" is a dead address on this computer: no test ever calls castle.dogs.red.
    let (st, key) = test_box_with_door(root, "http://127.0.0.1:9", None);
    st.people.add("Alex", "first-password-1", people::MEMBER).unwrap();
    st.people.set_password("alex", "first-password-1", ALEX_PASSWORD).unwrap();
    for dir in ["Projects", "People/owner/Pictures", "People/alex", "Shared", "Spaces"] {
        std::fs::create_dir_all(st.root.join(dir)).unwrap();
    }
    std::fs::write(st.root.join("Projects/plan.txt"), "the secret harbour plan").unwrap();
    std::fs::write(st.root.join("People/owner/own.txt"), "the owner's own harbour note").unwrap();
    std::fs::write(st.root.join("People/owner/Pictures/beach.jpg"), "owner picture").unwrap();
    std::fs::write(st.root.join("People/alex/diary.txt"), "alex's harbour diary").unwrap();
    std::fs::write(st.root.join("Shared/list.txt"), "harbour shopping").unwrap();
    // A shared space of the Owner and Alex, which Sam is not in.
    let known = |p: &str| st.people.get(p).is_some();
    let trip = st.spaces.add("Trip", people::OWNER, &["alex".to_string()], &known).unwrap();
    std::fs::create_dir_all(st.root.join("Spaces").join(&trip.id)).unwrap();
    std::fs::write(st.root.join("Spaces").join(&trip.id).join("route.txt"), "the harbour route").unwrap();
    (st, key)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_member_lands_in_a_folder_of_their_own_with_nothing_asked_first() {
    let root = crate::wallet::tests::scratch();
    let (st, key) = a_castle(&root);
    let id = approve(&st, "cloud-sam", "Sam", grants::Grants::door_default());
    assert_eq!(id, "sam");
    // No password on the box, none to choose: they sign in with their Castle account.
    let person = st.people.get("sam").unwrap();
    assert!(!person.has_password && !person.first_password && !person.sealed && !person.master && !person.is_admin());
    assert!(st.people.sign_in("sam", "").is_err(), "nobody signs in as them by name");
    // Their folder is there, with the folders Storage opens in.
    for folder in ["Documents", "Music", "Pictures", "Videos"] {
        assert!(st.root.join("People/sam").join(folder).is_dir(), "{folder}");
    }

    let sam = enter(&st, &key, "cloud-sam").await;
    let me = get(&st, &key, "/me", &sam).await;
    assert_eq!(me.status, StatusCode::OK, "{}", me.text);
    assert_eq!((me.body["admin"].as_bool(), me.body["door"].as_bool()), (Some(false), Some(true)));
    assert_eq!(me.body["grants"]["storage"]["home"], "write");
    let listed = get(&st, &key, "/people", &sam).await;
    assert_eq!(listed.body["me"]["firstPassword"], false, "nothing asks them to choose a password: {}", listed.text);
    // Of the others: nobody they share nothing with; of someone in a shared space with them,
    // the name and role and nothing more.
    let ids = |a: &Answer| a.body["people"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(ids(&listed), ["sam"], "{}", listed.text);
    let known = |p: &str| st.people.get(p).is_some();
    st.spaces.add("Family", people::OWNER, &["sam".to_string()], &known).unwrap();
    let listed = get(&st, &key, "/people", &sam).await;
    assert_eq!(ids(&listed), ["owner", "sam"], "{}", listed.text);
    let other = listed.body["people"].as_array().unwrap().iter().find(|p| p["id"] == "owner").unwrap();
    assert_eq!((other["hasPassword"].as_bool(), other["sealed"].as_bool(), other["master"].as_bool(), other["created"].as_u64()), (Some(false), Some(false), Some(false), Some(0)), "{other}");
    assert!(other.get("door").is_none(), "{other}");
    st.spaces.remove_member_everywhere("sam").unwrap();

    // Storage: the top shows the way to what is theirs and to Shared, nothing else.
    assert_eq!(get(&st, &key, "/list?path=", &sam).await.names(), ["People", "Shared"]);
    assert_eq!(get(&st, &key, "/list?path=People", &sam).await.names(), ["sam"]);
    let own = get(&st, &key, "/list?path=People%2Fsam", &sam).await.names();
    assert!(own.contains(&"Pictures".to_string()) && own.contains(&"Documents".to_string()), "{own:?}");
    // A photo goes up into their own folder and comes back as it was: nothing is locked.
    let up = put_file(&st, &key, "/upload?parent=People%2Fsam%2FPictures&name=cat.jpg", &sam, "a cat").await;
    assert_eq!(up.status, StatusCode::OK, "{}", up.text);
    assert_eq!(get(&st, &key, "/file?path=People%2Fsam%2FPictures%2Fcat.jpg", &sam).await.text, "a cat");
    assert_eq!(std::fs::read(st.root.join("People/sam/Pictures/cat.jpg")).unwrap(), b"a cat");
    // Shared (World) is theirs to look in and save from; adding to it is the Owner's to give.
    assert_eq!(me.body["grants"]["storage"]["shared"], "read");
    assert_eq!(get(&st, &key, "/file?path=Shared%2Flist.txt", &sam).await.text, "harbour shopping");
    assert_eq!(put_file(&st, &key, "/upload?parent=Shared&name=hello.txt", &sam, "hello").await.status, StatusCode::FORBIDDEN);
    assert_eq!(post(&st, &key, "/trash", &sam, json!({ "id": "Shared/list.txt" })).await.status, StatusCode::FORBIDDEN);
    let kept = post(&st, &key, "/copy", &sam, json!({ "ids": ["Shared/list.txt"], "target": "People/sam/Documents" })).await;
    assert_eq!(kept.status, StatusCode::OK, "a copy for themselves only looks at it: {}", kept.text);
    let mut adding = grants::Grants::door_default();
    adding.storage.shared = grants::Level::Write;
    st.grants.set("sam", adding).unwrap();
    assert_eq!(put_file(&st, &key, "/upload?parent=Shared&name=hello.txt", &sam, "hello").await.status, StatusCode::OK);
    assert_eq!(post(&st, &key, "/mkdir", &sam, json!({ "parent": "People/sam", "name": "Recipes" })).await.status, StatusCode::OK);
    assert_eq!(post(&st, &key, "/rename", &sam, json!({ "id": "People/sam/Recipes", "name": "Cooking" })).await.status, StatusCode::OK);
    assert_eq!(post(&st, &key, "/trash", &sam, json!({ "id": "People/sam/Cooking" })).await.status, StatusCode::NO_CONTENT);

    // A password here would lock their folder away from the web, their only way in.
    let password = post(&st, &key, "/people/password", &sam, json!({ "old": "", "new": "a-new-password-1" })).await;
    assert_eq!(password.status, StatusCode::CONFLICT, "{}", password.text);
    assert!(!st.people.get("sam").unwrap().sealed);
    // Master is never theirs to turn on.
    assert_eq!(post(&st, &key, "/master", &sam, json!({ "on": true, "password": "" })).await.status, StatusCode::FORBIDDEN);
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_made_by_an_older_box_is_not_asked_for_a_password_nobody_knows() {
    let root = crate::wallet::tests::scratch();
    let (st, key) = a_castle(&root);
    // Before: the door made members with a random first password and "choose your own".
    st.people.add("Pat", &crate::random_hex(32), people::MEMBER).unwrap();
    std::fs::create_dir_all(st.root.join("People/pat")).unwrap();
    st.grants.set("pat", grants::Grants::door_default()).unwrap();
    st.door.as_ref().unwrap().remember("cloud-pat", Some("pat")).unwrap();
    assert!(st.people.get("pat").unwrap().first_password);
    let pat = enter(&st, &key, "cloud-pat").await;
    assert_eq!(get(&st, &key, "/people", &pat).await.body["me"]["firstPassword"], false);
    let up = put_file(&st, &key, "/upload?parent=People%2Fpat&name=note.txt", &pat, "a note").await;
    assert_eq!(up.status, StatusCode::OK, "{}", up.text);
    assert_eq!(get(&st, &key, "/file?path=People%2Fpat%2Fnote.txt", &pat).await.text, "a note");
    // A member an admin added at home still chooses their own password first.
    st.people.add("Robin", "first-password-9", people::MEMBER).unwrap();
    let robin = crate::wallet::tests::sign_in(&st, "robin", "first-password-9").await;
    let listed = crate::wallet::tests::call(&st, "GET", "/people", &robin, None).await;
    assert_eq!(listed.body["me"]["firstPassword"], true, "{}", listed.text);
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_newcomer_is_never_handed_a_folder_someone_left_behind() {
    let root = crate::wallet::tests::scratch();
    let (st, _key) = a_castle(&root);
    // Someone called Sam was here, was removed, and their folder stayed, closed.
    std::fs::create_dir_all(st.root.join("People/sam/Documents")).unwrap();
    std::fs::write(st.root.join("People/sam/Documents/will.txt"), "old sam's own").unwrap();
    let id = approve(&st, "cloud-sam2", "Sam", grants::Grants::door_default());
    assert_eq!(id, "sam-2", "their name, and an id nothing was left under");
    assert!(!st.root.join("People/sam-2/Documents/will.txt").exists());
    // An empty folder (made ready for them) is theirs; a name with a heart is their name.
    std::fs::create_dir_all(st.root.join("People/jo/Pictures")).unwrap();
    assert_eq!(approve(&st, "cloud-jo", "Jo \u{2764}", grants::Grants::door_default()), "jo-2");
    assert_eq!(st.people.get("jo-2").unwrap().name, "Jo");
    // Nobody becomes the Owner, an existing member or one of Castle's own folders by a name.
    for taken in ["Owner", "Alex", "Shared", "\u{2764}\u{2764}"] {
        let id = approve(&st, &format!("cloud-{taken}"), taken, grants::Grants::door_default());
        assert!(id.starts_with("guest"), "{taken} became {id}");
    }
    let _ = std::fs::remove_dir_all(root);
}

/// Every way a storage call could read, copy out, link to or change something that is not
/// Sam's: the Owner's own folder, another member's, a shared space Sam is not in, the box's
/// administrative storage, and the folders that hold everyone's (People, Spaces) taken whole.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_reaches_nothing_of_anyone_elses() {
    let root = crate::wallet::tests::scratch();
    let (st, key) = a_castle(&root);
    approve(&st, "cloud-sam", "Sam", grants::Grants::door_default());
    let sam = enter(&st, &key, "cloud-sam").await;
    std::fs::write(st.root.join("People/sam/mine.txt"), "sam's harbour list").unwrap();

    let others = ["People/owner/own.txt", "People/owner/Pictures/beach.jpg", "People/alex/diary.txt", "Spaces/trip/route.txt", "Projects/plan.txt"];
    for id in others {
        let q = id.replace('/', "%2F");
        let folder = crate::parent_of(id).replace('/', "%2F");
        for path in [format!("/list?path={folder}"), format!("/file?path={q}"), format!("/thumb?path={q}"), format!("/play?path={q}"), format!("/rules?path={folder}"), format!("/find/text?path={folder}&q=harbour")] {
            let a = get(&st, &key, &path, &sam).await;
            assert_eq!(a.status, StatusCode::FORBIDDEN, "{path}: {}", a.text);
            assert!(!a.text.contains("harbour") && !a.text.contains("picture"), "{path}: {}", a.text);
        }
        assert_eq!(get(&st, &key, &format!("/stat?path={q}"), &sam).await.status, StatusCode::BAD_REQUEST, "{id}");
        for (path, body) in [
            ("/download", json!({ "ids": [id] })),
            ("/download", json!({ "ids": [crate::parent_of(id)] })),
            ("/copy", json!({ "ids": [id], "target": "People/sam" })),
            ("/copy", json!({ "ids": [crate::parent_of(id)], "target": "Shared" })),
            ("/copy", json!({ "ids": ["People/sam/mine.txt"], "target": crate::parent_of(id) })),
            ("/move", json!({ "id": id, "target": "People/sam" })),
            ("/move", json!({ "id": "People/sam/mine.txt", "target": crate::parent_of(id) })),
            ("/rename", json!({ "id": id, "name": "taken.txt" })),
            ("/trash", json!({ "id": id })),
            ("/delete", json!({ "id": id })),
            ("/star", json!({ "id": id })),
            ("/share", json!({ "id": id })),
            ("/convert", json!({ "id": id })),
            ("/mkdir", json!({ "parent": crate::parent_of(id), "name": "mine" })),
            ("/upload/parts/start", json!({ "parent": crate::parent_of(id), "name": "mine.txt", "size": 4 })),
        ] {
            let a = post(&st, &key, path, &sam, body.clone()).await;
            assert_eq!(a.status, StatusCode::FORBIDDEN, "{path} {body}: {}", a.text);
        }
        let up = put_file(&st, &key, &format!("/upload?parent={folder}&name=mine.txt"), &sam, "mine").await;
        assert_eq!(up.status, StatusCode::FORBIDDEN, "upload into {folder}: {}", up.text);
    }
    // Nothing was touched.
    assert_eq!(std::fs::read_to_string(st.root.join("People/alex/diary.txt")).unwrap(), "alex's harbour diary");
    assert!(!st.root.join("People/alex/mine.txt").exists() && !st.root.join("People/sam/own.txt").exists());

    // The folders that hold everyone's are never taken whole, by anyone: a zip of People
    // would carry every person's folder out with it.
    let owner_token = "t".repeat(64);
    let alex = crate::wallet::tests::sign_in(&st, "alex", ALEX_PASSWORD).await;
    for whole in ["People", "Spaces", "/People/", "Spaces/"] {
        let a = post(&st, &key, "/download", &sam, json!({ "ids": [whole] })).await;
        assert_eq!(a.status, StatusCode::FORBIDDEN, "download {whole}: {}", a.text);
        for home in [&alex, &owner_token] {
            let a = crate::wallet::tests::call(&st, "POST", "/download", home, Some(json!({ "ids": [whole], "zip": true }))).await;
            assert_ne!(a.status, StatusCode::OK, "download {whole} at home: {}", a.text);
            let a = crate::wallet::tests::call(&st, "POST", "/copy", home, Some(json!({ "ids": [whole], "target": "Shared" }))).await;
            assert_ne!(a.status, StatusCode::OK, "copy {whole} at home: {}", a.text);
        }
    }

    // The whole tree, a search of everything, the trash, the stars: only theirs and Shared.
    for path in ["/tree", "/find/text?q=harbour", "/starred", "/spaces", "/shares", "/jobs"] {
        let a = get(&st, &key, path, &sam).await;
        assert_eq!(a.status, StatusCode::OK, "{path}: {}", a.text);
        for theirs in ["own.txt", "beach.jpg", "diary.txt", "route.txt", "plan.txt", "\"id\":\"Projects", "People/owner", "People/alex", "Spaces/trip"] {
            assert!(!a.text.contains(theirs), "{path} shows {theirs}: {}", a.text);
        }
    }
    let found = get(&st, &key, "/find/text?q=harbour", &sam).await;
    assert!(found.text.contains("People/sam/mine.txt") && found.text.contains("Shared/list.txt"), "{}", found.text);
    // Something of Alex's in the trash is not Sam's to see, put back or delete.
    let trashed = crate::wallet::tests::call(&st, "POST", "/trash", &alex, Some(json!({ "id": "People/alex/diary.txt" }))).await;
    assert_eq!(trashed.status, StatusCode::NO_CONTENT, "{}", trashed.text);
    let key_in_trash = std::fs::read_dir(st.root.join(crate::META_DIR).join("trash")).unwrap().flatten().find(|e| e.path().is_dir()).unwrap().file_name().to_string_lossy().to_string();
    assert!(!get(&st, &key, "/tree", &sam).await.text.contains("diary.txt"));
    for path in ["/restore", "/delete"] {
        assert_eq!(post(&st, &key, path, &sam, json!({ "id": format!("trash:{key_in_trash}") })).await.status, StatusCode::FORBIDDEN, "{path}");
    }
    // A shared space is made by someone whose grants reach Spaces: an invite's do not.
    assert_eq!(post(&st, &key, "/spaces/add", &sam, json!({ "name": "Mine", "members": ["alex"] })).await.status, StatusCode::FORBIDDEN);
    // Home's links name disk paths: a member's way in is the core folders, so /home is closed.
    assert_eq!(get(&st, &key, "/home", &sam).await.status, StatusCode::FORBIDDEN);
    let pin = post(&st, &key, "/home/pin", &sam, json!({ "name": "Videos/theirs", "path": st.root.join("People/alex").to_string_lossy() })).await;
    assert_ne!(pin.status, StatusCode::OK, "{}", pin.text);
    let _ = std::fs::remove_dir_all(root);
}

/// Removed from the box: their Castle account opens nothing, and never becomes whoever is
/// given the same name next.
#[tokio::test(flavor = "multi_thread")]
async fn a_removed_members_account_never_comes_in_as_the_next_person_of_that_name() {
    let root = crate::wallet::tests::scratch();
    let (st, key) = a_castle(&root);
    approve(&st, "cloud-sam", "Sam", grants::Grants::door_default());
    let sam = enter(&st, &key, "cloud-sam").await;
    assert_eq!(get(&st, &key, "/me", &sam).await.status, StatusCode::OK);
    let gone = crate::wallet::tests::call(&st, "POST", "/people/remove", &"t".repeat(64), Some(json!({ "id": "sam" }))).await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT, "{}", gone.text);
    assert_eq!(get(&st, &key, "/me", &sam).await.status, StatusCode::UNAUTHORIZED, "their sessions ended");
    assert_eq!(st.door.as_ref().unwrap().member("cloud-sam"), None, "the door forgot the account");
    // Someone else called Sam is added at home: the old account's tickets still open nothing.
    st.people.add("Sam", "first-password-3", people::MEMBER).unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    for app in [true, false] {
        let ticket = door::mint_test_ticket(&key, "home", "cloud-sam", &crate::random_hex(8), now + 60, app);
        let asked = json!({ "mode": if app { "app" } else { "browser" }, "t": ticket, "publicKey": Client::new().key() });
        let req = edge_req(&key, "POST", "/home/api/v1/enter").header(header::CONTENT_TYPE, "application/json").body(Body::from(asked.to_string())).unwrap();
        let res = door::router(st.clone()).oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "app ticket: {app}");
        assert!(res.headers().get(header::SET_COOKIE).is_none());
    }
    // A mapping left by an older box to someone who is gone is refused the same way.
    st.door.as_ref().unwrap().remember("cloud-ghost", Some("nobody-here")).unwrap();
    let ticket = door::mint_test_ticket(&key, "home", "cloud-ghost", &crate::random_hex(8), now + 60, false);
    let asked = json!({ "mode": "browser", "t": ticket, "publicKey": Client::new().key() });
    let req = edge_req(&key, "POST", "/home/api/v1/enter").header(header::CONTENT_TYPE, "application/json").body(Body::from(asked.to_string())).unwrap();
    assert_eq!(door::router(st.clone()).oneshot(req).await.unwrap().status(), StatusCode::FORBIDDEN);
    let _ = std::fs::remove_dir_all(root);
}

/// Looking only: an invite that opens Shared to read changes nothing anywhere.
#[tokio::test(flavor = "multi_thread")]
async fn a_look_only_member_changes_nothing() {
    let root = crate::wallet::tests::scratch();
    let (st, key) = a_castle(&root);
    let look = grants::Grants { storage: grants::StorageGrant { shared: grants::Level::Read, home: grants::Level::None, folders: Vec::new() }, apps: vec![grants::STORAGE.into()] };
    approve(&st, "cloud-sam", "Sam", look);
    let sam = enter(&st, &key, "cloud-sam").await;
    assert_eq!(get(&st, &key, "/file?path=Shared%2Flist.txt", &sam).await.text, "harbour shopping");
    assert_eq!(get(&st, &key, "/list?path=", &sam).await.names(), ["Shared"]);
    for (path, body) in [
        ("/mkdir", json!({ "parent": "Shared", "name": "New" })),
        ("/rename", json!({ "id": "Shared/list.txt", "name": "x.txt" })),
        ("/trash", json!({ "id": "Shared/list.txt" })),
        ("/delete", json!({ "id": "Shared/list.txt" })),
        ("/copy", json!({ "ids": ["Shared/list.txt"], "target": "Shared" })),
        ("/share", json!({ "id": "Shared/list.txt" })),
        ("/spaces/add", json!({ "name": "Mine", "members": [] })),
        ("/mkdir", json!({ "parent": "People/sam", "name": "New" })),
    ] {
        let a = post(&st, &key, path, &sam, body.clone()).await;
        assert_eq!(a.status, StatusCode::FORBIDDEN, "{path} {body}: {}", a.text);
    }
    assert_eq!(put_file(&st, &key, "/upload?parent=Shared&name=a.txt", &sam, "a").await.status, StatusCode::FORBIDDEN);
    assert_eq!(std::fs::read_to_string(st.root.join("Shared/list.txt")).unwrap(), "harbour shopping");
    let _ = std::fs::remove_dir_all(root);
}

/// Every call both routers have, asked by a member with the invite's default grants: the
/// ones a member may make are exactly the ones written down here, and every other one (the
/// drives, settings, Security, the Global log, Machines, the Stable, docked phones, the box's
/// terminal and screen, downloads, torrents, the door's own controls, people admin) is
/// refused before it runs.
#[tokio::test(flavor = "multi_thread")]
async fn everything_that_is_the_boxs_is_refused_to_a_member() {
    let root = crate::wallet::tests::scratch();
    let (st, key) = a_castle(&root);
    approve(&st, "cloud-sam", "Sam", grants::Grants::door_default());
    let sam = enter(&st, &key, "cloud-sam").await;
    let given = grants::Grants::door_default();

    let calls = crate::calls(&st).merge(door::door_calls());
    let mut open: Vec<&str> = Vec::new();
    for path in calls.paths() {
        let need = grants::door_need_of(path).or_else(|| grants::need_of(path));
        let may = match need {
            Some(grants::Need::Anyone) => true,
            Some(grants::Need::Storage(_)) => given.has_app(grants::STORAGE),
            Some(grants::Need::Section(app)) => given.has_app(app),
            Some(grants::Need::Master | grants::Need::Admin) | None => false,
        };
        if may {
            open.push(path);
            continue;
        }
        let asked = path.replace("{id}", "owner").replace("{app}", "money24");
        for method in ["GET", "POST", "PUT"] {
            let a = ask(&st, &key, method, &asked, &sam, Some(json!({}))).await;
            assert_eq!(a.status, StatusCode::FORBIDDEN, "{method} {path} must be refused to a member: {}", a.text);
        }
    }
    open.sort();
    open.dedup();
    let expected = [
        "/apps/{app}/approval", "/backups", "/backups/adopt", "/backups/fits", "/backups/new", "/backups/sample", "/backups/{id}", "/backups/{id}/cancel", "/backups/{id}/file", "/backups/{id}/step", "/backups/{id}/verify", "/calendar", "/calendar/delete", "/calendar/events", "/calendar/export", "/calendar/import", "/calendar/save", "/calendar/skip", "/calendar/upcoming",
        "/comms", "/comms/delete", "/comms/file", "/comms/import", "/comms/search", "/comms/thread",
        "/contacts", "/contacts/delete", "/contacts/duplicates", "/contacts/export", "/contacts/history", "/contacts/import", "/contacts/merge", "/contacts/photo", "/contacts/restore", "/contacts/save",
        "/convert", "/convert/look", "/convert/replace", "/convert/start", "/copy", "/delete", "/door/devices", "/door/devices/enroll", "/download", "/download-progress", "/file", "/find/text", "/handoff", "/jobs", "/jobs/media", "/jobs/media/preview", "/jobs/stop", "/jobs/youtube",
        "/link/down", "/link/up", "/list", "/master", "/me", "/me/folders", "/me/notices", "/mkdir", "/move", "/my-activity", "/people", "/people/password", "/people/rename", "/play", "/rename", "/restore", "/rules",
        "/session", "/session/end", "/share", "/share/end", "/shares", "/signout", "/spaces", "/spaces/add", "/spaces/members", "/spaces/remove", "/star", "/starred", "/stat", "/stats",
        "/theater", "/theater/art", "/theater/cards", "/theater/details", "/theater/download", "/theater/items", "/theater/play", "/theater/search",
        "/thumb", "/trash", "/tree", "/upload", "/upload/parts/start", "/upload/parts/{id}",
    ];
    assert_eq!(open, expected, "what an invited member may call changed: check each new call keeps to the person asking, then write it down here");

    // The ones that matter most, by name, so this reads without the list above.
    for (method, path) in [
        ("GET", "/host/drives"), ("GET", "/host/list?path=%2F"), ("GET", "/host/file?path=%2Fetc%2Fpasswd"), ("POST", "/host/terminal/open"), ("POST", "/host/screen/open"), ("GET", "/host/console"),
        ("GET", "/storage/places"), ("POST", "/storage/place"), ("GET", "/bucket"), ("GET", "/bucket/list"),
        ("GET", "/settings"), ("PUT", "/settings"), ("GET", "/system"), ("GET", "/box"), ("POST", "/box/stop"), ("GET", "/specs"),
        ("GET", "/security"), ("GET", "/security/log"), ("GET", "/security/global"), ("GET", "/security/access"), ("POST", "/security/token/rotate"), ("GET", "/alerts"),
        ("GET", "/watch"), ("GET", "/watch/events"), ("GET", "/sessions"), ("POST", "/sessions/end"),
        ("GET", "/clones"), ("POST", "/clones/start"), ("GET", "/docked"), ("POST", "/docked/input"), ("GET", "/deployments"),
        ("GET", "/downloads"), ("POST", "/downloads/start"), ("GET", "/torrents"), ("GET", "/mullvad"), ("GET", "/network"), ("GET", "/links"), ("POST", "/links/add"),
        ("GET", "/wallet/items"), ("POST", "/wallet/reveal"), ("GET", "/transfers/verify"),
        ("GET", "/door"), ("POST", "/door/invites"), ("POST", "/door/decide"), ("PUT", "/door/page"), ("GET", "/door/apps"),
        ("POST", "/people/add"), ("POST", "/people/remove"), ("POST", "/people/master"), ("GET", "/people/owner/grants"), ("PUT", "/people/sam/grants"), ("POST", "/session/start"),
        ("POST", "/theater/library/add"), ("POST", "/theater/scan"), ("POST", "/theater/edit"),
        ("GET", "/lock"), ("POST", "/lock/unlock"), ("POST", "/lock/list"), ("PUT", "/lock/upload"), ("GET", "/arcade"), ("GET", "/ai"), ("GET", "/phoenix"), ("GET", "/steam"), ("GET", "/presence"), ("GET", "/sites"), ("GET", "/changes"),
    ] {
        let a = ask(&st, &key, method, path, &sam, Some(json!({}))).await;
        assert_eq!(a.status, StatusCode::FORBIDDEN, "{method} {path}: {}", a.text);
    }
    // A member cannot give themselves more, nor rename anyone else.
    assert_eq!(ask(&st, &key, "PUT", "/people/sam/grants", &sam, Some(serde_json::to_value(grants::Grants::home_default()).unwrap())).await.status, StatusCode::FORBIDDEN);
    assert_eq!(post(&st, &key, "/people/rename", &sam, json!({ "id": "owner", "name": "Sam" })).await.status, StatusCode::FORBIDDEN);
    assert_eq!(st.grants.of("sam", true), given);
    // The door says it is a castle to anyone (that is how castle.dogs.red tells an app the box
    // answers), and nothing else without a door session.
    let hello = get(&st, &key, "/hello", "").await;
    assert_eq!((hello.status, hello.body["name"].as_str()), (StatusCode::OK, Some("castle")), "{}", hello.text);
    // The box token and a session started at home do not open the door either.
    for stranger in ["t".repeat(64), crate::wallet::tests::sign_in(&st, "alex", ALEX_PASSWORD).await, String::new()] {
        assert_eq!(get(&st, &key, "/me", &stranger).await.status, StatusCode::UNAUTHORIZED);
    }
    let _ = std::fs::remove_dir_all(root);
}

/// Theater for a member: the libraries their kind of person may see, whatever role the call
/// names, with no word of where the files are; the admins' own library does not exist for
/// them, by any call; and changing Theater stays an admin's.
#[tokio::test(flavor = "multi_thread")]
async fn theater_shows_a_member_only_the_libraries_for_them() {
    let root = crate::wallet::tests::scratch();
    let (st, key) = a_castle(&root);
    for (dir, file) in [("Media/Family", "Picnic.mp4"), ("Media/Private", "Taxes.mp4")] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
        std::fs::write(root.join(dir).join(file), "not really a film").unwrap();
    }
    let family = st.theater.add_library(&root.join("Media/Family"), "videos", "Family", "family").unwrap();
    let private = st.theater.add_library(&root.join("Media/Private"), "videos", "Private", "admins").unwrap();
    st.theater.scan(None);
    let items = st.theater.items(None);
    let id_of = |library: &str| items.iter().find(|i| i.library == library).map(|i| i.id.clone()).unwrap();
    let (picnic, taxes) = (id_of(&family.id), id_of(&private.id));

    approve(&st, "cloud-sam", "Sam", grants::Grants::door_default());
    let mut restricted = grants::Grants::door_default();
    restricted.apps.retain(|app| app != "theater");
    approve(&st, "cloud-jo", "Jo", restricted);
    let sam = enter(&st, &key, "cloud-sam").await;
    let jo = enter(&st, &key, "cloud-jo").await;

    // Without the grant Theater is not theirs at all.
    for path in ["/theater", "/theater/items", "/theater/cards?kind=videos"] {
        assert_eq!(get(&st, &key, path, &jo).await.status, StatusCode::FORBIDDEN, "{path}");
    }
    assert_eq!(post(&st, &key, "/theater/play", &jo, json!({ "id": picnic })).await.status, StatusCode::FORBIDDEN);

    let overview = get(&st, &key, "/theater", &sam).await;
    assert_eq!(overview.status, StatusCode::OK, "{}", overview.text);
    assert!(overview.text.contains("Family") && !overview.text.contains("Private") && !overview.text.contains("Media"), "{}", overview.text);
    // Whatever role the call names, the admins' library is not in the answer.
    for path in ["/theater/items", "/theater/items?library=", "/theater/cards?kind=videos", "/theater/cards?kind=videos&role=Admin", "/theater/cards?kind=videos&role=", "/theater/search?q=taxes&role=Admin", "/theater/search?q=mp4&role=Admin"] {
        let path = if path.ends_with("library=") { format!("{path}{}", private.id) } else { path.to_string() };
        let a = get(&st, &key, &path, &sam).await;
        assert_eq!(a.status, StatusCode::OK, "{path}: {}", a.text);
        assert!(!a.text.contains("Taxes") && !a.text.contains(&taxes) && !a.text.contains("Private"), "{path}: {}", a.text);
    }
    let cards = get(&st, &key, "/theater/cards?kind=videos&role=Admin", &sam).await;
    assert!(cards.text.contains("Picnic"), "{}", cards.text);
    assert!(!get(&st, &key, "/theater/items", &sam).await.text.contains("Picnic.mp4"), "no file paths for a member");
    // Their own library's film plays; the admins' is not there, by any call that names it.
    let play = post(&st, &key, "/theater/play", &sam, json!({ "id": picnic })).await;
    assert_eq!(play.status, StatusCode::OK, "{}", play.text);
    assert_eq!(post(&st, &key, "/theater/download", &sam, json!({ "ids": [picnic] })).await.status, StatusCode::OK);
    for a in [
        post(&st, &key, "/theater/play", &sam, json!({ "id": taxes })).await,
        post(&st, &key, "/theater/download", &sam, json!({ "ids": [picnic, taxes] })).await,
        get(&st, &key, &format!("/theater/details?id={taxes}"), &sam).await,
        get(&st, &key, &format!("/theater/art?id={taxes}&kind=thumb"), &sam).await,
        get(&st, &key, &format!("/theater/art?id={taxes}&kind=poster"), &sam).await,
    ] {
        assert!(a.status == StatusCode::CONFLICT || a.status == StatusCode::NOT_FOUND, "{} {}", a.status, a.text);
        assert!(!a.text.contains("/api/v1/media/") && !a.text.contains("/api/v1/download/"), "{}", a.text);
    }
    // Changing Theater is an admin's.
    for (path, body) in [
        ("/theater/library/add", json!({ "path": root.join("People/alex").to_string_lossy(), "kind": "videos" })),
        ("/theater/library/update", json!({ "id": private.id, "audience": "everyone" })),
        ("/theater/library/remove", json!({ "id": family.id })),
        ("/theater/scan", json!({})),
        ("/theater/edit", json!({ "id": picnic, "title": "Mine" })),
        ("/theater/subtitles", json!({ "id": picnic })),
    ] {
        assert_eq!(post(&st, &key, path, &sam, body).await.status, StatusCode::FORBIDDEN, "{path}");
    }
    // The Owner still sees all of it, paths included.
    let owner = crate::wallet::tests::call(&st, "GET", "/theater/items", &"t".repeat(64), None).await;
    assert!(owner.text.contains("Taxes") && owner.text.contains("Picnic.mp4"), "{}", owner.text);
    let _ = std::fs::remove_dir_all(root);
}

/// Comms and Contacts are each person's own: a member's calls reach theirs whoever they name.
#[tokio::test(flavor = "multi_thread")]
async fn a_members_address_book_and_messages_are_their_own_whoever_they_name() {
    let root = crate::wallet::tests::scratch();
    let (st, key) = a_castle(&root);
    approve(&st, "cloud-sam", "Sam", grants::Grants::door_default());
    let sam = enter(&st, &key, "cloud-sam").await;
    let owner_token = "t".repeat(64);
    let kept = crate::wallet::tests::call(&st, "POST", "/contacts/save", &owner_token, Some(json!({ "person": "owner", "contact": { "name": "The Owner's Banker" } }))).await;
    assert_eq!(kept.status, StatusCode::OK, "{}", kept.text);
    let banker = kept.body["id"].as_str().unwrap().to_string();

    for path in ["/contacts", "/contacts?person=owner", "/contacts/export?person=owner", "/contacts/duplicates?person=owner", "/contacts/history?person=owner", "/comms?person=owner", "/comms/search?person=owner&q=banker"] {
        let a = get(&st, &key, path, &sam).await;
        assert_eq!(a.status, StatusCode::OK, "{path}: {}", a.text);
        assert!(!a.text.contains("Banker"), "{path}: {}", a.text);
    }
    assert_eq!(get(&st, &key, &format!("/contacts/photo?person=owner&id={banker}"), &sam).await.status, StatusCode::NOT_FOUND);
    assert_eq!(get(&st, &key, "/comms/file?person=owner&name=photo.jpg", &sam).await.status, StatusCode::NOT_FOUND);
    // Naming the Owner changes nothing of the Owner's: the card lands in Sam's own book.
    let mine = post(&st, &key, "/contacts/save", &sam, json!({ "person": "owner", "contact": { "name": "Sam's Plumber" } })).await;
    assert_eq!(mine.status, StatusCode::OK, "{}", mine.text);
    let gone = post(&st, &key, "/contacts/delete", &sam, json!({ "person": "owner", "ids": [banker] })).await;
    assert_eq!(gone.body["deleted"], 0, "{}", gone.text);
    assert!(get(&st, &key, "/contacts", &sam).await.text.contains("Plumber"));
    let owners = crate::wallet::tests::call(&st, "GET", "/contacts?person=owner", &owner_token, None).await;
    assert!(owners.text.contains("Banker") && !owners.text.contains("Plumber"), "{}", owners.text);
    let _ = std::fs::remove_dir_all(root);
}
