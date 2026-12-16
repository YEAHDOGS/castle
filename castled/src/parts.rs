//! Uploads in pieces: one file of any size sent as many requests, each small enough for
//! anything in between (Cloudflare takes at most 100 MB in one request, door.rs).
//!
//! `POST /upload/parts/start` is checked exactly like a whole upload (main.rs
//! `vault_upload_ready` / `host_upload_ready`) and starts that same upload with a body fed
//! from the pieces as they come (`vault_upload_land` / `host_upload_land`): the file lands
//! in the holding folder, is checked against the size (and SHA-256) the sender said, and
//! only then gets its name, the same as an upload in one request. Nothing short ever lands.
//!
//! `PUT /upload/parts/{id}?at=<offset>` sends the next piece. `at` must be where the box is
//! (`got`), or the answer is 409 with `got` so the sender carries on from there: a piece that
//! broke off halfway keeps what arrived, and the sender resends from `got`. One piece at a
//! time per upload. The piece that brings the last byte waits for the file to land (up to a
//! minute) and answers what was added, or `finishing` when a big copy to another drive is
//! still going; `GET /upload/parts/{id}` tells where an upload is, for resuming and for
//! waiting on one that is finishing.
//!
//! An upload nobody has sent to for an hour is ended: its half-received file is removed and
//! nothing is added. Uploads are kept in memory only; a box restart ends them all the same way.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{Extension, Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::{ApiError, ApiResult, Caller, MASTER_OFF, Shared, UploadQuery, Who};

/// An upload nobody has sent to for this long is ended.
pub const IDLE: Duration = Duration::from_secs(60 * 60);
/// How often abandoned uploads are looked for.
pub const SWEEP_EVERY: Duration = Duration::from_secs(5 * 60);
/// How long the last piece waits for the file to land before answering `finishing`.
const FINISH_WAIT: Duration = Duration::from_secs(60);
/// Uploads in pieces one person may have open at once.
const MAX_OPEN_PER_PERSON: usize = 32;
/// Chunks waiting between a piece and the file it feeds.
const QUEUE: usize = 8;

/// The calls on the private router (grants.rs maps them).
pub const START: &str = "/upload/parts/start";
pub const PIECE: &str = "/upload/parts/{id}";

/// A piece's call: its body is a slice of the file, never read into the security record, and
/// each piece is not recorded on its own (the start is, and the transfer history keeps the upload).
pub fn is_piece(path: &str) -> bool {
    path.strip_prefix("/upload/parts/").is_some_and(|id| !id.is_empty() && !id.contains('/') && path != START)
}

type Chunk = Result<Bytes, std::io::Error>;
type Outcome = Result<Value, (StatusCode, String)>;

/// The uploads in pieces under way.
#[derive(Default)]
pub struct Parts {
    open: Mutex<HashMap<String, Arc<Upload>>>,
}

pub struct Upload {
    person: String,
    size: u64,
    /// Bytes passed on to the file so far.
    got: AtomicU64,
    /// Held while a piece arrives: one piece at a time.
    feed: tokio::sync::Mutex<Feed>,
    state: Mutex<Status>,
}

struct Feed {
    /// Dropped once the last byte is in (the file is then complete) or the upload is ended.
    sender: Option<mpsc::Sender<Chunk>>,
    task: Option<tokio::task::JoinHandle<()>>,
}

struct Status {
    touched: Instant,
    /// What the upload came to, once it did.
    outcome: Option<Outcome>,
}

impl Upload {
    fn touch(&self) {
        self.state.lock().unwrap().touched = Instant::now();
    }

    fn outcome(&self) -> Option<Outcome> {
        self.state.lock().unwrap().outcome.clone()
    }

    fn got(&self) -> u64 {
        self.got.load(Ordering::SeqCst)
    }

    /// Where it is, as GET answers it.
    fn report(&self) -> Value {
        let got = self.got();
        let mut out = json!({ "got": got, "size": self.size, "finishing": false, "done": false });
        match self.outcome() {
            Some(Ok(node)) => {
                out["done"] = json!(true);
                out["node"] = node;
            }
            Some(Err((_, why))) => out["error"] = json!(why),
            None => out["finishing"] = json!(got == self.size),
        }
        out
    }
}

/// Ends an upload's file: what it had received is removed and nothing is added.
fn abandon(sender: mpsc::Sender<Chunk>, why: &'static str) {
    tokio::spawn(async move {
        let _ = sender.send(Err(std::io::Error::other(why))).await;
    });
}

