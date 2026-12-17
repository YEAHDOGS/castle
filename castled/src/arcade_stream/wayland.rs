//! Sees what the stage's own desktop shows: a small Wayland client that asks labwc for each new
//! picture of its one output (wlr-screencopy), in plain shared memory. Only the few messages
//! that takes are written here; a library for it would be many times this file.
//!
//! A message is the object it is for (u32), its size and number (u32), then its values, all in
//! the machine's own byte order.

use std::{
    collections::HashMap,
    ffi::{c_char, c_int, c_uint, c_void},
    io::{Error, ErrorKind, Read, Result, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::net::UnixStream,
    },
    path::Path,
    time::Duration,
};

unsafe extern "C" {
    fn memfd_create(name: *const c_char, flags: c_uint) -> c_int;
    fn ftruncate(fd: c_int, len: i64) -> c_int;
    fn mmap(addr: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, offset: i64) -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> c_int;
    fn sendmsg(fd: c_int, message: *const MsgHdr, flags: c_int) -> isize;
}

const MFD_CLOEXEC: c_uint = 1;
const PROT_READ: c_int = 1;
const MAP_SHARED: c_int = 1;
const MSG_NOSIGNAL: c_int = 0x4000;
const SOL_SOCKET: c_int = 1;
const SCM_RIGHTS: c_int = 1;

#[repr(C)]
struct IoVec {
    base: *const c_void,
    len: usize,
}

#[repr(C)]
struct MsgHdr {
    name: *const c_void,
    name_len: u32,
    iov: *const IoVec,
    iov_len: usize,
    control: *const c_void,
    control_len: usize,
    flags: c_int,
}

/// One passed descriptor, as the system lays it out on a 64-bit machine.
#[repr(C)]
struct PassedFd {
    len: usize,
    level: c_int,
    kind: c_int,
    fd: c_int,
    pad: c_int,
}

/// Memory the desktop draws the picture into, for this process to read.
struct Shared {
    at: *const u8,
    len: usize,
    _fd: OwnedFd,
}

// SAFETY: the mapping belongs to this value alone and is as good on one thread as another.
unsafe impl Send for Shared {}

impl Shared {
    fn new(len: usize) -> Result<Self> {
        // SAFETY: each call is checked; the descriptor is owned from here on, and the mapping
        // is as long as the file behind it.
        unsafe {
            let fd = memfd_create(c"castle-arcade".as_ptr(), MFD_CLOEXEC);
            if fd < 0 {
                return Err(Error::last_os_error());
            }
            let fd = OwnedFd::from_raw_fd(fd);
            if ftruncate(fd.as_raw_fd(), len as i64) != 0 {
                return Err(Error::last_os_error());
            }
            let at = mmap(std::ptr::null_mut(), len, PROT_READ, MAP_SHARED, fd.as_raw_fd(), 0);
            if at as isize == -1 {
                return Err(Error::last_os_error());
            }
            Ok(Self { at: at as *const u8, len, _fd: fd })
        }
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: mapped for `len` bytes until drop. The desktop writes to it only between
        // asking for a picture and its "ready", and it is read only after that.
        unsafe { std::slice::from_raw_parts(self.at, self.len) }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        // SAFETY: the mapping made in `new`, taken down once.
        unsafe { munmap(self.at as *mut c_void, self.len) };
    }
}

struct Message {
    object: u32,
    opcode: u16,
    body: Vec<u8>,
}

impl Message {
    fn u32(&self, word: usize) -> u32 {
        self.body.get(word * 4..word * 4 + 4).map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]])).unwrap_or(0)
    }

    fn text(&self, word: usize) -> String {
        let from = word * 4 + 4;
        let len = (self.u32(word) as usize).saturating_sub(1);
        self.body.get(from..from + len).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default()
    }
}

struct Wire {
    socket: UnixStream,
    next: u32,
    free: Vec<u32>,
}

const DISPLAY: u32 = 1;

impl Wire {
    fn id(&mut self) -> u32 {
        self.free.pop().unwrap_or_else(|| {
            self.next += 1;
            self.next
        })
    }

    fn send(&mut self, object: u32, opcode: u16, args: &[u32]) -> Result<()> {
        self.socket.write_all(&message(object, opcode, args))
    }

