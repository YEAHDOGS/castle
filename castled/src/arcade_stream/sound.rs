//! Makes the game's sound small enough to send: Opus, ten milliseconds at a time, in its
//! low-delay form. libopus is on every desktop Linux (ffmpeg brings it) and is opened by name,
//! so the daemon itself does not need it; without it the game plays with no sound.

use std::ffi::{CStr, c_char, c_int, c_void};

pub const RATE: i32 = 48000;
/// Left and right, ten milliseconds of them.
pub const SAMPLES: usize = 480 * 2;
const LOW_DELAY: c_int = 2051; // OPUS_APPLICATION_RESTRICTED_LOWDELAY
const SET_BITRATE: c_int = 4002;
const BITRATE: c_int = 96_000;

unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
}

type Create = unsafe extern "C" fn(i32, c_int, c_int, *mut c_int) -> *mut c_void;
type Control = unsafe extern "C" fn(*mut c_void, c_int, ...) -> c_int;
type Encode = unsafe extern "C" fn(*mut c_void, *const f32, c_int, *mut u8, i32) -> i32;

pub struct Opus {
    state: *mut c_void,
    encode: Encode,
}

// SAFETY: the encoder's state is used by one thread at a time, through `&mut`.
unsafe impl Send for Opus {}

impl Opus {
    pub fn open() -> Option<Self> {
        const RTLD_NOW: c_int = 2;
        // SAFETY: the three functions have the signatures of opus.h, which libopus.so.0 has
        // kept since its first release; each is checked to be there before use. The library
        // and the one encoder stay for the life of the process.
        unsafe {
            let library = dlopen(c"libopus.so.0".as_ptr(), RTLD_NOW);
            if library.is_null() {
                return None;
            }
            let find = |name: &CStr| Some(dlsym(library, name.as_ptr())).filter(|f| !f.is_null());
            let create: Create = std::mem::transmute(find(c"opus_encoder_create")?);
            let control: Control = std::mem::transmute(find(c"opus_encoder_ctl")?);
            let encode: Encode = std::mem::transmute(find(c"opus_encode_float")?);
            let mut error = 0;
            let state = create(RATE, 2, LOW_DELAY, &mut error);
            if state.is_null() || error != 0 {
                return None;
            }
            control(state, SET_BITRATE, BITRATE);
            Some(Self { state, encode })
        }
    }

    /// One packet, of ten milliseconds of sound.
    pub fn packet(&mut self, samples: &[f32; SAMPLES]) -> Option<Vec<u8>> {
        let mut out = vec![0u8; 1500];
        // SAFETY: `samples` holds the 480 pairs said, and `out` the bytes said.
        let len = unsafe { (self.encode)(self.state, samples.as_ptr(), (SAMPLES / 2) as c_int, out.as_mut_ptr(), out.len() as i32) };
        (len > 0).then(|| {
            out.truncate(len as usize);
            out
        })
    }
}
