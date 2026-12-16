//! The storage root through the box's own calls (storage.rs): where ids lead, who may open
//! what, the trash on the root's own drive, and setting and moving the root.

use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use serde_json::json;
use tower::ServiceExt;

use crate::wallet::tests::{call, scratch, sign_in, test_box};
use crate::*;

const OWNER_TOKEN: &str = "tttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttt";

/// A box whose storage root is `<scratch>/files`, with Sam and Alex as members who chose
/// their own passwords. Answers the box, the root, and Sam's and Alex's sessions.
async fn box_with_root() -> (PathBuf, Shared, PathBuf, String, String) {
    let dir = scratch();
    let st = test_box(&dir.join("vault"));
    let root = dir.join("files");
    std::fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    for (name, id) in [("Sam", "sam"), ("Alex", "alex")] {
        st.people.add(name, "first-password-1", people::MEMBER).unwrap();
        std::fs::create_dir_all(st.root.join(PEOPLE_DIR).join(id)).unwrap();
        st.people.set_password(id, "first-password-1", &format!("{id}-password-1")).unwrap();
    }
    st.files.set_root(root.clone(), None).unwrap();
    let people: Vec<(String, String)> = st.people.list().into_iter().map(|p| (p.id, p.name)).collect();
    st.files.ensure_all(&people).unwrap();
    let sam = sign_in(&st, "sam", "sam-password-1").await;
    let alex = sign_in(&st, "alex", "alex-password-1").await;
    (dir, st, root, sam, alex)
}

async fn upload(st: &Shared, bearer: &str, parent: &str, name: &str, body: &'static [u8]) -> StatusCode {
    let parent = parent.replace('/', "%2F");
    let req = Request::builder()
        .method("PUT")
        .uri(format!("/api/v1/upload?parent={parent}&name={name}"))
        .header(header::HOST, "127.0.0.1")
        .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
        .body(Body::from(body))
        .unwrap();
    crate::router(st.clone(), None).oneshot(req).await.unwrap().status()
}

fn ids(body: &serde_json::Value) -> Vec<String> {
    body.as_array().map(|a| a.iter().filter_map(|n| n["id"].as_str().map(str::to_string)).collect()).unwrap_or_default()
}

fn who(person: &str, admin: bool, master: bool, folder: Option<&str>) -> Who {
    Who {
        person: person.into(),
        admin,
        sealed: false,
        space: None,
        first: false,
        spaces: vec![],
        master,
        shut: None,
        grants: (!admin).then(grants::Grants::home_default),
        door: false,
        mode: grants::Mode::Read,
        folder: folder.map(str::to_string),
        on_root: folder.is_some(),
        removed: Vec::new(),
    }
}

