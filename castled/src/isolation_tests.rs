//! Several made-up people in one castle, through the real routers (the private one and the public
//! door): what each must never learn of the others. Every check is made from both sides, and each
//! "sees nothing" has something there to be seen: the person it belongs to does see it.
//!
//! `owner` is at home (a session on the private router); `mom`, `third` and `guest` came in by an
//! invite, with a session at the door on a device of their own. Files are in a scratch vault.

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::grants::{Grants, Level};
use crate::member_tests::{approve, ask, enter, get, post, put_file};
use crate::tests::test_box_with_door;
use crate::wallet::tests::{Answer, call, scratch};
use crate::{META_DIR, Shared, people};

const MIB: usize = 1 << 20;

struct Castle {
    dir: PathBuf,
    st: Shared,
    key: Vec<u8>,
    /// Sessions: the owner's at home, the others' at the door.
    owner: String,
    mom: String,
    third: String,
    guest: String,
}

impl Castle {
    async fn new() -> Self {
        let dir = scratch();
        let vault = dir.join("vault");
        std::fs::create_dir_all(&vault).unwrap();
        // castle.dogs.red is a dead address on this computer: nothing here calls it.
        let (st, key) = test_box_with_door(&vault, "http://127.0.0.1:9", None);
        std::fs::create_dir_all(st.root.join("People/owner")).unwrap();
        std::fs::write(st.root.join("People/owner/own.txt"), "the owner's own note").unwrap();
        std::fs::write(st.root.join("Shared/list.txt"), "harbour shopping").unwrap();
        // The way in is the invite's default, except the guest, who may only look at Shared.
        let mut look = Grants::door_default();
        look.storage.home = Level::None;
        look.apps = vec!["storage".into()];
        for (name, grants) in [("Mom", Grants::door_default()), ("Third", Grants::door_default()), ("Guest", look)] {
            let id = name.to_lowercase();
            assert_eq!(approve(&st, &format!("cloud-{id}"), name, grants), id);
        }
        let owner = home(&st, people::OWNER);
        let mom = enter(&st, &key, "cloud-mom").await;
        let third = enter(&st, &key, "cloud-third").await;
        let guest = enter(&st, &key, "cloud-guest").await;
        Self { dir, st, key, owner, mom, third, guest }
    }

    /// Transfers is not in an invite's default sections: given to Mom and Third, so that what it
    /// shows them can be checked.
    fn give_transfers(&self) {
        for person in ["mom", "third"] {
            let mut grants = Grants::door_default();
            grants.apps.push("transfers".into());
            self.st.grants.set(person, grants).unwrap();
        }
    }

    /// A call by the owner, at home.
    async fn own(&self, method: &str, path: &str, body: Option<Value>) -> Answer {
        call(&self.st, method, path, &self.owner, body).await
    }

    /// The owner makes "Family" with Mom in it, and puts a file there. Answers its folder's id.
    async fn family(&self) -> String {
        let made = self.own("POST", "/spaces/add", Some(json!({ "name": "Family", "members": ["mom"] }))).await;
        assert_eq!(made.status, StatusCode::OK, "{}", made.text);
        assert_eq!((&made.body["members"], &made.body["managers"]), (&json!(["owner", "mom"]), &json!(["owner"])));
        let folder = format!("Spaces/{}", made.body["id"].as_str().unwrap());
        assert_eq!(put_home(&self.st, &self.owner, &folder, "plan.txt", b"the family plan".to_vec()).await, StatusCode::OK);
        folder
    }
}

impl Drop for Castle {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A session at home (the private router) for someone on the box.
fn home(st: &Shared, person: &str) -> String {
    st.sessions.start("at home", person, None).unwrap().secret
}

fn enc(id: &str) -> String {
    id.replace('/', "%2F").replace(' ', "%20")
}

async fn put_home(st: &Shared, bearer: &str, parent: &str, name: &str, bytes: Vec<u8>) -> StatusCode {
    let req = Request::builder()
        .method("PUT")
        .uri(format!("/api/v1/upload?parent={}&name={name}", enc(parent)))
        .header(header::HOST, "127.0.0.1")
        .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
        .body(Body::from(bytes))
        .unwrap();
    crate::router(st.clone(), None).oneshot(req).await.unwrap().status()
}

/// Opens a link that needs no session (a download, a share), on the private router.
async fn open_link(st: &Shared, url: &str) -> (StatusCode, String) {
    let req = Request::builder().uri(url).header(header::HOST, "127.0.0.1").body(Body::empty()).unwrap();
    let res = crate::router(st.clone(), None).oneshot(req).await.unwrap();
    let status = res.status();
    (status, String::from_utf8_lossy(&axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap()).to_string())
}

/// A download link asked for at home, not opened yet.
async fn link_for(st: &Shared, bearer: &str, id: &str) -> String {
    let link = call(st, "POST", "/download", bearer, Some(json!({ "ids": [id] }))).await;
    assert_eq!(link.status, StatusCode::OK, "{}", link.text);
    link.body["url"].as_str().unwrap().to_string()
}

/// Whether `text` holds `word`, in any case.
fn says(text: &str, word: &str) -> bool {
    text.to_lowercase().contains(&word.to_lowercase())
}

/// Everything kept under `dir`, files and their names.
fn kept_under(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            kept_under(&path, out);
        } else {
            let bytes = std::fs::read(&path).unwrap_or_default();
            out.push((path, bytes));
        }
    }
}

// ---- 1. Transfers and activity ----

