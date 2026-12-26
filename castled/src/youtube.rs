use super::*;
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

#[derive(Deserialize)]
pub struct RequestBody {
    url: String,
    format: String,
    #[serde(default)]
    quality: u16,
}

#[derive(Deserialize)]
pub struct PreviewBody {
    url: String,
}

#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub service: &'static str,
    pub url: String,
    pub title: String,
    pub file_stem: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel_handle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_string: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upload_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub like_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fps: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filesize_approx: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    pub audio_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extractor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_id: Option<String>,
}

static ACTIVE_PREVIEWS: AtomicUsize = AtomicUsize::new(0);
const MAX_PREVIEWS: usize = 6;

struct PreviewSlot;

impl PreviewSlot {
    fn acquire() -> Option<Self> {
        let mut cur = ACTIVE_PREVIEWS.load(Ordering::Relaxed);
        while cur < MAX_PREVIEWS {
            match ACTIVE_PREVIEWS.compare_exchange_weak(
                cur,
                cur + 1,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Some(Self),
                Err(next) => cur = next,
            }
        }
        None
    }
}

impl Drop for PreviewSlot {
    fn drop(&mut self) {
        ACTIVE_PREVIEWS.fetch_sub(1, Ordering::AcqRel);
    }
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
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

struct Source {
    service: &'static str,
    url: String,
    short: bool,
}

fn source(input: &str) -> Option<Source> {
    let link = reqwest::Url::parse(input.trim()).ok()?;
    if !matches!(link.scheme(), "http" | "https")
        || link.port().is_some()
        || !link.username().is_empty()
        || link.password().is_some()
    {
        return None;
    }
    if let Some(id) = video_id(input) {
        return Some(Source {
            service: "YouTube",
            url: format!("https://www.youtube.com/watch?v={id}"),
            short: false,
        });
    }
    let host = link.host_str()?;
    let path = link.path().trim_end_matches('/');
    let parts = path.strip_prefix('/')?.split('/').collect::<Vec<_>>();
    let slug = |s: &str| {
        !s.is_empty()
            && s.len() <= 128
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    };
    let number = |s: &str| !s.is_empty() && s.len() <= 24 && s.bytes().all(|c| c.is_ascii_digit());
    let fb = |id: &str| {
        Some(Source {
            service: "Facebook",
            url: format!("https://www.facebook.com/watch/?v={id}"),
            short: false,
        })
    };
    let (service, short) = match (host, parts.as_slice()) {
        ("instagram.com" | "www.instagram.com", ["p" | "reel" | "reels" | "tv", id])
            if slug(id) =>
        {
            ("Instagram", false)
        }
        ("instagram.com" | "www.instagram.com", [user, "p" | "reel" | "reels" | "tv", id])
            if !user.is_empty()
                && user.len() <= 64
                && user
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._".contains(&c))
                && slug(id) =>
        {
            ("Instagram", false)
        }
        ("tiktok.com" | "www.tiktok.com" | "m.tiktok.com", [author, "video", id])
            if author.starts_with('@')
                && author.len() <= 64
                && author[1..]
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                && number(id) =>
        {
            ("TikTok", false)
        }
        ("vm.tiktok.com" | "vt.tiktok.com", [code]) if slug(code) => ("TikTok", true),
        ("www.tiktok.com" | "tiktok.com", ["t", code]) if slug(code) => ("TikTok", true),
        ("fb.watch", [code]) if slug(code) => ("Facebook", true),
        ("www.facebook.com" | "m.facebook.com" | "facebook.com" | "web.facebook.com", parts) => {
            match parts {
                ["share", "r" | "v", code] if slug(code) => ("Facebook", true),
                ["reel", id] if number(id) => ("Facebook", false),
                ["watch" | "video.php"] => {
                    let id = link.query_pairs().find(|(key, _)| key == "v")?.1;
                    if number(&id) {
                        return fb(&id);
                    }
                    return None;
                }
                [_, "videos", id] | ["videos", id] | [_, "videos", _, id] if number(id) => {
                    return fb(id);
                }
                _ => return None,
            }
        }
        _ => return None,
    };
    let host = match (service, short) {
        ("Instagram", _) => "www.instagram.com",
        ("TikTok", false) => "www.tiktok.com",
        ("Facebook", false) => "www.facebook.com",
        _ => host,
    };
    Some(Source {
        service,
        url: format!("https://{host}{path}/"),
        short,
    })
}

// Follow share links one step at a time, validating each destination before requesting it.
fn expand(source_link: &Source) -> Result<String, Option<String>> {
    if !source_link.short {
        return Ok(source_link.url.clone());
    }
    let failure = || {
        Some(format!(
            "Open the {} share link and paste the full video URL.",
            source_link.service
        ))
    };
    let client = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(8))
        .user_agent(
            "Mozilla/5.0 (Linux; Android 13) AppleWebKit/537.36 Chrome/122.0 Mobile Safari/537.36",
        )
        .build()
        .map_err(|_| failure())?;
    let mut current = source_link.url.clone();
    for _ in 0..4 {
        let res = client.get(&current).send().map_err(|_| failure())?;
        let location = res
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(failure)?;
        let next = res.url().join(location).map_err(|_| failure())?;
        let dest = source(next.as_str())
            .filter(|s| s.service == source_link.service)
            .ok_or_else(failure)?;
        if !dest.short {
            return Ok(dest.url);
        }
        if dest.url == current {
            break;
        }
        current = dest.url;
    }
    Err(failure())
}

