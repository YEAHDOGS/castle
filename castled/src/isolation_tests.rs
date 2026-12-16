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

// ---- 3. Community (Shared) ----

#[tokio::test(flavor = "multi_thread")]
async fn community_is_to_look_in_until_more_is_given() {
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
    // Only what they may change is theirs to share by link: their own file, not Community's.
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