#[tokio::test(flavor = "multi_thread")]
async fn nobody_sees_anothers_transfers_or_activity_either_way() {
    let c = Castle::new().await;
    let (st, key) = (&c.st, &c.key[..]);
    assert_eq!(get(st, key, "/transfers", &c.mom).await.status, StatusCode::FORBIDDEN);
    assert_eq!(get(st, key, "/my-activity", &c.mom).await.body, json!([]), "her own activity is hers with nothing given");
    c.give_transfers();
    // Mom, at the door: one up, one down. The owner, at home: the same, and one into Shared.
    let up = put_file(st, key, "/upload?parent=People%2Fmom%2FDocuments&name=mom-tax.pdf", &c.mom, "mom's tax").await;
    assert_eq!(up.status, StatusCode::OK, "{}", up.text);
    let link = post(st, key, "/download", &c.mom, json!({ "ids": ["People/mom/Documents/mom-tax.pdf"] })).await;
    assert_eq!(link.status, StatusCode::OK, "{}", link.text);
    let url = link.body["url"].as_str().unwrap();
    let saved = get(st, key, &url[url.find("/api/v1").unwrap() + "/api/v1".len()..], &c.mom).await;
    assert_eq!(saved.text, "mom's tax");
    assert_eq!(put_home(st, &c.owner, "People/owner", "owner-will.pdf", b"the owner's will".to_vec()).await, StatusCode::OK);
    assert_eq!(put_home(st, &c.owner, "Shared", "owner-flyer.pdf", b"a flyer".to_vec()).await, StatusCode::OK);
    assert_eq!(open_link(st, &link_for(st, &c.owner, "People/owner/owner-will.pdf").await).await.1, "the owner's will");

    for path in ["/transfers", "/my-activity", "/transfers?person=mom", "/transfers?person=owner", "/my-activity?limit=500"] {
        let (owner, mom, third) = (c.own("GET", path, None).await, get(st, key, path, &c.mom).await, get(st, key, path, &c.third).await);
        assert_eq!((owner.status, mom.status, third.status), (StatusCode::OK, StatusCode::OK, StatusCode::OK), "{path}");
        assert!(!says(&owner.text, "mom-tax"), "{path}: the owner is shown Mom's: {}", owner.text);
        assert!(!says(&mom.text, "owner-"), "{path}: Mom is shown the owner's: {}", mom.text);
        assert!(!says(&third.text, "mom-tax") && !says(&third.text, "owner-"), "{path}: {}", third.text);
    }
    // Their own are there: one up and one down each, and the owner's second up.
    let count = |a: &Value, kind: &str| a.as_array().unwrap().iter().filter(|r| r["kind"] == kind).count();
    let (owner, mom) = (c.own("GET", "/my-activity", None).await.body, get(st, key, "/my-activity", &c.mom).await.body);
    assert_eq!((count(&mom, "upload"), count(&mom, "download")), (1, 1), "{mom}");
    assert_eq!((count(&owner, "upload"), count(&owner, "download")), (2, 1), "{owner}");
    let rows = |a: &Value| a["history"].as_array().unwrap().iter().map(|r| r["person"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(rows(&get(st, key, "/transfers", &c.mom).await.body), ["mom", "mom"]);
    assert_eq!(rows(&c.own("GET", "/transfers", None).await.body), ["owner", "owner", "owner"]);

    // Choosing to keep them private is not itself told to anyone, or written in the record.
    assert_eq!(post(st, key, "/transfers/private", &c.mom, json!({ "private": true })).await.status, StatusCode::OK);
    let record = std::fs::read_to_string(st.root.join(META_DIR).join("security/activity.log")).unwrap_or_default();
    assert!(!says(&record, "transfers.private") && !says(&record, "transfers/private"), "{record}");
    assert_eq!(get(st, key, "/my-activity", &c.mom).await.body.as_array().unwrap().len(), 2, "and hers are still hers");
}

/// Under a storage root a person's folder is named after them, not after their id, and the two can
/// differ. What is theirs is told by the folder that is really theirs.
#[tokio::test(flavor = "multi_thread")]
async fn transfers_follow_the_folder_that_is_really_the_persons() {
    let c = Castle::new().await;
    let st = &c.st;
    c.give_transfers();
    let root = c.dir.join("files");
    // A folder called `mom` is there already, nobody's: Mom's own gets another name.
    std::fs::create_dir_all(root.join("user/mom")).unwrap();
    st.files.set_root(root.canonicalize().unwrap(), None).unwrap();
    st.files.ensure_all(&st.people.list().into_iter().map(|p| (p.id, p.name)).collect::<Vec<_>>()).unwrap();
    let folder = st.files.folder_of("mom").unwrap();
    assert_ne!(folder, "mom", "or this checks nothing");

    let up = put_file(st, &c.key, &format!("/upload?parent=user%2F{folder}%2FDocuments&name=letter.txt"), &c.mom, "dear all").await;
    assert_eq!(up.status, StatusCode::OK, "{}", up.text);
    for path in ["/transfers", "/my-activity"] {
        let hers = get(st, &c.key, path, &c.mom).await;
        assert!(says(&hers.text, "letter.txt"), "{path}: her own is hers to see: {}", hers.text);
        assert!(!says(&hers.text, c.dir.file_name().unwrap().to_str().unwrap()), "{path}: no disk path: {}", hers.text);
        assert!(!says(&c.own("GET", path, None).await.text, "letter.txt"), "{path}");
        assert!(!says(&get(st, &c.key, path, &c.third).await.text, "letter.txt"), "{path}");
    }
}

// ---- 2. A shared space ("Family") ----

#[tokio::test(flavor = "multi_thread")]
async fn a_shared_space_is_its_members_and_its_managers_alone() {
    let c = Castle::new().await;
    let (st, key) = (&c.st, &c.key[..]);
    let family = c.family().await;
    let plan = format!("{}%2Fplan.txt", enc(&family));

    // Mom opens it at the door with the invite's grants, no folder grant besides, and adds to it.
    assert!(st.grants.of("mom", true).storage.folders.is_empty());
    let me = get(st, key, "/me", &c.mom).await;
    assert_eq!(me.body["spaces"], json!([{ "id": family, "name": "Family" }]), "the app has it to show: {}", me.text);
    assert_eq!(get(st, key, &format!("/list?path={}", enc(&family)), &c.mom).await.names(), ["plan.txt"]);
    assert_eq!(get(st, key, &format!("/file?path={plan}"), &c.mom).await.text, "the family plan");
    let up = put_file(st, key, &format!("/upload?parent={}&name=recipe.txt", enc(&family)), &c.mom, "soup").await;
    assert_eq!(up.status, StatusCode::OK, "{}", up.text);
    assert_eq!(c.own("GET", &format!("/file?path={}%2Frecipe.txt", enc(&family)), None).await.text, "soup");

    // Someone who is not in it: not its files, not its name.
    for who in [&c.third, &c.guest] {
        for path in [format!("/list?path={}", enc(&family)), format!("/file?path={plan}")] {
            let refused = get(st, key, &path, who).await;
            assert_eq!(refused.status, StatusCode::FORBIDDEN, "{path}: {}", refused.text);
        }
        // Asked about by name, it is answered as a file that is not there would be.
        let (real, made_up) = (get(st, key, &format!("/stat?path={plan}"), who).await, get(st, key, "/stat?path=Spaces%2Ffamily%2Fno-such.txt", who).await);
        assert_eq!((real.status, &real.text), (made_up.status, &made_up.text));
        assert!(!real.status.is_success());
        let up = put_file(st, key, &format!("/upload?parent={}&name=x.txt", enc(&family)), who, "x").await;
        assert_eq!(up.status, StatusCode::FORBIDDEN);
        assert_eq!(get(st, key, "/me", who).await.body["spaces"], json!([]));
        for path in ["/list?path=", "/tree"] {
            let seen = get(st, key, path, who).await;
            assert!(seen.status == StatusCode::OK && !says(&seen.text, "family"), "{path}: {}", seen.text);
        }
    }

    // A member who is not a manager says nothing about who is in it, at the door or at home; nor
    // does someone outside it.
    let add = json!({ "id": "family", "members": ["owner", "mom", "third"] });
    assert_eq!(post(st, key, "/spaces/members", &c.mom, add.clone()).await.status, StatusCode::FORBIDDEN);
    for person in ["mom", "third"] {
        let refused = call(st, "POST", "/spaces/members", &home(st, person), Some(add.clone())).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{person}: {}", refused.text);
    }
    assert_eq!(st.spaces.get("family").unwrap().members, ["owner", "mom"]);

    // Never by link, whoever asks (a link from before that was the rule: spaces.rs tests).
    for bearer in [c.owner.clone(), home(st, "mom")] {
        let refused = call(st, "POST", "/share", &bearer, Some(json!({ "id": format!("{family}/plan.txt") }))).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.text);
    }
    assert_eq!(c.own("GET", "/shares", None).await.body, json!([]));

    // The manager may. Taken out again, the links someone had to what is in it end with it.
    assert_eq!(c.own("POST", "/spaces/members", Some(add)).await.status, StatusCode::OK);
    assert_eq!(get(st, key, &format!("/file?path={plan}"), &c.third).await.text, "the family plan");
    let link = link_for(st, &home(st, "third"), &format!("{family}/plan.txt")).await;
    let out = c.own("POST", "/spaces/members", Some(json!({ "id": "family", "members": ["owner", "mom"] }))).await;
    assert_eq!(out.status, StatusCode::OK, "{}", out.text);
    assert_eq!(get(st, key, &format!("/file?path={plan}"), &c.third).await.status, StatusCode::FORBIDDEN);
    assert_eq!(open_link(st, &link).await.0, StatusCode::NOT_FOUND);

    // Mom is taken off the box: she is in no space's lists, and her way in is closed.
    let gone = c.own("POST", "/people/remove", Some(json!({ "id": "mom" }))).await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT, "{}", gone.text);
    let kept: Value = serde_json::from_slice(&std::fs::read(st.root.join(META_DIR).join("spaces.json")).unwrap()).unwrap();
    assert_eq!((&kept["spaces"][0]["members"], &kept["spaces"][0]["managers"]), (&json!(["owner"]), &json!(["owner"])), "{kept}");
    assert_eq!(get(st, key, "/me", &c.mom).await.status, StatusCode::UNAUTHORIZED);
}

// ---- 3. World (Shared) ----