impl Parts {
    /// Starts an upload of `size` bytes for `person`: `land` reads the body and adds the file.
    fn begin<F, Fut>(&self, person: &str, size: u64, land: F) -> String
    where
        F: FnOnce(Body) -> Fut,
        Fut: std::future::Future<Output = ApiResult<Value>> + Send + 'static,
    {
        let (sender, receiver) = mpsc::channel::<Chunk>(QUEUE);
        let body = Body::from_stream(futures_util::stream::unfold(receiver, |mut receiver| async move { receiver.recv().await.map(|chunk| (chunk, receiver)) }));
        let upload = Arc::new(Upload {
            person: person.to_string(),
            size,
            got: AtomicU64::new(0),
            feed: tokio::sync::Mutex::new(Feed { sender: Some(sender), task: None }),
            state: Mutex::new(Status { touched: Instant::now(), outcome: None }),
        });
        let landing = land(body);
        let me = upload.clone();
        let task = tokio::spawn(async move {
            let outcome = landing.await.map_err(|e| (e.0, e.1));
            me.state.lock().unwrap().outcome = Some(outcome);
        });
        upload.feed.try_lock().expect("a new upload is not yet shared").task = Some(task);
        let id = crate::random_hex(16);
        self.open.lock().unwrap().insert(id.clone(), upload);
        id
    }

    fn get(&self, id: &str) -> Option<Arc<Upload>> {
        self.open.lock().unwrap().get(id).cloned()
    }

    /// Whether any upload is still receiving or landing, anyone's.
    pub fn any_open(&self) -> bool {
        self.open.lock().unwrap().values().any(|u| u.outcome().is_none())
    }

    fn open_for(&self, person: &str) -> usize {
        self.open.lock().unwrap().values().filter(|u| u.person == person && u.outcome().is_none()).count()
    }

    /// Forgets uploads nobody has touched for `idle`. One still receiving is ended first, so
    /// its half-received file is removed; one whose last byte is in and is still landing is
    /// left to finish.
    pub fn sweep(&self, idle: Duration) {
        self.open.lock().unwrap().retain(|_, upload| {
            if upload.state.lock().unwrap().touched.elapsed() < idle {
                return true;
            }
            if upload.outcome().is_some() {
                return false;
            }
            let Ok(mut feed) = upload.feed.try_lock() else {
                return true;
            };
            match feed.sender.take() {
                Some(sender) => {
                    abandon(sender, "the upload was abandoned");
                    false
                }
                // Its last byte is in: it is landing.
                None => true,
            }
        });
    }
}

/// Looks for abandoned uploads every few minutes, for as long as the box runs.
pub fn keep_tidy(st: Shared) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(SWEEP_EVERY);
        loop {
            every.tick().await;
            st.parts.sweep(IDLE);
        }
    });
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Route {
    /// Into the vault (`PUT /upload`).
    #[default]
    Vault,
    /// Into a folder on this computer (`PUT /host/upload`).
    Host,
}

#[derive(Deserialize)]
pub struct StartBody {
    #[serde(default)]
    parent: String,
    name: String,
    size: u64,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    batch: String,
    #[serde(default, rename = "batchName")]
    batch_name: String,
    #[serde(default)]
    route: Route,
    /// The backup job this file is for (backups.rs): its transfer is its person's alone.
    #[serde(default)]
    job: String,
}

pub async fn start(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>, Json(b): Json<StartBody>) -> ApiResult<Json<Value>> {
    if b.size == 0 {
        return Err(ApiError::bad("an empty file goes up in one request"));
    }
    st.parts.sweep(IDLE);
    if st.parts.open_for(&who.person) >= MAX_OPEN_PER_PERSON {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too many uploads under way: finish some first".into()));
    }
    let size = b.size;
    let q = UploadQuery { parent: b.parent, name: b.name, size: Some(size), sha256: b.sha256, batch: b.batch, batch_name: b.batch_name, job: b.job };
    let id = match b.route {
        Route::Vault => {
            let ready = crate::vault_upload_ready(&st, &caller, &who, &q)?;
            let landing = st.clone();
            st.parts.begin(&who.person, size, move |body| async move { crate::vault_upload_land(landing, ready, q, body).await.map(|node| json!(node)) })
        }
        Route::Host => {
            // `PUT /host/upload` needs Master (grants.rs): the same here.
            if !who.master {
                return Err(ApiError(StatusCode::FORBIDDEN, MASTER_OFF.into()));
            }
            let ready = crate::host_upload_ready(&st, &caller, &who, &q).await?;
            let landing = st.clone();
            st.parts.begin(&who.person, size, move |body| async move { crate::host_upload_land(landing, ready, q, body).await.map(|node| json!(node)) })
        }
    };
    Ok(Json(json!({ "id": id, "got": 0 })))
}