#[test]
fn single_post_sources() {
    for (url, service) in [
        (
            "https://www.instagram.com/reel/ABC_123/?igsh=secret",
            "Instagram",
        ),
        (
            "https://www.instagram.com/some.user/reel/ABC_123/",
            "Instagram",
        ),
        ("https://instagram.com/p/Ab-c/", "Instagram"),
        (
            "https://www.tiktok.com/@a.b/video/123456789?share=1",
            "TikTok",
        ),
        ("https://vm.tiktok.com/abc123/", "TikTok"),
        ("https://www.facebook.com/reel/1234567/", "Facebook"),
        ("https://facebook.com/user/videos/1234567/", "Facebook"),
        ("https://m.facebook.com/watch/?v=1234567", "Facebook"),
        ("https://www.facebook.com/share/v/abc123/", "Facebook"),
        ("https://fb.watch/abcd/", "Facebook"),
        ("https://youtu.be/abcdefghijk", "YouTube"),
    ] {
        let post = source(url).unwrap();
        assert_eq!(post.service, service);
        assert!(!post.url.contains("secret"));
    }
    for url in [
        "https://www.tiktok.com/@profile",
        "https://instagram.com.evil.com/p/a",
        "https://facebook.com/share/p/post",
        "https://instagram.com/p/a%2Fb/",
        "https://localhost/watch?v=123",
        "https://www.instagram.com:8888/reel/abc/",
        "file:///tmp/file",
    ] {
        assert!(source(url).is_none());
    }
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

pub async fn preview(Json(body): Json<PreviewBody>) -> ApiResult<Json<Preview>> {
    let post = source(&body.url).ok_or_else(|| {
        ApiError(
            StatusCode::BAD_REQUEST,
            explain_url_rejection(&body.url).into(),
        )
    })?;
    let slot = PreviewSlot::acquire().ok_or_else(|| {
        ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many previews running at once. Try again in a moment.".into(),
        )
    })?;
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        fetch_preview(&post)
    })
    .await
    .map_err(|_| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Preview task failed.".into(),
        )
    })?
    .map(Json)
}

fn format_duration(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn format_upload_date(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() == 8 && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        Some(format!(
            "{}-{}-{}",
            &trimmed[0..4],
            &trimmed[4..6],
            &trimmed[6..8]
        ))
    } else {
        None
    }
}

fn clean_text(raw: &str, max_chars: usize, preserve_newlines: bool) -> Option<String> {
    let cleaned: String = if preserve_newlines {
        raw.replace("\r\n", "\n")
            .replace('\r', "\n")
            .chars()
            .filter(|c| *c == '\n' || !c.is_control())
            .take(max_chars)
            .collect::<String>()
            .trim()
            .to_string()
    } else {
        raw.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .filter(|c| !c.is_control())
            .take(max_chars)
            .collect()
    };
    (!cleaned.is_empty()).then_some(cleaned)
}

