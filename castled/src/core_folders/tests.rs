use super::*;
use crate::tests::{edge_req, test_box_with_door};
use serde_json::{Value, json};
use tower::ServiceExt;

struct Browser {
    app: Router,
    key: Vec<u8>,
    cookie: String,
    client: door::devices::tests::Client,
    session: String,
}

impl Browser {
    async fn call(&self, method: &str, path: &str, body: &str) -> (StatusCode, String) {
        let req = edge_req(&self.key, method, &format!("/home/api/v1/{path}"))
            .header("castle-proof", self.client.proof(&self.session,method,&format!("/home/api/v1/{path}"),body))
            .header(header::COOKIE, &self.cookie)
            .header(header::ORIGIN, "https://castle.dogs.red")
            .header("x-castle-door", "1")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_owned())).unwrap();
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let body = axum::body::to_bytes(res.into_body(), 1 << 16).await.unwrap();
        (status, String::from_utf8_lossy(&body).into_owned())
    }

    async fn ok(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, answer) = self.call(method, path, &body.to_string()).await;
        assert!(status.is_success(), "{path} {status} {answer}");
        serde_json::from_str(&answer).unwrap_or(Value::Null)
    }

    async fn denied(&self, method: &str, path: &str, body: Value) {
        let (status, answer) = self.call(method, path, &body.to_string()).await;
        assert!(status.is_client_error(), "{path} {status} {answer}");
        assert!(!answer.contains("owner-secret"));
    }
}

fn setup() -> (PathBuf, Shared, Browser) {
    let root = crate::wallet::tests::scratch();
    let vault = root.join("vault");
    let places = root.join("places");
    for folder in ["bigship/Castle/user/sam", "bigship/Castle/shared", "ssd/People/sam"] {
        let path = places.join(folder).join("Documents");
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("same.txt"), folder).unwrap();
    }
    for folder in ["places/bigship/Castle/user/owner/Documents", "places/ssd/People/owner/Documents", "vault/People/owner/Documents", "vault/Projects", "vault/LifeData", "vault/VST"] {
        let path = root.join(folder);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("secret.txt"), "owner-secret").unwrap();
    }
    let (mut st, key) = test_box_with_door(&vault, "https://castle.dogs.red", None);
    Arc::get_mut(&mut st).unwrap().places = Some(places::Places { places, state: root.join("state"), default: vault });
    st.people.add("Sam", "sam-password-1", people::MEMBER).unwrap();
    st.door.as_ref().unwrap().remember("cloud-sam", Some("sam")).unwrap();
    st.grants.set("sam", grants::Grants::home_default()).unwrap();
    let client = door::devices::tests::Client::new();
    let session = st.sessions.start_door("browser", "sam", "", &client.trust(&st,"sam")).unwrap();
    let browser = Browser { client, session: session.view.id, app: door::router(st.clone()), key, cookie: format!("__Secure-castle={}", session.secret) };
    (root, st, browser)
}