    /// One message with a descriptor beside it.
    fn send_fd(&mut self, object: u32, opcode: u16, args: &[u32], fd: c_int) -> Result<()> {
        let bytes = message(object, opcode, args);
        let iov = IoVec { base: bytes.as_ptr().cast(), len: bytes.len() };
        // The length counts the header and the one descriptor, not the padding after it.
        let passed = PassedFd { len: 20, level: SOL_SOCKET, kind: SCM_RIGHTS, fd, pad: 0 };
        let header = MsgHdr { name: std::ptr::null(), name_len: 0, iov: &iov, iov_len: 1, control: (&raw const passed).cast(), control_len: size_of::<PassedFd>(), flags: 0 };
        // SAFETY: every pointer in the header is to a local that outlives the call.
        let sent = unsafe { sendmsg(self.socket.as_raw_fd(), &header, MSG_NOSIGNAL) };
        if sent == bytes.len() as isize { Ok(()) } else { Err(Error::last_os_error()) }
    }

    /// The next message for one of this client's objects.
    fn next(&mut self) -> Result<Message> {
        loop {
            let mut head = [0u8; 8];
            self.socket.read_exact(&mut head)?;
            let object = u32::from_ne_bytes([head[0], head[1], head[2], head[3]]);
            let word = u32::from_ne_bytes([head[4], head[5], head[6], head[7]]);
            let len = (word >> 16) as usize;
            if len < 8 {
                return Err(ErrorKind::InvalidData.into());
            }
            let mut body = vec![0u8; len - 8];
            self.socket.read_exact(&mut body)?;
            let message = Message { object, opcode: word as u16, body };
            match (object, message.opcode) {
                (DISPLAY, 0) => return Err(Error::other(format!("the desktop refused a message: {}", message.text(2)))),
                (DISPLAY, 1) => self.free.push(message.u32(0)),
                _ => return Ok(message),
            }
        }
    }

    /// Everything the desktop says until it has read all that was sent.
    fn round(&mut self, mut each: impl FnMut(&Message)) -> Result<()> {
        let done = self.id();
        self.send(DISPLAY, 0, &[done])?;
        loop {
            let message = self.next()?;
            if message.object == done {
                return Ok(());
            }
            each(&message);
        }
    }

    fn bind(&mut self, registry: u32, globals: &HashMap<String, (u32, u32)>, interface: &str, most: u32) -> Result<(u32, u32)> {
        let &(name, version) = globals.get(interface).ok_or_else(|| Error::new(ErrorKind::Unsupported, format!("the desktop has no {interface}")))?;
        let version = version.min(most);
        let id = self.id();
        let mut args = vec![name, interface.len() as u32 + 1];
        let mut text = interface.as_bytes().to_vec();
        text.resize((interface.len() / 4 + 1) * 4, 0);
        args.extend(text.chunks_exact(4).map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]])));
        args.extend([version, id]);
        self.send(registry, 0, &args)?;
        Ok((id, version))
    }
}

fn message(object: u32, opcode: u16, args: &[u32]) -> Vec<u8> {
    let len = 8 + args.len() * 4;
    let mut out = Vec::with_capacity(len);
    out.extend_from_slice(&object.to_ne_bytes());
    out.extend_from_slice(&((len as u32) << 16 | opcode as u32).to_ne_bytes());
    for arg in args {
        out.extend_from_slice(&arg.to_ne_bytes());
    }
    out
}

/// One picture: four bytes a dot.
pub struct Shot<'a> {
    pub bytes: &'a [u8],
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    /// Red is the first byte, not the third.
    pub red_first: bool,
}

#[derive(Clone, Copy, PartialEq)]
struct Shape {
    format: u32,
    width: u32,
    height: u32,
    stride: u32,
}

pub struct Screen {
    wire: Wire,
    shm: u32,
    output: u32,
    copier: u32,
    /// The desktop says when it has named every kind of buffer (since version 3).
    says_done: bool,
    shape: Option<Shape>,
    /// Two, so the next picture is drawn while the last is read.
    buffers: Vec<(u32, Shared)>,
    frame: u32,
    turn: usize,
}