/// An answer that says where the upload is, so the sender knows where to carry on.
fn refused(code: StatusCode, why: &str, got: u64) -> Response {
    (code, Json(json!({ "error": why, "got": got }))).into_response()
}

/// What the upload came to, as the last piece answers it.
fn ended(upload: &Upload, outcome: Outcome) -> Response {
    match outcome {
        Ok(node) => Json(json!({ "done": true, "got": upload.got(), "node": node })).into_response(),
        Err((code, why)) => refused(code, &why, upload.got()),
    }
}

/// The upload `id`, when it is this person's. Someone else's is not found, the same as none.
fn theirs(st: &Shared, who: &Who, id: &str) -> ApiResult<Arc<Upload>> {
    st.parts.get(id).filter(|u| u.person == who.person).ok_or_else(ApiError::not_found)
}

pub async fn status(State(st): State<Shared>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>) -> ApiResult<Json<Value>> {
    Ok(Json(theirs(&st, &who, &id)?.report()))
}

#[derive(Deserialize)]
pub struct AtQuery {
    at: u64,
}

pub async fn piece(State(st): State<Shared>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>, Query(q): Query<AtQuery>, body: Body) -> Response {
    let upload = match theirs(&st, &who, &id) {
        Ok(upload) => upload,
        Err(e) => return e.into_response(),
    };
    let Ok(mut feed) = upload.feed.try_lock() else {
        return refused(StatusCode::CONFLICT, "a piece of this upload is already arriving", upload.got());
    };
    upload.touch();
    if let Some(outcome) = upload.outcome() {
        return ended(&upload, outcome);
    }
    if q.at != upload.got() {
        return refused(StatusCode::CONFLICT, "send from where the box is", upload.got());
    }
    let Some(sender) = feed.sender.clone() else {
        // Every byte is in: it is landing.
        return Json(upload.report()).into_response();
    };
    let mut stream = body.into_data_stream();
    let mut broke = false;
    let mut closed = false;
    while let Some(chunk) = stream.next().await {
        let Ok(bytes) = chunk else {
            broke = true;
            break;
        };
        if bytes.is_empty() {
            continue;
        }
        let len = bytes.len() as u64;
        if upload.got() + len > upload.size {
            drop(sender);
            if let Some(sender) = feed.sender.take() {
                abandon(sender, "more arrived than the upload said");
            }
            return refused(StatusCode::BAD_REQUEST, &format!("more arrived than the {} bytes this upload said; nothing was added", upload.size), upload.got());
        }
        if sender.send(Ok(bytes)).await.is_err() {
            // The file stopped taking it: the upload failed (the outcome says why).
            closed = true;
            break;
        }
        upload.got.fetch_add(len, Ordering::SeqCst);
        upload.touch();
    }
    drop(sender);
    if upload.got() == upload.size || closed {
        // The file is complete (or failed): end its body and wait for it to land.
        feed.sender = None;
        if let Some(task) = feed.task.as_mut() {
            if tokio::time::timeout(FINISH_WAIT, task).await.is_ok() {
                feed.task = None;
            }
        }
        upload.touch();
        return match upload.outcome() {
            Some(outcome) => ended(&upload, outcome),
            None => Json(json!({ "got": upload.got(), "finishing": true })).into_response(),
        };
    }
    if broke {
        return refused(StatusCode::BAD_REQUEST, "the piece broke off: send again from got", upload.got());
    }
    Json(json!({ "got": upload.got() })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wallet::tests::{Answer, call, scratch, sign_in, test_box};
    use crate::{META_DIR, landing, people};
    use axum::http::{Request, header};
    use tower::ServiceExt;

    const OWNER: &str = "tttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttt";

    /// A file's worth of bytes that are not all the same.
    fn bytes(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 31 % 251) as u8).collect()
    }

    async fn put(st: &Shared, bearer: &str, id: &str, at: u64, body: Body) -> Answer {
        let req = Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/upload/parts/{id}?at={at}"))
            .header(header::HOST, "127.0.0.1")
            .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
            .body(body)
            .unwrap();
        let res = crate::router(st.clone(), None).oneshot(req).await.unwrap();
        let status = res.status();
        let raw = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
        Answer { status, cache: String::new(), body: serde_json::from_slice(&raw).unwrap_or(Value::Null), text: String::from_utf8_lossy(&raw).into_owned() }
    }

    async fn begin(st: &Shared, bearer: &str, start: Value) -> String {
        let a = call(st, "POST", "/upload/parts/start", bearer, Some(start)).await;
        assert_eq!(a.status, StatusCode::OK, "{}", a.text);
        assert_eq!(a.body["got"], 0);
        a.body["id"].as_str().unwrap().to_string()
    }

    fn holding(st: &Shared) -> usize {
        std::fs::read_dir(st.root.join(META_DIR).join("tmp")).map(|d| d.count()).unwrap_or(0)
    }

    // A file sent in pieces lands whole and byte for byte; a piece sent from the wrong place is
    // told where to carry on from; a piece that breaks off keeps what arrived; nobody else can
    // send to someone's upload.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_in_pieces_lands_whole_and_resumes_where_the_box_is() {
        let root = scratch();
        let st = test_box(&root);
        st.people.add("Mom", "correct horse battery", people::MEMBER).unwrap();
        let mom = sign_in(&st, "Mom", "correct horse battery").await;
        let file = bytes(300_000);
        let mut counter = landing::Counter::default();
        counter.add(&file);
        let sum = counter.finish().sha256;
        let id = begin(&st, OWNER, json!({ "parent": "Shared", "name": "film.mkv", "size": file.len(), "sha256": sum, "batch": "b1", "batchName": "Films" })).await;

        let first = put(&st, OWNER, &id, 0, Body::from(file[..100_000].to_vec())).await;
        assert_eq!((first.status, first.body["got"].as_u64()), (StatusCode::OK, Some(100_000)), "{}", first.text);

        // Resent from the start: told where the box is, nothing doubled.
        let again = put(&st, OWNER, &id, 0, Body::from(file[..100_000].to_vec())).await;
        assert_eq!((again.status, again.body["got"].as_u64()), (StatusCode::CONFLICT, Some(100_000)), "{}", again.text);

        // Someone else cannot send to it, nor see it.
        let hers = put(&st, &mom, &id, 100_000, Body::from(file[100_000..200_000].to_vec())).await;
        assert_eq!(hers.status, StatusCode::NOT_FOUND, "{}", hers.text);
        assert_eq!(call(&st, "GET", &format!("/upload/parts/{id}"), &mom, None).await.status, StatusCode::NOT_FOUND);

        // A piece that breaks off halfway keeps what arrived.
        let half = file[100_000..150_000].to_vec();
        let broken = futures_util::stream::iter(vec![Ok::<Bytes, std::io::Error>(Bytes::from(half)), Err(std::io::Error::other("cut"))]);
        let cut = put(&st, OWNER, &id, 100_000, Body::from_stream(broken)).await;
        assert_eq!((cut.status, cut.body["got"].as_u64()), (StatusCode::BAD_REQUEST, Some(150_000)), "{}", cut.text);
        let seen = call(&st, "GET", &format!("/upload/parts/{id}"), OWNER, None).await;
        assert_eq!((seen.body["got"].as_u64(), seen.body["size"].as_u64(), seen.body["done"].as_bool()), (Some(150_000), Some(300_000), Some(false)), "{}", seen.text);

        let rest = put(&st, OWNER, &id, 150_000, Body::from(file[150_000..250_000].to_vec())).await;
        assert_eq!(rest.body["got"].as_u64(), Some(250_000), "{}", rest.text);
        assert!(!root.join("Shared/film.mkv").exists(), "nothing lands before the last byte");
        let last = put(&st, OWNER, &id, 250_000, Body::from(file[250_000..].to_vec())).await;
        assert_eq!(last.status, StatusCode::OK, "{}", last.text);
        assert_eq!(last.body["done"], true, "{}", last.text);
        assert_eq!(last.body["node"]["id"], "Shared/film.mkv", "{}", last.text);
        assert_eq!(std::fs::read(st.root.join("Shared/film.mkv")).unwrap(), file);
        assert_eq!(holding(&st), 0, "nothing is left waiting");
        let done = call(&st, "GET", &format!("/upload/parts/{id}"), OWNER, None).await;
        assert_eq!(done.body["done"], true, "{}", done.text);

        // The transfer history keeps it as one upload, with its batch.
        let seen = call(&st, "GET", "/transfers", OWNER, None).await;
        let line = &seen.body["history"][0];
        assert_eq!((line["outcome"].as_str(), line["place"].as_str(), line["bytes"].as_u64(), line["batchName"].as_str()), (Some("done"), Some("Shared/film.mkv"), Some(300_000), Some("Films")), "{}", seen.text);
        std::fs::remove_dir_all(root).unwrap();
    }

    // More than the upload said ends it; a file that is not what was said adds nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_that_is_not_what_was_said_adds_nothing() {
        let root = scratch();
        let st = test_box(&root);
        let file = bytes(1000);
        let id = begin(&st, OWNER, json!({ "parent": "Shared", "name": "big.bin", "size": 500 })).await;
        let over = put(&st, OWNER, &id, 0, Body::from(file.clone())).await;
        assert_eq!(over.status, StatusCode::BAD_REQUEST, "{}", over.text);

        let id = begin(&st, OWNER, json!({ "parent": "Shared", "name": "big.bin", "size": 1000, "sha256": "0".repeat(64) })).await;
        let wrong = put(&st, OWNER, &id, 0, Body::from(file)).await;
        assert_eq!(wrong.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", wrong.text);
        let seen = call(&st, "GET", &format!("/upload/parts/{id}"), OWNER, None).await;
        assert!(seen.body["error"].is_string(), "{}", seen.text);

        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!root.join("Shared/big.bin").exists());
        assert_eq!(holding(&st), 0, "nothing is left waiting");
        assert_eq!(call(&st, "POST", "/upload/parts/start", OWNER, Some(json!({ "parent": "Shared", "name": "x", "size": 0 }))).await.status, StatusCode::BAD_REQUEST);
        std::fs::remove_dir_all(root).unwrap();
    }

    // An upload nobody sends to is ended: what it had received is removed, nothing is added.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_abandoned_upload_leaves_nothing_behind() {
        let root = scratch();
        let st = test_box(&root);
        let id = begin(&st, OWNER, json!({ "parent": "Shared", "name": "left.bin", "size": 2000 })).await;
        let first = put(&st, OWNER, &id, 0, Body::from(bytes(1000))).await;
        assert_eq!(first.status, StatusCode::OK, "{}", first.text);
        assert_eq!(holding(&st), 1, "the first piece is waiting in the holding folder");
        st.parts.sweep(Duration::from_secs(60));
        assert_eq!(call(&st, "GET", &format!("/upload/parts/{id}"), OWNER, None).await.status, StatusCode::OK, "a recent upload is kept");

        st.parts.sweep(Duration::ZERO);
        for _ in 0..50 {
            if holding(&st) == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(holding(&st), 0, "the half-received file was removed");
        assert!(!root.join("Shared/left.bin").exists());
        assert_eq!(call(&st, "GET", &format!("/upload/parts/{id}"), OWNER, None).await.status, StatusCode::NOT_FOUND);
        assert_eq!(put(&st, OWNER, &id, 1000, Body::from(bytes(1000))).await.status, StatusCode::NOT_FOUND);
        std::fs::remove_dir_all(root).unwrap();
    }

    // Into a sealed private space the pieces are sealed as they come, the same as one upload.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_in_pieces_into_a_sealed_space_is_sealed() {
        let root = scratch();
        let st = test_box(&root);
        st.people.add("Mom", "first-password-1", people::MEMBER).unwrap();
        std::fs::create_dir_all(st.root.join(crate::PEOPLE_DIR).join("mom")).unwrap();
        st.people.set_password("mom", "first-password-1", "mom-password-1").unwrap();
        let mom = sign_in(&st, "mom", "mom-password-1").await;
        let file = bytes(200_000);
        let id = begin(&st, &mom, json!({ "parent": "People/mom", "name": "letters.zip", "size": file.len() })).await;
        assert_eq!(put(&st, &mom, &id, 0, Body::from(file[..120_000].to_vec())).await.status, StatusCode::OK);
        let last = put(&st, &mom, &id, 120_000, Body::from(file[120_000..].to_vec())).await;
        assert_eq!(last.body["done"], true, "{}", last.text);
        let sealed = std::fs::read(st.root.join("People/mom/letters.zip")).unwrap();
        assert!(!sealed.windows(64).any(|w| w == &file[1000..1064]), "her copy is sealed");
        let back = call(&st, "GET", "/file?path=People%2Fmom%2Fletters.zip", &mom, None).await;
        assert_eq!(back.status, StatusCode::OK);

        // Into a folder on this computer needs Master, as one upload does.
        let host = call(&st, "POST", "/upload/parts/start", &mom, Some(json!({ "parent": "C:/", "name": "x.bin", "size": 10, "route": "host" }))).await;
        assert_eq!(host.status, StatusCode::FORBIDDEN, "{}", host.text);
        std::fs::remove_dir_all(root).unwrap();
    }
}