#[test]
fn ids_under_user_and_shared_lead_to_the_root_and_the_rest_to_the_vault() {
    let dir = scratch();
    let st = test_box(&dir.join("vault"));
    // No root: everything is the vault, as before.
    assert_eq!(resolve_id(&st, "user/sam/Documents").unwrap(), st.root.join("user/sam/Documents"));
    assert_eq!(resolve_id(&st, "Shared/a.jpg").unwrap(), st.root.join("Shared/a.jpg"));
    let root = dir.join("files");
    std::fs::create_dir_all(&root).unwrap();
    st.files.set_root(root.clone(), None).unwrap();
    assert_eq!(resolve_id(&st, "user/sam/Documents/a.txt").unwrap(), root.join("user/sam/Documents/a.txt"));
    assert_eq!(resolve_id(&st, "shared").unwrap(), root.join("shared"));
    assert_eq!(resolve_id(&st, "shared/Music/song.mp3").unwrap(), root.join("shared/Music/song.mp3"));
    // The vault keeps its own: the Private spaces, the old Shared, anything else.
    assert_eq!(resolve_id(&st, "People/sam/letter.txt").unwrap(), st.root.join("People/sam/letter.txt"));
    assert_eq!(resolve_id(&st, "Shared/a.jpg").unwrap(), st.root.join("Shared/a.jpg"));
    assert_eq!(resolve_id(&st, "users/x").unwrap(), st.root.join("users/x"));
    // The root's own trash is never reachable by id, nor anything hidden.
    assert!(resolve_id(&st, ".castle-trash/x").is_err() && resolve_id(&st, "shared/.castle-trash").is_err());
    assert!(resolve_id(&st, "user/../.castle/token").is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_persons_folder_opens_for_them_alone_an_admin_with_master_included() {
    let sam = who("sam", false, false, Some("sam"));
    let owner = who("owner", true, true, Some("owner"));
    let admin_on = who("alex", true, true, Some("alex"));
    for id in ["user/sam", "user/sam/Documents", "user/sam/Documents/a.txt"] {
        assert!(may_open(&sam, id), "{id}");
        assert!(!may_open(&owner, id) && !may_open(&admin_on, id), "{id} is Sam's alone");
    }
    // Nobody else's folder is even listed, Master or not.
    assert!(may_see(&sam, "user/sam") && !may_see(&owner, "user/sam") && !may_see(&admin_on, "user/sam"));
    assert!(may_see(&sam, "user") && may_see(&sam, "shared"));
    // A folder named like another person's, in other letters, is not theirs either.
    assert!(!may_open(&sam, "user/SAM/x") && !may_open(&sam, "user/alex/x"));
    // The shared folder is everyone's, as Shared is; writing follows the grants.
    assert!(may_open(&sam, "shared/Music/a.mp3") && may_open(&owner, "shared"));
    let mut looking = who("sam", false, false, Some("sam"));
    looking.grants = Some(grants::Grants { storage: grants::StorageGrant { shared: grants::Level::Read, home: grants::Level::Write, folders: vec![] }, apps: vec!["storage".into()] });
    assert!(granted(&looking, "shared/Music/a.mp3", grants::Mode::Read) && !granted(&looking, "shared/Music/a.mp3", grants::Mode::Add));
    assert!(granted(&looking, "user/sam/Documents/a.txt", grants::Mode::Change));
    assert!(!granted(&looking, "user", grants::Mode::Add), "user/ itself is listed, never written");
    // Without a root nothing of this applies: `user` is administrative storage.
    let no_root = who("sam", false, false, None);
    assert!(!may_open(&no_root, "user/sam/x") && !may_see(&no_root, "user"));
}

#[test]
fn folder_grants_on_the_vaults_shared_move_to_the_roots_shared() {
    let g = grants::Grants {
        storage: grants::StorageGrant { shared: grants::Level::None, home: grants::Level::None, folders: vec![grants::Folder { path: "Shared/Photos".into(), mode: grants::Level::Read }, grants::Folder { path: "Spaces/trip".into(), mode: grants::Level::Write }, grants::Folder { path: "SharedX".into(), mode: grants::Level::Read }] },
        apps: vec![],
    };
    let moved = grants::moved_to_shared(&g).unwrap();
    let paths: Vec<&str> = moved.storage.folders.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["shared/Photos", "Spaces/trip", "SharedX"]);
    assert!(grants::moved_to_shared(&moved).is_none(), "once is enough");
    assert!(grants::allows_for(&moved, "sam", true, Some("sam"), &[], "shared/Photos/a.jpg", grants::Mode::Read, true));
    assert!(grants::on_the_way_for(&moved, "sam", true, Some("sam"), &[], "shared"));
}

#[tokio::test(flavor = "multi_thread")]
async fn my_drive_shows_the_eight_folders_and_shared_with_where_they_live() {
    let (dir, st, root, sam, alex) = box_with_root().await;
    let top = call(&st, "GET", "/list?path=", &sam, None).await;
    assert_eq!(top.status, StatusCode::OK, "{}", top.text);
    let listed = ids(&top.body);
    let mut want: Vec<String> = storage::FOLDERS.iter().map(|f| format!("user/sam/{f}")).collect();
    want.push("shared".into());
    assert_eq!(listed, want);
    let tiles = top.body.as_array().unwrap();
    assert_eq!(tiles[7]["tile"], "backups");
    assert_eq!(tiles[8]["tile"], "shared");
    assert_eq!(tiles[8]["name"], "Shared");
    assert_eq!(tiles[0]["place"].as_str().unwrap(), disk_text(&root.join("user/sam/Documents")));
    // No old vault folder shows at the top any more.
    assert!(!listed.iter().any(|id| id == "People" || id == "Spaces" || id == "Shared"));
    // Alex sees Alex's, never Sam's.
    let theirs = ids(&call(&st, "GET", "/list?path=", &alex, None).await.body);
    assert!(theirs.contains(&"user/alex/Music".to_string()) && !theirs.iter().any(|id| id.starts_with("user/sam")));
    // The Owner, with Master always on, is refused Sam's folder and sees only their own.
    let owner_top = ids(&call(&st, "GET", "/list?path=", OWNER_TOKEN, None).await.body);
    assert!(owner_top.contains(&"user/owner/Documents".to_string()) && !owner_top.iter().any(|id| id.starts_with("user/sam")));
    for path in ["/list?path=user%2Fsam%2FDocuments", "/list?path=user%2Fsam", "/stat?path=user%2Fsam%2FDocuments"] {
        let refused = call(&st, "GET", path, OWNER_TOKEN, None).await;
        assert_ne!(refused.status, StatusCode::OK, "{path}: {}", refused.text);
        assert_ne!(call(&st, "GET", path, &alex, None).await.status, StatusCode::OK, "{path}");
    }
    // Listing user/ shows only your own folder.
    assert_eq!(ids(&call(&st, "GET", "/list?path=user", &alex, None).await.body), ["user/alex"]);
    // /me says where the person's own folder and the shared folder are.
    let me = call(&st, "GET", "/me", &sam, None).await;
    assert_eq!(me.body["files"]["home"], "user/sam");
    assert_eq!(me.body["files"]["shared"], "shared");
    assert_eq!(me.body["files"]["private"], "People/sam");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn files_go_into_the_root_and_nothing_is_made_at_the_top() {
    let (dir, st, root, sam, alex) = box_with_root().await;
    assert_eq!(upload(&st, &sam, "user/sam/Documents", "plan.txt", b"the plan").await, StatusCode::OK);
    assert_eq!(std::fs::read(root.join("user/sam/Documents/plan.txt")).unwrap(), b"the plan");
    assert!(!st.root.join("user").exists(), "nothing of it lands in the vault");
    // Alex cannot put anything in Sam's folder, nor read it.
    assert_eq!(upload(&st, &alex, "user/sam/Documents", "x.txt", b"x").await, StatusCode::FORBIDDEN);
    assert_eq!(call(&st, "GET", "/file?path=user%2Fsam%2FDocuments%2Fplan.txt", &alex, None).await.status, StatusCode::FORBIDDEN);
    assert_eq!(call(&st, "GET", "/file?path=user%2Fsam%2FDocuments%2Fplan.txt", OWNER_TOKEN, None).await.status, StatusCode::FORBIDDEN);
    // Nothing is made at My Drive's top, in user/ or beside the eight, even by the Owner.
    for parent in ["", "user", "user/sam"] {
        let made = call(&st, "POST", "/mkdir", &sam, Some(json!({ "parent": parent, "name": "Mine" }))).await;
        assert_eq!(made.status, StatusCode::FORBIDDEN, "{parent}: {}", made.text);
    }
    assert_eq!(call(&st, "POST", "/mkdir", OWNER_TOKEN, Some(json!({ "parent": "", "name": "Mine" }))).await.status, StatusCode::FORBIDDEN);
    assert_eq!(upload(&st, &sam, "user/sam", "loose.txt", b"x").await, StatusCode::FORBIDDEN);
    // The eight folders and shared/ stay where they are.
    for id in ["user/sam/Documents", "shared", "shared/Music", "user/sam"] {
        let trash = call(&st, "POST", "/trash", &sam, Some(json!({ "id": id }))).await;
        assert_ne!(trash.status, StatusCode::NO_CONTENT, "{id}");
        let renamed = call(&st, "POST", "/rename", &sam, Some(json!({ "id": id, "name": "Elsewhere" }))).await;
        assert_ne!(renamed.status, StatusCode::OK, "{id}");
    }
    // Shared is everyone's: Alex adds, Sam reads.
    assert_eq!(upload(&st, &alex, "shared/Pictures", "beach.jpg", b"jpg").await, StatusCode::OK);
    assert_eq!(call(&st, "GET", "/file?path=shared%2FPictures%2Fbeach.jpg", &sam, None).await.text, "jpg");
    // Out of an encrypted Private space a file is copied, never moved (it is opened on the way).
    std::fs::write(st.root.join("People/sam/old.txt"), b"old").unwrap();
    let moved = call(&st, "POST", "/move", &sam, Some(json!({ "id": "People/sam/old.txt", "target": "user/sam/Documents" }))).await;
    assert_eq!(moved.status, StatusCode::CONFLICT, "{}", moved.text);
    // From a space kept as it is, a move from the vault into the root (a rename here; across
    // drives a copy, then the original goes: storage.rs).
    std::fs::create_dir_all(st.root.join("People/owner")).unwrap();
    std::fs::write(st.root.join("People/owner/old.txt"), b"old").unwrap();
    let moved = call(&st, "POST", "/move", OWNER_TOKEN, Some(json!({ "id": "People/owner/old.txt", "target": "user/owner/Documents" }))).await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.text);
    assert_eq!(std::fs::read(root.join("user/owner/Documents/old.txt")).unwrap(), b"old");
    assert!(!st.root.join("People/owner/old.txt").exists());
    // A search from the top finds root files and the Private space both.
    let tree = ids(&call(&st, "GET", "/tree", &sam, None).await.body);
    assert!(tree.contains(&"user/sam/Documents/plan.txt".to_string()) && tree.contains(&"shared/Pictures/beach.jpg".to_string()), "{tree:?}");
    assert!(!tree.iter().any(|id| id.starts_with("user/alex")));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_trash_on_the_root_is_kept_on_its_own_drive() {
    let (dir, st, root, sam, alex) = box_with_root().await;
    assert_eq!(upload(&st, &sam, "user/sam/Music", "song.mp3", b"la la").await, StatusCode::OK);
    assert_eq!(call(&st, "POST", "/trash", &sam, Some(json!({ "id": "user/sam/Music/song.mp3" }))).await.status, StatusCode::NO_CONTENT);
    assert!(!root.join("user/sam/Music/song.mp3").exists());
    // The item is on the root's drive; the record in the vault's .castle.
    let kept: Vec<PathBuf> = std::fs::read_dir(root.join(storage::TRASH_DIR)).unwrap().flatten().map(|e| e.path()).collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(std::fs::read(kept[0].join("song.mp3")).unwrap(), b"la la");
    let key = kept[0].file_name().unwrap().to_string_lossy().to_string();
    assert!(st.root.join(META_DIR).join("trash").join(format!("{key}.json")).is_file());
    // The trash folder is never listed.
    let top = call(&st, "GET", "/list?path=", &sam, None).await;
    assert!(!top.text.contains(".castle-trash"));
    // In Sam's trash, not Alex's.
    let in_trash = |body: &serde_json::Value| body.as_array().unwrap().iter().filter(|n| n["trashed"] == true).count();
    assert_eq!(in_trash(&call(&st, "GET", "/tree", &sam, None).await.body), 1);
    assert_eq!(in_trash(&call(&st, "GET", "/tree", &alex, None).await.body), 0);
    let id = format!("trash:{key}");
    assert_eq!(call(&st, "POST", "/restore", &alex, Some(json!({ "id": id }))).await.status, StatusCode::FORBIDDEN);
    let back = call(&st, "POST", "/restore", &sam, Some(json!({ "id": id }))).await;
    assert_eq!(back.status, StatusCode::OK, "{}", back.text);
    assert_eq!(std::fs::read(root.join("user/sam/Music/song.mp3")).unwrap(), b"la la");
    assert!(!root.join(storage::TRASH_DIR).join(&key).exists());
    // Deleted for good from the trash.
    assert_eq!(call(&st, "POST", "/trash", &sam, Some(json!({ "id": "user/sam/Music/song.mp3" }))).await.status, StatusCode::NO_CONTENT);
    let key = std::fs::read_dir(root.join(storage::TRASH_DIR)).unwrap().flatten().next().unwrap().file_name().to_string_lossy().to_string();
    assert_eq!(call(&st, "POST", "/delete", &sam, Some(json!({ "id": format!("trash:{key}") }))).await.status, StatusCode::NO_CONTENT);
    assert!(!root.join(storage::TRASH_DIR).join(&key).exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn shared_trash_from_before_root_setup_restores_into_current_shared_storage() {
    let (dir, st, root, _, _) = box_with_root().await;
    let key = random_hex(16);
    let slot = trash_dir(&st).join(&key);
    std::fs::create_dir_all(&slot).unwrap();
    std::fs::write(slot.join("photo.jpg"), b"old shared photo").unwrap();
    std::fs::write(trash_dir(&st).join(format!("{key}.json")),
        json!({ "path": "Shared/Deleted folder/photo.jpg", "deleted": 1 }).to_string()).unwrap();
    let answer = call(&st, "POST", "/restore", OWNER_TOKEN, Some(json!({ "id": format!("trash:{key}") }))).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    assert_eq!(answer.body["id"], "shared/photo.jpg");
    assert_eq!(std::fs::read(root.join("shared/photo.jpg")).unwrap(), b"old shared photo");
    assert!(!st.root.join("Shared/photo.jpg").exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn interrupted_reference_update_is_retried_after_the_root_switch() {
    let (dir, st, old, _, _) = box_with_root().await;
    let next = dir.join("next");
    std::fs::create_dir_all(&next).unwrap();
    let pins = st.root.join(META_DIR).join(home::PINS_FILE);
    let place = old.join("shared").join("Music");
    st.stars.toggle("owner", stars::Place::Host, &host::text_of(&place)).unwrap();
    st.files.set_root(next.clone(), Some(old.clone())).unwrap();
    let state_file = st.root.join(META_DIR).join(storage::STATE_FILE);
    assert_eq!(storage::Files::load(state_file.clone(), None).unwrap().pending_carry(), Some((old.clone(), next.clone())));
    std::fs::write(&pins, b"unreadable pin list").unwrap();
    assert!(finish_storage_move(&st).is_err());
    assert!(st.files.pending_carry().is_some());
    std::fs::write(&pins, json!({"owner":{"links":{"Music":host::text_of(&place)}}}).to_string()).unwrap();
    finish_storage_move(&st).unwrap();
    assert!(storage::Files::load(state_file, None).unwrap().pending_carry().is_none());
    assert!(st.stars.mine("owner").host.contains(&host::text_of(&next.join("shared").join("Music"))));
    assert_eq!(PathBuf::from(&home::read_pins(&pins)["owner"].links["Music"]), next.join("shared").join("Music"));
    assert!(finish_storage_move(&st).is_ok());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_person_gets_the_eight_folders_at_once() {
    let (dir, st, root, _sam, _alex) = box_with_root().await;
    let added = call(&st, "POST", "/people/add", OWNER_TOKEN, Some(json!({ "name": "Ana María", "password": "first-password-1" }))).await;
    assert_eq!(added.status, StatusCode::OK, "{}", added.text);
    let id = added.body["person"]["id"].as_str().unwrap().to_string();
    let folder = st.files.folder_of(&id).unwrap();
    assert_eq!(folder, "ana-maria");
    for name in storage::FOLDERS {
        assert!(root.join("user").join(&folder).join(name).is_dir(), "{name}");
        assert!(root.join("shared").join(name).is_dir(), "shared/{name}");
    }
    // A rename keeps the folder.
    st.people.rename(&id, "Ana").unwrap();
    assert_eq!(st.files.folder_of(&id).as_deref(), Some("ana-maria"));
    let _ = std::fs::remove_dir_all(dir);
}

/// Waits for the Owner's last job to end; answers it.
async fn job_ended(st: &Shared) -> jobs::JobView {
    for _ in 0..200 {
        let jobs = st.jobs.list(people::OWNER);
        if let Some(job) = jobs.first().filter(|j| j.state != "running") {
            return job.clone();
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("the move did not end");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_owner_alone_sets_and_moves_the_root_and_bad_places_are_refused() {
    let dir = scratch();
    let st = test_box(&dir.join("vault"));
    st.people.add("Sam", "first-password-1", people::ADMIN).unwrap();
    st.people.set_password("sam", "first-password-1", "sam-password-1").unwrap();
    let sam = sign_in(&st, "sam", "sam-password-1").await;
    let first = dir.join("first");
    let text = |p: &Path| p.to_string_lossy().to_string();
    // An admin who is not the Owner may not.
    let refused = call(&st, "POST", "/storage/root", &sam, Some(json!({ "path": text(&first) }))).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.text);
    // Inside the vault's own folder, the vault itself, or a place that is not there.
    for bad in [st.root.join(META_DIR).join("files"), st.root.clone(), dir.join("not/there/at/all"), PathBuf::from("relative")] {
        let answer = call(&st, "POST", "/storage/root", OWNER_TOKEN, Some(json!({ "path": text(&bad) }))).await;
        assert_eq!(answer.status, StatusCode::CONFLICT, "{}: {}", bad.display(), answer.text);
    }
    assert!(st.files.root().is_none());
    // Set: the layout is made, grants naming Shared now name shared, and it is recorded.
    st.grants.set("sam", grants::Grants { storage: grants::StorageGrant { shared: grants::Level::Read, home: grants::Level::Write, folders: vec![grants::Folder { path: "Shared/Photos".into(), mode: grants::Level::Write }] }, apps: vec![] }).unwrap();
    let set = call(&st, "POST", "/storage/root", OWNER_TOKEN, Some(json!({ "path": text(&first) }))).await;
    assert_eq!(set.status, StatusCode::OK, "{}", set.text);
    let first = first.canonicalize().unwrap();
    assert_eq!(st.files.root().map(|r| r.canonicalize().unwrap()), Some(first.clone()));
    assert!(first.join("user/owner/Backups").is_dir() && first.join("user/sam/Documents").is_dir() && first.join("shared/Games").is_dir());
    assert_eq!(st.grants.kept("sam").unwrap().storage.folders[0].path, "shared/Photos");
    assert!(st.global.entries(50, None).iter().any(|e| e.action == "storage.root-set"));
    std::fs::write(first.join("user/owner/Documents/plan.txt"), b"plan").unwrap();
    // Stars: the Owner's on My Drive's item, and on the same folder through This computer.
    st.stars.toggle("owner", stars::Place::Vault, "user/owner/Documents/plan.txt").unwrap();
    st.stars.toggle("owner", stars::Place::Host, &host::text_of(&first.join("user/owner/Documents"))).unwrap();
    // A folder that already holds other things is not made the root.
    let crowded = dir.join("crowded");
    std::fs::create_dir_all(crowded.join("Films")).unwrap();
    let answer = call(&st, "POST", "/storage/root", OWNER_TOKEN, Some(json!({ "path": text(&crowded), "move": true }))).await;
    assert_eq!(answer.status, StatusCode::CONFLICT, "{}", answer.text);
    assert!(answer.text.contains("Films"), "{}", answer.text);
    // A second root without moving the files is refused: they are in the first.
    let second = dir.join("second");
    let answer = call(&st, "POST", "/storage/root", OWNER_TOKEN, Some(json!({ "path": text(&second) }))).await;
    assert_eq!(answer.status, StatusCode::CONFLICT, "{}", answer.text);
    // A place that already has Castle's folders in it is refused for a move.
    std::fs::create_dir_all(second.join("shared")).unwrap();
    let answer = call(&st, "POST", "/storage/root", OWNER_TOKEN, Some(json!({ "path": text(&second), "move": true }))).await;
    assert_eq!(answer.status, StatusCode::CONFLICT, "{}", answer.text);
    std::fs::remove_dir_all(second.join("shared")).unwrap();
    // Inside the first root is refused too.
    let answer = call(&st, "POST", "/storage/root", OWNER_TOKEN, Some(json!({ "path": text(&first.join("user/owner/Documents/new")), "move": true }))).await;
    assert_eq!(answer.status, StatusCode::CONFLICT, "{}", answer.text);
    // A pin into the root, and a failed download into it (retried after the move).
    let pins = st.root.join(META_DIR).join(home::PINS_FILE);
    let pinned = text(&first.join("user/owner/Documents"));
    std::fs::write(&pins, json!({ "owner": { "links": { "docs": pinned } } }).to_string()).unwrap();
    let failed = downloads::Job {
        id: "j1".into(),
        person: "owner".into(),
        dest: text(&first.join("user/owner/Downloads")),
        state: downloads::State::Failed,
        items: vec![downloads::Item { id: "i1".into(), state: downloads::State::Failed, path: text(&first.join("user/owner/Downloads/a.iso")), ..Default::default() }],
        ..Default::default()
    };
    st.downloader.keep_for_test(failed);
    // Moved: copied, read back, switched; the old copy stays and is listed.
    let moving = call(&st, "POST", "/storage/root", OWNER_TOKEN, Some(json!({ "path": text(&second), "move": true }))).await;
    assert_eq!(moving.status, StatusCode::OK, "{}", moving.text);
    let job = job_ended(&st).await;
    assert_eq!(job.state, "done", "{}", job.error);
    let second = second.canonicalize().unwrap();
    assert_eq!(st.files.root().map(|r| r.canonicalize().unwrap()), Some(second.clone()));
    assert_eq!(std::fs::read(second.join("user/owner/Documents/plan.txt")).unwrap(), b"plan");
    assert_eq!(std::fs::read(first.join("user/owner/Documents/plan.txt")).unwrap(), b"plan", "the old copy stays");
    assert!(st.files.old().iter().any(|p| p.canonicalize().ok() == Some(first.clone())));
    assert!(!st.files.is_moving());
    assert!(st.global.entries(50, None).iter().any(|e| e.action == "storage.root-moved"));
    // The pin and the download name the same places in the new root.
    assert_eq!(PathBuf::from(&home::read_pins(&pins)["owner"].links["docs"]), plain_path(&second).join("user/owner/Documents"));
    let kept = st.downloader.overview("owner").jobs;
    assert_eq!(PathBuf::from(&kept[0].dest), plain_path(&second).join("user/owner/Downloads"));
    assert_eq!(PathBuf::from(&kept[0].items[0].path), plain_path(&second).join("user/owner/Downloads/a.iso"));
    // Every star is where its item is now: My Drive's ids are the root's own, and the star
    // through This computer followed the folder to the new place.
    let mine = st.stars.mine("owner");
    assert!(mine.vault.contains("user/owner/Documents/plan.txt"));
    assert!(mine.host.contains(&host::text_of(&second.join("user/owner/Documents"))), "{:?}", mine.host);
    let tree = call(&st, "GET", "/tree", OWNER_TOKEN, None).await;
    let plan = tree.body.as_array().unwrap().iter().find(|n| n["id"] == "user/owner/Documents/plan.txt").cloned().unwrap();
    assert_eq!(plan["starred"], true);
    let view = call(&st, "GET", "/storage/root", OWNER_TOKEN, None).await;
    assert_eq!(view.body["old"].as_array().unwrap().len(), 1);
    // Listed, the old copy's folders stay closed; so it is let go only once they are gone.
    let early = call(&st, "POST", "/storage/root/forget", OWNER_TOKEN, Some(json!({ "path": view.body["old"][0] }))).await;
    assert_eq!(early.status, StatusCode::CONFLICT, "{}", early.text);
    assert_eq!(st.files.old().len(), 1);
    std::fs::remove_dir_all(first.join("user")).unwrap();
    // Its bin holds everyone's deleted files: still closed, still listed.
    std::fs::create_dir_all(first.join(".castle-trash/sam")).unwrap();
    let early = call(&st, "POST", "/storage/root/forget", OWNER_TOKEN, Some(json!({ "path": view.body["old"][0] }))).await;
    assert_eq!(early.status, StatusCode::CONFLICT, "{}", early.text);
    std::fs::remove_dir_all(first.join(".castle-trash")).unwrap();
    let forgot = call(&st, "POST", "/storage/root/forget", OWNER_TOKEN, Some(json!({ "path": view.body["old"][0] }))).await;
    assert_eq!(forgot.status, StatusCode::OK, "{}", forgot.text);
    assert!(st.files.old().is_empty() && first.join("shared").exists(), "forgetting touches nothing on the disk");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_folder_of_everyones_folders_is_never_taken_whole_and_a_removed_persons_folder_is_no_ones() {
    let (dir, st, root, sam, alex) = box_with_root().await;
    std::fs::write(root.join("user/alex/Documents/secret.txt"), b"alex's").unwrap();
    // Listed, but not downloaded or copied whole: that would carry everyone's folders along.
    for bearer in [sam.as_str(), OWNER_TOKEN] {
        for id in ["user", "People", "Spaces"] {
            let zip = call(&st, "POST", "/download", bearer, Some(json!({ "ids": [id], "zip": true }))).await;
            assert_eq!(zip.status, StatusCode::FORBIDDEN, "{id}: {}", zip.text);
        }
        let copy = call(&st, "POST", "/copy", bearer, Some(json!({ "ids": ["user"], "target": "shared" }))).await;
        assert_eq!(copy.status, StatusCode::FORBIDDEN, "{}", copy.text);
    }
    let listed = call(&st, "GET", "/tree", &sam, None).await;
    assert_eq!(listed.status, StatusCode::OK);
    // Alex keeps a star, a private file and a device signed in; then Alex is removed.
    st.stars.toggle("alex", stars::Place::Vault, "user/alex/Documents/secret.txt").unwrap();
    std::fs::write(st.root.join(PEOPLE_DIR).join("alex/diary.txt"), b"alex's diary").unwrap();
    let gone = call(&st, "POST", "/people/remove", OWNER_TOKEN, Some(json!({ "id": "alex" }))).await;
    assert!(gone.status.is_success(), "{}", gone.text);
    assert!(st.files.folder_of("alex").is_none() && st.people.was_removed("alex"));
    assert_eq!(call(&st, "GET", "/tree", &alex, None).await.status, StatusCode::UNAUTHORIZED, "their devices are signed out");
    // A newcomer called Alex: the same name and login, a new id, and nothing of the old Alex's.
    let added = call(&st, "POST", "/people/add", OWNER_TOKEN, Some(json!({ "name": "Alex", "password": "first-password-1" }))).await;
    assert!(added.status.is_success(), "{}", added.text);
    let id = added.body["person"]["id"].as_str().unwrap().to_string();
    assert_eq!((id.as_str(), &added.body["person"]["login"], &added.body["person"]["name"]), ("alex-2", &json!("alex"), &json!("Alex")));
    assert!(st.stars.mine(&id).vault.is_empty(), "no stars of the old Alex's");
    assert!(st.root.join(PEOPLE_DIR).join(&id).is_dir() && !st.root.join(PEOPLE_DIR).join(&id).join("diary.txt").exists());
    let folder = st.files.folder_of(&id).unwrap();
    assert_ne!(folder, "alex", "the old folder is no one's");
    assert_eq!(std::fs::read(root.join("user/alex/Documents/secret.txt")).unwrap(), b"alex's", "and it stays on the disk");
    // They sign in with the name, as the old Alex did, and choose their own password.
    st.people.set_password(&id, "first-password-1", "alex-password-2").unwrap();
    let newcomer = sign_in(&st, "Alex", "alex-password-2").await;
    let me = call(&st, "GET", "/me", &newcomer, None).await;
    assert_eq!(me.body["person"]["id"], json!(id));
    assert_eq!(me.body["files"]["home"], json!(format!("user/{folder}")));
    assert_eq!(me.body["files"]["private"], json!(format!("People/{id}")));
    for old in ["user/alex/Documents/secret.txt", "People/alex/diary.txt"] {
        let read = call(&st, "GET", &format!("/file?path={}", old.replace('/', "%2F")), &newcomer, None).await;
        assert!(!read.status.is_success(), "{old}: {}", read.text);
    }
    let starred = call(&st, "GET", "/starred", &newcomer, None).await;
    assert!(!starred.text.contains("secret.txt"), "{}", starred.text);
    // An unavailable drive is detected before assigning a new identity.
    st.files.set_ready(false);
    assert!(add_person(&st, "Jamie", "first-password-1", people::MEMBER).is_err());
    st.files.set_ready(true);
    assert!(st.people.get("jamie").is_none() && !st.people.was_removed("jamie"));
    let jamie = add_person(&st, "Jamie", "first-password-1", people::MEMBER).unwrap();
    assert_eq!((jamie.id.as_str(), jamie.login.as_str()), ("jamie", "jamie"));
    // If the drive disappears during provisioning, the rollback still reserves its id.
    let away = dir.join("temporarily-away");
    std::fs::rename(&root, &away).unwrap();
    assert!(add_person(&st, "Blair", "first-password-1", people::MEMBER).is_err());
    std::fs::rename(&away, &root).unwrap();
    assert!(st.people.get("blair").is_none() && st.people.was_removed("blair"));
    assert_eq!(add_person(&st, "Blair", "first-password-1", people::MEMBER).unwrap().id, "blair-2");
    // A box that removed people before removed ids were kept: their People/ folder is what is
    // left. It is not given out, at start or before.
    std::fs::create_dir_all(st.root.join(PEOPLE_DIR).join("robin")).unwrap();
    assert_eq!(add_person(&st, "Robin", "first-password-1", people::MEMBER).unwrap().id, "robin-2");
    std::fs::create_dir_all(st.root.join(PEOPLE_DIR).join("casey")).unwrap();
    retire_leftover_people(&st);
    assert!(st.people.was_removed("casey") && !st.people.was_removed("sam") && !st.people.was_removed("robin-2"));
    std::fs::remove_dir_all(st.root.join(PEOPLE_DIR).join("casey")).unwrap();
    assert_eq!(add_person(&st, "Casey", "first-password-1", people::MEMBER).unwrap().id, "casey-2", "the id stays kept once its folder is gone");
    // A box that removed someone before folders were retired retires theirs at start.
    st.files.assign("left", "Left").unwrap();
    let ids: Vec<String> = st.people.list().into_iter().map(|p| p.id).collect();
    st.files.retire_others(&ids).unwrap();
    assert!(st.files.folder_of("left").is_none() && st.files.folder_of("sam").is_some() && st.files.folder_of(&id).is_some());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn while_a_move_runs_changes_wait_and_its_target_stays_closed_even_after_a_stop() {
    let (dir, st, root, sam, _alex) = box_with_root().await;
    // A move under way: a change waits (409), a read does not.
    assert!(st.files.begin_move());
    assert_eq!(upload(&st, &sam, "user/sam/Documents", "late.txt", b"late").await, StatusCode::CONFLICT);
    let read = call(&st, "GET", "/tree", &sam, None).await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.text);
    // Its target is closed like a root from the moment it is noted.
    let target = dir.join("target");
    std::fs::create_dir_all(target.join("user/sam")).unwrap();
    st.files.set_target(&target).unwrap();
    assert!(st.files.closed_copies().contains(&target));
    st.files.end_move();
    assert_eq!(upload(&st, &sam, "user/sam/Documents", "late.txt", b"late").await, StatusCode::OK, "changes go on once it ends");
    // The box stopped mid-move: at the next start the partial copy is an old copy, kept
    // closed and listed for the Owner to delete.
    let file = st.root.join(META_DIR).join(storage::STATE_FILE);
    let again = storage::Files::open(file.clone(), None).unwrap();
    assert_eq!(again.old(), vec![target.clone()]);
    assert_eq!(again.root(), Some(root.clone()));
    // A move called off before it copied anything leaves no old copy behind.
    again.set_target(&dir.join("nothing")).unwrap();
    again.end_target(None).unwrap();
    assert!(!again.closed_copies().contains(&dir.join("nothing")));
    assert_eq!(storage::Files::open(file, None).unwrap().old(), vec![target]);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_hides_the_folders_they_do_not_use_and_search_still_finds_them() {
    let (dir, st, root, sam, alex) = box_with_root().await;
    assert_eq!(upload(&st, &sam, "user/sam/Games", "save.dat", b"level 9").await, StatusCode::OK);
    let hid = call(&st, "POST", "/me/folders", &sam, Some(json!({ "name": "Games", "hidden": true }))).await;
    assert_eq!(hid.status, StatusCode::OK, "{}", hid.text);
    assert_eq!(hid.body["hidden"], json!(["Games"]));
    assert_eq!(call(&st, "POST", "/me/folders", &sam, Some(json!({ "name": "Shared", "hidden": true }))).await.status, StatusCode::BAD_REQUEST);
    let top = ids(&call(&st, "GET", "/list?path=", &sam, None).await.body);
    assert!(!top.contains(&"user/sam/Games".to_string()) && top.contains(&"user/sam/Music".to_string()), "{top:?}");
    // Still there, still opens, and a search finds what is in it.
    assert!(root.join("user/sam/Games/save.dat").is_file());
    assert_eq!(call(&st, "GET", "/list?path=user%2Fsam%2FGames", &sam, None).await.status, StatusCode::OK);
    assert!(ids(&call(&st, "GET", "/tree", &sam, None).await.body).contains(&"user/sam/Games/save.dat".to_string()));
    // Sam's alone: Alex still sees all eight.
    assert_eq!(ids(&call(&st, "GET", "/list?path=", &alex, None).await.body).len(), 9);
    assert_eq!(call(&st, "GET", "/me", &sam, None).await.body["files"]["hidden"], json!(["Games"]));
    let shown = call(&st, "POST", "/me/folders", &sam, Some(json!({ "name": "Games", "hidden": false }))).await;
    assert_eq!(shown.body["hidden"], json!([]));
    assert!(ids(&call(&st, "GET", "/list?path=", &sam, None).await.body).contains(&"user/sam/Games".to_string()));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shared_space_still_reaches_its_members_alone_once_there_is_a_root() {
    let (dir, st, _root, sam, alex) = box_with_root().await;
    let made = call(&st, "POST", "/spaces/add", &sam, Some(json!({ "name": "Trip", "members": ["owner"] }))).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.text);
    std::fs::write(st.root.join("Spaces/trip/beach.jpg"), b"jpg").unwrap();
    // My Drive's top is still the eight and Shared: the space is not listed there.
    assert!(!ids(&call(&st, "GET", "/list?path=", &sam, None).await.body).iter().any(|id| id.starts_with("Spaces")));
    // Its members find it, and what is in it, in search and Recent, and /me names it.
    for bearer in [sam.as_str(), OWNER_TOKEN] {
        let tree = ids(&call(&st, "GET", "/tree", bearer, None).await.body);
        assert!(tree.contains(&"Spaces/trip".to_string()) && tree.contains(&"Spaces/trip/beach.jpg".to_string()), "{tree:?}");
        assert_eq!(call(&st, "GET", "/me", bearer, None).await.body["files"]["spaces"], json!([{ "id": "Spaces/trip", "name": "Trip" }]));
    }
    // Alex is not a member: nothing of it, anywhere.
    let tree = ids(&call(&st, "GET", "/tree", &alex, None).await.body);
    assert!(!tree.iter().any(|id| id.starts_with("Spaces")), "{tree:?}");
    assert_eq!(call(&st, "GET", "/me", &alex, None).await.body["files"]["spaces"], json!([]));
    assert_eq!(call(&st, "GET", "/list?path=Spaces%2Ftrip", &alex, None).await.status, StatusCode::FORBIDDEN);
    let found = call(&st, "GET", "/find/text?q=jpg", &alex, None).await;
    assert!(!found.text.contains("Spaces/trip"), "{}", found.text);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_backup_into_a_persons_folder_lands_on_the_storage_root_and_is_found_there() {
    let (dir, st, root, sam, _alex) = box_with_root().await;
    // Not beside everyone's folders: inside one of the eight.
    for parent in ["", "user", "user/sam"] {
        let refused = call(&st, "POST", "/backups/new", &sam, Some(json!({ "parent": parent, "folder": "Phone", "filesTotal": 1, "bytesTotal": 5 }))).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{parent}: {}", refused.text);
    }
    let made = call(&st, "POST", "/backups/new", &sam, Some(json!({ "parent": "user/sam/Backups", "folder": "Phone", "filesTotal": 1, "bytesTotal": 5 }))).await;
    assert_eq!(made.status, StatusCode::OK, "{}", made.text);
    assert!(root.join("user/sam/Backups/Phone").is_dir(), "the job's folder is made on the root");
    assert!(!st.root.join("user").exists(), "nothing named user is made in the vault");
    // The file goes up as any upload does, and the job finds it where it landed.
    assert_eq!(upload(&st, &sam, "user/sam/Backups/Phone", "a.txt", b"hello").await, StatusCode::OK);
    let id = made.body["id"].as_str().unwrap();
    let body = json!({ "path": "a.txt", "size": 5, "sha256": "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824", "md5": "5d41402abc4b2a76b9719d911017c592" });
    let kept = call(&st, "POST", &format!("/backups/{id}/file"), &sam, Some(body)).await;
    assert_eq!(kept.status, StatusCode::OK, "{}", kept.text);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_type_given_to_the_root_or_a_folder_above_it_does_not_take_everyones_files_offline() {
    let dir = scratch();
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    // A box whose rules keep the Owner's system marks, as the daemon's do.
    let base = std::sync::Arc::try_unwrap(test_box(&dir.join("vault"))).ok().expect("a fresh box");
    let rules = std::sync::Arc::new(rules::Rules::open(None, &base.root).with_marks(base.root.join(META_DIR).join("marks.json")));
    let st: Shared = std::sync::Arc::new(AppState { rules, ..base });
    let root = dir.join("files");
    std::fs::create_dir_all(&root).unwrap();
    st.files.set_root(root.clone(), None).unwrap();
    st.files.ensure_all(&[("owner".into(), "Owner".into())]).unwrap();
    std::fs::write(root.join("user/owner/Documents/plan.txt"), b"plan").unwrap();
    // The folder above the root, then the root itself, typed as system (as the box's own
    // folder types file could): looked at again, the files are still there to open.
    for marked in [dir.clone(), root.clone()] {
        st.rules.mark_system(&marked, true).unwrap();
        watch_root(&st);
        assert!(st.files.is_ready(), "{}", marked.display());
        let listed = call(&st, "GET", "/list?path=user%2Fowner%2FDocuments", OWNER_TOKEN, None).await;
        assert_eq!(listed.status, StatusCode::OK, "{}", listed.text);
        assert!(listed.text.contains("plan.txt"), "{}", listed.text);
        st.rules.mark_system(&marked, false).unwrap();
    }
    // A drive that goes away is still noticed, and its coming back.
    let away = dir.join("away");
    std::fs::rename(&root, &away).unwrap();
    watch_root(&st);
    assert!(!st.files.is_ready());
    std::fs::rename(&away, &root).unwrap();
    watch_root(&st);
    assert!(st.files.is_ready());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_persons_folder_opens_for_the_owner_alone() {
    let (dir, st, root, sam, _alex) = box_with_root().await;
    std::fs::write(root.join("user/alex/Documents/notes.txt"), b"alex's notes").unwrap();
    let gone = call(&st, "POST", "/people/remove", OWNER_TOKEN, Some(json!({ "id": "alex" }))).await;
    assert!(gone.status.is_success(), "{}", gone.text);
    // The Owner sees it at My Drive's top, named as removed, and opens what is in it.
    let top = call(&st, "GET", "/list?path=", OWNER_TOKEN, None).await;
    let tile = top.body.as_array().unwrap().iter().find(|n| n["id"] == "user/alex").cloned();
    assert_eq!(tile.map(|t| t["name"].clone()), Some(json!("alex (removed)")), "{}", top.text);
    let read = call(&st, "GET", "/file?path=user%2Falex%2FDocuments%2Fnotes.txt", OWNER_TOKEN, None).await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.text);
    assert!(ids(&call(&st, "GET", "/tree", OWNER_TOKEN, None).await.body).contains(&"user/alex/Documents/notes.txt".to_string()));
    // It stays where it is: the folder itself is not deleted or moved from Castle.
    assert!(!call(&st, "POST", "/trash", OWNER_TOKEN, Some(json!({ "id": "user/alex" }))).await.status.is_success());
    // Nobody else: not Sam, and not a newcomer of the same name.
    let added = call(&st, "POST", "/people/add", OWNER_TOKEN, Some(json!({ "name": "Alex", "password": "first-password-1" }))).await;
    let id = added.body["person"]["id"].as_str().unwrap().to_string();
    st.people.set_password(&id, "first-password-1", "alex-password-2").unwrap();
    let newcomer = sign_in(&st, "Alex", "alex-password-2").await;
    for bearer in [sam.as_str(), newcomer.as_str()] {
        let read = call(&st, "GET", "/file?path=user%2Falex%2FDocuments%2Fnotes.txt", bearer, None).await;
        assert!(!read.status.is_success(), "{}", read.text);
        assert!(!call(&st, "GET", "/list?path=", bearer, None).await.text.contains("(removed)"));
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_move_does_not_start_while_the_roots_drive_is_away() {
    let (dir, st, root, _sam, _alex) = box_with_root().await;
    let next = dir.join("next");
    let text = |p: &Path| p.to_string_lossy().to_string();
    let untouched = |st: &Shared| {
        assert_eq!(st.files.root(), Some(root.clone()));
        assert!(st.files.closed_copies().is_empty() && !st.files.is_moving());
        assert!(!next.exists(), "nothing is made in the new place");
    };
    // Known to be away (the half-minute look found it gone).
    st.files.set_ready(false);
    let answer = call(&st, "POST", "/storage/root", OWNER_TOKEN, Some(json!({ "path": text(&next), "move": true }))).await;
    assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE, "{}", answer.text);
    untouched(&st);
    // Gone since the last look: the old root is looked at again before anything is copied.
    st.files.set_ready(true);
    let away = dir.join("away");
    std::fs::rename(&root, &away).unwrap();
    let answer = call(&st, "POST", "/storage/root", OWNER_TOKEN, Some(json!({ "path": text(&next), "move": true }))).await;
    assert_eq!(answer.status, StatusCode::CONFLICT, "{}", answer.text);
    untouched(&st);
    std::fs::rename(&away, &root).unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn storage_settings_written_at_once_from_several_places_are_all_kept() {
    let dir = scratch();
    std::fs::create_dir_all(dir.join("files")).unwrap();
    let file = dir.join(storage::STATE_FILE);
    let files = std::sync::Arc::new(storage::Files::load(file.clone(), None).unwrap());
    files.set_root(dir.join("files"), None).unwrap();
    let people: Vec<(String, String)> = (0..6).map(|n| (format!("p{n}"), format!("P{n}"))).collect();
    std::thread::scope(|s| {
        let f = files.clone();
        s.spawn(move || {
            for n in 0..40 {
                f.set_hidden("p0", "Games", n % 2 == 0).unwrap();
            }
        });
        let f = files.clone();
        let people = people.clone();
        s.spawn(move || {
            for _ in 0..40 {
                f.ensure_all(&people).unwrap();
            }
        });
        let f = files.clone();
        let dir = dir.clone();
        s.spawn(move || {
            for n in 0..40 {
                f.set_target(&dir.join(format!("target-{n}"))).unwrap();
                f.end_target(None).unwrap();
            }
            f.set_target(&dir.join("last")).unwrap();
        });
    });
    // What is on the disk is what the box holds: no write put back an older copy.
    let read = storage::Files::load(file, None).unwrap();
    assert_eq!(read.root(), files.root());
    assert_eq!(read.assigned_people(), files.assigned_people());
    assert_eq!(read.assigned_people().len(), 6);
    assert_eq!(read.hidden_of("p0"), files.hidden_of("p0"));
    assert_eq!(read.closed_copies(), vec![dir.join("last")]);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_was_deleted_from_the_vaults_own_folders_before_the_root_comes_back_into_documents() {
    let (dir, st, root, _, _) = box_with_root().await;
    // The vault's Archive folder is still there, but no longer shown in My Drive.
    std::fs::create_dir_all(st.root.join("Archive")).unwrap();
    for (path, body) in [("notes.txt", "loose notes"), ("Archive/old.txt", "an old file")] {
        let key = random_hex(16);
        let slot = trash_dir(&st).join(&key);
        std::fs::create_dir_all(&slot).unwrap();
        std::fs::write(slot.join(name_of(path)), body).unwrap();
        std::fs::write(trash_dir(&st).join(format!("{key}.json")), json!({ "path": path, "deleted": 1 }).to_string()).unwrap();
        let answer = call(&st, "POST", "/restore", OWNER_TOKEN, Some(json!({ "id": format!("trash:{key}") }))).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
        assert_eq!(answer.body["id"], json!(format!("user/owner/Documents/{}", name_of(path))));
        assert_eq!(std::fs::read_to_string(root.join("user/owner/Documents").join(name_of(path))).unwrap(), body);
    }
    assert!(!st.root.join("notes.txt").exists() && !st.root.join("Archive/old.txt").exists());
    let _ = std::fs::remove_dir_all(dir);
}