impl Screen {
    /// Opens the desktop and gives its output the size asked for.
    pub fn open(socket: &Path, width: u32, height: u32, refresh: u32) -> Result<Self> {
        let socket = UnixStream::connect(socket)?;
        socket.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut wire = Wire { socket, next: DISPLAY, free: Vec::new() };
        let registry = wire.id();
        wire.send(DISPLAY, 1, &[registry])?;
        let mut globals = HashMap::new();
        wire.round(|m| {
            if m.object == registry && m.opcode == 0 {
                let interface = m.text(1);
                let version = m.u32(2 + (m.u32(1) as usize).div_ceil(4));
                globals.insert(interface, (m.u32(0), version));
            }
        })?;
        let (shm, _) = wire.bind(registry, &globals, "wl_shm", 1)?;
        let (output, _) = wire.bind(registry, &globals, "wl_output", 1)?;
        let (copier, version) = wire.bind(registry, &globals, "zwlr_screencopy_manager_v1", 3)?;
        if version < 2 {
            return Err(Error::new(ErrorKind::Unsupported, "the desktop's screencopy is too old"));
        }
        let (outputs, _) = wire.bind(registry, &globals, "zwlr_output_manager_v1", 1)?;
        // The one output there is: named by the manager ("head"), then sized.
        let (mut head, mut serial) = (0, 0);
        wire.round(|m| match (m.object == outputs, m.opcode) {
            (true, 0) if head == 0 => head = m.u32(0),
            (true, 1) => serial = m.u32(0),
            _ => {}
        })?;
        if head == 0 {
            return Err(Error::other("the desktop has no output"));
        }
        let (config, config_head) = (wire.id(), wire.id());
        wire.send(outputs, 0, &[config, serial])?;
        wire.send(config, 0, &[config_head, head])?;
        wire.send(config_head, 1, &[width, height, refresh * 1000])?;
        wire.send(config, 2, &[])?;
        let mut taken = None;
        while taken.is_none() {
            wire.round(|m| {
                if m.object == config {
                    taken = Some(m.opcode == 0);
                }
            })?;
        }
        if taken != Some(true) {
            return Err(Error::other("the desktop did not take the picture's size"));
        }
        Ok(Self { wire, shm, output, copier, says_done: version >= 3, shape: None, buffers: Vec::new(), frame: 0, turn: 0 })
    }

    /// Asks for the next picture that differs from the last.
    fn ask(&mut self) -> Result<()> {
        self.frame = self.wire.id();
        self.wire.send(self.copier, 0, &[self.frame, 0, self.output])
    }

    fn make_buffers(&mut self, shape: Shape) -> Result<()> {
        for (buffer, _) in std::mem::take(&mut self.buffers) {
            self.wire.send(buffer, 0, &[])?;
        }
        let len = shape.stride as usize * shape.height as usize;
        for _ in 0..2 {
            let shared = Shared::new(len)?;
            let (pool, buffer) = (self.wire.id(), self.wire.id());
            self.wire.send_fd(self.shm, 0, &[pool, len as u32], shared._fd.as_raw_fd())?;
            self.wire.send(pool, 0, &[buffer, 0, shape.width, shape.height, shape.stride, shape.format])?;
            self.wire.send(pool, 1, &[])?;
            self.buffers.push((buffer, shared));
        }
        self.shape = Some(shape);
        Ok(())
    }

    /// Hands every new picture to `each` until it says to stop, or the desktop goes.
    /// A game that shows nothing new for a while is no error.
    pub fn watch(&mut self, mut each: impl FnMut(Shot) -> bool) -> Result<()> {
        self.wire.socket.set_read_timeout(None)?;
        self.ask()?;
        let mut offered = None;
        loop {
            let message = self.wire.next()?;
            if message.object != self.frame {
                continue;
            }
            let copy = match message.opcode {
                0 => {
                    offered = Some(Shape { format: message.u32(0), width: message.u32(1), height: message.u32(2), stride: message.u32(3) });
                    !self.says_done
                }
                6 => true,
                2 => {
                    let Some(shape) = self.shape else { return Err(ErrorKind::InvalidData.into()) };
                    let drawn = self.turn;
                    self.turn = 1 - self.turn;
                    self.wire.send(self.frame, 1, &[])?;
                    self.ask()?;
                    let shot = Shot {
                        bytes: self.buffers[drawn].1.bytes(),
                        width: shape.width as usize,
                        height: shape.height as usize,
                        stride: shape.stride as usize,
                        red_first: RED_FIRST.contains(&shape.format),
                    };
                    if !each(shot) {
                        return Ok(());
                    }
                    false
                }
                3 => {
                    self.wire.send(self.frame, 1, &[])?;
                    std::thread::sleep(Duration::from_millis(5));
                    self.ask()?;
                    false
                }
                _ => false,
            };
            if copy {
                let shape = offered.ok_or(ErrorKind::InvalidData)?;
                if !RED_FIRST.contains(&shape.format) && !BLUE_FIRST.contains(&shape.format) {
                    return Err(Error::other(format!("the desktop's pictures are of a kind not known here ({:#x})", shape.format)));
                }
                if self.shape != Some(shape) {
                    self.make_buffers(shape)?;
                }
                self.wire.send(self.frame, 2, &[self.buffers[self.turn].0])?;
            }
        }
    }
}

/// wl_shm's own numbers for ARGB and XRGB, and the four letters of ABGR and XBGR.
const BLUE_FIRST: [u32; 2] = [0, 1];
const RED_FIRST: [u32; 2] = [u32::from_le_bytes(*b"AB24"), u32::from_le_bytes(*b"XB24")];
