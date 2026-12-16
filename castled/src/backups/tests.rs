use super::*;
use crate::backup_send::{self, Options, State};
use crate::people;
use crate::wallet::tests::{Answer, call, scratch, sign_in, test_box};
use axum::body::Body;
use axum::http::{Request, header};
use std::net::SocketAddr;
use tower::ServiceExt;

const OWNER: &str = "tttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttt";

/// Bytes that do not repeat much, so nothing about them is special.
fn bytes(n: usize, seed: u8) -> Vec<u8> {
    (0..n).map(|i| ((i * 31 + seed as usize) % 251) as u8).collect()
}

fn md5_of(data: &[u8]) -> String {
    let mut h = sums::Hasher::default();
    h.update(data);
    h.finish().md5
}

fn sha_of(data: &[u8]) -> String {
    let mut h = sums::Hasher::default();
    h.update(data);
    h.finish().sha256
}

/// Read-only files are made writable again, so the test can clean up after itself.
fn unlock_all(dir: &Path) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            unlock_all(&path);
        } else if let Ok(meta) = std::fs::metadata(&path) {
            let mut perms = meta.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = std::fs::set_permissions(&path, perms);
        }
    }
}

fn clean_up(dirs: &[&Path]) {
    for dir in dirs {
        unlock_all(dir);
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// The box on a real port, for the sender (which talks HTTP like the desktop app does).
async fn serve(st: &Shared) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = crate::router(st.clone(), None).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

/// Runs the sender off the async threads (its HTTP client blocks), as `castled backup-send` does.
async fn send(file: &Path, bearer: &str, opts: Options) -> (Result<backup_send::Ran, String>, Vec<Value>) {
    let (file, bearer) = (file.to_path_buf(), bearer.to_string());
    let worker = std::thread::spawn(move || {
        let mut said = Vec::new();
        let out = backup_send::run(&file, &bearer, &opts, &mut |v| said.push(v));
        (out, said)
    });
    tokio::task::spawn_blocking(move || worker.join().unwrap()).await.unwrap()
}

fn quick(stop_after: Option<u64>) -> Options {
    Options { piece: 100_000, stop_after, pause: Duration::from_millis(20) }
}

/// Waits until the job is not being read back any more, and answers it.
async fn settled(st: &Shared, bearer: &str, id: &str) -> Answer {
    for _ in 0..400 {
        let a = call(st, "GET", &format!("/backups/{id}"), bearer, None).await;
        if a.body["verify"].is_null() && a.body["state"] != VERIFYING {
            return a;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the read-back did not finish");
}

/// A folder like the GTA VI repack: big .bin files, small ones, an MD5 list one folder down
/// that points up (`*..\name`), an empty file, and a name the box will not take.
fn repack(dir: &Path, damaged: bool) -> Vec<u8> {
    std::fs::create_dir_all(dir.join("MD5")).unwrap();
    std::fs::create_dir_all(dir.join("Redist")).unwrap();
    let big = bytes(300_000, 7);
    let small = bytes(5_000, 9);
    std::fs::write(dir.join("fg-01.bin"), &big).unwrap();
    std::fs::write(dir.join("Redist").join("setup.txt"), &small).unwrap();
    std::fs::write(dir.join("a.txt"), b"hello").unwrap();
    std::fs::write(dir.join("empty.txt"), b"").unwrap();
    std::fs::write(dir.join(".hidden"), b"left out").unwrap();
    let want = if damaged { "0".repeat(32) } else { md5_of(&big) };
    let list = format!("; FitGirl\r\n{want} *..\\fg-01.bin\r\n{} *..\\Redist\\setup.txt\r\n", md5_of(&small));
    std::fs::write(dir.join("MD5").join("fitgirl-bins.md5"), list).unwrap();
    big
}

async fn mom_with_sealed_space(st: &Shared) -> String {
    st.people.add("Mom", "first-password-1", people::MEMBER).unwrap();
    std::fs::create_dir_all(st.root.join(crate::PEOPLE_DIR).join("mom")).unwrap();
    st.people.set_password("mom", "first-password-1", "mom-password-1").unwrap();
    sign_in(st, "mom", "mom-password-1").await
}

fn state_file(dir: &Path, base: &str, source: &Path, parent: &str) -> PathBuf {
    let file = dir.join("job.json");
    State { source: source.to_string_lossy().into_owned(), box_url: base.into(), parent: parent.into(), ..State::default() }.save(&file).unwrap();
    file
}

// The whole flow, as the desktop app runs it: analyze and sample, the folder's own MD5 list
// checked, every file hashed and sent, a pause mid-file that carries on from where the box
// is, the read-back from the disk, the sums and manifest beside the data (sealed, in a sealed
// space), read-only, and a timeline of every step. Then "Verify again".
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_is_backed_up_resumes_mid_file_and_is_verified_from_the_disk() {
    let root = scratch();
    let src = scratch().join("GTA VI repack");
    let device = scratch();
    let st = test_box(&root);
    let mom = mom_with_sealed_space(&st).await;
    let big = repack(&src, false);
    let base = serve(&st).await;
    let file = state_file(&device, &base, &src, "People/mom");

    // Paused once the run has sent 150 000 bytes: in the middle of fg-01.bin.
    let (first, said) = send(&file, &mom, quick(Some(150_000))).await;
    assert!(first.is_ok(), "{first:?}");
    assert!(said.iter().any(|l| l["event"] == "paused"), "{said:?}");
    let kept = State::load(&file).unwrap();
    assert_eq!(kept.current.as_ref().map(|c| c.path.as_str()), Some("fg-01.bin"), "the upload under way is kept");
    assert!(kept.checked, "the MD5 list was checked before anything was sent");
    assert!(!root.join("People/mom/GTA VI repack/fg-01.bin").exists(), "nothing half sent has a name");

    let (second, said) = send(&file, &mom, quick(None)).await;
    let ran = second.unwrap_or_else(|e| panic!("{e}: {said:?}"));
    assert_eq!(ran.resumed_at, Some(200_000), "it carried on mid-file from where the box was");
    assert!(ran.sent_bytes < 300_000 + 5_000 + 200, "the first two pieces were not sent again: {}", ran.sent_bytes);
    let kept = State::load(&file).unwrap();
    assert_eq!(kept.outcome, "verified", "{}", kept.error);

    let place = kept.place.clone();
    assert_eq!(place, "People/mom/GTA VI repack");
    let job = call(&st, "GET", &format!("/backups/{}", kept.job), &mom, None).await;
    assert_eq!(job.body["state"], VERIFIED, "{}", job.text);
    assert_eq!(job.body["filesTotal"], 5, "the name the box will not take was left out: {}", job.text);
    assert_eq!(job.body["leftOut"], json!([".hidden"]));
    let report = job.body["report"].as_str().unwrap();
    assert!(report.starts_with("All 5 files verified (SHA-256 + MD5)"), "{report}");
    let steps: Vec<(&str, &str)> = job.body["steps"].as_array().unwrap().iter().map(|s| (s["step"].as_str().unwrap(), s["state"].as_str().unwrap())).collect();
    assert_eq!(steps, [("analyze", "done"), ("sample", "done"), ("source-check", "done"), ("send", "done"), ("package", "skipped"), ("verify", "done"), ("sums", "done"), ("done", "done")]);
    let check = job.body["steps"][2]["detail"].as_str().unwrap();
    assert!(check.contains("2 files match MD5/fitgirl-bins.md5"), "{check}");
    assert!(job.body["sample"]["options"].as_array().is_some_and(|o| o.len() == 5));

    // Sealed in her space: the bytes on the disk are not the file, and open with her key.
    let on_disk = std::fs::read(root.join("People/mom/GTA VI repack/fg-01.bin")).unwrap();
    assert!(!on_disk.windows(64).any(|w| w == &big[1000..1064]));
    let sums_back = call(&st, "GET", "/file?path=People%2Fmom%2FGTA%20VI%20repack%2FSHA256SUMS", &mom, None).await;
    assert_eq!(sums_back.status, StatusCode::OK, "{}", sums_back.text);
    assert!(sums_back.text.contains(&format!("{}  fg-01.bin\n", sha_of(&big))), "{}", sums_back.text);
    assert!(sums_back.text.contains("  Redist/setup.txt\n"));
    let manifest = call(&st, "GET", "/file?path=People%2Fmom%2FGTA%20VI%20repack%2Fcastle-manifest.json", &mom, None).await;
    let manifest: Value = serde_json::from_str(&manifest.text).unwrap();
    assert_eq!((manifest["person"].as_str(), manifest["files"].as_u64(), manifest["compression"]["sentAs"].as_str()), (Some("mom"), Some(5), Some("files")));
    // Back up: read-only.
    assert!(std::fs::metadata(root.join("People/mom/GTA VI repack/fg-01.bin")).unwrap().permissions().readonly());

    // Verify again re-reads it all against SHA256SUMS.
    let again = call(&st, "POST", &format!("/backups/{}/verify", kept.job), &mom, Some(json!({ "again": true }))).await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.text);
    let after = settled(&st, &mom, &kept.job).await;
    assert_eq!(after.body["state"], VERIFIED, "{}", after.text);
    assert!(after.body["report"].as_str().unwrap().starts_with("Verified again: all 5 files"), "{}", after.text);
    assert_eq!(after.body["steps"].as_array().unwrap().last().unwrap()["step"], "verify-again");

    // Running the finished job again does nothing.
    let (third, _) = send(&file, &mom, quick(None)).await;
    assert_eq!(third.unwrap().sent_bytes, 0);
    clean_up(&[&root, src.parent().unwrap(), &device]);
}

// A folder whose own checksum list says it is damaged is stopped before anything is sent.
#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_source_is_stopped_before_anything_is_sent() {
    let root = scratch();
    let src = scratch().join("Repack");
    let device = scratch();
    let st = test_box(&root);
    repack(&src, true);
    let base = serve(&st).await;
    let file = state_file(&device, &base, &src, "Shared");
    let (out, _) = send(&file, OWNER, quick(None)).await;
    let why = out.unwrap_err();
    assert_eq!(why, "fg-01.bin does not match its MD5: the source is damaged");
    let kept = State::load(&file).unwrap();
    assert!(kept.sent.is_empty());
    let job = call(&st, "GET", &format!("/backups/{}", kept.job), OWNER, None).await;
    assert_eq!((job.body["state"].as_str(), job.body["error"].as_str()), (Some(FAILED), Some(why.as_str())));
    assert!(!root.join("Shared/Repack/fg-01.bin").exists());
    clean_up(&[&root, src.parent().unwrap(), &device]);
}

async fn start_job(st: &Shared, bearer: &str, parent: &str, folder: &str, files: u64, bytes: u64) -> String {
    let a = call(st, "POST", "/backups/new", bearer, Some(json!({ "parent": parent, "folder": folder, "filesTotal": files, "bytesTotal": bytes, "source": "C:\\Users\\me\\x" }))).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.text);
    a.body["id"].as_str().unwrap().to_string()
}

async fn put_piece(st: &Shared, bearer: &str, id: &str, at: u64, data: Vec<u8>) -> Answer {
    let req = Request::builder()
        .method("PUT")
        .uri(format!("/api/v1/upload/parts/{id}?at={at}"))
        .header(header::HOST, "127.0.0.1")
        .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
        .body(Body::from(data))
        .unwrap();
    let res = crate::router(st.clone(), None).oneshot(req).await.unwrap();
    let status = res.status();
    let raw = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
    Answer { status, cache: String::new(), body: serde_json::from_slice(&raw).unwrap_or(Value::Null), text: String::from_utf8_lossy(&raw).into_owned() }
}

/// Sends `data` into the job's folder as `name`, saying `sha` up front.
async fn upload(st: &Shared, bearer: &str, job: &str, parent: &str, name: &str, data: &[u8], sha: &str) -> Answer {
    let start = call(st, "POST", "/upload/parts/start", bearer, Some(json!({ "parent": parent, "name": name, "size": data.len(), "sha256": sha, "job": job }))).await;
    assert_eq!(start.status, StatusCode::OK, "{}", start.text);
    put_piece(st, bearer, start.body["id"].as_str().unwrap(), 0, data.to_vec()).await
}

// A file whose bytes are not the SHA-256 the device said is refused before it gets a name,
// the box will not take it as the job's, and the job cannot be verified without it.
#[tokio::test(flavor = "multi_thread")]
async fn a_hash_mismatch_refuses_the_commit() {
    let root = scratch();
    let st = test_box(&root);
    let data = bytes(1000, 3);
    let id = start_job(&st, OWNER, "Shared", "Pics", 1, 1000).await;
    let wrong = upload(&st, OWNER, &id, "Shared/Pics", "x.bin", &data, &"0".repeat(64)).await;
    assert_eq!(wrong.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", wrong.text);
    assert!(!root.join("Shared/Pics/x.bin").exists());
    let told = call(&st, "POST", &format!("/backups/{id}/file"), OWNER, Some(json!({ "path": "x.bin", "size": 1000, "sha256": sha_of(&data), "md5": md5_of(&data) }))).await;
    assert_eq!(told.status, StatusCode::NOT_FOUND, "{}", told.text);
    let verify = call(&st, "POST", &format!("/backups/{id}/verify"), OWNER, None).await;
    assert_eq!(verify.status, StatusCode::CONFLICT, "{}", verify.text);
    assert!(verify.text.contains("0 of 1 files have landed"), "{}", verify.text);
    // A file the device says is bigger than what landed is not taken either.
    let right = upload(&st, OWNER, &id, "Shared/Pics", "x.bin", &data, &sha_of(&data)).await;
    assert_eq!(right.body["done"], true, "{}", right.text);
    let short = call(&st, "POST", &format!("/backups/{id}/file"), OWNER, Some(json!({ "path": "x.bin", "size": 1001, "sha256": sha_of(&data), "md5": md5_of(&data) }))).await;
    assert_eq!(short.status, StatusCode::CONFLICT, "{}", short.text);
    clean_up(&[&root]);
}

// Verify again re-reads the files against what was sent (SHA-256 and MD5), checks SHA256SUMS
// beside them still says the same, and says which one changed.
#[tokio::test(flavor = "multi_thread")]
async fn verify_again_finds_a_file_that_changed_on_the_disk() {
    let root = scratch();
    let st = test_box(&root);
    let data = bytes(70_000, 5);
    let id = start_job(&st, OWNER, "Shared", "Docs", 1, data.len() as u64).await;
    // Not yet verified: there is no SHA256SUMS to verify again against.
    assert_eq!(call(&st, "POST", &format!("/backups/{id}/verify"), OWNER, Some(json!({ "again": true }))).await.status, StatusCode::CONFLICT);
    assert_eq!(upload(&st, OWNER, &id, "Shared/Docs", "notes.bin", &data, &sha_of(&data)).await.body["done"], true);
    let told = call(&st, "POST", &format!("/backups/{id}/file"), OWNER, Some(json!({ "path": "notes.bin", "size": data.len(), "sha256": sha_of(&data), "md5": md5_of(&data) }))).await;
    assert_eq!(told.status, StatusCode::OK, "{}", told.text);
    assert_eq!(call(&st, "POST", &format!("/backups/{id}/verify"), OWNER, None).await.status, StatusCode::OK);
    let done = settled(&st, OWNER, &id).await;
    assert_eq!(done.body["state"], VERIFIED, "{}", done.text);
    let sums_file = std::fs::read_to_string(root.join("Shared/Docs/SHA256SUMS")).unwrap();
    assert_eq!(sums_file, format!("{}  notes.bin\n", sha_of(&data)));
    assert_eq!(std::fs::read_to_string(root.join("Shared/Docs/MD5SUMS")).unwrap(), format!("{}  notes.bin\n", md5_of(&data)));
    assert_eq!(call(&st, "POST", &format!("/backups/{id}/verify"), OWNER, None).await.status, StatusCode::CONFLICT, "the first read-back happens once");

    // Someone (or the disk) changes a byte.
    let path = root.join("Shared/Docs/notes.bin");
    unlock_all(&root.join("Shared/Docs"));
    let mut changed = data.clone();
    changed[500] ^= 0xff;
    std::fs::write(&path, &changed).unwrap();
    assert_eq!(call(&st, "POST", &format!("/backups/{id}/verify"), OWNER, Some(json!({ "again": true }))).await.status, StatusCode::OK);
    let found = settled(&st, OWNER, &id).await;
    assert_eq!(found.body["state"], FAILED, "{}", found.text);
    assert_eq!(found.body["error"], "notes.bin does not match what was sent and verified (of 1 that do not)");
    let last = found.body["steps"].as_array().unwrap().last().unwrap().clone();
    assert_eq!((last["step"].as_str(), last["state"].as_str()), (Some("verify-again"), Some("failed")));
    assert_eq!(last["result"]["mismatched"], json!(["notes.bin"]));

    // Put right, it verifies again.
    std::fs::write(&path, &data).unwrap();
    call(&st, "POST", &format!("/backups/{id}/verify"), OWNER, Some(json!({ "again": true }))).await;
    assert_eq!(settled(&st, OWNER, &id).await.body["state"], VERIFIED);

    // SHA256SUMS loses its line (or gains one): the file still matches what was sent, but the
    // list beside it no longer says so, and Verify again says that rather than "all is well".
    let list = root.join("Shared/Docs/SHA256SUMS");
    std::fs::write(&list, format!("{}  other.bin
", sha_of(b"x"))).unwrap();
    call(&st, "POST", &format!("/backups/{id}/verify"), OWNER, Some(json!({ "again": true }))).await;
    let found = settled(&st, OWNER, &id).await;
    assert_eq!(found.body["state"], FAILED, "{}", found.text);
    assert_eq!(found.body["error"], "notes.bin is not in SHA256SUMS any more (and 1 more)");
    let last = found.body["steps"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["result"]["list"], json!(["notes.bin is not in SHA256SUMS any more", "SHA256SUMS names other.bin, which this job did not send"]));
    std::fs::write(&list, format!("{}  notes.bin
", sha_of(&data))).unwrap();
    call(&st, "POST", &format!("/backups/{id}/verify"), OWNER, Some(json!({ "again": true }))).await;
    assert_eq!(settled(&st, OWNER, &id).await.body["state"], VERIFIED);
    clean_up(&[&root]);
}

// Jobs are their starter's alone: the owner does not see a member's, the member does not see
// the owner's, not in the list, not by id, not to act on; nothing she uploads, for the job or
// not, is in the owner's Transfers, and the security record keeps no names from them.
#[tokio::test(flavor = "multi_thread")]
async fn a_job_is_its_starters_alone_the_owner_included() {
    let root = scratch();
    let st = test_box(&root);
    let mom = mom_with_sealed_space(&st).await;
    let hers = start_job(&st, &mom, "People/mom", "SecretTrip", 1, 10).await;
    let owners = start_job(&st, OWNER, "Shared", "OwnerSecret", 1, 10).await;
    let ids = |a: &Answer| a.body["jobs"].as_array().unwrap().iter().map(|j| j["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(ids(&call(&st, "GET", "/backups", &mom, None).await), [hers.clone()]);
    assert_eq!(ids(&call(&st, "GET", "/backups", OWNER, None).await), [owners.clone()]);
    for (who, other) in [(OWNER, &hers), (mom.as_str(), &owners)] {
        assert_eq!(call(&st, "GET", &format!("/backups/{other}"), who, None).await.status, StatusCode::NOT_FOUND);
        assert_eq!(call(&st, "POST", &format!("/backups/{other}/verify"), who, None).await.status, StatusCode::NOT_FOUND);
        assert_eq!(call(&st, "POST", &format!("/backups/{other}/cancel"), who, None).await.status, StatusCode::NOT_FOUND);
        let step = call(&st, "POST", &format!("/backups/{other}/step"), who, Some(json!({ "step": "send", "state": "done" }))).await;
        assert_eq!(step.status, StatusCode::NOT_FOUND);
        let file = call(&st, "POST", &format!("/backups/{other}/file"), who, Some(json!({ "path": "a", "size": 1, "sha256": "0".repeat(64), "md5": "0".repeat(32) }))).await;
        assert_eq!(file.status, StatusCode::NOT_FOUND);
    }

    // Her job's upload and an ordinary one: both hers in Transfers, neither the owner's.
    let data = bytes(10, 1);
    assert_eq!(upload(&st, &mom, &hers, "People/mom/SecretTrip", "diary.bin", &data, &sha_of(&data)).await.body["done"], true);
    let start = call(&st, "POST", "/upload/parts/start", &mom, Some(json!({ "parent": "Shared", "name": "ordinary.bin", "size": 10 }))).await;
    assert_eq!(put_piece(&st, &mom, start.body["id"].as_str().unwrap(), 0, data.clone()).await.body["done"], true);
    let names = |a: &Answer| a.body["history"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert!(names(&call(&st, "GET", "/transfers", OWNER, None).await).is_empty());
    assert_eq!(names(&call(&st, "GET", "/transfers", &mom, None).await), ["ordinary.bin", "diary.bin"]);
    // Nor one that names a job that is not hers.
    let start = call(&st, "POST", "/upload/parts/start", &mom, Some(json!({ "parent": "Shared", "name": "not-a-job.bin", "size": 10, "job": owners }))).await;
    assert_eq!(put_piece(&st, &mom, start.body["id"].as_str().unwrap(), 0, data.clone()).await.body["done"], true);
    assert!(names(&call(&st, "GET", "/transfers", OWNER, None).await).is_empty());
    assert_eq!(names(&call(&st, "GET", "/transfers", &mom, None).await), ["not-a-job.bin", "ordinary.bin", "diary.bin"]);

    // The owner's own job calls (an admin's are recorded with detail) leave no names behind.
    assert_eq!(upload(&st, OWNER, &owners, "Shared/OwnerSecret", "plans.bin", &data, &sha_of(&data)).await.body["done"], true);
    let empty = Request::builder()
        .method("PUT")
        .uri(format!("/api/v1/upload?parent=Shared%2FOwnerSecret&name=blank-plans.txt&size=0&job={owners}"))
        .header(header::HOST, "127.0.0.1")
        .header(header::AUTHORIZATION, format!("Bearer {OWNER}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(crate::router(st.clone(), None).oneshot(empty).await.unwrap().status(), StatusCode::OK);
    let mut seen = String::new();
    fn read_all(dir: &Path, skip: &[&str], out: &mut String) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                read_all(&path, skip, out);
            } else if !skip.iter().any(|s| path.file_name().is_some_and(|n| n == *s)) {
                out.push_str(&String::from_utf8_lossy(&std::fs::read(&path).unwrap_or_default()));
            }
        }
    }
    read_all(&root.join(crate::META_DIR).join("security"), &[LOG_FILE, "transfers.log"], &mut seen);
    for secret in ["OwnerSecret", "SecretTrip", "plans.bin", "blank-plans", "diary.bin"] {
        assert!(!seen.contains(secret), "{secret} is in the security record");
    }
    clean_up(&[&root]);
}

// One read-back at a time; one waiting behind someone else's is told only that.
#[tokio::test(flavor = "multi_thread")]
async fn a_read_back_waiting_on_someone_elses_says_nothing_about_it() {
    let root = scratch();
    let st = test_box(&root);
    let mom = mom_with_sealed_space(&st).await;
    let data = bytes(2000, 2);
    let id = start_job(&st, &mom, "People/mom", "Photos", 1, 2000).await;
    assert_eq!(upload(&st, &mom, &id, "People/mom/Photos", "p.jpg", &data, &sha_of(&data)).await.body["done"], true);
    assert_eq!(call(&st, "POST", &format!("/backups/{id}/file"), &mom, Some(json!({ "path": "p.jpg", "size": 2000, "sha256": sha_of(&data), "md5": md5_of(&data) }))).await.status, StatusCode::OK);

    *st.backups.disk.lock().unwrap() = Some(people::OWNER.to_string());
    assert_eq!(call(&st, "POST", &format!("/backups/{id}/verify"), &mom, None).await.status, StatusCode::OK);
    let mut waiting = Value::Null;
    for _ in 0..200 {
        let a = call(&st, "GET", &format!("/backups/{id}"), &mom, None).await;
        if a.body["verify"]["waiting"].as_str().is_some_and(|w| !w.is_empty()) {
            waiting = a.body.clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(waiting["verify"]["waiting"], "waiting for another person's transfer to finish");
    assert!(!waiting.to_string().contains(people::OWNER), "nothing names whose it is");
    *st.backups.disk.lock().unwrap() = None;
    assert_eq!(settled(&st, &mom, &id).await.body["state"], VERIFIED);
    clean_up(&[&root]);
}

// The history is append-only and chained: jobs are read back from it when the box starts,
// and a line changed in the middle shows.
#[test]
fn the_history_is_chained_and_read_back_at_start() {
    let dir = scratch();
    let hub = Backups::open(dir.clone()).unwrap();
    let info = Info { name: "Trip".into(), place: "Shared/Trip".into(), files_total: 1, bytes_total: 5, ..Info::default() };
    hub.append("j1", "mom", "created", serde_json::to_value(&info).unwrap()).unwrap();
    hub.step("j1", "mom", &Step { step: "send".into(), state: "running".into(), ..Step::default() }).unwrap();
    hub.step("j1", "mom", &Step { step: "send".into(), state: "done".into(), bytes: 5, ..Step::default() }).unwrap();
    hub.append("j1", "mom", "file", serde_json::to_value(Landed { path: "a.txt".into(), size: 5, sha256: "a".repeat(64), md5: "b".repeat(32) }).unwrap()).unwrap();
    hub.set_state("j1", "mom", StateData { state: VERIFYING.into(), ..StateData::default() }).unwrap();
    assert_eq!(hub.verify_log(), Verdict { intact: true, entries: 5, broken_at: None });

    // Opened again (the box restarted mid read-back): the job is back, asking to be verified.
    let again = Backups::open(dir.clone()).unwrap();
    let job = again.get("mom", "j1", true).unwrap();
    assert_eq!((job.state.as_str(), job.files_landed, job.steps.len()), (SENDING, 1, 1), "{job:?}");
    assert_eq!(job.steps[0].state, "done", "a step replaces the one with its key");
    assert!(job.error.contains("restarted"));
    assert_eq!(job.landed, Some(vec!["a.txt".to_string()]));
    assert!(again.get("owner", "j1", false).is_none(), "the owner does not see it");
    assert!(again.list("owner").is_empty());

    let file = dir.join(LOG_FILE);
    let text = std::fs::read_to_string(&file).unwrap().replacen("Shared/Trip", "Shared/Elsewhere", 1);
    std::fs::write(&file, text).unwrap();
    assert_eq!(again.verify_log().broken_at, Some(1));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_private_call_is_known() {
    assert!(is_private_call("/backups/new", None, b"{}"));
    assert!(is_private_call("/backups/abc/file", None, b""));
    assert!(is_private_call("/upload/parts/start", None, br#"{"parent":"Shared","name":"x","job":"abc"}"#));
    assert!(!is_private_call("/upload/parts/start", None, br#"{"parent":"Shared","name":"x"}"#));
    // An empty file of a job goes up in one request, the job in its query.
    assert!(is_private_call("/upload", Some("parent=Shared%2FPics&name=empty.txt&size=0&job=abc"), b""));
    assert!(is_private_call("/host/upload", Some("job=abc&parent=%2Fsrv&name=x"), b""));
    assert!(!is_private_call("/upload", Some("parent=Shared&name=x&job="), b""));
    assert!(!is_private_call("/upload", Some("parent=Shared&name=x"), b""));
    assert!(!is_private_call("/transfers", None, b""));
}

#[test]
fn room_is_measured_on_the_disk_of_a_folder_not_made_yet() {
    let dir = scratch();
    std::fs::create_dir_all(&dir).unwrap();
    assert!(space_at(&dir) > 0);
    // The same disk: the same free space, give or take what other tests write meanwhile.
    let (deeper, here) = (space_at(&dir.join("backups").join("photos")), space_at(&dir));
    assert!(deeper.abs_diff(here) < 256 * 1024 * 1024, "{deeper} and {here}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A box whose storage root is `<scratch>/files` with Sam as a member (storage.rs): answers
/// the box, the root and Sam's session.
async fn box_with_root() -> (PathBuf, Shared, PathBuf, String) {
    let dir = scratch();
    let st = test_box(&dir.join("vault"));
    let root = dir.join("files");
    std::fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    st.people.add("Sam", "first-password-1", people::MEMBER).unwrap();
    std::fs::create_dir_all(st.root.join(crate::PEOPLE_DIR).join("sam")).unwrap();
    st.people.set_password("sam", "first-password-1", "sam-password-1").unwrap();
    st.files.set_root(root.clone(), None).unwrap();
    let everyone: Vec<(String, String)> = st.people.list().into_iter().map(|p| (p.id, p.name)).collect();
    st.files.ensure_all(&everyone).unwrap();
    let sam = sign_in(&st, "sam", "sam-password-1").await;
    (dir, st, root, sam)
}

// With a storage root, a backup goes into the person's own Backups folder under it: the box
// finds each file there as it lands and reads it back from there, it shows in My Drive, and
// after the Owner moves the root it is verified again from where it is now. It is never made
// beside everyone's folders.
#[tokio::test(flavor = "multi_thread")]
async fn a_backup_lands_under_the_storage_root_and_is_found_after_the_root_moves() {
    let (dir, st, root, sam) = box_with_root().await;
    for closed in ["", "user", "user/sam"] {
        let refused = call(&st, "POST", "/backups/new", &sam, Some(json!({ "parent": closed, "folder": "Trip", "filesTotal": 1, "bytesTotal": 1 }))).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{closed:?}: {}", refused.text);
    }
    assert!(!root.join("user/Trip").exists() && !root.join("user/sam/Trip").exists());

    let src = scratch().join("Trip");
    let device = scratch();
    repack(&src, false);
    let base = serve(&st).await;
    let file = state_file(&device, &base, &src, "user/sam/Backups");
    let (out, said) = send(&file, &sam, quick(None)).await;
    out.unwrap_or_else(|e| panic!("{e}: {said:?}"));
    let kept = State::load(&file).unwrap();
    assert_eq!((kept.outcome.as_str(), kept.place.as_str()), ("verified", "user/sam/Backups/Trip"), "{}", kept.error);
    assert!(root.join("user/sam/Backups/Trip/fg-01.bin").is_file(), "the files are under the root");
    assert!(root.join("user/sam/Backups/Trip/SHA256SUMS").is_file());
    assert!(!st.root.join("user").exists(), "nothing was made in the vault");
    let listed = call(&st, "GET", "/list?path=user%2Fsam%2FBackups%2FTrip", &sam, None).await;
    assert!(listed.text.contains("user/sam/Backups/Trip/fg-01.bin"), "{}", listed.text);

    // The Owner moves the root: the job's place is an id, so it is found in the new one.
    let moved = dir.join("moved");
    crate::storage::copy_tree(&root, &moved).unwrap();
    st.files.set_root(moved.clone(), Some(root.clone())).unwrap();
    clean_up(&[&root]);
    assert_eq!(call(&st, "POST", &format!("/backups/{}/verify", kept.job), &sam, Some(json!({ "again": true }))).await.status, StatusCode::OK);
    let after = settled(&st, &sam, &kept.job).await;
    assert_eq!(after.body["state"], VERIFIED, "{}", after.text);
    clean_up(&[&dir, src.parent().unwrap(), &device]);
}

// A read-back writes the sums after its request has answered: while the Owner moves the
// storage root it waits, saying only that everyone's files are moving, and carries on after.
#[tokio::test(flavor = "multi_thread")]
async fn a_read_back_waits_for_a_root_move() {
    let (dir, st, _root, sam) = box_with_root().await;
    let data = bytes(3000, 4);
    let id = start_job(&st, &sam, "user/sam/Backups", "Notes", 1, 3000).await;
    assert_eq!(upload(&st, &sam, &id, "user/sam/Backups/Notes", "n.bin", &data, &sha_of(&data)).await.body["done"], true);
    let told = call(&st, "POST", &format!("/backups/{id}/file"), &sam, Some(json!({ "path": "n.bin", "size": 3000, "sha256": sha_of(&data), "md5": md5_of(&data) }))).await;
    assert_eq!(told.status, StatusCode::OK, "{}", told.text);

    // Held behind someone else's read-back, then a move begins.
    *st.backups.disk.lock().unwrap() = Some(people::OWNER.to_string());
    assert_eq!(call(&st, "POST", &format!("/backups/{id}/verify"), &sam, None).await.status, StatusCode::OK);
    assert!(st.files.begin_move());
    *st.backups.disk.lock().unwrap() = None;
    let mut said = String::new();
    for _ in 0..200 {
        let a = call(&st, "GET", &format!("/backups/{id}"), &sam, None).await;
        said = a.body["verify"]["waiting"].as_str().unwrap_or_default().to_string();
        if said == MOVING_WAIT {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(said, MOVING_WAIT);
    assert_eq!(call(&st, "GET", &format!("/backups/{id}"), &sam, None).await.body["state"], VERIFYING);
    st.files.end_move();
    let done = settled(&st, &sam, &id).await;
    assert_eq!(done.body["state"], VERIFIED, "{}", done.text);
    clean_up(&[&dir]);
}

// The box going away mid-job (unreachable, or restarted and forgetting the upload under way)
// is waited out, not failed: the run ends "waiting", the box's job is still sending with no
// failed step, and the next run carries on and verifies it.
#[tokio::test(flavor = "multi_thread")]
async fn a_box_that_goes_away_mid_job_is_waited_for_not_failed() {
    let root = scratch();
    let src = scratch().join("Away");
    let device = scratch();
    let st = test_box(&root);
    repack(&src, false);
    let base = serve(&st).await;
    let file = state_file(&device, &base, &src, "Shared");

    let (first, _) = send(&file, OWNER, quick(Some(150_000))).await;
    assert!(first.is_ok());
    // The box restarts (its uploads in pieces are forgotten) and cannot be reached for a while.
    st.parts.sweep(Duration::ZERO);
    let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let nowhere = format!("http://{}", gone.local_addr().unwrap());
    drop(gone);
    let mut kept = State::load(&file).unwrap();
    kept.box_url = nowhere;
    kept.save(&file).unwrap();
    let (second, said) = send(&file, OWNER, quick(None)).await;
    assert!(second.is_ok(), "{second:?}");
    assert!(said.iter().any(|l| l["event"] == "waiting"), "{said:?}");
    let kept = State::load(&file).unwrap();
    assert_eq!(kept.outcome, "waiting");
    assert!(kept.error.contains("could not be reached"), "{}", kept.error);
    let job = call(&st, "GET", &format!("/backups/{}", kept.job), OWNER, None).await;
    assert_eq!(job.body["state"], SENDING, "the job is not failed: {}", job.text);
    assert!(job.body["steps"].as_array().unwrap().iter().all(|s| s["state"] != "failed"), "{}", job.text);

    // Back again: the file the box forgot is begun again, and the job is verified.
    let mut kept = State::load(&file).unwrap();
    kept.box_url = base.clone();
    kept.save(&file).unwrap();
    let (third, said) = send(&file, OWNER, quick(None)).await;
    third.unwrap_or_else(|e| panic!("{e}: {said:?}"));
    let kept = State::load(&file).unwrap();
    assert_eq!(kept.outcome, "verified", "{}", kept.error);
    assert_eq!(settled(&st, OWNER, &kept.job).await.body["state"], VERIFIED);
    clean_up(&[&root, src.parent().unwrap(), &device]);
}

// A read-back that cannot reach the place at all (the storage root's drive unplugged) is not
// the files being wrong: the job is left sending, the step says why, and it verifies once the
// drive is back.
#[tokio::test(flavor = "multi_thread")]
async fn a_read_back_with_the_drive_away_waits_rather_than_fails() {
    let (dir, st, _root, sam) = box_with_root().await;
    let data = bytes(1500, 6);
    let id = start_job(&st, &sam, "user/sam/Backups", "Away", 1, 1500).await;
    assert_eq!(upload(&st, &sam, &id, "user/sam/Backups/Away", "a.bin", &data, &sha_of(&data)).await.body["done"], true);
    let told = call(&st, "POST", &format!("/backups/{id}/file"), &sam, Some(json!({ "path": "a.bin", "size": 1500, "sha256": sha_of(&data), "md5": md5_of(&data) }))).await;
    assert_eq!(told.status, StatusCode::OK, "{}", told.text);
    // The verify call itself is refused while the drive is away; one under way finds it gone.
    *st.backups.disk.lock().unwrap() = Some(people::OWNER.to_string());
    assert_eq!(call(&st, "POST", &format!("/backups/{id}/verify"), &sam, None).await.status, StatusCode::OK);
    st.files.set_ready(false);
    *st.backups.disk.lock().unwrap() = None;
    let away = settled(&st, &sam, &id).await;
    assert_eq!(away.body["state"], SENDING, "{}", away.text);
    assert!(away.body["error"].as_str().unwrap().contains("not there now"), "{}", away.text);
    assert!(away.body["steps"].as_array().unwrap().iter().all(|s| s["step"] != "done"), "{}", away.text);
    st.files.set_ready(true);
    assert_eq!(call(&st, "POST", &format!("/backups/{id}/verify"), &sam, None).await.status, StatusCode::OK);
    let done = settled(&st, &sam, &id).await;
    assert_eq!(done.body["state"], VERIFIED, "{}", done.text);
    assert_eq!(done.body["error"], "");
    clean_up(&[&dir]);
}

// A backup made by hand (the GTA VI repack, by a script: plain files with SHA256SUMS and
// MD5SUMS) is adopted where it is: every file it lists is read back and checked, nothing in
// the folder is written, and from then on it has a history and Verify again. A damaged one
// says which file.
#[tokio::test(flavor = "multi_thread")]
async fn a_backup_made_by_hand_is_adopted_and_checked_where_it_is() {
    let root = scratch();
    let st = test_box(&root);
    let mom = mom_with_sealed_space(&st).await;
    let made = |name: &str, damaged: bool| {
        let dir = root.join("Shared").join(name);
        std::fs::create_dir_all(dir.join("Redist")).unwrap();
        let (big, small) = (bytes(40_000, 1), bytes(900, 2));
        std::fs::write(dir.join("fg-01.bin"), &big).unwrap();
        std::fs::write(dir.join("Redist").join("a.txt"), &small).unwrap();
        let sha_small = if damaged { "f".repeat(64) } else { sha_of(&small) };
        std::fs::write(dir.join("SHA256SUMS"), format!("{} *fg-01.bin\n{sha_small}  Redist/a.txt\n", sha_of(&big))).unwrap();
        // MD5SUMS covers one of the two: the other's MD5 is read and kept.
        std::fs::write(dir.join("MD5SUMS"), format!("{}  fg-01.bin\n", md5_of(&big))).unwrap();
        dir
    };
    let dir = made("GTA VI", false);
    let before: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
    let a = call(&st, "POST", "/backups/adopt", &mom, Some(json!({ "place": "Shared/GTA VI" }))).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.text);
    let id = a.body["id"].as_str().unwrap().to_string();
    let done = settled(&st, &mom, &id).await;
    assert_eq!(done.body["state"], VERIFIED, "{}", done.text);
    assert_eq!(done.body["report"], "Checked where it is: all 2 files match SHA256SUMS and MD5SUMS, 39.9 KiB.");
    assert_eq!((done.body["adopted"].as_bool(), done.body["filesTotal"].as_u64()), (Some(true), Some(2)));
    assert_eq!(done.body["written"]["sha256"], "SHA256SUMS");
    let after: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(before, after, "nothing was written in the folder");
    assert!(!std::fs::metadata(dir.join("fg-01.bin")).unwrap().permissions().readonly(), "nor changed");
    // Hers alone, like any job.
    assert_eq!(call(&st, "GET", &format!("/backups/{id}"), OWNER, None).await.status, StatusCode::NOT_FOUND);
    // Verify again checks SHA-256 and the MD5 read for the file MD5SUMS left out.
    assert_eq!(call(&st, "POST", &format!("/backups/{id}/verify"), &mom, Some(json!({ "again": true }))).await.status, StatusCode::OK);
    assert_eq!(settled(&st, &mom, &id).await.body["state"], VERIFIED);
    std::fs::write(dir.join("Redist").join("a.txt"), bytes(900, 3)).unwrap();
    call(&st, "POST", &format!("/backups/{id}/verify"), &mom, Some(json!({ "again": true }))).await;
    assert_eq!(settled(&st, &mom, &id).await.body["error"], "Redist/a.txt does not match what was sent and verified (of 1 that do not)");

    // One whose list says otherwise than its files: failed, naming the file.
    made("Damaged", true);
    let b = call(&st, "POST", "/backups/adopt", &mom, Some(json!({ "place": "Shared/Damaged" }))).await;
    let failed = settled(&st, &mom, b.body["id"].as_str().unwrap()).await;
    assert_eq!(failed.body["state"], FAILED, "{}", failed.text);
    assert_eq!(failed.body["error"], "Redist/a.txt does not match its SHA-256 in SHA256SUMS (of 1 that do not)");
    // No SHA256SUMS: nothing to check against.
    std::fs::create_dir_all(root.join("Shared/Plain")).unwrap();
    assert_eq!(call(&st, "POST", "/backups/adopt", &mom, Some(json!({ "place": "Shared/Plain" }))).await.status, StatusCode::BAD_REQUEST);
    // Someone else's space is not hers to check.
    assert_eq!(call(&st, "POST", "/backups/adopt", &mom, Some(json!({ "place": "People/owner" }))).await.status, StatusCode::FORBIDDEN);
    clean_up(&[&root]);
}
