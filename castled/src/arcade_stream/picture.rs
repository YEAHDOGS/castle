//! Makes the game's picture small enough to send: from the desktop's dots to the two planes a
//! video encoder takes (NV12), then H.264 by ffmpeg on the graphics card (or by the processor
//! when the card cannot). ffmpeg writes an FLV stream, the plainest wrapping there is: each
//! picture comes out the moment it is made, already in the form the app's decoder reads.

/// Four bytes a dot, blue first unless `red_first`, `stride` bytes a row, to NV12. `half` takes
/// each square of four dots as one.
pub fn nv12(dots: &[u8], (width, height): (usize, usize), stride: usize, red_first: bool, half: bool, out: &mut Vec<u8>) {
    let small;
    let (dots, width, height, stride) = if half {
        small = halved(dots, width, height, stride);
        (&small[..], width / 2, height / 2, width / 2 * 4)
    } else {
        (dots, width, height, stride)
    };
    out.resize(width * height * 3 / 2, 0);
    let (luma, chroma) = out.split_at_mut(width * height);
    let (r, b) = if red_first { (0, 2) } else { (2, 0) };
    for (row, line) in luma.chunks_exact_mut(width).enumerate() {
        let dots = &dots[row * stride..row * stride + width * 4];
        for (y, dot) in line.iter_mut().zip(dots.chunks_exact(4)) {
            *y = ((66 * dot[r] as u32 + 129 * dot[1] as u32 + 25 * dot[b] as u32 + 128 + (16 << 8)) >> 8) as u8;
        }
    }
    for (row, line) in chroma.chunks_exact_mut(width).enumerate() {
        let top = &dots[row * 2 * stride..][..width * 4];
        let low = &dots[(row * 2 + 1) * stride..][..width * 4];
        for ((uv, top), low) in line.chunks_exact_mut(2).zip(top.chunks_exact(8)).zip(low.chunks_exact(8)) {
            let sum = |c: usize| top[c] as i32 + top[c + 4] as i32 + low[c] as i32 + low[c + 4] as i32;
            let (red, green, blue) = (sum(r), sum(1), sum(b));
            uv[0] = ((-38 * red - 74 * green + 112 * blue + 512 + (128 << 10)) >> 10) as u8;
            uv[1] = ((112 * red - 94 * green - 18 * blue + 512 + (128 << 10)) >> 10) as u8;
        }
    }
}

fn halved(dots: &[u8], width: usize, height: usize, stride: usize) -> Vec<u8> {
    let mut out = vec![0u8; width / 2 * 4 * (height / 2)];
    for (row, line) in out.chunks_exact_mut(width / 2 * 4).enumerate() {
        let top = &dots[row * 2 * stride..][..width * 4];
        let low = &dots[(row * 2 + 1) * stride..][..width * 4];
        for ((to, top), low) in line.chunks_exact_mut(4).zip(top.chunks_exact(8)).zip(low.chunks_exact(8)) {
            for c in 0..4 {
                to[c] = ((top[c] as u16 + top[c + 4] as u16 + low[c] as u16 + low[c + 4] as u16 + 2) >> 2) as u8;
            }
        }
    }
    out
}

/// What an FLV stream carries of a video.
#[derive(Debug, PartialEq)]
pub enum Tag {
    Config(Vec<u8>),
    Picture { key: bool, bytes: Vec<u8> },
}

