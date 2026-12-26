//! A terminal without a window for one program, as Terminal.app or ssh makes one. Only on a Mac.

use super::screen::Screen;
use std::ffi::CStr;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command};
use std::sync::Mutex;
use std::thread::sleep;
use std::time::{Duration, Instant};
use std::{io, mem, ptr};

/// Enough also for a slow computer.
const LONG: Duration = Duration::from_secs(60);
/// What gives the terminal back: no open picture, no colors, no marks, the cursor and the first screen.
const END: &str = "\u{1b}[?2026l\u{1b}[0m\u{1b}[?2004l\u{1b}[?25h\u{1b}[?1049l";

/// How the terminal treats what it gets, such as whether it shows what somebody types.
type Modes = (u64, u64, u64, u64, [u8; libc::NCCS]);

/// What the program finds as its terminal. It is killed when this goes away, also after a failure.
pub struct Pty {
    /// The side of the window.
    window: Option<File>,
    /// Held open, so that a program that ends does not close the terminal.
    _terminal: File,
    child: Child,
    /// From before the start.
    modes: Modes,
    /// All that has come.
    pub bytes: Vec<u8>,
    pub screen: Screen,
}

fn open(path: &str) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).custom_flags(libc::O_NOCTTY);
    options.open(path)
}

fn check(result: i32) -> io::Result<()> {
    match result {
        0.. => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

impl Pty {
    pub fn start(mut command: Command, size: (usize, usize)) -> Self {
        /// `ptsname` has one place for all threads.
        static NAME: Mutex<()> = Mutex::new(());
        let window = open("/dev/ptmx").unwrap();
        let number = window.as_raw_fd();
        // SAFETY: the file is open, and the name is copied before another thread can ask for one.
        let terminal = unsafe {
            check(libc::grantpt(number)).unwrap();
            check(libc::unlockpt(number)).unwrap();
            check(libc::fcntl(number, libc::F_SETFL, libc::O_NONBLOCK)).unwrap();
            let _one = NAME.lock();
            open(CStr::from_ptr(libc::ptsname(number)).to_str().unwrap()).unwrap()
        };
        let end = || terminal.try_clone().unwrap();
        command.stdin(end()).stdout(end()).stderr(end());
        // SAFETY: both calls are allowed between fork and exec.
        unsafe {
            command.pre_exec(|| {
                check(libc::setsid())?;
                check(libc::ioctl(0, libc::TIOCSCTTY.into(), 0))
            });
        }
        set_size(&window, size);
        let modes = modes(&window);
        let child = command.spawn().unwrap();
        Self {
            window: Some(window),
            _terminal: terminal,
            child,
            modes,
            bytes: Vec::new(),
            screen: Screen::new(size, false),
        }
    }

    fn window(&self) -> &File {
        self.window.as_ref().unwrap()
    }

    pub fn resize(&mut self, size: (usize, usize)) {
        self.read();
        self.screen.resize(size);
        self.set_size(size);
    }

    /// Only for the program. What it has written before is still to be read.
    pub fn set_size(&self, size: (usize, usize)) {
        set_size(self.window(), size);
    }

    /// All that has come.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }

    /// Reads what is there now.
    pub fn read(&mut self) {
        let old = self.bytes.len();
        self.read_bytes();
        self.screen.read(&self.bytes[old..]);
    }

    fn read_bytes(&mut self) {
        let mut buffer = [0; 65536];
        while let Some(Ok(size @ 1..)) = self.window.as_mut().map(|window| window.read(&mut buffer))
        {
            self.bytes.extend(&buffer[..size]);
        }
    }

    /// Reads until a whole picture is right.
    pub fn until(&mut self, what: &str, is_right: impl Fn(&Screen) -> bool) {
        let start = Instant::now();
        loop {
            let status = self.child.try_wait().unwrap();
            self.read();
            if !self.screen.is_open && is_right(&self.screen) {
                return;
            }
            assert!(status.is_none(), "not {what}: {status:?} {:?}", self.text());
            let text = self.screen.text();
            assert!(
                start.elapsed() < LONG,
                "not {what}:\n{text}\n{:?}",
                self.text()
            );
            self.wait();
        }
    }

    /// Until something comes, at most a moment.
    fn wait(&self) {
        let mut window = libc::pollfd {
            fd: self.window().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: the file is open, and the value lives until the end of the call.
        unsafe { libc::poll(&mut window, 1, 10) };
    }

    /// Reads until this has come, on whatever screen.
    pub fn until_text(&mut self, text: &str) {
        let start = Instant::now();
        while !self.text().contains(text) {
            assert!(start.elapsed() < LONG, "no {text:?} in {:?}", self.text());
            sleep(Duration::from_millis(10));
            self.read();
        }
    }

    pub fn press(&mut self, keys: &str) {
        let mut left = keys.as_bytes();
        let start = Instant::now();
        while !left.is_empty() {
            match self.window().write(left) {
                Ok(size) => left = &left[size..],
                Err(error) => {
                    // A long paste has to wait until the program takes the first part.
                    let is_full = error.kind() == io::ErrorKind::WouldBlock;
                    let text = self.text();
                    assert!(is_full && start.elapsed() < LONG, "{error} after {text:?}");
                    self.wait();
                    self.read();
                }
            }
        }
    }

    pub fn signal(&self, signal: i32) {
        // SAFETY: the process is a child that nobody has waited for, so its number belongs to nobody else.
        check(unsafe { libc::kill(self.child.id() as i32, signal) }).unwrap();
    }

    /// To the program that a shell has in the front.
    pub fn signal_front(&self, signal: i32) {
        // SAFETY: the shell has not waited for the program, because it is still in the front.
        check(unsafe {
            let group = libc::tcgetpgrp(self.window().as_raw_fd());
            assert!(group > 1 && group != self.child.id() as i32);
            libc::kill(-group, signal)
        })
        .unwrap();
    }

    /// Stops the program as nobody can prevent, and waits until it stands still.
    pub fn freeze(&self) {
        self.signal(libc::SIGSTOP);
        let mut status = 0;
        // SAFETY: as in `signal`.
        check(unsafe { libc::waitpid(self.child.id() as i32, &mut status, libc::WUNTRACED) })
            .unwrap();
        assert!(libc::WIFSTOPPED(status));
    }

    /// The window goes away.
    pub fn close(&mut self) {
        self.window = None;
    }

    /// Waits until the program has ended, and gives its code. It reads, because the last program of a terminal waits
    /// until somebody has read everything.
    pub fn end(&mut self) -> i32 {
        let start = Instant::now();
        loop {
            self.read();
            if let Some(status) = self.child.try_wait().unwrap() {
                self.read();
                return status.code().unwrap_or(-status.signal().unwrap_or(0));
            }
            assert!(
                start.elapsed() < LONG,
                "still runs:\n{}",
                self.screen.text()
            );
            sleep(Duration::from_millis(10));
        }
    }

    /// The terminal treats keys and lines as before.
    pub fn assert_modes(&self) {
        assert_eq!(modes(self.window()), self.modes);
    }

    /// What came after the end of the second screen, which gave back the cursor and the first screen.
    pub fn rest(&self) -> String {
        let screen = &self.screen;
        assert!(!screen.is_second && screen.has_cursor && !screen.is_open);
        let text = self.text();
        let last = text.rfind("\u{1b}[?1049l").expect("no end") + 8;
        assert!(text[..last].ends_with(END), "{text:?}");
        text[last..].into()
    }
}

fn modes(window: &File) -> Modes {
    // SAFETY: zeros are a valid value, and the call fills them.
    let modes = unsafe {
        let mut modes: libc::termios = mem::zeroed();
        check(libc::tcgetattr(window.as_raw_fd(), &raw mut modes)).unwrap();
        modes
    };
    // The system says with PENDIN that it still has to look through what was typed.
    let local = modes.c_lflag & !libc::PENDIN;
    (
        modes.c_iflag,
        modes.c_oflag,
        modes.c_cflag,
        local,
        modes.c_cc,
    )
}

impl Drop for Pty {
    fn drop(&mut self) {
        // Does nothing if it has ended. Else it waits for a reader too.
        let _ = self.child.kill();
        while let Ok(None) = self.child.try_wait() {
            self.read_bytes();
            sleep(Duration::from_millis(10));
        }
    }
}

fn set_size(window: &File, (columns, rows): (usize, usize)) {
    let size = libc::winsize {
        ws_row: rows as u16,
        ws_col: columns as u16,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: the call only reads the size.
    check(unsafe { libc::ioctl(window.as_raw_fd(), libc::TIOCSWINSZ, ptr::from_ref(&size)) })
        .unwrap();
}