fn safe_http_url(raw: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(raw.trim()).ok()?;
    matches!(parsed.scheme(), "http" | "https").then(|| parsed.into())
}

fn parse_preview_json(
    service: &'static str,
    fallback_url: &str,
    info: &serde_json::Value,
    thumbnail: Option<String>,
) -> Preview {
    let str_field = |keys: &[&str], max_chars: usize| -> Option<String> {
        keys.iter().find_map(|k| {
            info.get(*k)
                .and_then(|v| v.as_str())
                .and_then(|s| clean_text(s, max_chars, false))
        })
    };
    let u64_field = |keys: &[&str]| -> Option<u64> {
        keys.iter().find_map(|k| {
            info.get(*k).and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_f64().filter(|n| *n >= 0.0).map(|n| n as u64))
            })
        })
    };

    let title = str_field(&["title", "fulltitle", "alt_title"], 240)
        .unwrap_or_else(|| format!("{service} video"));
    let file_stem = title_stem(&title);
    let url = str_field(&["webpage_url", "original_url"], 512)
        .and_then(|u| safe_http_url(&u))
        .unwrap_or_else(|| fallback_url.to_string());
    let channel = str_field(&["channel", "uploader", "creator", "artist"], 120);
    let channel_handle = str_field(&["uploader_id", "channel_id"], 80)
        .filter(|h| channel.as_deref() != Some(h.as_str()));
    let channel_url =
        str_field(&["channel_url", "uploader_url"], 512).and_then(|u| safe_http_url(&u));
    let duration = info
        .get("duration")
        .and_then(|v| v.as_f64())
        .filter(|d| d.is_finite() && *d >= 0.0);
    let duration_string =
        str_field(&["duration_string"], 32).or_else(|| duration.map(format_duration));
    let upload_date = info
        .get("upload_date")
        .and_then(|v| v.as_str())
        .and_then(format_upload_date)
        .or_else(|| {
            info.get("timestamp")
                .and_then(|v| v.as_i64())
                .and_then(|ts| chrono::DateTime::from_timestamp(ts, 0))
                .map(|dt| dt.format("%Y-%m-%d").to_string())
        });
    let view_count = u64_field(&["view_count"]);
    let like_count = u64_field(&["like_count"]);
    let comment_count = u64_field(&["comment_count"]);

    let mut max_height = info
        .get("height")
        .and_then(|v| v.as_u64())
        .map(|h| h as u32);
    let mut max_fps = info
        .get("fps")
        .and_then(|v| v.as_f64())
        .filter(|f| *f > 0.0)
        .map(|f| f.round() as u32);
    let mut has_video = info
        .get("vcodec")
        .and_then(|v| v.as_str())
        .is_some_and(|c| c != "none");

    if let Some(formats) = info.get("formats").and_then(|v| v.as_array()) {
        for fmt in formats {
            let vcodec = fmt.get("vcodec").and_then(|v| v.as_str()).unwrap_or("");
            if vcodec == "none" {
                continue;
            }
            if let Some(h) = fmt
                .get("height")
                .and_then(|v| v.as_u64())
                .filter(|h| *h > 0)
            {
                has_video = true;
                max_height = Some(max_height.map_or(h as u32, |cur| cur.max(h as u32)));
            }
            if let Some(f) = fmt
                .get("fps")
                .and_then(|v| v.as_f64())
                .filter(|f| *f > 0.0)
                .map(|f| f.round() as u32)
            {
                max_fps = Some(max_fps.map_or(f, |cur| cur.max(f)));
            }
        }
    }

    let resolution = str_field(&["resolution"], 40)
        .filter(|r| !r.eq_ignore_ascii_case("audio only"))
        .or_else(|| {
            let w = info.get("width").and_then(|v| v.as_u64())?;
            let h = info.get("height").and_then(|v| v.as_u64())?;
            (w > 0 && h > 0).then(|| format!("{w}x{h}"))
        });
    let filesize_approx = u64_field(&["filesize", "filesize_approx"]);
    let description = info
        .get("description")
        .and_then(|v| v.as_str())
        .and_then(|s| clean_text(s, 2000, true));
    let categories = info
        .get("categories")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().and_then(|s| clean_text(s, 60, false)))
                .take(6)
                .collect()
        })
        .unwrap_or_default();
    let tags = info
        .get("tags")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().and_then(|s| clean_text(s, 60, false)))
                .take(12)
                .collect()
        })
        .unwrap_or_default();
    let audio_only = !has_video && max_height.is_none() && resolution.is_none();
    let extractor = str_field(&["extractor_key", "extractor"], 64);
    let video_id = str_field(&["id"], 80);

    Preview {
        service,
        url,
        title,
        file_stem,
        channel,
        channel_handle,
        channel_url,
        duration,
        duration_string,
        upload_date,
        view_count,
        like_count,
        comment_count,
        resolution,
        fps: max_fps,
        max_height,
        filesize_approx,
        description,
        categories,
        tags,
        thumbnail,
        audio_only,
        extractor,
        video_id,
    }
}

