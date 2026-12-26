use super::*;
use std::process::Stdio;
use std::time::{Duration, Instant};

#[derive(Deserialize)]
pub struct RequestBody {
    url: String,
    format: String,
}

fn video_id(input: &str) -> Option<String> {
    let url = reqwest::Url::parse(input.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let id = match url.host_str()? {
        "youtu.be" => url.path().strip_prefix('/')?.to_owned(),
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" => {
            let path = url.path();
            if path == "/watch" {
                url.query_pairs().find(|(k, _)| k == "v")?.1.into_owned()
            } else {
                path.strip_prefix("/shorts/")
                    .or_else(|| path.strip_prefix("/embed/"))
                    .or_else(|| path.strip_prefix("/live/"))?
                    .to_owned()
            }
        }
        _ => return None,
    };
    (id.len() == 11
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)))
    .then_some(id)
}

pub async fn start(
    State(st): State<Shared>,
    Extension(who): Extension<Who>,
    Json(body): Json<RequestBody>,
) -> ApiResult<Json<jobs::JobView>> {
    let bad = |msg: &str| ApiError(StatusCode::BAD_REQUEST, msg.into());
    let id = video_id(&body.url).ok_or_else(|| bad("Paste a single YouTube video link."))?;
    let ext = body.format;
    if !matches!(ext.as_str(), "mp3" | "mp4") {
        return Err(bad("Choose MP3 or MP4."));
    }
    let dir = root_downloads(&st, &who)
        .ok_or_else(|| bad("Your Castle Downloads folder is unavailable."))?;
    st.rules.may_add(&dir)?;
    let folder = format!(
        "{}/{}/{}",
        storage::USER_DIR,
        who.folder.as_ref().unwrap(),
        storage::DOWNLOADS
    );
    let name = format!("YouTube {id} - {}.{ext}", random_hex(4));
    let target = format!("{folder}/{name}");
    let state = st.clone();
    let user = who.clone();
    let label = format!("YouTube {id} ({ext})");
    let work = Box::new(move |job: &jobs::Working<'_>| {
        let started = download::now_ms();
        let record = transfers::Start {
            person: user.person.clone(),
            name: name.clone(),
            place: target.clone(),
            from: format!("https://youtu.be/{id}"),
            batch_name: "YouTube".into(),
            mine_only: true,
            ..Default::default()
        };
        let temp = dir.join(format!(".youtube-{}", random_hex(12)));

        let result: Result<String, Option<String>> = (|| {
            std::fs::create_dir(&temp).map_err(|_| Some("Cannot write to Downloads.".into()))?;
            fetch(&temp, &id, &ext, job)?;
            if root_downloads(&state, &user).as_ref() != Some(&dir)
                || state.rules.may_add(&dir).is_err()
            {
                return Err(Some("Downloads folder changed.".into()));
            }
            std::fs::hard_link(temp.join(format!("media.{ext}")), dir.join(&name))
                .map_err(|_| Some("Cannot save the finished file in Downloads.".into()))?;
            Ok(target)
        })();
        let _ = std::fs::remove_dir_all(temp);
        let (outcome, bytes, message) = match &result {
            Ok(_) => (
                "done",
                dir.join(&name).metadata().map_or(0, |m| m.len()),
                "",
            ),
            Err(Some(reason)) => ("failed", 0, reason.as_str()),
            Err(None) => ("stopped", 0, ""),
        };
        state.transfers.record(
            transfers::Kind::Fetch,
            record,
            started,
            bytes,
            outcome,
            message,
        );
        result
    });
    st.jobs
        .run_work(label, folder, 0, false, &who.person, work)
        .map(Json)
        .map_err(bad)
}