#[tokio::test(flavor = "multi_thread")]
async fn world_is_to_look_in_until_more_is_given() {
    let c = Castle::new().await;
    let (st, key) = (&c.st, &c.key[..]);
    for who in [&c.mom, &c.third, &c.guest] {
        let read = get(st, key, "/file?path=Shared%2Flist.txt", who).await;
        assert_eq!((read.status, read.text.as_str()), (StatusCode::OK, "harbour shopping"));
        assert!(get(st, key, "/list?path=Shared", who).await.names().contains(&"list.txt".to_string()));
        assert_eq!(put_file(st, key, "/upload?parent=Shared&name=new.txt", who, "new").await.status, StatusCode::FORBIDDEN);
        assert_eq!(put_file(st, key, "/upload?parent=Shared&name=list.txt", who, "other").await.status, StatusCode::FORBIDDEN);
        // Deleting is POST /trash; there is no DELETE on a file at all.
        assert_eq!(ask(st, key, "DELETE", "/file?path=Shared%2Flist.txt", who, None).await.status, StatusCode::METHOD_NOT_ALLOWED);
        for (path, body) in [
            ("/trash", json!({ "id": "Shared/list.txt" })),
            ("/rename", json!({ "id": "Shared/list.txt", "name": "mine.txt" })),
            ("/move", json!({ "id": "Shared/list.txt", "target": "People/mom" })),
        ] {
            let refused = post(st, key, path, who, body).await;
            assert_eq!(refused.status, StatusCode::FORBIDDEN, "{path}: {}", refused.text);
        }
    }
    let there: Vec<String> = std::fs::read_dir(st.root.join("Shared")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into()).collect();
    assert_eq!(there, ["list.txt"]);
    assert_eq!(std::fs::read_to_string(st.root.join("Shared/list.txt")).unwrap(), "harbour shopping");

    // Given on purpose, to Mom alone.
    let mut more = Grants::door_default();
    more.storage.shared = Level::Write;
    assert_eq!(c.own("PUT", "/people/mom/grants", Some(json!(more))).await.status, StatusCode::OK);
    assert_eq!(put_file(st, key, "/upload?parent=Shared&name=new.txt", &c.mom, "new").await.status, StatusCode::OK);
    assert_eq!(put_file(st, key, "/upload?parent=Shared&name=two.txt", &c.third, "two").await.status, StatusCode::FORBIDDEN);
}

/// Less given: the links someone has already asked for end with it, wherever they are signed in,
/// and so do the share links they made. Their session at home is theirs and stays.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_taken_back_closes_the_links_made_with_it() {
    let c = Castle::new().await;
    let st = &c.st;
    let at_home = home(st, "mom");
    let link = link_for(st, &at_home, "Shared/list.txt").await;
    // Only what they may change is theirs to share by link: their own file, not World's.
    let refused = call(st, "POST", "/share", &at_home, Some(json!({ "id": "Shared/list.txt" }))).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.text);
    std::fs::write(st.root.join("People/mom/note.txt"), "mom's note").unwrap();
    let shared = call(st, "POST", "/share", &at_home, Some(json!({ "id": "People/mom/note.txt" }))).await;
    assert_eq!(shared.status, StatusCode::OK, "{}", shared.text);
    let shared = shared.body["url"].as_str().unwrap().to_string();
    assert_eq!(open_link(st, &shared).await, (StatusCode::OK, "mom's note".into()));

    let mut less = Grants::door_default();
    less.storage.shared = Level::None;
    less.storage.home = Level::None;
    assert_eq!(c.own("PUT", "/people/mom/grants", Some(json!(less))).await.status, StatusCode::OK);
    assert_eq!(open_link(st, &link).await.0, StatusCode::NOT_FOUND, "a link asked for at home");
    assert_eq!(open_link(st, &shared).await.0, StatusCode::NOT_FOUND, "a share link");
    assert_eq!(get(st, &c.key, "/me", &c.mom).await.status, StatusCode::UNAUTHORIZED, "the door's session");
    assert_eq!(call(st, "GET", "/me", &at_home, None).await.status, StatusCode::OK, "the one at home");
    assert_eq!(get(st, &c.key, "/me", &c.third).await.status, StatusCode::OK, "nobody else's");
}

// ---- 4. Theater ----

#[tokio::test(flavor = "multi_thread")]
async fn theater_never_says_where_anything_is_on_the_box() {
    let c = Castle::new().await;
    let (st, key) = (&c.st, &c.key[..]);
    let films = c.dir.join("drive-bay-seven").join("Films");
    let music = c.dir.join("drive-bay-seven").join("Songs");
    for dir in [&films, &music.join("Ada")] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(films.join("Picnic (2019).mp4"), "not really a film").unwrap();
    std::fs::write(films.join("Picnic (2019).en.srt"), "1\n00:00:01,000 --> 00:00:02,000\nHello\n").unwrap();
    std::fs::write(music.join("Ada").join("Picnic Song.mp3"), "not really a song").unwrap();
    for (path, kind) in [(&films, "movies"), (&music, "music")] {
        // Straight to the library: the call for it needs a box that may open the whole computer.
        st.theater.add_library(path, kind, "", "everyone").unwrap();
    }
    st.theater.scan(None);
    let film = st.theater.items(None).into_iter().find(|i| i.kind == "movie").expect("the film was found");
    assert!(film.path.contains("drive-bay-seven") && film.subtitles.len() == 1, "there is something to hide");

    for path in ["/theater", "/theater/items", "/theater/cards?kind=movies", "/theater/cards?kind=music", "/theater/search?q=picnic", "/theater/search?q=picnic&role=Admin"] {
        for who in [&c.mom, &c.third] {
            let seen = get(st, key, path, who).await;
            assert_eq!(seen.status, StatusCode::OK, "{path}: {}", seen.text);
            for hidden in ["drive-bay-seven", ".srt", ".mp4", ".mp3", c.dir.file_name().unwrap().to_str().unwrap()] {
                assert!(!says(&seen.text, hidden), "{path} says {hidden}: {}", seen.text);
            }
            if path != "/theater" {
                let there = if path.contains("music") { "Ada" } else { "Picnic" };
                assert!(says(&seen.text, there), "{path} shows it all the same: {}", seen.text);
            }
        }
        assert_eq!(get(st, key, path, &c.guest).await.status, StatusCode::FORBIDDEN, "{path}: not given Theater");
    }
    assert!(says(&c.own("GET", "/theater/items", None).await.text, "drive-bay-seven"), "the owner, who keeps the libraries, is told");

    // A library is never someone's own folder or the castle's: not even for the owner.
    std::fs::create_dir_all(st.root.join("People/mom/Videos")).unwrap();
    for path in ["People", "People/mom", "People/mom/Videos", META_DIR, ".castle/security"] {
        let refused = st.theater.add_library(&st.root.join(path), "videos", "", "everyone");
        assert!(refused.is_err_and(|why| why.contains("cannot be added")), "{path}");
    }
    assert_eq!(c.own("GET", "/theater", None).await.body["libraries"].as_array().unwrap().len(), 2);

    // Keeping the libraries is an admin's.
    for (path, body) in [
        ("/theater/scan", json!({})),
        ("/theater/edit", json!({ "id": film.id, "title": "Mine" })),
        ("/theater/library/add", json!({ "path": films.to_str().unwrap(), "kind": "movies", "name": "", "audience": "everyone" })),
        ("/theater/library/update", json!({ "id": film.library, "audience": "admins" })),
        ("/theater/library/remove", json!({ "id": film.library })),
    ] {
        assert_eq!(post(st, key, path, &c.mom, body.clone()).await.status, StatusCode::FORBIDDEN, "{path} at the door");
        assert_eq!(call(st, "POST", path, &home(st, "mom"), Some(body)).await.status, StatusCode::FORBIDDEN, "{path} at home");
    }
}

// ---- 5. The meter, and who else is here ----

