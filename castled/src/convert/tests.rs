//! What a file may become, how ffmpeg is asked, and above all the order of a Replace: nothing
//! is written over, and an original goes to Trash only once the new file is there, whole.
//! The tests that need ffmpeg make their own small files with it, and pass without it.

use serde_json::{Value, json};

use super::*;
use crate::wallet::tests::{call, scratch, sign_in, test_box};

const OWNER: &str = "tttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttttt";

fn stream(index: u32, kind: &str, codec: &str) -> Stream {
    Stream { index, codec_type: kind.into(), codec_name: codec.into(), width: 1920, height: 1080, pix_fmt: "yuv420p".into(), ..Stream::default() }
}

fn film(video: &str, audio: &str) -> Probe {
    Probe { streams: vec![stream(0, "video", video), stream(1, "audio", audio)], duration_ms: 90_000 }
}

fn song(audio: &str) -> Probe {
    Probe { streams: vec![stream(0, "audio", audio)], duration_ms: 90_000 }
}

/// A box whose ffmpeg can write everything.
fn everything() -> HashSet<String> {
    let mut can = HashSet::new();
    for to in ["mp4", "mov", "mkv", "webm", "gif", "jpg", "png", "webp", "bmp", "tiff", "avif"].iter().chain(&SOUND_OUT) {
        let (encoders, muxer) = needs(to).unwrap();
        can.extend(encoders.iter().map(|e| e.to_string()));
        can.insert(format!("muxer:{muxer}"));
    }
    can
}

#[test]
fn a_file_may_become_what_fits_it_and_never_what_it_already_is() {
    let can = everything();
    let of = |name: &str, p: &Probe| outputs(Path::new(name), p, &can);
    assert_eq!(of("song.mp3", &song("mp3")), ["m4a", "wav", "flac", "ogg", "opus", "amr"]);
    // A film can be made smaller, so its own format stays; a long one is never a GIF.
    let long = of("film.mp4", &film("h264", "aac"));
    assert!(long.contains(&"mp4") && long.contains(&"mp3") && !long.contains(&"gif"), "{long:?}");
    let short = Probe { duration_ms: 9_000, ..film("h264", "aac") };
    assert!(of("clip.mov", &short).contains(&"gif"));
    // No sound in it, so no song comes out of it.
    let silent = Probe { streams: vec![stream(0, "video", "h264")], duration_ms: 90_000 };
    assert!(!of("silent.mp4", &silent).contains(&"mp3"));
    // A call recording in a video's wrapping is sound, whatever its name says.
    let call = of("call.3gp", &song("amr_nb"));
    assert!(call.contains(&"mp3") && !call.contains(&"mp4"), "{call:?}");
    // A picture's other names count as its format; only a GIF can become a video.
    let still = Probe { streams: vec![stream(0, "video", "mjpeg")], duration_ms: 0 };
    let photo = of("beach.JPEG", &still);
    assert!(photo.contains(&"png") && !photo.contains(&"jpg") && !photo.contains(&"mp4"), "{photo:?}");
    assert!(of("cat.gif", &still).contains(&"mp4"));
    // Not a thing ffmpeg is asked about, even when it could read it.
    assert!(of("notes.txt", &song("mp3")).is_empty() && of("list.m3u8", &film("h264", "aac")).is_empty());
}

#[test]
fn only_what_this_boxs_ffmpeg_can_write_is_offered() {
    let mut can = everything();
    can.remove("libmp3lame");
    can.remove("muxer:webm");
    let out = outputs(Path::new("film.mkv"), &film("h264", "aac"), &can);
    assert!(out.contains(&"mp4") && !out.contains(&"mp3") && !out.contains(&"webm"), "{out:?}");
    assert!(outputs(Path::new("film.mkv"), &film("h264", "aac"), &HashSet::new()).is_empty());
}

