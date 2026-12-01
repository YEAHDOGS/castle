//! The terminal's other end: the box's own sign-in prompt, as if someone sat at its keyboard.
//!
//! The daemon runs as the unprivileged `castle` account with no way to become anyone else
//! (NoNewPrivileges), which is right for everything else it does. So the terminal is a
//! second, tiny job of this same binary, `castled console`, started by systemd once per
//! connection on a socket only the `castle` account may open (os/tools/castle/box/
//! castle-console.socket). It makes a pseudo-terminal and runs the system's own `login` in
//! it. What that means:
//!   * Opening a terminal in the app asks for an account name and its password, checked by
//!     the system (PAM), with the system's own lockout after wrong guesses. A stolen Castle
//!     session alone opens a login prompt and nothing more.
//!   * The sign-in is recorded by the system like any other (wtmp, the journal), on top of
//!     the Castle record of who opened the terminal.
//!   * Closing the terminal hangs up the line: the shell and what it started get SIGHUP.
//!
//! The wire, both ways, is frames: one byte of kind, two bytes of length (big-endian), then
//! that many bytes. To the terminal: 0 = keys, 1 = size (columns, rows: two bytes each). From
//! it: 0 = what the screen shows, 2 = the sign-in ended. The daemon passes frames through to
//! the app untouched (relay.rs); this end checks them.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

pub const KIND_DATA: u8 = 0;
pub const KIND_SIZE: u8 = 1;
pub const KIND_ENDED: u8 = 2;
pub const MAX_FRAME: usize = u16::MAX as usize;

#[cfg(target_os = "linux")]
mod pty {
    use std::{
        ffi::{CStr, c_char, c_int, c_ulong},
        fs::{File, OpenOptions},
        io::{Read, Write},
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::{fs::OpenOptionsExt, process::CommandExt},
        },
        process::{Command, Stdio},
    };

    use super::{KIND_DATA, KIND_ENDED, KIND_SIZE, MAX_FRAME};

    unsafe extern "C" {
        fn posix_openpt(flags: c_int) -> c_int;
        fn grantpt(fd: c_int) -> c_int;
        fn unlockpt(fd: c_int) -> c_int;
        fn ptsname_r(fd: c_int, buf: *mut c_char, len: usize) -> c_int;
        fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
        fn setsid() -> c_int;
        fn kill(pid: c_int, sig: c_int) -> c_int;
    }

    const O_RDWR: c_int = 0o2;
    const O_NOCTTY: c_int = 0o400;
    const O_CLOEXEC: c_int = 0o2_000_000;
    const TIOCSWINSZ: c_ulong = 0x5414;
    const TIOCSCTTY: c_ulong = 0x540E;
    const SIGHUP: c_int = 1;
    const LOGIN: &str = "/usr/bin/login";

    #[repr(C)]
    struct WinSize {
        rows: u16,
        cols: u16,
        x: u16,
        y: u16,
    }

    fn resize(master: &File, cols: u16, rows: u16) {
        let size = WinSize { rows: rows.clamp(2, 500), cols: cols.clamp(10, 1000), x: 0, y: 0 };
        // SAFETY: TIOCSWINSZ reads one WinSize, which lives for the whole call.
        unsafe { ioctl(master.as_raw_fd(), TIOCSWINSZ, &size as *const WinSize) };
    }

    /// The pseudo-terminal's controlling side, and the path of the side `login` gets.
    fn open_pty() -> std::io::Result<(File, String)> {
        // SAFETY: plain calls on a descriptor this function owns; each result is checked.
        unsafe {
            let fd = posix_openpt(O_RDWR | O_NOCTTY | O_CLOEXEC);
            if fd < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let master = File::from_raw_fd(fd);
            if grantpt(fd) != 0 || unlockpt(fd) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            let mut name = [0 as c_char; 128];
            if ptsname_r(fd, name.as_mut_ptr(), name.len()) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            let path = CStr::from_ptr(name.as_ptr()).to_string_lossy().into_owned();
            Ok((master, path))
        }
    }

    fn frame(out: &mut impl Write, kind: u8, data: &[u8]) -> std::io::Result<()> {
        let mut buf = Vec::with_capacity(data.len() + 3);
        buf.push(kind);
        buf.extend_from_slice(&(data.len() as u16).to_be_bytes());
        buf.extend_from_slice(data);
        out.write_all(&buf)?;
        out.flush()
    }

    pub fn serve() -> i32 {
        let (master, path) = match open_pty() {
            Ok(pty) => pty,
            Err(err) => {
                eprintln!("[castle-console] no terminal: {err}");
                return 1;
            }
        };
        resize(&master, 80, 24);
        let slave = match OpenOptions::new().read(true).write(true).custom_flags(O_NOCTTY).open(&path) {
            Ok(file) => file,
            Err(err) => {
                eprintln!("[castle-console] {path}: {err}");
                return 1;
            }
        };
        let (Ok(out), Ok(err)) = (slave.try_clone(), slave.try_clone()) else { return 1 };
        let mut login = Command::new(LOGIN);
        login.env_clear().env("TERM", "xterm-256color").env("LANG", "C.UTF-8").stdin(Stdio::from(slave)).stdout(Stdio::from(out)).stderr(Stdio::from(err));
        // SAFETY: only async-signal-safe calls between fork and exec: a new session, with
        // the terminal on standard input as its controlling terminal.
        unsafe {
            login.pre_exec(|| {
                if setsid() < 0 || ioctl(0, TIOCSCTTY, 0 as c_ulong) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let pid = match login.spawn() {
            Ok(child) => child.id() as c_int,
            Err(err) => {
                eprintln!("[castle-console] {LOGIN}: {err}");
                return 1;
            }
        };

        // The screen: everything the terminal shows goes back as frames. When `login` (and
        // the shell it became) ends, reading fails, and the connection is told and closed.
        let Ok(mut reader) = master.try_clone() else { return 1 };
        std::thread::spawn(move || {
            let mut stdout = std::io::stdout().lock();
            let mut buf = [0u8; 16 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if frame(&mut stdout, KIND_DATA, &buf[..n]).is_err() {
                            break;
                        }
                    }
                }
            }
            let _ = frame(&mut stdout, KIND_ENDED, &[]);
            std::process::exit(0);
        });

        // The keys: frames from the app. Anything malformed ends the connection.
        let mut stdin = std::io::stdin().lock();
        let mut writer = master;
        let mut head = [0u8; 3];
        let mut body = vec![0u8; MAX_FRAME];
        while stdin.read_exact(&mut head).is_ok() {
            let len = u16::from_be_bytes([head[1], head[2]]) as usize;
            if stdin.read_exact(&mut body[..len]).is_err() {
                break;
            }
            match head[0] {
                KIND_DATA => {
                    if writer.write_all(&body[..len]).is_err() {
                        break;
                    }
                }
                KIND_SIZE if len == 4 => resize(&writer, u16::from_be_bytes([body[0], body[1]]), u16::from_be_bytes([body[2], body[3]])),
                _ => break,
            }
        }
        // The app went away: hang up the line, as a modem would.
        // SAFETY: signals the session this process started; nothing is dereferenced.
        unsafe { kill(-pid, SIGHUP) };
        0
    }
}

/// `castled console`: one terminal on standard input and output (a socket systemd hands
/// over). Linux only.
pub fn serve() -> i32 {
    #[cfg(target_os = "linux")]
    {
        pty::serve()
    }
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("castled console runs on a Linux box only");
        2
    }
}