#[tokio::test(flavor = "multi_thread")]
async fn the_meter_and_the_list_of_people_tell_nothing_of_anyone_else() {
    let c = Castle::new().await;
    let (st, key) = (&c.st, &c.key[..]);
    let before = get(st, key, "/stats", &c.mom).await;
    assert_eq!((before.status, &before.body["quota"]), (StatusCode::OK, &Value::Null), "{}", before.text);

    let owner_before = c.own("GET", "/stats", None).await.body;
    assert_eq!(put_home(st, &c.owner, "People/owner", "film.bin", vec![7; MIB]).await, StatusCode::OK);
    lock_up(&c, "Zebrafish.bin", &vec![9; MIB]).await;
    assert_eq!(get(st, key, "/stats", &c.mom).await.text, before.text, "a MiB of the owner's, and one in Lock, do not show");
    let owner_after = c.own("GET", "/stats", None).await.body;
    assert!(owner_after["quota"].as_u64().unwrap() > 0);
    assert_eq!(owner_after["used"].as_u64().unwrap() - owner_before["used"].as_u64().unwrap(), MIB as u64, "the owner's own moves by the file, and does not count Lock");

    // It does move with what is hers.
    let up = put_file(st, key, "/upload?parent=People%2Fmom&name=a.txt", &c.mom, "12345").await;
    assert_eq!(up.status, StatusCode::OK, "{}", up.text);
    let after = get(st, key, "/stats", &c.mom).await.body;
    assert_eq!(after["used"].as_u64().unwrap(), before.body["used"].as_u64().unwrap() + 5);

    // Who is here: themselves, until they share a space with someone.
    let ids = |body: &Value| {
        let mut ids: Vec<String> = body["people"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap().to_string()).collect();
        ids.sort();
        ids
    };
    for (who, id) in [(&c.mom, "mom"), (&c.third, "third"), (&c.guest, "guest")] {
        let seen = get(st, key, "/people", who).await;
        assert_eq!(seen.status, StatusCode::OK);
        assert_eq!(ids(&seen.body), [id], "{}", seen.text);
    }
    c.family().await;
    assert_eq!(ids(&get(st, key, "/people", &c.mom).await.body), ["mom", "owner"]);
    let third = get(st, key, "/people", &c.third).await;
    assert!(ids(&third.body) == ["third"] && !says(&third.text, "mom"), "{}", third.text);
    assert_eq!(ids(&c.own("GET", "/people", None).await.body), ["guest", "mom", "owner", "third"], "the owner sees who is in the castle");
}

// ---- 6. Lock ----

const PASS: &str = "seven brass herons wait by the canal";