fn load_preview_thumbnail(dir: &Path, ffmpeg: Option<&Path>) -> Option<String> {
    let candidates = [
        ("preview.jpg", "image/jpeg"),
        ("preview.jpeg", "image/jpeg"),
        ("preview.webp", "image/webp"),
        ("preview.png", "image/png"),
    ];
    let (path, mut mime) = candidates
        .into_iter()
        .map(|(name, m)| (dir.join(name), m))
        .find(|(p, _)| p.is_file())?;
    let mut bytes = std::fs::read(&path).ok()?;
    if bytes.is_empty() {
        return None;
    }
    if bytes.len() > 512 * 1024
        && let Some(ff) = ffmpeg
    {
        let small = dir.join("preview_sm.jpg");
        let ok = std::process::Command::new(ff)
            .args(["-y", "-loglevel", "error", "-i"])
            .arg(&path)
            .args(["-vf", "scale='min(640,iw)':-2", "-q:v", "5"])
            .arg(&small)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if ok
            && let Ok(shrunk) = std::fs::read(&small)
            && !shrunk.is_empty()
            && shrunk.len() < bytes.len()
        {
            bytes = shrunk;
            mime = "image/jpeg";
        }
    }
    if bytes.len() > 1_000_000 {
        return None;
    }
    Some(format!(
        "data:{mime};base64,{}",
        crate::contacts::base64_encode(&bytes)
    ))
}

fn fetch_preview(post: &Source) -> ApiResult<Preview> {
    let url = expand(post).map_err(|msg| {
        ApiError(
            StatusCode::BAD_REQUEST,
            msg.unwrap_or_else(|| "Could not resolve share link.".into()),
        )
    })?;
    let dir = std::env::temp_dir().join(format!("castle-preview-{}", random_hex(12)));
    std::fs::create_dir_all(&dir).map_err(|_| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Cannot create temporary preview folder.".into(),
        )
    })?;
    let _guard = TempDirGuard(dir.clone());
    let ffmpeg = theater::ffmpeg_paths().map(|(ff, _)| ff);
    let mut cmd = service_paths::command("yt-dlp");
    cmd.args([
        "--ignore-config",
        "--no-playlist",
        "--playlist-items",
        "1",
        "--use-extractors",
        "youtube,instagram,tiktok,facebook,facebook:reel",
        "--no-cache-dir",
        "--js-runtimes",
        "node",
        "--match-filter",
        "!is_live",
        "--no-simulate",
        "--skip-download",
        "--write-thumbnail",
        "--write-info-json",
        "-o",
        "preview.%(ext)s",
    ]);
    if let Some(ff) = ffmpeg.as_deref() {
        cmd.arg("--ffmpeg-location")
            .arg(ff)
            .args(["--convert-thumbnails", "jpg"]);
    }
    let stdout_path = dir.join("stdout.log");
    let stderr_path = dir.join("stderr.log");
    let stdout_io = std::fs::File::create(&stdout_path)
        .map(Stdio::from)
        .unwrap_or_else(|_| Stdio::null());
    let stderr_io = std::fs::File::create(&stderr_path)
        .map(Stdio::from)
        .unwrap_or_else(|_| Stdio::null());
    let mut child = cmd
        .arg(&url)
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(stdout_io)
        .stderr(stderr_io)
        .spawn()
        .map_err(|_| {
            ApiError(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Install yt-dlp on the Castle host.".into(),
            )
        })?;
    let start = Instant::now();
    loop {
        if start.elapsed() > Duration::from_secs(35) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ApiError(
                StatusCode::GATEWAY_TIMEOUT,
                "Preview timed out. You can still try downloading directly.".into(),
            ));
        }
        if let Some(status) = child.try_wait().map_err(|_| {
            ApiError(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not check yt-dlp.".into(),
            )
        })? {
            let info_path = dir.join("preview.info.json");
            if status.success() && info_path.is_file() {
                let raw = std::fs::read_to_string(&info_path).map_err(|_| {
                    ApiError(
                        StatusCode::BAD_GATEWAY,
                        "Could not read video preview metadata.".into(),
                    )
                })?;
                let info: serde_json::Value = serde_json::from_str(&raw).map_err(|_| {
                    ApiError(
                        StatusCode::BAD_GATEWAY,
                        "Could not parse video preview metadata.".into(),
                    )
                })?;
                let thumbnail = load_preview_thumbnail(&dir, ffmpeg.as_deref());
                return Ok(parse_preview_json(post.service, &url, &info, thumbnail));
            }
            let stderr = read_tail(&stderr_path, 16 * 1024);
            let stdout = read_tail(&stdout_path, 16 * 1024);
            return Err(ApiError(
                StatusCode::UNPROCESSABLE_ENTITY,
                explain_failure(post.service, &stderr, &stdout),
            ));
        }
        std::thread::sleep(Duration::from_millis(120));
    }
}