#[tokio::test]
async fn merged_files_and_mutations_through_the_public_door() {
    let (root, st, web) = setup();
    let items = web.ok("GET", "list?path=core%3ADocuments", Value::Null).await;
    let items = items.as_array().unwrap();
    assert_eq!(items.len(), 3);
    assert!(items.iter().all(|i| i["name"] == "same.txt"));
    assert_eq!(items.iter().filter(|i| i["shared"] == true).count(), 1);
    for (tag, value) in [("mine", "bigship/Castle/user/sam"), ("shared", "bigship/Castle/shared"), ("fast", "ssd/People/sam")] {
        let id = format!("core:Documents/{tag}/same.txt");
        assert!(items.iter().any(|i| i["id"] == id));
        assert_eq!(web.call("GET", &format!("file?path={id}"), "").await, (StatusCode::OK, value.to_string()));
    }
    let (status, _) = web.call("PUT", "upload?parent=core:Games&name=play.txt", "play").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(fs::read(root.join("places/ssd/People/sam/Games/play.txt")).unwrap(), b"play");
    let file = web.ok("POST", "rename", json!({"id":"core:Games/fast/play.txt", "name":"score.txt"})).await;
    let moved = web.ok("POST", "move", json!({"id":file["id"],"target":"core:Music"})).await;
    let link = web.ok("POST", "download", json!({"ids":[moved["id"]]})).await;
    let path = link["url"].as_str().unwrap().trim_start_matches("/api/v1/");
    assert_eq!(web.call("GET", path, "").await, (StatusCode::OK, "play".into()));
    web.ok("POST", "delete", json!({"id":moved["id"]})).await;
    assert!(!root.join("places/ssd/People/sam/Music/score.txt").exists());
    fs::write(settings_file(&st.root), r#"{"storage.peopleDrive":"bigship"}"#).unwrap();
    let dir = web.ok("POST", "mkdir", json!({"parent":"core:Pictures","name":"album"})).await;
    assert_eq!(dir["id"], "core:Pictures/mine/album");
    let start = web.ok("POST", "upload/parts/start", json!({"parent":dir["id"],"name":"one.jpg","size":4})).await;
    let (status, _) = web.call("PUT", &format!("upload/parts/{}?at=0", start["id"].as_str().unwrap()), "data").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(fs::read(root.join("places/bigship/Castle/user/sam/Pictures/album/one.jpg")).unwrap(), b"data");
    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn owner_and_member_use_the_same_ids_but_different_roots() {
    let (root, st, web) = setup();
    let private = crate::router(st.clone(), None);
    let owner = |path: &str| {
        let req = Request::builder().uri(format!("/api/v1/{path}")).header(header::HOST, "127.0.0.1")
            .header(header::AUTHORIZATION, format!("Bearer {}", "t".repeat(64))).body(Body::empty()).unwrap();
        private.clone().oneshot(req)
    };
    let list = owner("list?path=core:Documents").await.unwrap();
    assert_eq!(list.status(), StatusCode::OK);
    let list: Value = serde_json::from_slice(&axum::body::to_bytes(list.into_body(), 1 << 16).await.unwrap()).unwrap();
    assert_eq!(list.as_array().unwrap().len(), 4);
    for tag in ["mine", "fast", "private"] {
        let path = format!("file?path=core:Documents/{tag}/secret.txt");
        let file = owner(&path).await.unwrap();
        assert_eq!(file.status(), StatusCode::OK);
        web.denied("GET", &path, Value::Null).await;
    }
    let path = "file?path=core:Documents/shared/same.txt";
    assert_eq!(owner(path).await.unwrap().status(), StatusCode::OK);
    assert_eq!(web.call("GET", path, "").await.0, StatusCode::OK);
    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn member_cannot_address_other_people_drives_or_system_files() {
    let (root, st, web) = setup();
    web.ok("GET", "list?path=core:Documents", Value::Null).await;
    for path in ["host/drives", "storage/places", "storage/layout", "home", "list?path=People/owner", "file?path=Projects/secret.txt",
        "list?path=core:LifeData", "list?path=core:VST", "list?path=core:Documents/owner",
        "file?path=core:Documents/shared/../user/owner/Documents/secret.txt",
        "file?path=core%3ADocuments%2Fshared%2F%2e%2e%2f%2E%2E%2fuser%2Fowner%2FDocuments%2Fsecret.txt",
        "file?path=core:Documents/mine/%252e%252e%252fowner/secret.txt", "list?path=core:Documents/mine/..%5Cowner",
        "list?path=core:Music/fast//etc", "stat?path=core:Documents/fast/../../owner/Documents/secret.txt"] {
        web.denied("GET", path, Value::Null).await;
    }
    // `core:Projects` is one of the 9 personal roots and resolves to sam's own Projects,
    // never to the owner's administrative vault `Projects/secret.txt`.
    let sam_projects = web.ok("GET", "list?path=core:Projects", Value::Null).await;
    assert_eq!(sam_projects.as_array().unwrap().len(), 0);
    for id in ["People", "People/owner", "core:Documents/shared/../../user/owner/Documents", "core:Documents/fast/../../owner/Documents", "core:Documents/owner", "core:Music/mine/../.."] {
        web.denied("POST", "download", json!({"ids":[id]})).await;
        web.denied("POST", "mkdir", json!({"parent":id,"name":"new"})).await;
        web.denied("POST", "move", json!({"id":"core:Documents/shared/same.txt","target":id})).await;
        web.denied("POST", "delete", json!({"id":id})).await;
    }
    web.denied("POST", "rename", json!({"id":"core:Documents/shared/same.txt","name":"../escape"})).await;
    web.denied("PUT", "upload?parent=core:Documents/shared/%2E%2E%2Fuser/owner&name=x", Value::Null).await;
    let mut grants = grants::Grants::door_default();
    grants.storage.shared = grants::Level::Read;
    grants.storage.home = grants::Level::None;
    st.grants.set("sam", grants).unwrap();
    let list = web.ok("GET", "list?path=core:Documents", Value::Null).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["shared"], true);
    web.denied("GET", "file?path=core:Documents/mine/same.txt", Value::Null).await;
    web.denied("PUT", "upload?parent=core:Documents&name=x", Value::Null).await;
    web.denied("POST", "delete", json!({"id":"core:Documents/shared/same.txt"})).await;
    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn shared_links_never_lead_to_another_person() {
    let (root, _, web) = setup();
    let castle = root.join("places/bigship/Castle");
    let private = castle.join("user/owner/Documents");
    let shared = castle.join("shared");
    #[cfg(unix)]
    use std::os::unix::fs::symlink as link;
    // Creating symlinks needs developer mode on Windows. Junctions work without
    // elevation and exercise the same directory escape through a reparse point.
    #[cfg(windows)]
    fn link(target: &Path, at: PathBuf) -> std::io::Result<()> {
        use std::os::windows::process::CommandExt;
        let status = std::process::Command::new("powershell.exe")
            .creation_flags(0x08000000)
            .args(["-NoProfile", "-NonInteractive", "-Command", "New-Item -ItemType Junction -Path $env:LINK_AT -Target $env:LINK_TO -ErrorAction Stop | Out-Null"])
            .env("LINK_AT", at).env("LINK_TO", target).status()?;
        assert!(status.success());
        Ok(())
    }
    for path in ["Documents/escape", "Games"] {
        link(&private, shared.join(path)).unwrap();
    }
    let list = web.ok("GET", "list?path=core:Documents", Value::Null).await;
    assert!(!list.to_string().contains("escape"));
    for id in ["core:Documents/shared/escape", "core:Games/shared"] {
        web.denied("GET", &format!("list?path={id}"), Value::Null).await;
        web.denied("GET", &format!("file?path={id}/secret.txt"), Value::Null).await;
        web.denied("PUT", &format!("upload?parent={id}&name=x"), Value::Null).await;
        web.denied("POST", "download", json!({"ids":[format!("{id}/secret.txt")]})).await;
        web.denied("POST", "move", json!({"id":"core:Documents/shared/same.txt","target":id})).await;
        web.denied("POST", "delete", json!({"id":format!("{id}/secret.txt")})).await;
    }
    // A directory replaced between requests must invalidate both kinds of transfer.
    let album = shared.join("Documents/album");
    fs::create_dir(&album).unwrap();
    fs::write(album.join("secret.txt"), "public").unwrap();
    let id = "core:Documents/shared/album";
    let download = web.ok("POST", "download", json!({"ids":[format!("{id}/secret.txt")]})).await;
    let upload = web.ok("POST", "upload/parts/start", json!({"parent":id,"name":"x","size":4})).await;
    fs::rename(&album, shared.join("Documents/old")).unwrap();
    link(&private, album).unwrap();
    web.denied("GET", download["url"].as_str().unwrap().trim_start_matches("/api/v1/"), Value::Null).await;
    web.denied("PUT", &format!("upload/parts/{}?at=0", upload["id"].as_str().unwrap()), Value::Null).await;
    assert_eq!(fs::read(private.join("secret.txt")).unwrap(), b"owner-secret");
    assert!(!private.join("x").exists());
    let _ = fs::remove_dir_all(root);
}

/// A newcomer at the door who calls themselves after a folder that already holds someone's
/// files (on a drive, on BIGSHIP, or the owner's own BIGSHIP folder) gets another name.
#[tokio::test]
async fn a_newcomer_never_gets_a_folder_that_holds_someone_s_files() {
    let (root, st, _web) = setup();
    for folder in ["places/ssd/People/alex/Documents", "places/bigship/Castle/user/jamie/Documents"] {
        let path = root.join(folder);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("left.txt"), "not yours").unwrap();
    }
    let alex = door::add_member(&st, "Alex").unwrap();
    assert_ne!(alex, "alex", "alex's files on the SSD stay alex's");
    let jamie = door::add_member(&st, "Jamie").unwrap();
    assert_ne!(jamie, "jamie", "jamie's files on BIGSHIP stay jamie's");
    let robin = door::add_member(&st, "Robin").unwrap();
    assert_eq!(robin, "robin", "a free name is used as it is");
    assert!(door::passed_over(&st, "casey", Some("Casey")), "never the owner's own BIGSHIP folder");
    assert!(door::passed_over(&st, "owner", None));
    assert!(!door::passed_over(&st, "casey", None));
    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn storage_root_reconciles_all_nine_roots_photos_alias_and_personal_app_data() {
    let root = crate::wallet::tests::scratch();
    let vault = root.join("vault");
    let storage_root = root.join("storage-root");
    let legacy_places = root.join("places");

    // Put decoy files in legacy bigship/ssd mounts to verify they are ignored when a storage root is active.
    let decoy = legacy_places.join("bigship/Castle/user/sam/Documents");
    fs::create_dir_all(&decoy).unwrap();
    fs::write(decoy.join("decoy.txt"), "legacy-decoy").unwrap();

    let (mut st, key) = test_box_with_door(&vault, "https://castle.dogs.red", None);
    Arc::get_mut(&mut st).unwrap().places = Some(places::Places { places: legacy_places, state: root.join("state"), default: vault.clone() });
    st.people.add("Sam", "sam-password-1", people::MEMBER).unwrap();
    st.door.as_ref().unwrap().remember("cloud-sam", Some("sam")).unwrap();
    st.grants.set("sam", grants::Grants::home_default()).unwrap();

    // Activate PR #13 storage root with user/sam + user/owner + shared/.
    fs::create_dir_all(&storage_root).unwrap();
    st.files.set_root(storage_root.clone(), None).unwrap();
    st.files.ensure_all(&[("owner".into(), "Owner".into()), ("sam".into(), "Sam".into())]).unwrap();

    // Seed files in Sam's storage root and Shared, plus Owner's secret and a shared App Data decoy.
    fs::write(storage_root.join("user/sam/Documents/notes.txt"), "sam-notes").unwrap();
    fs::write(storage_root.join("shared/Documents/family.txt"), "shared-doc").unwrap();
    fs::write(storage_root.join("user/sam/Pictures/beach.jpg"), "sam-pic").unwrap();
    fs::write(storage_root.join("shared/Pictures/trip.jpg"), "shared-pic").unwrap();
    fs::write(storage_root.join("user/owner/Documents/secret.txt"), "owner-secret").unwrap();
    fs::create_dir_all(storage_root.join("user/sam/App Data")).unwrap();
    fs::write(storage_root.join("user/sam/App Data/prefs.json"), "{\"ok\":true}").unwrap();
    fs::create_dir_all(storage_root.join("shared/App Data")).unwrap();
    fs::write(storage_root.join("shared/App Data/leaked.json"), "must-never-show").unwrap();

    let client = door::devices::tests::Client::new();
    let session = st.sessions.start_door("browser", "sam", "", &client.trust(&st, "sam")).unwrap();
    let web = Browser { client, session: session.view.id, app: door::router(st.clone()), key, cookie: format!("__Secure-castle={}", session.secret) };

    // 1. Storage root Documents shows Sam's + Shared files, NEVER legacy bigship decoy or Owner's files.
    let docs = web.ok("GET", "list?path=core:Documents", Value::Null).await;
    let docs = docs.as_array().unwrap();
    assert_eq!(docs.len(), 2);
    assert!(docs.iter().any(|n| n["id"] == "core:Documents/mine/notes.txt" && n["shared"] == false));
    assert!(docs.iter().any(|n| n["id"] == "core:Documents/shared/family.txt" && n["shared"] == true));
    assert!(!docs.iter().any(|n| n["name"] == "decoy.txt"));
    assert_eq!(web.call("GET", "file?path=core:Documents/mine/notes.txt", "").await, (StatusCode::OK, "sam-notes".into()));
    assert_eq!(web.call("GET", "file?path=core:Documents/shared/family.txt", "").await, (StatusCode::OK, "shared-doc".into()));

    // 2. Photos cleanly aliases physical Pictures without duplicating directories, and legacy core:Pictures still works.
    let photos = web.ok("GET", "list?path=core:Photos", Value::Null).await;
    let photos = photos.as_array().unwrap();
    assert_eq!(photos.len(), 2);
    assert!(photos.iter().any(|n| n["id"] == "core:Photos/mine/beach.jpg"));
    assert!(photos.iter().any(|n| n["id"] == "core:Photos/shared/trip.jpg"));
    assert_eq!(web.call("GET", "file?path=core:Photos/mine/beach.jpg", "").await, (StatusCode::OK, "sam-pic".into()));
    assert_eq!(web.call("GET", "file?path=core:Pictures/mine/beach.jpg", "").await, (StatusCode::OK, "sam-pic".into()));

    // Writing to core:Photos writes into physical Pictures/ (no duplicate Photos/ folder created!).
    let (status, _) = web.call("PUT", "upload?parent=core:Photos&name=sunset.jpg", "sun").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(fs::read(storage_root.join("user/sam/Pictures/sunset.jpg")).unwrap(), b"sun");
    assert!(!storage_root.join("user/sam/Photos").exists(), "Photos must alias Pictures without creating a duplicate folder");

    // 3. All 9 canonical roots are accepted and write into Sam's storage root.
    for kind in ["Documents", "Music", "Photos", "Videos", "Projects", "Games", "Devices", "Downloads", "App Data"] {
        let encoded = kind.replace(' ', "%20");
        let list = web.ok("GET", &format!("list?path=core:{encoded}"), Value::Null).await;
        assert!(list.is_array(), "root {kind} should list cleanly");
    }
    let dir = web.ok("POST", "mkdir", json!({"parent":"core:Devices","name":"Pixel"})).await;
    assert_eq!(dir["id"], "core:Devices/mine/Pixel");
    assert!(storage_root.join("user/sam/Devices/Pixel").is_dir());

    // 4. App Data is strictly personal-only: never merges shared/, and refuses shared tag directly.
    let app_data = web.ok("GET", "list?path=core:App%20Data", Value::Null).await;
    let app_data = app_data.as_array().unwrap();
    assert_eq!(app_data.len(), 1);
    assert_eq!(app_data[0]["id"], "core:App Data/mine/prefs.json");
    web.denied("GET", "file?path=core:App%20Data/shared/leaked.json", Value::Null).await;
    web.denied("GET", "list?path=core:App%20Data/shared", Value::Null).await;
    web.denied("POST", "move", json!({"id":"core:Documents/shared/family.txt","target":"core:App Data"})).await;

    // 5. Unready storage root returns 503 instead of silently empty listing.
    st.files.set_ready(false);
    let (status, _) = web.call("GET", "list?path=core:Documents", "").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);

    let _ = fs::remove_dir_all(root);
}