/// Puts one file in the owner's Lock: set up and opened the first time, for the owner's session.
async fn lock_up(c: &Castle, name: &str, plain: &[u8]) {
    let unlock = || c.own("POST", "/lock/unlock", Some(json!({ "passphrase": PASS })));
    if c.own("POST", "/lock/list", Some(json!({ "path": "" }))).await.status != StatusCode::OK {
        let begun = c.own("POST", "/lock/setup/begin", Some(json!({ "passphrase": PASS }))).await;
        assert_eq!(begun.status, StatusCode::OK, "{}", begun.text);
        let sure = json!({ "pendingId": begun.body["pendingId"], "recoveryKey": begun.body["recoveryKey"] });
        assert_eq!(c.own("POST", "/lock/setup/confirm", Some(sure)).await.status, StatusCode::NO_CONTENT);
        assert_eq!(unlock().await.status, StatusCode::OK);
    }
    let body = [json!({ "path": name, "mime": "application/octet-stream" }).to_string().as_bytes(), b"\n", plain].concat();
    let put = Request::builder()
        .method("PUT")
        .uri("/api/v1/lock/upload")
        .header(header::HOST, "127.0.0.1")
        .header(header::AUTHORIZATION, format!("Bearer {}", c.owner))
        .body(Body::from(body))
        .unwrap();
    assert_eq!(crate::router(c.st.clone(), None).oneshot(put).await.unwrap().status(), StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn lock_is_the_owners_alone_and_leaves_no_trace_of_what_is_in_it() {
    let c = Castle::new().await;
    let (st, key) = (&c.st, &c.key[..]);
    let folders = [st.root.clone()];
    lock_up(&c, "first.bin", b"first").await;
    assert!(st.changes.run(&folders, META_DIR));
    let secret = "Zebrafish-holiday.txt";
    let inside = "quetzal marmalade";
    lock_up(&c, secret, inside.as_bytes()).await;
    std::fs::write(st.root.join("Shared/seen-change.txt"), "an ordinary file").unwrap();
    assert!(st.changes.run(&folders, META_DIR));

    let listed = c.own("POST", "/lock/list", Some(json!({ "path": "" }))).await;
    assert!(says(&listed.text, secret), "the owner has it: {}", listed.text);
    let ticket = c.own("POST", "/lock/ticket", Some(json!({ "path": secret }))).await.body["ticket"].as_str().unwrap().to_string();
    assert_eq!(open_link(st, &format!("/api/v1/lock/open/{ticket}")).await, (StatusCode::OK, inside.into()));

    // Open for the owner right now, and shut to everyone else: at the door, at home, with the
    // right passphrase.
    let at_home = home(st, "mom");
    for path in [
        "/lock/unlock", "/lock/list", "/lock/ticket", "/lock/mkdir", "/lock/rename", "/lock/delete", "/lock/verify", "/lock/close", "/lock/recover",
        "/lock/setup/begin", "/lock/setup/confirm",
    ] {
        let body = json!({ "passphrase": PASS, "path": secret, "to": "x", "recoveryKey": "x", "pendingId": "x" });
        for (who, bearer) in [("mom", &c.mom), ("third", &c.third), ("guest", &c.guest)] {
            let refused = post(st, key, path, bearer, body.clone()).await;
            assert_eq!(refused.status, StatusCode::FORBIDDEN, "{who} {path}: {}", refused.text);
            assert!(!says(&refused.text, "zebrafish"));
        }
        assert_eq!(call(st, "POST", path, &at_home, Some(body)).await.status, StatusCode::FORBIDDEN, "at home: {path}");
    }
    assert_eq!(get(st, key, "/lock", &c.mom).await.status, StatusCode::FORBIDDEN);
    assert_eq!(put_file(st, key, "/lock/upload", &c.mom, "{\"path\":\"x\",\"mime\":\"\"}\nx").await.status, StatusCode::FORBIDDEN);
    assert_eq!(c.own("POST", "/lock/list", Some(json!({ "path": "" }))).await.status, StatusCode::OK, "none of that shut the owner's");

    // No other part of the castle has heard of it, whoever asks; not even the owner's own lists.
    // Text is looked for before names are: the words searched for are ours, not a trace.
    for q in ["zebrafish", "quetzal"] {
        let found = c.own("GET", &format!("/find/text?q={q}"), None).await;
        assert_eq!((found.status, found.body["results"].as_array().map(Vec::len)), (StatusCode::OK, Some(0)), "{}", found.text);
    }
    st.access.flush();
    for path in ["/transfers", "/my-activity", "/security/access?limit=500", "/security", "/changes", "/list?path=", "/tree", "/people", "/me"] {
        let own = c.own("GET", path, None).await;
        assert_eq!(own.status, StatusCode::OK, "{path}: {}", own.text);
        let hers = get(st, key, path, &c.mom).await;
        for (text, whose) in [(&own.text, "the owner's"), (&hers.text, "Mom's")] {
            assert!(!says(text, "zebrafish-holiday") && !text.contains(&ticket), "{whose} {path}: {text}");
        }
    }
    for path in [".castle", ".castle/lock"] {
        assert!(!c.own("GET", &format!("/list?path={}", enc(path)), None).await.status.is_success(), "{path}");
    }
    let calls = c.own("GET", "/security/access?limit=500", None).await;
    assert!(says(&calls.text, "\"/lock\""), "that Lock was used is in the access log: {}", calls.text);
    let changes = serde_json::to_string(&st.changes.overview(&folders)).unwrap();
    assert!(says(&changes, "seen-change.txt") && !says(&changes, "zebrafish"), "{changes}");

    // Nor is it in any file of the castle's, by name, by ticket, or as it was.
    st.access.flush();
    let mut files = Vec::new();
    kept_under(&st.root, &mut files);
    assert!(files.len() > 10, "there is something to look in");
    for (path, bytes) in &files {
        let name = path.to_string_lossy();
        assert!(!says(&name, "zebrafish") && !name.contains(&ticket), "{name}");
        for hidden in ["Zebrafish-holiday", inside, ticket.as_str(), PASS] {
            assert!(!bytes.windows(hidden.len()).any(|w| w == hidden.as_bytes()), "{name} holds {hidden}");
        }
    }
}

// ---- A session that ended ----

/// The door says which it was: time alone (the app goes back in by itself), or someone's decision.
#[tokio::test(flavor = "multi_thread")]
async fn only_a_session_that_ran_out_is_said_to_have_expired() {
    let c = Castle::new().await;
    let (st, key) = (&c.st, &c.key[..]);
    let id = |bearer: &str| st.sessions.inspect_door(bearer).unwrap().id;
    let day = Duration::from_secs(24 * 60 * 60 + 1);

    st.sessions.backdate_created(&id(&c.mom), day);
    let ran_out = get(st, key, "/me", &c.mom).await;
    assert_eq!((ran_out.status, &ran_out.body["expired"]), (StatusCode::UNAUTHORIZED, &json!(true)), "{}", ran_out.text);

    st.sessions.end(&id(&c.third)).unwrap();
    let ended = get(st, key, "/me", &c.third).await;
    assert_eq!((ended.status, &ended.body["expired"]), (StatusCode::UNAUTHORIZED, &Value::Null), "{}", ended.text);

    // It ran out, and then the way in was taken back: a decision.
    st.sessions.backdate_created(&id(&c.guest), day);
    assert_eq!(get(st, key, "/me", &c.guest).await.body["expired"], true);
    assert_eq!(c.own("POST", "/people/remove", Some(json!({ "id": "guest" }))).await.status, StatusCode::NO_CONTENT);
    let taken = get(st, key, "/me", &c.guest).await;
    assert_eq!((taken.status, &taken.body["expired"]), (StatusCode::UNAUTHORIZED, &Value::Null), "{}", taken.text);
}

// ---- 7. Mom onboarding synthetic acceptance suite ----

fn named_box(root: &Path, castle: &str, key: Vec<u8>, cloud: &str) -> Shared {
    std::fs::create_dir_all(root).unwrap();
    let base = crate::wallet::tests::test_box(root);
    let meta = root.join(META_DIR);
    let cfg = crate::door::Config {
        name: castle.into(),
        url: format!("https://castle.dogs.red/{castle}"),
        origin: "https://castle.dogs.red".into(),
        bind: crate::door::DEFAULT_BIND.parse().unwrap(),
        cloud: cloud.into(),
        keys: vec![key],
        apps: None,
        uplink: false,
        owner: None,
        title: None,
    };
    let door = std::sync::Arc::new(crate::door::Door::open(cfg, &meta));
    let mut st = std::sync::Arc::try_unwrap(base).ok().expect("unique test box");
    st.door = Some(door);
    std::sync::Arc::new(st)
}

/// Full approved non-admin onboarding: join device -> Owner decide -> browser cookie sign-in
/// -> second device approval & revocation -> deny closes sessions, share links, and waiting devices.
#[tokio::test(flavor = "multi_thread")]
async fn mom_onboarding_invite_device_signin_and_revocation() {
    use crate::door::devices::tests::{Client, body as json_body};
    use crate::tests::edge_req;
    use axum::{Json as AxumJson, Router, routing::{get as axum_get, post as axum_post}};

    let decisions = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let dec_ref = decisions.clone();
    let cloud_app = Router::new()
        .route(
            "/api/door/box/requests",
            axum_get(|| async {
                AxumJson(json!({
                    "requests": [
                        { "person": "cloud-mom", "name": "Mom", "handle": "mom", "status": "pending", "role": "member", "invite": "inv-mom" },
                        { "person": "cloud-stranger", "name": "Stranger", "handle": "stranger", "status": "pending", "role": "member", "invite": "inv-stranger" }
                    ]
                }))
            }),
        )
        .route("/api/door/box/invites", axum_get(|| async { AxumJson(json!({ "invites": [] })) }))
        .route(
            "/api/door/box/decide",
            axum_post(move |AxumJson(v): AxumJson<Value>| {
                let dec_ref = dec_ref.clone();
                async move {
                    dec_ref.lock().unwrap().push(v);
                    AxumJson(json!({ "ok": true }))
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cloud_url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, cloud_app).await.unwrap() });

    let dir = scratch();
    let (st, key) = test_box_with_door(&dir.join("vault"), &cloud_url, None);
    let owner = home(&st, people::OWNER);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();

    // 1. Mom's first device shows itself with a join-only ticket.
    let phone1 = Client::new();
    let join_t = crate::door::mint_test_ticket_of(&key, "home", "cloud-mom", &crate::random_hex(8), now + 60, Some("join"));
    let joined = phone1.enter(&st, &key, "join", &join_t).await;
    assert_eq!(joined.status(), StatusCode::ACCEPTED);
    assert!(st.sessions.list(None).iter().all(|s| !s.door), "join ticket never creates a door session");

    // Stranger also shows a joining device, then is denied: their waiting device must be cleared.
    let stranger_dev = Client::new();
    let stranger_t = crate::door::mint_test_ticket_of(&key, "home", "cloud-stranger", &crate::random_hex(8), now + 60, Some("join"));
    assert_eq!(stranger_dev.enter(&st, &key, "join", &stranger_t).await.status(), StatusCode::ACCEPTED);
    let deny_stranger = call(&st, "POST", "/door/decide", &owner, Some(json!({ "person": "cloud-stranger", "approve": false }))).await;
    assert_eq!(deny_stranger.status, StatusCode::OK, "{}", deny_stranger.text);
    let after_deny = call(&st, "GET", "/door", &owner, None).await;
    let stranger_req = after_deny.body["requests"].as_array().unwrap().iter().find(|r| r["person"] == "cloud-stranger").unwrap();
    assert!(stranger_req["joiningDevice"].is_null(), "denied joiner's waiting device must be cleared: {stranger_req}");

    // 2. Owner sees Mom's joiningDevice in GET /door; approving without device id is refused 409.
    let mom_req = after_deny.body["requests"].as_array().unwrap().iter().find(|r| r["person"] == "cloud-mom").unwrap();
    let device_id = mom_req["joiningDevice"]["id"].as_str().unwrap().to_string();
    assert_eq!(mom_req["joiningDevice"]["code"], crate::door::devices::code_of(&phone1.key()));
    let no_dev = call(&st, "POST", "/door/decide", &owner, Some(json!({ "person": "cloud-mom", "approve": true }))).await;
    assert_eq!(no_dev.status, StatusCode::CONFLICT, "cannot approve unseen device");

    let approved = call(&st, "POST", "/door/decide", &owner, Some(json!({ "person": "cloud-mom", "approve": true, "device": device_id }))).await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.text);
    assert_eq!(approved.body["person"], "mom");

    // 3. Mom signs in via browser ticket on Phone 1 -> receives __Secure-castle cookie scoped to /home/.
    let browser_t = crate::door::mint_test_ticket(&key, "home", "cloud-mom", &crate::random_hex(8), now + 60, false);
    let entered = phone1.enter(&st, &key, "browser", &browser_t).await;
    assert_eq!(entered.status(), StatusCode::OK);
    let cookie = entered.headers().get(header::SET_COOKIE).unwrap().to_str().unwrap().to_string();
    assert!(cookie.starts_with("__Secure-castle=") && cookie.contains("Path=/home/") && cookie.contains("HttpOnly") && cookie.contains("Secure") && cookie.contains("SameSite=Strict"), "{cookie}");
    let cookie_pair = cookie.split(';').next().unwrap().to_string();
    let enter_body = json_body(entered).await;
    let sid = enter_body["sessionId"].as_str().unwrap().to_string();

    // Authenticated signed browser call works as non-admin with World read-only and home write.
    let req_me = edge_req(&key, "GET", "/home/api/v1/me")
        .header(header::COOKIE, &cookie_pair)
        .header("castle-proof", phone1.proof(&sid, "GET", "/home/api/v1/me", ""))
        .body(Body::empty())
        .unwrap();
    let res_me = crate::door::router(st.clone()).oneshot(req_me).await.unwrap();
    assert_eq!(res_me.status(), StatusCode::OK);
    let me = json_body(res_me).await;
    assert_eq!((me["admin"].as_bool(), me["door"].as_bool()), (Some(false), Some(true)));
    assert_eq!((me["grants"]["storage"]["shared"].as_str(), me["grants"]["storage"]["home"].as_str()), (Some("read"), Some("write")));

    // 4. Mom's second unknown device (Phone 2) waits (202) until Owner allows it, then works, then stops on revoke.
    let phone2 = Client::new();
    let app_t = crate::door::mint_test_ticket(&key, "home", "cloud-mom", &crate::random_hex(8), now + 60, true);
    assert_eq!(phone2.enter(&st, &key, "app", &app_t).await.status(), StatusCode::ACCEPTED);
    let dev_list = call(&st, "GET", "/door/devices", &owner, None).await;
    let pending2 = dev_list.body["pending"].as_array().unwrap().iter().find(|d| d["person"] == "mom").unwrap();
    let dev2_id = pending2["id"].as_str().unwrap().to_string();
    assert_eq!(pending2["code"], crate::door::devices::code_of(&phone2.key()));
    assert_eq!(call(&st, "POST", "/door/devices", &owner, Some(json!({ "action": "allow", "id": dev2_id, "person": "mom" }))).await.status, StatusCode::OK);

    let app_t2 = crate::door::mint_test_ticket(&key, "home", "cloud-mom", &crate::random_hex(8), now + 60, true);
    let enter2 = phone2.enter(&st, &key, "app", &app_t2).await;
    assert_eq!(enter2.status(), StatusCode::OK);
    let enter2_body = json_body(enter2).await;
    let tok2 = enter2_body["session"].as_str().unwrap().to_string();
    let sid2 = enter2_body["sessionId"].as_str().unwrap().to_string();
    assert_eq!(call(&st, "POST", "/door/devices", &owner, Some(json!({ "action": "revoke", "id": dev2_id, "person": "mom" }))).await.status, StatusCode::OK);
    let after_rev = edge_req(&key, "GET", "/home/api/v1/me")
        .header(header::AUTHORIZATION, format!("Bearer {tok2}"))
        .header("castle-proof", phone2.proof(&sid2, "GET", "/home/api/v1/me", ""))
        .body(Body::empty())
        .unwrap();
    assert_eq!(crate::door::router(st.clone()).oneshot(after_rev).await.unwrap().status(), StatusCode::UNAUTHORIZED);

    // 5. Denying Mom via POST /door/decide closes her sessions, external share links, and waiting devices immediately.
    std::fs::write(st.root.join("People/mom/note.txt"), "mom's note").unwrap();
    let share_req = edge_req(&key, "POST", "/home/api/v1/share")
        .header(header::COOKIE, &cookie_pair)
        .header(header::ORIGIN, "https://castle.dogs.red")
        .header(header::CONTENT_TYPE, "application/json")
        .header("castle-proof", phone1.proof(&sid, "POST", "/home/api/v1/share", r#"{"id":"People/mom/note.txt"}"#))
        .body(Body::from(r#"{"id":"People/mom/note.txt"}"#))
        .unwrap();
    let share_res = crate::door::router(st.clone()).oneshot(share_req).await.unwrap();
    assert_eq!(share_res.status(), StatusCode::OK);
    let share_url = json_body(share_res).await["url"].as_str().unwrap().to_string();
    assert_eq!(open_link(&st, &share_url).await, (StatusCode::OK, "mom's note".into()));

    // Queue a pending 3rd device before denying Mom.
    let phone3 = Client::new();
    let app_t3 = crate::door::mint_test_ticket(&key, "home", "cloud-mom", &crate::random_hex(8), now + 60, true);
    assert_eq!(phone3.enter(&st, &key, "app", &app_t3).await.status(), StatusCode::ACCEPTED);

    let denied_mom = call(&st, "POST", "/door/decide", &owner, Some(json!({ "person": "cloud-mom", "approve": false }))).await;
    assert_eq!(denied_mom.status, StatusCode::OK, "{}", denied_mom.text);
    // Phone 1 cookie session is dead, share link is dead, Phone 3 is purged from pending.
    let dead_me = edge_req(&key, "GET", "/home/api/v1/me")
        .header(header::COOKIE, &cookie_pair)
        .header("castle-proof", phone1.proof(&sid, "GET", "/home/api/v1/me", ""))
        .body(Body::empty())
        .unwrap();
    assert_eq!(crate::door::router(st.clone()).oneshot(dead_me).await.unwrap().status(), StatusCode::UNAUTHORIZED);
    assert_eq!(open_link(&st, &share_url).await.0, StatusCode::NOT_FOUND, "external share link ends when non-admin is denied");
    let dev_after = call(&st, "GET", "/door/devices", &owner, None).await;
    assert!(!dev_after.body["pending"].as_array().unwrap().iter().any(|d| d["person"] == "mom"), "waiting devices cleared on deny: {}", dev_after.text);

    let _ = std::fs::remove_dir_all(&dir);
}

/// Two-person only Shared Space (Owner + Mom) vs Third member, anti-enumeration oracles, and
/// complete revocation of Mom from the Shared Space without leaking to Third or breaking World.
#[tokio::test(flavor = "multi_thread")]
async fn mom_two_person_shared_space_vs_third_member_and_revocation() {
    let c = Castle::new().await;
    let (st, key) = (&c.st, &c.key[..]);
    let family = c.family().await;
    let plan = format!("{family}/plan.txt");
    let plan_q = enc(&plan);

    // Mom works inside two-person Family space: upload, star, download link, trash a draft.
    assert_eq!(put_file(st, key, &format!("/upload?parent={}&name=draft.txt", enc(&family)), &c.mom, "mom draft").await.status, StatusCode::OK);
    assert_eq!(post(st, key, "/star", &c.mom, json!({ "id": plan })).await.status, StatusCode::OK);
    let mom_dl = post(st, key, "/download", &c.mom, json!({ "ids": [plan] })).await;
    assert_eq!(mom_dl.status, StatusCode::OK, "{}", mom_dl.text);
    let mom_dl_url = mom_dl.body["url"].as_str().unwrap().to_string();
    assert_eq!(post(st, key, "/trash", &c.mom, json!({ "id": format!("{family}/draft.txt") })).await.status, StatusCode::NO_CONTENT);
    let trash_id = get(st, key, "/tree", &c.mom).await.body.as_array().unwrap().iter().find(|n| n["name"] == "draft.txt" && n["trashed"] == true).unwrap()["id"].as_str().unwrap().to_string();

    // Anti-oracle checks:
    // 1. Third probing POST /spaces/remove on existing non-empty `family` vs nonexistent space gets IDENTICAL 403.
    let rm_real = post(st, key, "/spaces/remove", &c.third, json!({ "id": "family" })).await;
    let rm_fake = post(st, key, "/spaces/remove", &c.third, json!({ "id": "no-such-space" })).await;
    assert_eq!((rm_real.status, &rm_real.text), (StatusCode::FORBIDDEN, &rm_fake.text), "spaces/remove must not leak space existence");

    // 2. Mom (a member of Family) probing POST /spaces/add with name "Family" cannot enumerate whether `third` exists.
    let add_real = post(st, key, "/spaces/add", &c.mom, json!({ "name": "Family", "members": ["third"] })).await;
    let add_fake = post(st, key, "/spaces/add", &c.mom, json!({ "name": "Family", "members": ["nobody-here"] })).await;
    assert_eq!((add_real.status, &add_real.text), (StatusCode::FORBIDDEN, &add_fake.text), "spaces/add must not enumerate box users");

    // 3. Third sees zero trace in /spaces, /me, /people, /tree, /find/text, /stats (even after large upload in Family).
    let third_stats_before = get(st, key, "/stats", &c.third).await.text;
    assert_eq!(put_home(st, &c.owner, &family, "big.bin", vec![5; MIB]).await, StatusCode::OK);
    assert_eq!(get(st, key, "/stats", &c.third).await.text, third_stats_before, "Family uploads do not move Third's stats");
    assert_eq!(get(st, key, "/spaces", &c.third).await.body, json!([]));
    assert!(!says(&get(st, key, "/find/text?q=family", &c.third).await.text, "plan.txt"));

    // 4. Owner revokes Mom from Family (back to Owner-only; case-insensitive id works too).
    let revoke_mom = c.own("POST", "/spaces/members", Some(json!({ "id": "Family", "members": ["owner"] }))).await;
    assert_eq!(revoke_mom.status, StatusCode::OK, "{}", revoke_mom.text);
    assert_eq!(revoke_mom.body["members"], json!(["owner"]));

    // Mom immediately loses ALL access: files, listing, download link, trashed item restore/delete, stars, /me, /spaces, /people.
    assert_eq!(get(st, key, &format!("/file?path={plan_q}"), &c.mom).await.status, StatusCode::FORBIDDEN);
    assert_eq!(get(st, key, &format!("/list?path={}", enc(&family)), &c.mom).await.status, StatusCode::FORBIDDEN);
    assert_eq!(put_file(st, key, &format!("/upload?parent={}&name=late.txt", enc(&family)), &c.mom, "late").await.status, StatusCode::FORBIDDEN);
    assert_eq!(open_link(st, &mom_dl_url).await.0, StatusCode::NOT_FOUND, "download link invalidated on space removal");
    assert_eq!(post(st, key, "/restore", &c.mom, json!({ "id": trash_id })).await.status, StatusCode::FORBIDDEN, "cannot restore trashed space file after removal");
    assert_eq!(post(st, key, "/delete", &c.mom, json!({ "id": trash_id })).await.status, StatusCode::FORBIDDEN, "cannot delete trashed space file after removal");
    assert_eq!(get(st, key, "/me", &c.mom).await.body["spaces"], json!([]));
    assert_eq!(get(st, key, "/spaces", &c.mom).await.body, json!([]));
    assert_eq!(get(st, key, "/starred", &c.mom).await.body["vault"], json!([]));
    assert!(!says(&get(st, key, "/tree", &c.mom).await.text, "plan.txt"));
    let mom_people: Vec<String> = get(st, key, "/people", &c.mom).await.body["people"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap().to_string()).collect();
    assert_eq!(mom_people, ["mom"], "after removal from Family, Mom sees only herself");

    // Third is STILL completely locked out of Family, while Mom keeps her own folder and World read-only.
    assert_eq!(get(st, key, &format!("/file?path={plan_q}"), &c.third).await.status, StatusCode::FORBIDDEN);
    assert_eq!(put_file(st, key, "/upload?parent=People%2Fmom&name=still-mine.txt", &c.mom, "ok").await.status, StatusCode::OK);
    assert_eq!(get(st, key, "/file?path=Shared%2Flist.txt", &c.mom).await.text, "harbour shopping");
    assert_eq!(put_file(st, key, "/upload?parent=Shared&name=nope.txt", &c.mom, "nope").await.status, StatusCode::FORBIDDEN);
}

/// World (legacy Shared root and storage-root `shared/`) stays strictly separate from two-person
/// Shared Spaces and read-only by default, with no physical box disk paths exposed to door non-admins.
#[tokio::test(flavor = "multi_thread")]
async fn world_legacy_shared_root_is_separate_and_read_only_with_storage_root() {
    let c = Castle::new().await;
    let (st, key) = (&c.st, &c.key[..]);
    let family = c.family().await;
    let root = c.dir.join("storage-root");
    std::fs::create_dir_all(root.join("shared")).unwrap();
    std::fs::write(root.join("shared/world-notice.txt"), "world bulletin").unwrap();
    st.files.set_root(root.canonicalize().unwrap(), None).unwrap();
    st.files.ensure_all(&st.people.list().into_iter().map(|p| (p.id, p.name)).collect::<Vec<_>>()).unwrap();
    let mom_folder = st.files.folder_of("mom").unwrap();

    // Door non-admin listing top never sees physical disk paths in `place`.
    let top = get(st, key, "/list?path=", &c.mom).await;
    assert_eq!(top.status, StatusCode::OK, "{}", top.text);
    assert!(!says(&top.text, "storage-root"), "no box disk path exposed to door non-admin: {}", top.text);
    for tile in top.body.as_array().unwrap() {
        assert!(tile.get("place").is_none() || tile["place"].is_null(), "door non-admin tile must omit disk place: {tile}");
    }

    // World (`shared` AND legacy `Shared`) is read-only for Mom and Third; copy out to own folder works.
    for who in [&c.mom, &c.third] {
        assert_eq!(get(st, key, "/file?path=shared%2Fworld-notice.txt", who).await.text, "world bulletin");
        assert_eq!(get(st, key, "/file?path=Shared%2Flist.txt", who).await.text, "harbour shopping");
        for parent in ["shared", "Shared"] {
            assert_eq!(put_file(st, key, &format!("/upload?parent={parent}&name=bad.txt"), who, "bad").await.status, StatusCode::FORBIDDEN);
            assert_eq!(post(st, key, "/mkdir", who, json!({ "parent": parent, "name": "New" })).await.status, StatusCode::FORBIDDEN);
            assert_eq!(post(st, key, "/upload/parts/start", who, json!({ "parent": parent, "name": "p.bin", "size": 4 })).await.status, StatusCode::FORBIDDEN);
        }
        for (path, body) in [
            ("/rename", json!({ "id": "shared/world-notice.txt", "name": "x.txt" })),
            ("/move", json!({ "id": "shared/world-notice.txt", "target": format!("user/{mom_folder}/Documents") })),
            ("/trash", json!({ "id": "shared/world-notice.txt" })),
            ("/delete", json!({ "id": "shared/world-notice.txt" })),
            ("/share", json!({ "id": "shared/world-notice.txt" })),
            ("/star", json!({ "id": "shared/world-notice.txt" })),
        ] {
            assert_eq!(post(st, key, path, who, body).await.status, StatusCode::FORBIDDEN, "{path}");
        }
    }
    assert_eq!(post(st, key, "/copy", &c.mom, json!({ "ids": ["shared/world-notice.txt"], "target": format!("user/{mom_folder}/Documents") })).await.status, StatusCode::OK);

    // Two-person Family space stays separate and writable for Mom while World is read-only (and even if World is set to None).
    assert_eq!(put_file(st, key, &format!("/upload?parent={}&name=private-shared.txt", enc(&family)), &c.mom, "only us").await.status, StatusCode::OK);
    assert!(!get(st, key, "/list?path=shared", &c.third).await.names().contains(&"private-shared.txt".to_string()));
    assert!(!get(st, key, "/list?path=Shared", &c.third).await.names().contains(&"private-shared.txt".to_string()));

    let mut no_world = Grants::door_default();
    no_world.storage.shared = Level::None;
    st.grants.set("mom", no_world).unwrap();
    assert_eq!(get(st, key, "/file?path=shared%2Fworld-notice.txt", &c.mom).await.status, StatusCode::FORBIDDEN);
    assert_eq!(get(st, key, "/file?path=Shared%2Flist.txt", &c.mom).await.status, StatusCode::FORBIDDEN);
    assert_eq!(get(st, key, &format!("/file?path={}%2Fprivate-shared.txt", enc(&family)), &c.mom).await.text, "only us");
}

/// No cross-Castle access: two independent castles with distinct keys and vaults refuse each other's
/// tickets, edge signatures, sessions, device proofs, handoffs, and sealed-channel inner paths.
#[tokio::test(flavor = "multi_thread")]
async fn no_cross_castle_access_across_tickets_devices_sessions_and_sealed_channel() {
    use crate::door::devices::tests::{Client, body as json_body};
    use crate::tests::edge_req;

    let dir = scratch();
    let key_a = vec![0x11u8; 32];
    let key_b = vec![0x22u8; 32];
    let st_a = named_box(&dir.join("alpha"), "castle-alpha", key_a.clone(), "http://127.0.0.1:9");
    let st_b = named_box(&dir.join("beta"), "castle-beta", key_b.clone(), "http://127.0.0.1:9");

    // Mom is an approved non-admin member of castle-alpha ONLY.
    approve(&st_a, "cloud-mom", "Mom", Grants::door_default());
    let mom_dev = Client::new();
    mom_dev.trust(&st_a, "mom");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();

    // Sign Mom into castle-alpha.
    let t_a = crate::door::mint_test_ticket(&key_a, "castle-alpha", "cloud-mom", &crate::random_hex(8), now + 60, true);
    let begin_a = edge_req(&key_a, "POST", "/castle-alpha/api/v1/enter")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "mode": "app", "t": t_a, "publicKey": mom_dev.key() }).to_string()))
        .unwrap();
    let res_begin = crate::door::router(st_a.clone()).oneshot(begin_a).await.unwrap();
    assert_eq!(res_begin.status(), StatusCode::OK);
    let nonce_a = json_body(res_begin).await["nonce"].as_str().unwrap().to_string();
    let sig_a = mom_dev.sign_in("castle-alpha", "app", &t_a, &nonce_a);
    let prove_a = edge_req(&key_a, "POST", "/castle-alpha/api/v1/prove")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "nonce": nonce_a, "signature": sig_a }).to_string()))
        .unwrap();
    let res_prove = crate::door::router(st_a.clone()).oneshot(prove_a).await.unwrap();
    assert_eq!(res_prove.status(), StatusCode::OK);
    let entered_a = json_body(res_prove).await;
    let tok_a = entered_a["session"].as_str().unwrap().to_string();
    let sid_a = entered_a["sessionId"].as_str().unwrap().to_string();

    // 1. Ticket minted for castle-alpha is refused by castle-beta (wrong key -> Signature; beta key + alpha name -> OtherCastle).
    let alpha_t_with_alpha_key = crate::door::mint_test_ticket(&key_a, "castle-alpha", "cloud-mom", &crate::random_hex(8), now + 60, true);
    let alpha_t_with_beta_key = crate::door::mint_test_ticket(&key_b, "castle-alpha", "cloud-mom", &crate::random_hex(8), now + 60, true);
    assert_eq!(st_b.door.as_ref().unwrap().check_ticket(&alpha_t_with_alpha_key, crate::door::TicketKind::App), Err(crate::door::Refused::Signature));
    assert_eq!(st_b.door.as_ref().unwrap().check_ticket(&alpha_t_with_beta_key, crate::door::TicketKind::App), Err(crate::door::Refused::OtherCastle));

    // Even a ticket minted with beta's key for castle-beta naming cloud-mom is refused (NotMember).
    let beta_t_for_mom = crate::door::mint_test_ticket(&key_b, "castle-beta", "cloud-mom", &crate::random_hex(8), now + 60, true);
    assert_eq!(st_b.door.as_ref().unwrap().check_ticket(&beta_t_for_mom, crate::door::TicketKind::App), Err(crate::door::Refused::NotMember));

    // 2. Edge request signed with alpha's key or targeting /castle-alpha/... sent to castle-beta is refused.
    let cross_edge = edge_req(&key_a, "GET", "/castle-beta/api/v1/me").body(Body::empty()).unwrap();
    assert_eq!(crate::door::router(st_b.clone()).oneshot(cross_edge).await.unwrap().status(), StatusCode::UNAUTHORIZED);
    let cross_path = edge_req(&key_b, "GET", "/castle-alpha/api/v1/me").body(Body::empty()).unwrap();
    assert_eq!(crate::door::router(st_b.clone()).oneshot(cross_path).await.unwrap().status(), StatusCode::NOT_FOUND);

    // 3. Mom's valid castle-alpha session token + device proof sent to castle-beta is refused 401.
    let cross_session = edge_req(&key_b, "GET", "/castle-beta/api/v1/me")
        .header(header::AUTHORIZATION, format!("Bearer {tok_a}"))
        .header("castle-proof", mom_dev.proof(&sid_a, "GET", "/castle-beta/api/v1/me", ""))
        .body(Body::empty())
        .unwrap();
    assert_eq!(crate::door::router(st_b.clone()).oneshot(cross_session).await.unwrap().status(), StatusCode::UNAUTHORIZED);

    // 4. Handoff on castle-alpha trying to bounce to castle-beta is clamped to /castle-alpha/.
    let handoff_body = json!({ "next": "/castle-beta/apps/notes/" }).to_string();
    let handoff_req = edge_req(&key_a, "POST", "/castle-alpha/api/v1/handoff")
        .header(header::AUTHORIZATION, format!("Bearer {tok_a}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header("castle-proof", mom_dev.proof(&sid_a, "POST", "/castle-alpha/api/v1/handoff", &handoff_body))
        .body(Body::from(handoff_body))
        .unwrap();
    let handoff_res = crate::door::router(st_a.clone()).oneshot(handoff_req).await.unwrap();
    assert_eq!(handoff_res.status(), StatusCode::OK);
    let handoff_url = json_body(handoff_res).await["url"].as_str().unwrap().to_string();
    assert!(handoff_url.contains("/castle-alpha/enter?") && handoff_url.contains("next=%2Fcastle-alpha%2F") && !handoff_url.contains("castle-beta"), "{handoff_url}");

    // 5. Sealed channel on castle-alpha cannot dispatch an inner request to /castle-beta/api/v1/me.
    use ring::{agreement, rand::{SecureRandom, SystemRandom}};
    let rng = SystemRandom::new();
    let client_eph = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).unwrap();
    let ce = client_eph.compute_public_key().unwrap();
    let mut cn = [0u8; crate::door::seal::NONCE_LEN];
    rng.fill(&mut cn).unwrap();
    let mut hello = Vec::with_capacity(crate::door::seal::HELLO_LEN);
    hello.push(crate::door::seal::VERSION);
    hello.extend_from_slice(ce.as_ref());
    hello.extend_from_slice(&cn);
    let hello_res = crate::door::router(st_a.clone())
        .oneshot(edge_req(&key_a, "POST", "/castle-alpha/api/v1/seal/hello").body(Body::from(hello)).unwrap())
        .await
        .unwrap();
    assert_eq!(hello_res.status(), StatusCode::OK);
    let reply = axum::body::to_bytes(hello_res.into_body(), 1 << 20).await.unwrap();
    let identity = &reply[1..1 + 65];
    let be = &reply[1 + 65..1 + 130];
    let sid_bytes = &reply[1 + 130..1 + 130 + 16];
    let th = crate::door::seal::transcript("castle-alpha", identity, ce.as_ref(), &cn, be, sid_bytes);
    let shared = agreement::agree_ephemeral(client_eph, &agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, be), |k| k.to_vec()).unwrap();
    let (c2s, s2c) = crate::door::seal::session_secrets(&shared, &th);
    let (req_k, req_iv) = crate::door::seal::exchange_key(&c2s, &th, b"req", 1);
    let (res_k, res_iv) = crate::door::seal::exchange_key(&s2c, &th, b"res", 1);
    let dev_sig = mom_dev.sign_bytes(&crate::door::seal::device_message(&th));
    let head = json!({
        "m": "GET",
        "p": "/castle-beta/api/v1/me",
        "h": [["authorization", format!("Bearer {tok_a}")]],
        "d": { "k": mom_dev.key(), "s": dev_sig }
    });
    let mut sealed_body = vec![crate::door::seal::VERSION];
    sealed_body.extend_from_slice(sid_bytes);
    sealed_body.extend_from_slice(&1u64.to_be_bytes());
    sealed_body.extend(crate::door::seal::Sealer::new(&req_k, &req_iv).records(head.to_string().as_bytes(), true));
    let sealed_res = crate::door::router(st_a.clone())
        .oneshot(edge_req(&key_a, "POST", "/castle-alpha/api/v1/seal").body(Body::from(sealed_body)).unwrap())
        .await
        .unwrap();
    assert_eq!(sealed_res.status(), StatusCode::OK);
    let enc_reply = axum::body::to_bytes(sealed_res.into_body(), 1 << 20).await.unwrap();
    let mut opener = crate::door::seal::Opener::new(&res_k, &res_iv);
    opener.push(&enc_reply[1..]);
    let (plain_head, _) = opener.next().unwrap().unwrap();
    let inner_res: Value = serde_json::from_slice(&plain_head).unwrap();
    assert_eq!(inner_res["s"], 404, "sealed channel on castle-alpha must refuse /castle-beta/ inner path: {inner_res}");

    let _ = std::fs::remove_dir_all(&dir);
}