#[test]
fn what_already_fits_goes_across_as_it_is_and_a_second_way_is_there_when_that_fails() {
    let has = |way: &[String], a: &str, b: &str| way.windows(2).any(|w| w[0] == a && w[1] == b);
    let mkv = ways(Path::new("film.mkv"), &film("h264", "aac"), "mp4", None);
    assert!(mkv.len() == 2 && has(&mkv[0], "-c:v", "copy") && has(&mkv[0], "-c:a", "copy") && has(&mkv[1], "-c:v", "libx264"));
    // Made smaller, or in a form an MP4 that plays everywhere does not hold: made anew.
    let smaller = ways(Path::new("film.mkv"), &film("h264", "aac"), "mp4", Some(720));
    assert!(has(&smaller[0], "-c:v", "libx264"));
    let hevc = ways(Path::new("film.mkv"), &film("hevc", "ac3"), "mp4", None);
    assert!(has(&hevc[0], "-c:v", "libx264") && has(&hevc[0], "-c:a", "aac"));
    // Asking for more lines than it has makes nothing bigger.
    assert!(keeps_video(&film("h264", "aac"), "mp4", Some(2160)));
    // The sound of a film comes out as it is when the new file can hold it.
    let sound = ways(Path::new("film.mp4"), &film("h264", "aac"), "m4a", None);
    assert!(has(&sound[0], "-c:a", "copy") && has(&sound[0], "-map", "0:1") && has(&sound[1], "-c:a", "aac"));
    // Subtitles that are words come along; drawn ones only into an MKV.
    let mut subbed = film("h264", "aac");
    subbed.streams.extend([stream(2, "subtitle", "subrip"), stream(3, "subtitle", "hdmv_pgs_subtitle")]);
    let mp4 = ways(Path::new("film.mkv"), &subbed, "mp4", None);
    assert!(has(&mp4[0], "-map", "0:2") && !has(&mp4[0], "-map", "0:3") && has(&mp4[0], "-c:s", "mov_text"));
    // 24-bit sound stays 24-bit where the new file can hold it.
    let mut studio = song("flac");
    studio.streams[0].bits_per_raw_sample = "24".into();
    assert!(has(&ways(Path::new("take.flac"), &studio, "wav", None)[0], "-c:a", "pcm_s24le"));
    assert!(has(&ways(Path::new("take.flac"), &song("flac"), "wav", None)[0], "-c:a", "pcm_s16le"));
}

#[test]
fn a_new_file_keeps_the_name_with_a_new_ending_and_a_taken_one_gets_a_number() {
    assert_eq!(named("holiday.final.mov", "mp3"), "holiday.final.mp3");
    assert_eq!(named("no ending", "mp3"), "no ending.mp3");
    let dir = scratch();
    let make = |text: &str| {
        let tmp = dir.join("tmp.part");
        std::fs::write(&tmp, text).unwrap();
        tmp
    };
    assert_eq!(publish(&make("one"), &dir, "song.mp3").unwrap(), "song.mp3");
    assert_eq!(publish(&make("two"), &dir, "song.mp3").unwrap(), "song (2).mp3");
    assert_eq!(publish(&make("three"), &dir, "song.mp3").unwrap(), "song (3).mp3");
    assert_eq!(std::fs::read_to_string(dir.join("song.mp3")).unwrap(), "one", "nothing is written over");
    assert!(!dir.join("tmp.part").exists());
    // Nothing to give the name to: the claim on it is taken back.
    assert!(publish(&dir.join("gone.part"), &dir, "other.mp3").is_err() && !dir.join("other.mp3").exists());
    let _ = std::fs::remove_dir_all(dir);
}

/// A box with a storage root, and Sam, a member with files in it.
async fn home() -> (PathBuf, Shared, PathBuf, String) {
    let dir = scratch();
    let st = test_box(&dir.join("vault"));
    let root = dir.join("files");
    std::fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    st.people.add("Sam", "first-password-1", people::MEMBER).unwrap();
    std::fs::create_dir_all(st.root.join("People/sam")).unwrap();
    st.people.set_password("sam", "first-password-1", "sam-password-1").unwrap();
    st.files.set_root(root.clone(), None).unwrap();
    let people: Vec<(String, String)> = st.people.list().into_iter().map(|p| (p.id, p.name)).collect();
    st.files.ensure_all(&people).unwrap();
    let sam = sign_in(&st, "sam", "sam-password-1").await;
    (dir, st, root, sam)
}