fn fetch(dir: &Path, id: &str, ext: &str, job: &jobs::Working<'_>) -> Result<(), Option<String>> {
    let (ffmpeg, _) = theater::ffmpeg_paths()
        .ok_or_else(|| Some("Install FFmpeg and ffprobe on the Castle host.".into()))?;
    let mut cmd = service_paths::command("yt-dlp");
    cmd.args([
        "--ignore-config",
        "--no-playlist",
        "--no-cache-dir",
        "--js-runtimes",
        "node",
        "--max-filesize",
        "2G",
        "--match-filter",
        "!is_live",
        "--ffmpeg-location",
    ])
    .arg(ffmpeg)
    .args(["-o", "media.%(ext)s"]);
    if ext == "mp3" {
        cmd.args([
            "-x",
            "--audio-format",
            "mp3",
            "--audio-quality",
            "0",
            "-f",
            "ba/b",
        ]);
    } else {
        cmd.args([
            "-f",
            "bv[ext=mp4][vcodec^=avc1]+ba[ext=m4a]/b[ext=mp4]",
            "--merge-output-format",
            "mp4",
        ]);
    }
    let mut child = cmd
        .arg(format!("https://www.youtube.com/watch?v={id}"))
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Some("Install yt-dlp on the Castle host.".into()))?;
    let start = Instant::now();
    loop {
        if job.stopped() || start.elapsed() > Duration::from_secs(1800) {
            let _ = child.kill();
            let _ = child.wait();
            return Err((!job.stopped()).then(|| "YouTube download timed out.".into()));
        }
        if let Some(status) = child
            .try_wait()
            .map_err(|_| Some("Could not check yt-dlp.".into()))?
        {
            if status.success() && dir.join(format!("media.{ext}")).is_file() {
                return Ok(());
            }
            return Err(Some("Download failed. Check that the video is public, under 2 GB and available to the host. Update yt-dlp and check Node.js on the host.".into()));
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

#[test]
fn only_single_youtube_videos() {
    for url in [
        "https://youtu.be/abcdefghijk?si=test",
        "https://music.youtube.com/watch?v=abcdefghijk&list=x",
        "https://www.youtube.com/shorts/abcdefghijk",
    ] {
        assert_eq!(video_id(url).as_deref(), Some("abcdefghijk"));
    }
    for url in [
        "https://evil.youtube.com/watch?v=abcdefghijk",
        "https://youtu.be/abcdefghi;j",
        "https://youtube.com/playlist?list=abcdefghijk",
    ] {
        assert_eq!(video_id(url), None);
    }
}

#[tokio::test]
#[ignore = "requires yt-dlp, FFmpeg, Node and live YouTube access"]
async fn youtube_to_device() {
    use crate::wallet::tests::{call, scratch, sign_in, test_box};
    use serde_json::json;
    let root = scratch();
    let st = test_box(&root);
    st.people
        .add("Mom", "correct horse battery", people::MEMBER)
        .unwrap();
    let drive = root.join("drive");
    std::fs::create_dir_all(&drive).unwrap();
    st.files
        .set_first_root(
            drive.canonicalize().unwrap(),
            &[("mom".into(), "Mom".into())],
        )
        .unwrap();
    let token = sign_in(&st, "Mom", "correct horse battery").await;
    for format in ["mp3", "mp4"] {
        let job = call(
            &st,
            "POST",
            "/jobs/youtube",
            &token,
            Some(json!({"url":"https://youtu.be/jNQXAC9IVRw","format":format})),
        )
        .await;
        assert_eq!(job.status, StatusCode::OK, "{}", job.text);
        let now = Instant::now();
        loop {
            assert!(now.elapsed().as_secs() < 120);
            let jobs = call(&st, "GET", "/jobs", &token, None).await;
            let row = &jobs.body[0];
            if row["state"] == "running" {
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
            assert_eq!(row["state"], "done", "{row}");
            let link = call(
                &st,
                "POST",
                "/download",
                &token,
                Some(json!({"ids":[row["to"]],"host":[],"zip":false,"pack":false})),
            )
            .await;
            assert_eq!(link.status, StatusCode::OK, "{}", link.text);
            assert!(link.body["name"].as_str().unwrap().ends_with(format));
            let history = call(&st, "GET", "/transfers?youtube=true", &token, None).await;
            let owner = call(&st, "GET", "/transfers?youtube=true", &"t".repeat(64), None).await;
            assert_eq!(owner.body["history"], json!([]));
            let recent = &history.body["history"][0];
            assert_eq!(recent["place"], row["to"]);
            assert_eq!(recent["outcome"], "done");
            assert!(recent["at"].as_u64().unwrap() >= recent["started"].as_u64().unwrap());
            use tower::ServiceExt;
            let request = axum::http::Request::builder()
                .uri(link.body["url"].as_str().unwrap())
                .header("host", "127.0.0.1")
                .body(axum::body::Body::empty())
                .unwrap();
            let response = crate::router(st.clone(), None)
                .oneshot(request)
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(response.into_body(), 32 * 1024 * 1024)
                .await
                .unwrap();
            assert!(bytes.len() > 1024);
            if format == "mp4" {
                assert_eq!(&bytes[4..8], b"ftyp");
            } else {
                assert!(bytes.starts_with(b"ID3") || bytes[0] == 0xff);
            }
            break;
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}