/// Reads an FLV stream's next video tag. An error: the stream ended.
pub fn next_tag(from: &mut impl std::io::Read, begun: &mut bool) -> std::io::Result<Tag> {
    if !*begun {
        // "FLV", a version, flags, the header's length, and the first tag's "length before".
        let mut head = [0u8; 13];
        from.read_exact(&mut head)?;
        if &head[..3] != b"FLV" {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        *begun = true;
    }
    loop {
        let mut head = [0u8; 11];
        from.read_exact(&mut head)?;
        let len = u32::from_be_bytes([0, head[1], head[2], head[3]]) as usize;
        let mut body = vec![0u8; len + 4];
        from.read_exact(&mut body)?;
        body.truncate(len);
        // A video tag of H.264: kind of picture and codec, what it is, and a time that is
        // always 0 here (no picture waits for a later one).
        if head[0] != 9 || len < 5 || body[0] & 15 != 7 {
            continue;
        }
        let key = body[0] >> 4 == 1;
        match body[1] {
            0 => return Ok(Tag::Config(body.split_off(5))),
            1 => return Ok(Tag::Picture { key, bytes: body.split_off(5) }),
            _ => {}
        }
    }
}

#[cfg(target_os = "linux")]
pub use encoder::Encoder;

#[cfg(target_os = "linux")]
mod encoder {
    use std::{
        collections::VecDeque,
        io::Write,
        os::fd::AsRawFd,
        process::{Child, Command, Stdio},
        sync::{Arc, Condvar, Mutex},
    };

    use super::{Tag, next_tag};

    /// The newest picture waiting for the encoder. One that was not taken in time is replaced:
    /// a late picture is worth nothing.
    #[derive(Default)]
    struct Slot {
        picture: Option<(Vec<u8>, u32)>,
        spare: Vec<u8>,
        closed: bool,
    }

    pub struct Encoder {
        slot: Arc<(Mutex<Slot>, Condvar)>,
        child: Child,
        pub half: bool,
    }

    impl Encoder {
        /// `node` is the graphics card; None encodes on the processor. `each` gets what is
        /// made, with the stamp its picture was offered with; None once, when the encoder ends.
        pub fn start(node: Option<&str>, (width, height): (u32, u32), kbps: u32, half: bool, mut each: impl FnMut(Option<(Tag, u32)>) + Send + 'static) -> std::io::Result<Self> {
            let (width, height) = if half { (width / 2, height / 2) } else { (width, height) };
            let mut ffmpeg = Command::new("ffmpeg");
            ffmpeg.args(["-hide_banner", "-nostdin", "-loglevel", "error"]);
            if let Some(node) = node {
                ffmpeg.args(["-vaapi_device", node]);
            }
            ffmpeg.args(["-probesize", "32", "-analyzeduration", "0", "-f", "rawvideo", "-pix_fmt", "nv12", "-framerate", "60"]);
            ffmpeg.args(["-color_range", "tv", "-colorspace", "smpte170m", "-color_primaries", "smpte170m", "-color_trc", "smpte170m"]);
            ffmpeg.args(["-s", &format!("{width}x{height}"), "-i", "pipe:0", "-an", "-fps_mode", "passthrough"]);
            match node {
                Some(_) => ffmpeg.args(["-vf", "format=nv12,hwupload", "-c:v", "h264_vaapi", "-profile:v", "main", "-bf", "0", "-async_depth", "1"]),
                None => ffmpeg.args(["-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency", "-pix_fmt", "yuv420p", "-threads", "2"]),
            };
            ffmpeg.args(["-g", "60", "-b:v", &format!("{kbps}k"), "-maxrate", &format!("{kbps}k"), "-bufsize", &format!("{}k", kbps / 4)]);
            ffmpeg.args(["-f", "flv", "-flvflags", "no_duration_filesize", "-flush_packets", "1", "pipe:1"]);
            let mut child = ffmpeg.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
            let (Some(mut input), Some(mut output)) = (child.stdin.take(), child.stdout.take()) else { return Err(std::io::ErrorKind::BrokenPipe.into()) };
            widen(&input);

            let slot = Arc::new((Mutex::new(Slot::default()), Condvar::new()));
            let stamps = Arc::new(Mutex::new(VecDeque::new()));
            let (taken, given) = (slot.clone(), stamps.clone());
            std::thread::spawn(move || {
                let (lock, more) = &*taken;
                loop {
                    let Ok(mut slot) = lock.lock() else { return };
                    while slot.picture.is_none() && !slot.closed {
                        let Ok(next) = more.wait(slot) else { return };
                        slot = next;
                    }
                    let Some((bytes, stamp)) = slot.picture.take().filter(|_| !slot.closed) else { return };
                    drop(slot);
                    if let Ok(mut stamps) = given.lock() {
                        stamps.push_back(stamp);
                    }
                    if input.write_all(&bytes).is_err() {
                        return;
                    }
                    if let Ok(mut slot) = lock.lock() {
                        slot.spare = bytes;
                    }
                }
            });
            std::thread::spawn(move || {
                let mut begun = false;
                while let Ok(tag) = next_tag(&mut output, &mut begun) {
                    let stamp = match tag {
                        Tag::Config(_) => 0,
                        Tag::Picture { .. } => stamps.lock().ok().and_then(|mut s| s.pop_front()).unwrap_or(0),
                    };
                    each(Some((tag, stamp)));
                }
                each(None);
            });
            Ok(Self { slot, child, half })
        }

        /// Puts a picture before the encoder, written by `draw` into the bytes it is given.
        pub fn offer(&self, stamp: u32, draw: impl FnOnce(&mut Vec<u8>)) {
            let (lock, more) = &*self.slot;
            let mut bytes = match lock.lock() {
                Ok(mut slot) => std::mem::take(&mut slot.spare),
                Err(_) => return,
            };
            draw(&mut bytes);
            if let Ok(mut slot) = lock.lock() {
                if let Some((old, _)) = slot.picture.replace((bytes, stamp)) {
                    slot.spare = old;
                }
                more.notify_one();
            }
        }
    }

    impl Drop for Encoder {
        fn drop(&mut self) {
            if let Ok(mut slot) = self.slot.0.lock() {
                slot.closed = true;
            }
            self.slot.1.notify_all();
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    /// Lets the pipe hold a whole picture, so handing one over is one step, not seventeen.
    fn widen(pipe: &impl AsRawFd) {
        unsafe extern "C" {
            fn fcntl(fd: std::ffi::c_int, cmd: std::ffi::c_int, ...) -> std::ffi::c_int;
        }
        const F_SETPIPE_SZ: std::ffi::c_int = 1031;
        // SAFETY: a plain call on an open descriptor. Refused, the pipe stays as it was.
        unsafe { fcntl(pipe.as_raw_fd(), F_SETPIPE_SZ, 1024 * 1024) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_come_out_as_television_has_them() {
        // Two rows of two dots with a stride longer than the row: one colour each time.
        let picture = |blue: u8, green: u8, red: u8, red_first: bool| {
            let dot = if red_first { [red, green, blue, 255] } else { [blue, green, red, 255] };
            let row: Vec<u8> = [dot, dot].concat().into_iter().chain([9; 8]).collect();
            let mut out = Vec::new();
            nv12(&[row.clone(), row].concat(), (2, 2), 16, red_first, false, &mut out);
            out
        };
        assert_eq!(picture(0, 0, 0, false), [16, 16, 16, 16, 128, 128]);
        assert_eq!(picture(255, 255, 255, false), [235, 235, 235, 235, 128, 128]);
        assert_eq!(picture(0, 0, 255, false), [82, 82, 82, 82, 90, 240], "red");
        assert_eq!(picture(0, 0, 255, true), picture(0, 0, 255, false), "whichever byte comes first");
    }

    #[test]
    fn half_size_is_a_quarter_of_the_dots() {
        // Left half black, right half white, 4x4.
        let row: Vec<u8> = [[0u8; 8], [255u8; 8]].concat();
        let mut out = Vec::new();
        nv12(&row.repeat(4), (4, 4), 16, false, true, &mut out);
        assert_eq!(out, [16, 235, 16, 235, 128, 128]);
    }

    #[test]
    fn pictures_are_read_out_of_the_stream() {
        let mut stream = b"FLV\x01\x01\0\0\0\x09\0\0\0\0".to_vec();
        let mut tag = |kind: u8, body: &[u8]| {
            stream.push(kind);
            stream.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
            stream.extend_from_slice(&[0; 7]);
            stream.extend_from_slice(body);
            stream.extend_from_slice(&(body.len() as u32 + 11).to_be_bytes());
        };
        tag(18, b"onMetaData");
        tag(9, &[0x17, 0, 0, 0, 0, 1, 0x4d]);
        tag(9, &[0x17, 1, 0, 0, 0, 5, 6]);
        tag(9, &[0x27, 1, 0, 0, 0, 7]);
        let (mut from, mut begun) = (&stream[..], false);
        assert_eq!(next_tag(&mut from, &mut begun).unwrap(), Tag::Config(vec![1, 0x4d]));
        assert_eq!(next_tag(&mut from, &mut begun).unwrap(), Tag::Picture { key: true, bytes: vec![5, 6] });
        assert_eq!(next_tag(&mut from, &mut begun).unwrap(), Tag::Picture { key: false, bytes: vec![7] });
        assert!(next_tag(&mut from, &mut begun).is_err());
    }
}
