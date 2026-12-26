use super::*;
use std::process::Stdio;
use std::time::{Duration, Instant};

#[derive(Deserialize)]
pub struct RequestBody {
    url: String,
    format: String,
    #[serde(default)]
    quality: u16,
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

fn title_stem(title: &str) -> String {
    let mut stem = String::new();
    let mut space = false;
    for c in title.chars() {
        if c.is_whitespace() || c == '_' {
            space = !stem.is_empty();
        } else if c.is_alphanumeric() {
            if stem.len() + c.len_utf8() + usize::from(space) > 200 {
                break;
            }
            if space {
                stem.push('_');
            }
            stem.push(c);
            space = false;
        }
    }
    let upper = stem.to_ascii_uppercase();
    if stem.is_empty() {
        return "Video".into();
    }
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.as_bytes()[3].is_ascii_digit())
    {
        stem.push('_');
    }
    stem
}

#[test]
fn clean_video_titles() {
    assert_eq!(title_stem("  What's   up?! / 2026 🎥 "), "Whats_up_2026");
    assert_eq!(title_stem("Café_東京 — 4K"), "Café_東京_4K");
    assert_eq!(title_stem("../..."), "Video");
    assert_eq!(title_stem("CON"), "CON_");
    assert!(title_stem(&"猫".repeat(250)).len() <= 200);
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
    let quality = body.quality;
    if !matches!(
        (ext.as_str(), quality),
        ("mp3", 0 | 96 | 128 | 192 | 256 | 320) | ("mp4", 0 | 360 | 480 | 720 | 1080 | 1440 | 2160)
    ) {
        return Err(bad("Choose a supported quality for this format."));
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
    let destination = folder.clone();
    let state = st.clone();
    let user = who.clone();
    let label = format!("YouTube {id} ({ext})");
    let work = Box::new(move |job: &jobs::Working<'_>| {
        let started = download::now_ms();
        let mut record = transfers::Start {
            person: user.person.clone(),
            name: format!("YouTube {id}.{ext}"),
            place: destination.clone(),
            from: format!("https://youtu.be/{id}"),
            batch_name: "YouTube".into(),
            mine_only: true,
            ..Default::default()
        };
        let temp = dir.join(format!(".youtube-{}", random_hex(12)));

        let result: Result<String, Option<String>> = (|| {
            std::fs::create_dir(&temp).map_err(|_| Some("Cannot write to Downloads.".into()))?;
            fetch(&temp, &id, &ext, quality, job)?;
            let title = std::fs::read_to_string(temp.join("title.txt"))
                .map_err(|_| Some("Could not read the video title.".into()))?;
            let stem = title_stem(&title);
            if root_downloads(&state, &user).as_ref() != Some(&dir)
                || state.rules.may_add(&dir).is_err()
            {
                return Err(Some("Downloads folder changed.".into()));
            }
            let source = temp.join(format!("media.{ext}"));
            for copy in 1..=10000 {
                let name = if copy == 1 {
                    format!("{stem}.{ext}")
                } else {
                    format!("{stem}_{copy}.{ext}")
                };
                match std::fs::hard_link(&source, dir.join(&name)) {
                    Ok(()) => {
                        record.name = name;
                        record.place = format!("{destination}/{}", record.name);
                        return Ok(record.place.clone());
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(_) => break,
                }
            }
            Err(Some("Cannot save the finished file in Downloads.".into()))
        })();
        let _ = std::fs::remove_dir_all(temp);
        let (outcome, bytes, message) = match &result {
            Ok(_) => (
                "done",
                dir.join(&record.name).metadata().map_or(0, |m| m.len()),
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

fn fetch(
    dir: &Path,
    id: &str,
    ext: &str,
    quality: u16,
    job: &jobs::Working<'_>,
) -> Result<(), Option<String>> {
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
    .args([
        "--print-to-file",
        "after_move:%(title)s",
        "title.txt",
        "-o",
        "media.%(ext)s",
    ]);
    if ext == "mp3" {
        cmd.args([
            "-x",
            "--audio-format",
            "mp3",
            "--audio-quality",
            &quality.to_string(),
            "-f",
            "ba/b",
        ]);
    } else {
        let cap = if quality == 0 {
            String::new()
        } else {
            format!("[height<={quality}]")
        };
        cmd.args([
            "-f",
            &format!("bv[ext=mp4]{cap}+ba[ext=m4a]/b[ext=mp4]{cap}"),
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
            Some(json!({"url":"https://youtu.be/jNQXAC9IVRw","format":format,"quality":if format == "mp3" {192} else {360}})),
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
            assert_eq!(link.body["name"], format!("Me_at_the_zoo.{format}"));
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