async fn post(st: &Shared, path: &str, who: &str, body: Value) -> (StatusCode, Value) {
    let a = call(st, "POST", path, who, Some(body)).await;
    (a.status, a.body)
}

async fn trashed(st: &Shared, who: &str) -> Vec<(String, String)> {
    let tree = call(st, "GET", "/tree", who, None).await;
    let text = |n: &Value, k: &str| n[k].as_str().unwrap_or("").to_string();
    tree.body.as_array().unwrap().iter().filter(|n| n["trashed"] == true).map(|n| (text(n, "id"), text(n, "name"))).collect()
}

#[tokio::test]
async fn a_replace_waits_for_the_new_file_then_puts_the_original_in_trash_and_it_comes_back() {
    let (dir, st, root, sam) = home().await;
    let music = root.join("user/sam/Music");
    // The same file by its own id, and by the tile it is shown under.
    for (n, id) in ["user/sam/Music/a.wav", "core:Music/mine/a.wav"].into_iter().enumerate() {
        std::fs::write(music.join("a.wav"), b"the original").unwrap();
        let ask = |made: &str, size: u64| json!({ "id": id, "made": made, "size": size });
        // Not there, cut short, or empty: the original stays.
        for (made, size) in [("a.mp3", 3), ("../a.mp3", 3), ("a.wav", 12)] {
            let (status, body) = post(&st, "/convert/replace", &sam, ask(made, size)).await;
            assert!(status.is_client_error(), "{made}: {status} {body}");
        }
        std::fs::write(music.join("a.mp3"), b"ne").unwrap();
        let (status, body) = post(&st, "/convert/replace", &sam, ask("a.mp3", 3)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(body["error"].as_str().unwrap().contains("original was kept"), "{body}");
        std::fs::write(music.join("a.mp3"), b"").unwrap();
        assert_eq!(post(&st, "/convert/replace", &sam, ask("a.mp3", 0)).await.0, StatusCode::CONFLICT);
        // The original changed since the app read it: both stay.
        std::fs::write(music.join("a.mp3"), b"new").unwrap();
        let mut stale = ask("a.mp3", 3);
        stale["modified"] = json!(1);
        let (status, body) = post(&st, "/convert/replace", &sam, stale).await;
        assert!(status == StatusCode::CONFLICT && body["error"].as_str().unwrap().contains("changed"), "{body}");
        assert_eq!(std::fs::read(music.join("a.wav")).unwrap(), b"the original");
        assert_eq!(trashed(&st, &sam).await.len(), n, "nothing went to Trash");

        let (status, body) = post(&st, "/convert/replace", &sam, ask("a.mp3", 3)).await;
        assert_eq!((status, body["name"].as_str()), (StatusCode::OK, Some("a.mp3")), "{body}");
        assert!(!music.join("a.wav").exists() && music.join("a.mp3").exists());
        assert_eq!(trashed(&st, &sam).await.len(), n + 1);
        std::fs::remove_file(music.join("a.mp3")).unwrap();
    }
    let bin = trashed(&st, &sam).await;
    assert!(bin.iter().all(|(_, name)| name == "a.wav"), "{bin:?}");
    assert_eq!(post(&st, "/restore", &sam, json!({ "id": bin[0].0 })).await.0, StatusCode::OK);
    assert_eq!(std::fs::read(music.join("a.wav")).unwrap(), b"the original");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_star_and_the_date_follow_the_new_file() {
    let (dir, st, root, sam) = home().await;
    let pictures = root.join("user/sam/Pictures");
    std::fs::write(pictures.join("b.png"), b"old").unwrap();
    let long_ago = SystemTime::now() - Duration::from_secs(900_000);
    std::fs::OpenOptions::new().write(true).open(pictures.join("b.png")).unwrap().set_modified(long_ago).unwrap();
    assert_eq!(post(&st, "/star", &sam, json!({ "id": "user/sam/Pictures/b.png" })).await.0, StatusCode::OK);
    std::fs::write(pictures.join("b.jpg"), b"new").unwrap();
    let (status, body) = post(&st, "/convert/replace", &sam, json!({ "id": "user/sam/Pictures/b.png", "made": "b.jpg", "size": 3 })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let stat = call(&st, "GET", "/stat?path=user%2Fsam%2FPictures%2Fb.jpg", &sam, None).await;
    assert_eq!((stat.body["starred"].as_bool(), stat.body["modified"].as_u64()), (Some(true), Some(millis(long_ago))), "{}", stat.text);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn nobody_converts_what_is_not_theirs_and_a_sealed_folder_takes_nothing() {
    let (dir, st, root, sam) = home().await;
    std::fs::create_dir_all(root.join("user/owner/Music")).unwrap();
    std::fs::write(root.join("user/owner/Music/o.wav"), b"mine").unwrap();
    std::fs::create_dir_all(st.root.join("Projects")).unwrap();
    std::fs::write(st.root.join("Projects/p.wav"), b"admin").unwrap();
    for target in [json!({ "id": "user/owner/Music/o.wav" }), json!({ "id": "Projects/p.wav" }), json!({ "host": root.join("user/owner/Music/o.wav").to_string_lossy() })] {
        for path in ["/convert/look", "/convert/start", "/convert/replace"] {
            let mut body = target.clone();
            body["to"] = json!("mp3");
            body["made"] = json!("x.mp3");
            body["size"] = json!(1);
            assert_eq!(post(&st, path, &sam, body).await.0, StatusCode::FORBIDDEN, "{path} {target}");
        }
    }
    for id in ["", "user/sam/Music", "user/sam/../owner/Music/o.wav", ".castle/token", "core:Music/mine"] {
        assert!(post(&st, "/convert/look", &sam, json!({ "id": id })).await.0.is_client_error(), "{id}");
    }
    // Lent to look at only: shown, and nothing offered.
    std::fs::write(root.join("shared/s.wav"), b"shared").unwrap();
    st.grants.set("sam", grants::Grants { storage: grants::StorageGrant { shared: grants::Level::Read, home: grants::Level::Write, folders: vec![] }, apps: vec!["storage".into()] }).unwrap();
    let (status, body) = post(&st, "/convert/look", &sam, json!({ "id": "shared/s.wav" })).await;
    assert_eq!((status, &body["add"], &body["replace"]), (StatusCode::OK, &json!(false), &json!(false)), "{body}");
    assert_eq!(post(&st, "/convert/start", &sam, json!({ "id": "shared/s.wav", "to": "mp3" })).await.0, StatusCode::FORBIDDEN);
    let _ = std::fs::remove_dir_all(dir);
}

/// Makes a small file with ffmpeg; None on a computer without it.
fn made_with_ffmpeg(path: &Path, args: &[&str]) -> Option<()> {
    let (ffmpeg, _) = theater::ffmpeg_paths()?;
    let ok = Command::new(ffmpeg).args(["-v", "error", "-y"]).args(args).arg(path).status().is_ok_and(|s| s.success());
    assert!(ok, "the test's own file could not be made: {args:?}");
    Some(())
}

async fn ended(st: &Shared, who: &str, id: &str) -> Value {
    for _ in 0..600 {
        let jobs = call(st, "GET", "/jobs", who, None).await;
        let job = jobs.body.as_array().unwrap().iter().find(|j| j["id"] == id).cloned().unwrap();
        if job["state"] != "running" {
            return job;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the conversion never ended");
}

const CLIP: [&str; 14] = ["-f", "lavfi", "-i", "testsrc=s=320x240:d=3:r=15", "-f", "lavfi", "-i", "sine=d=3", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"];

async fn convert(st: &Shared, who: &str, body: Value) -> Value {
    let (status, job) = post(st, "/convert/start", who, body).await;
    assert_eq!(status, StatusCode::OK, "{job}");
    ended(st, who, job["id"].as_str().unwrap()).await
}

#[tokio::test(flavor = "multi_thread")]
async fn ffmpeg_makes_every_format_it_offers() {
    let (dir, st, root, sam) = home().await;
    let home = root.join("user/sam/Videos");
    if made_with_ffmpeg(&home.join("clip.mov"), &CLIP).is_none() {
        return;
    }
    made_with_ffmpeg(&home.join("song.wav"), &["-f", "lavfi", "-i", "sine=d=2", "-ac", "2"]);
    made_with_ffmpeg(&home.join("scan 100%d.tif"), &["-f", "lavfi", "-i", "testsrc=s=64x48", "-frames:v", "1", "-update", "1", "-c:v", "tiff", "-f", "image2"]);
    made_with_ffmpeg(&home.join("photo.jpg"), &["-f", "lavfi", "-i", "testsrc=s=65x49", "-frames:v", "1"]);
    made_with_ffmpeg(&home.join("wave.gif"), &["-f", "lavfi", "-i", "testsrc=s=65x49:d=1:r=5"]);
    for name in ["clip.mov", "song.wav", "scan 100%d.tif", "photo.jpg", "wave.gif"] {
        let id = format!("core:Videos/mine/{name}");
        let (_, look) = post(&st, "/convert/look", &sam, json!({ "id": id })).await;
        let offered = look["castle"].as_array().unwrap().clone();
        assert!(offered.len() >= 4, "{name}: {look}");
        for to in offered {
            let job = convert(&st, &sam, json!({ "id": id, "to": to })).await;
            assert_eq!(job["state"], "done", "{name} to {to}: {job}");
            let made = home.join(job["to"].as_str().unwrap());
            assert!(std::fs::metadata(&made).unwrap().len() > 0, "{name} to {to}");
            std::fs::remove_file(made).unwrap();
        }
        assert!(home.join(name).exists(), "a copy leaves the original");
    }
    assert_eq!(std::fs::read_dir(&home).unwrap().count(), 5, "nothing half made is left");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_is_replaced_only_by_a_whole_one_and_a_failure_leaves_it_alone() {
    let (dir, st, root, sam) = home().await;
    let videos = root.join("user/sam/Videos");
    if made_with_ffmpeg(&videos.join("clip.mp4"), &CLIP).is_none() {
        return;
    }
    std::fs::write(videos.join("clip.mp3"), b"someone else's").unwrap();
    let clip = std::fs::read(videos.join("clip.mp4")).unwrap();
    // A taken name gets a number, and what had it is untouched.
    let copy = convert(&st, &sam, json!({ "id": "user/sam/Videos/clip.mp4", "to": "mp3" })).await;
    assert_eq!((&copy["state"], &copy["to"]), (&json!("done"), &json!("clip (2).mp3")), "{copy}");
    assert_eq!(std::fs::read(videos.join("clip.mp3")).unwrap(), b"someone else's");
    assert_eq!(std::fs::read(videos.join("clip.mp4")).unwrap(), clip);

    // Made anew in its own format, it takes its own name once that is free.
    let smaller = convert(&st, &sam, json!({ "id": "user/sam/Videos/clip.mp4", "to": "mp4", "lines": 480, "replace": true })).await;
    assert_eq!((&smaller["state"], &smaller["to"], &smaller["replaces"]), (&json!("done"), &json!("clip.mp4"), &json!(true)), "{smaller}");
    assert!(videos.join("clip.mp4").exists() && !videos.join("clip (2).mp4").exists());
    let bin = trashed(&st, &sam).await;
    assert_eq!(bin.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>(), ["clip.mp4"]);

    // Cut off halfway: what ffmpeg can still read of it is shorter, so it is not replaced.
    made_with_ffmpeg(&videos.join("long.mkv"), &["-f", "lavfi", "-i", "testsrc=s=320x240:d=20:r=15", "-c:v", "libx264", "-pix_fmt", "yuv420p"]);
    let whole = std::fs::read(videos.join("long.mkv")).unwrap();
    std::fs::write(videos.join("long.mkv"), &whole[..whole.len() / 2]).unwrap();
    let failed = convert(&st, &sam, json!({ "id": "user/sam/Videos/long.mkv", "to": "mp4", "replace": true })).await;
    assert_eq!(failed["state"], "failed", "{failed}");
    assert!(failed["error"].as_str().unwrap().contains("shorter"), "{failed}");
    assert!(videos.join("long.mkv").exists() && !videos.join("long.mp4").exists());
    // Not a video at all.
    std::fs::write(videos.join("broken.mp4"), vec![7u8; 4000]).unwrap();
    let (status, body) = post(&st, "/convert/start", &sam, json!({ "id": "user/sam/Videos/broken.mp4", "to": "mkv", "replace": true })).await;
    assert!(status == StatusCode::CONFLICT && body["error"].as_str().unwrap().contains("damaged"), "{body}");
    // A playlist dressed as a film is not followed to the files it names.
    std::fs::write(videos.join("list.mp4"), "ffconcat version 1.0\nfile 'clip.mp4'\n").unwrap();
    assert_eq!(post(&st, "/convert/start", &sam, json!({ "id": "user/sam/Videos/list.mp4", "to": "mkv" })).await.0, StatusCode::CONFLICT);
    assert_eq!(trashed(&st, &sam).await.len(), 1);
    let left: Vec<String> = std::fs::read_dir(&videos).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with('.')).collect();
    assert!(left.is_empty(), "{left:?}");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conversion_that_is_stopped_leaves_nothing_and_keeps_the_original() {
    let (dir, st, root, sam) = home().await;
    let videos = root.join("user/sam/Videos");
    if made_with_ffmpeg(&videos.join("big.mp4"), &["-f", "lavfi", "-i", "testsrc2=s=1920x1080:d=90:r=60", "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"]).is_none() {
        return;
    }
    let (status, job) = post(&st, "/convert/start", &sam, json!({ "id": "user/sam/Videos/big.mp4", "to": "webm", "replace": true })).await;
    assert_eq!(status, StatusCode::OK, "{job}");
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let asked = std::time::Instant::now();
    assert!(call(&st, "POST", "/jobs/stop", &sam, Some(json!({ "id": job["id"] }))).await.status.is_success());
    let job = ended(&st, &sam, job["id"].as_str().unwrap()).await;
    assert_eq!(job["state"], "stopped", "{job}");
    // Not only marked so: an ffmpeg that went on would have worked on for a minute.
    assert!(asked.elapsed() < Duration::from_secs(15), "stopped only after {:?}", asked.elapsed());
    let left: Vec<_> = std::fs::read_dir(&videos).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left, ["big.mp4"]);
    assert!(trashed(&st, &sam).await.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn the_owners_own_token_reaches_the_computers_files_only_with_master() {
    let (dir, st, root, _) = home().await;
    std::fs::write(root.join("shared/h.wav"), b"x").unwrap();
    // This box was given no host part, or Master is off: refused either way, in words.
    let (status, body) = post(&st, "/convert/look", OWNER, json!({ "host": root.join("shared/h.wav").to_string_lossy() })).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_replace_does_not_trash_the_original() {
    let (dir, st, root, sam) = home().await;
    let videos = root.join("user/sam/Videos");
    let orig = videos.join("clip.mov");
    let made = videos.join("clip.mp4");
    std::fs::write(&orig, b"original video bytes").unwrap();
    std::fs::write(&made, b"converted video bytes").unwrap();
    let was = seen(&orig).unwrap();
    let spot = Spot {
        path: orig.clone(),
        dir: videos.clone(),
        vault_id: Some("user/sam/Videos/clip.mov".into()),
        host: false,
        sealed: false,
        add: true,
        change: true,
    };
    let who = Who {
        person: "sam".into(),
        admin: false,
        sealed: false,
        space: None,
        first: false,
        spaces: Vec::new(),
        master: false,
        shut: None,
        grants: None,
        door: false,
        mode: grants::Mode::Change,
        folder: Some("sam".into()),
        on_root: true,
        removed: Vec::new(),
    };
    let ready = Arc::new(AtomicBool::new(false));
    let go = Arc::new(AtomicBool::new(false));
    let (r2, g2, st2) = (ready.clone(), go.clone(), st.clone());
    let view = st
        .jobs
        .run_work(
            "clip.mov".into(),
            "clip.mp4".into(),
            1000,
            true,
            "sam",
            Box::new(move |job| {
                r2.store(true, Ordering::SeqCst);
                while !g2.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                finish_replace(&st2, &who, &spot, "clip.mp4", was, job)
            }),
        )
        .unwrap();
    while !ready.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(st.jobs.stop(&view.id, "sam"));
    go.store(true, Ordering::SeqCst);
    let done = ended(&st, &sam, &view.id).await;
    assert_eq!(done["state"], "stopped", "{done}");
    assert!(orig.exists(), "cancelled Replace must never move the original to Trash");
    assert_eq!(std::fs::read(&orig).unwrap(), b"original video bytes");
    assert!(trashed(&st, &sam).await.is_empty(), "Trash must remain empty");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn probe_capture_enforces_byte_cap_and_timeout() {
    // Byte cap: process writes far more than 64 bytes and must be rejected.
    let mut noisy = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", "for /L %i in (1,1,50) do @echo 12345678901234567890"]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", "i=0; while [ $i -lt 50 ]; do echo 12345678901234567890; i=$((i+1)); done"]);
        c
    };
    assert!(run_capture(&mut noisy, Duration::from_secs(5), 64).is_none(), "output over byte cap must be rejected");

    // Wall-clock timeout: hung process must be killed quickly and return None.
    let mut slow = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", "ping -n 10 127.0.0.1 >nul"]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", "sleep 10"]);
        c
    };
    let started = Instant::now();
    assert!(run_capture(&mut slow, Duration::from_millis(150), 1024).is_none(), "timed-out probe must return None");
    assert!(started.elapsed() < Duration::from_secs(5), "probe timeout took too long: {:?}", started.elapsed());
}

#[test]
fn stalled_conversion_is_killed_and_fails() {
    let dir = scratch();
    let tmp = dir.join("stalled.part");
    let jobs = jobs::Jobs::default();
    let tmp2 = tmp.clone();
    let started = Instant::now();
    let view = jobs
        .run_work(
            "hang.mp4".into(),
            "hang.webm".into(),
            1000,
            false,
            "owner",
            Box::new(move |job| {
                let mut cmd = if cfg!(windows) {
                    let mut c = Command::new("cmd");
                    c.args(["/C", "ping -n 10 127.0.0.1 >nul"]);
                    c
                } else {
                    let mut c = Command::new("sh");
                    c.args(["-c", "sleep 10"]);
                    c
                };
                run_monitored(&mut cmd, &tmp2, job, Duration::from_millis(200), Duration::from_millis(25)).map(|()| "hang.webm".into())
            }),
        )
        .unwrap();
    let done = loop {
        let found = jobs.list("owner").into_iter().find(|j| j.id == view.id).unwrap();
        if found.state != "running" {
            break found;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(done.state, "failed", "{done:?}");
    assert!(done.error.contains("stalled"), "{done:?}");
    assert!(started.elapsed() < Duration::from_secs(5), "stalled conversion took too long: {:?}", started.elapsed());
    let _ = std::fs::remove_dir_all(dir);
}