pub async fn start(
    State(st): State<Shared>,
    Extension(who): Extension<Who>,
    Json(body): Json<RequestBody>,
) -> ApiResult<Json<jobs::JobView>> {
    let bad = |msg: &str| ApiError(StatusCode::BAD_REQUEST, msg.into());
    let post = source(&body.url).ok_or_else(|| bad(explain_url_rejection(&body.url)))?;
    let service = post.service;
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
    let label = format!("{service} ({ext})");
    let work = Box::new(move |job: &jobs::Working<'_>| {
        let started = download::now_ms();
        let mut record = transfers::Start {
            person: user.person.clone(),
            name: format!("{service}.{ext}"),
            place: destination.clone(),
            from: post.url.clone(),
            batch_name: service.into(),
            mine_only: true,
            ..Default::default()
        };
        let temp = dir.join(format!(".youtube-{}", random_hex(12)));

        let result: Result<String, Option<String>> = (|| {
            std::fs::create_dir(&temp).map_err(|_| Some("Cannot write to Downloads.".into()))?;
            let url = expand(&post)?;
            fetch(&temp, service, &url, &ext, quality, job)?;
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

fn explain_url_rejection(input: &str) -> &'static str {
    let Ok(link) = reqwest::Url::parse(input.trim()) else {
        return "Paste a valid http:// or https:// video link.";
    };
    if !matches!(link.scheme(), "http" | "https") {
        return "Paste a valid http:// or https:// video link.";
    }
    let host = link.host_str().unwrap_or("");
    let path = link.path();
    if matches!(
        host,
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" | "youtu.be"
    ) {
        if path.starts_with("/playlist") {
            return "Playlists aren’t supported. Paste a single YouTube video link.";
        }
        return "Paste a single YouTube video, Shorts, or YouTube Music track link.";
    }
    if matches!(host, "instagram.com" | "www.instagram.com") {
        if path.starts_with("/stories/") {
            return "Instagram Stories require signing in and aren’t supported. Paste a public Reel or post link.";
        }
        return "Paste a single Instagram Reel or post link (/reel/ or /p/), not a profile.";
    }
    if matches!(
        host,
        "tiktok.com" | "www.tiktok.com" | "m.tiktok.com" | "vm.tiktok.com" | "vt.tiktok.com"
    ) {
        return "Paste a single TikTok video or share link, not a profile.";
    }
    if matches!(
        host,
        "facebook.com" | "www.facebook.com" | "m.facebook.com" | "web.facebook.com" | "fb.watch"
    ) {
        return "Paste a single Facebook Reel, Watch, or video link, not a profile or text post.";
    }
    "Unsupported link. Paste a single public video link from YouTube, Instagram, TikTok, or Facebook."
}

fn read_tail(path: &Path, max_bytes: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if len > max_bytes && file.seek(SeekFrom::End(-(max_bytes as i64))).is_err() {
        return String::new();
    }
    let mut buf = Vec::new();
    let _ = file.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

fn clean_ytdlp_error(stderr: &str) -> Option<String> {
    let raw = stderr
        .lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix("ERROR:"))?;
    let mut detail = raw.trim();
    if let Some(rest) = detail.strip_prefix('[')
        && let Some((_, after)) = rest.split_once(']')
    {
        detail = after.trim();
        if let Some((head, after_id)) = detail.split_once(':')
            && !head.is_empty()
            && !head.contains(char::is_whitespace)
            && head.len() <= 64
        {
            detail = after_id.trim();
        }
    }
    for cut in [
        "; please report this issue",
        ". Use --cookies-from-browser",
        " Use --cookies-from-browser",
        ". See https://",
        " See https://",
        " (caused by ",
    ] {
        if let Some((before, _)) = detail.split_once(cut) {
            detail = before.trim();
        }
    }
    let cleaned: String = detail
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(220)
        .collect();
    (!cleaned.is_empty()).then_some(cleaned)
}

fn explain_failure(service: &str, stderr: &str, stdout: &str) -> String {
    let detail = clean_ytdlp_error(stderr);
    let combined = format!("{}\n{}", detail.as_deref().unwrap_or(""), stdout).to_ascii_lowercase();

    if combined.contains("does not pass filter (!is_live)")
        || combined.contains("this live event will begin")
        || combined.contains("premieres in")
    {
        return "Live streams and upcoming premieres aren’t supported.".into();
    }
    if combined.contains("max-filesize") {
        return "This video exceeds Castle’s 2 GB size limit.".into();
    }
    if combined.contains("isn't available to everyone")
        || combined.contains("can't be seen by certain audiences")
        || combined.contains("restricted to certain audiences")
    {
        return format!(
            "{service} restricted this video: it isn’t available to everyone (private, age-gated, or audience-restricted without signing in)."
        );
    }
    if combined.contains("account is private")
        || combined.contains("private account")
        || combined.contains("private video")
        || combined.contains("this video is private")
        || combined.contains("post is private")
        || combined.contains("only available to followers")
        || combined.contains("friends only")
    {
        return format!("This {service} video is from a private account or marked private.");
    }
    if combined.contains("confirm your age")
        || combined.contains("age-restricted")
        || combined.contains("age restricted")
        || combined.contains("inappropriate for some users")
    {
        return format!("This {service} video is age-restricted and requires signing in.");
    }
    if combined.contains("not a bot") {
        return format!(
            "{service} asked the Castle host to confirm it isn’t a bot. Update yt-dlp or try again later."
        );
    }
    if combined.contains("rate-limit")
        || combined.contains("rate limit")
        || combined.contains("too many requests")
        || combined.contains("http error 429")
    {
        return format!(
            "{service} rate-limited the Castle host or requires login for this link. Wait a bit and try again."
        );
    }
    if combined.contains("login required")
        || combined.contains("requires login")
        || combined.contains("must be logged in")
        || combined.contains("log in to")
        || combined.contains("sign in")
        || combined.contains("cookies")
        || combined.contains("empty media response")
    {
        return format!(
            "{service} requires signing in to view this video. Only public videos can be downloaded."
        );
    }
    if combined.contains("copyright")
        || combined.contains("blocked it in your country")
        || combined.contains("not available in your country")
        || combined.contains("geo-restricted")
        || combined.contains("geoblocked")
        || combined.contains("available in your country")
    {
        return format!("This {service} video is blocked in your region or removed for copyright.");
    }
    if combined.contains("video unavailable")
        || combined.contains("post isn't available")
        || combined.contains("page isn't available")
        || combined.contains("content isn't available")
        || combined.contains("http error 404")
        || combined.contains("not found")
        || combined.contains("has been removed")
        || combined.contains("was deleted")
        || combined.contains("does not exist")
        || combined.contains("account has been terminated")
    {
        return format!("This {service} video is unavailable, deleted, or the link is broken.");
    }
    if combined.contains("no video formats found")
        || combined.contains("there is no video")
        || combined.contains("requested format is not available")
    {
        return format!(
            "No downloadable video was found at this {service} link (it may be a photo post or an unsupported format)."
        );
    }
    if combined.contains("unable to download webpage")
        || combined.contains("failed to connect")
        || combined.contains("timed out")
        || combined.contains("connection refused")
        || combined.contains("name or service not known")
        || combined.contains("network is unreachable")
    {
        return format!(
            "The Castle host could not reach {service}. Check the host’s internet connection and try again."
        );
    }
    if let Some(reason) = detail {
        return format!("{service} download failed: {reason}");
    }
    format!(
        "{service} download failed. Check that the video is public, under 2 GB, and reachable from the Castle host."
    )
}

fn fetch(
    dir: &Path,
    service: &str,
    url: &str,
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
        "--playlist-items",
        "1",
        "--use-extractors",
        "youtube,instagram,tiktok,facebook,facebook:reel",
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
        let selector = if quality == 0 {
            "bv[ext=mp4]+ba[ext=m4a]/b[ext=mp4]/bv+ba/b".to_string()
        } else {
            format!(
                "bv[ext=mp4][height<={quality}]+ba[ext=m4a]/b[ext=mp4][height<={quality}]/bv[height<={quality}]+ba/b[height<={quality}]/wv[ext=mp4]+ba[ext=m4a]/w[ext=mp4]/bv+ba/b"
            )
        };
        cmd.args([
            "-f",
            &selector,
            "--merge-output-format",
            "mp4",
            "--remux-video",
            "mp4",
        ]);
    }
    let stdout_path = dir.join("stdout.log");
    let stderr_path = dir.join("stderr.log");
    let stdout_io = std::fs::File::create(&stdout_path)
        .map(Stdio::from)
        .unwrap_or_else(|_| Stdio::null());
    let stderr_io = std::fs::File::create(&stderr_path)
        .map(Stdio::from)
        .unwrap_or_else(|_| Stdio::null());
    let mut child = cmd
        .arg(url)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(stdout_io)
        .stderr(stderr_io)
        .spawn()
        .map_err(|_| Some("Install yt-dlp on the Castle host.".into()))?;
    let start = Instant::now();
    loop {
        if job.stopped() || start.elapsed() > Duration::from_secs(1800) {
            let _ = child.kill();
            let _ = child.wait();
            return Err((!job.stopped()).then(|| "Video download timed out.".into()));
        }
        if let Some(status) = child
            .try_wait()
            .map_err(|_| Some("Could not check yt-dlp.".into()))?
        {
            if status.success() && dir.join(format!("media.{ext}")).is_file() {
                return Ok(());
            }
            let stderr = read_tail(&stderr_path, 16 * 1024);
            let stdout = read_tail(&stdout_path, 16 * 1024);
            return Err(Some(explain_failure(service, &stderr, &stdout)));
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

#[test]
fn parse_preview_metadata() {
    let raw = serde_json::json!({
        "id": "jNQXAC9IVRw",
        "title": "Me at the zoo!",
        "webpage_url": "https://www.youtube.com/watch?v=jNQXAC9IVRw",
        "channel": "jawed",
        "uploader_id": "@jawed",
        "channel_url": "https://www.youtube.com/channel/UC4QobU6STFB0P71PMvOGN5A",
        "duration": 19.0,
        "upload_date": "20050423",
        "view_count": 350000000,
        "like_count": 17000000,
        "comment_count": 10000000,
        "width": 320,
        "height": 240,
        "fps": 15.0,
        "description": "The first video on YouTube.\r\nIn front of the elephants.",
        "categories": ["Film & Animation"],
        "tags": ["me at the zoo", "jawed"],
        "extractor_key": "Youtube",
        "formats": [
            {"vcodec": "none", "acodec": "opus"},
            {"vcodec": "av01", "height": 240, "fps": 15.0}
        ]
    });
    let prev = parse_preview_json(
        "YouTube",
        "https://www.youtube.com/watch?v=jNQXAC9IVRw",
        &raw,
        Some("data:image/jpeg;base64,AAAA".into()),
    );
    assert_eq!(prev.title, "Me at the zoo!");
    assert_eq!(prev.file_stem, "Me_at_the_zoo");
    assert_eq!(prev.channel.as_deref(), Some("jawed"));
    assert_eq!(prev.channel_handle.as_deref(), Some("@jawed"));
    assert_eq!(prev.duration_string.as_deref(), Some("0:19"));
    assert_eq!(prev.upload_date.as_deref(), Some("2005-04-23"));
    assert_eq!(prev.max_height, Some(240));
    assert_eq!(prev.fps, Some(15));
    assert_eq!(prev.resolution.as_deref(), Some("320x240"));
    assert!(!prev.audio_only);
    assert_eq!(prev.categories, vec!["Film & Animation"]);
    assert_eq!(prev.tags, vec!["me at the zoo", "jawed"]);
}

#[test]
fn clear_error_messages() {
    assert!(
        explain_failure(
            "Instagram",
            "ERROR: [Instagram] DhLKm6KzrlR: This content isn't available to everyone: It can't be seen by certain audiences.",
            ""
        )
        .contains("restricted this video")
    );
    assert!(
        explain_failure(
            "YouTube",
            "ERROR: [youtube] abcdefghijk: Private video. Sign in if you've been granted access to this video",
            ""
        )
        .contains("private account or marked private")
    );
    assert!(
        explain_failure(
            "Instagram",
            "ERROR: [Instagram] abc: Requested content is not available, rate-limit reached or login required.",
            ""
        )
        .contains("rate-limited")
    );
    assert!(
        explain_failure(
            "YouTube",
            "ERROR: [youtube] abcdefghijk: Sign in to confirm your age. This video may be inappropriate for some users.",
            ""
        )
        .contains("age-restricted")
    );
    assert!(
        explain_failure(
            "YouTube",
            "",
            "[download] abcdefghijk: does not pass filter (!is_live), skipping .."
        )
        .contains("Live streams")
    );
    assert!(
        explain_failure(
            "YouTube",
            "",
            "[download] File is larger than max-filesize (2147483648 bytes). Aborting."
        )
        .contains("2 GB")
    );
    assert!(
        explain_failure(
            "Instagram",
            "ERROR: [Instagram] xyz: Empty media response. Use --cookies-from-browser to authenticate.",
            ""
        )
        .contains("requires signing in")
    );
    assert_eq!(
        explain_failure(
            "TikTok",
            "ERROR: [TikTok] 12345: Custom upstream error; please report this issue on https://github.com/yt-dlp/yt-dlp",
            ""
        ),
        "TikTok download failed: Custom upstream error"
    );
    assert!(
        explain_url_rejection("https://www.instagram.com/stories/user/123/").contains("Stories")
    );
    assert!(
        explain_url_rejection("https://www.youtube.com/playlist?list=abc").contains("Playlists")
    );
    assert!(explain_url_rejection("https://www.tiktok.com/@user").contains("not a profile"));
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
    let preview = call(
        &st,
        "POST",
        "/jobs/media/preview",
        &token,
        Some(json!({"url":"https://youtu.be/jNQXAC9IVRw"})),
    )
    .await;
    assert_eq!(preview.status, StatusCode::OK, "{}", preview.text);
    assert_eq!(preview.body["title"], "Me at the zoo");
    assert_eq!(preview.body["fileStem"], "Me_at_the_zoo");
    assert_eq!(preview.body["service"], "YouTube");
    assert!(
        preview.body["channel"]
            .as_str()
            .is_some_and(|c| !c.is_empty())
    );
    assert!(
        preview.body["thumbnail"]
            .as_str()
            .is_some_and(|t| t.starts_with("data:image/"))
    );
    for format in ["mp3", "mp4"] {
        let job = call(
            &st,
            "POST",
            "/jobs/media",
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
            let history = call(&st, "GET", "/transfers?conversions=true", &token, None).await;
            let owner = call(
                &st,
                "GET",
                "/transfers?conversions=true",
                &"t".repeat(64),
                None,
            )
            .await;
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
