//! The terminal of `watch`: its modes, its size, its keys and what is written to it. Whatever ends the program, the
//! shell gets its terminal back.

use libc::{SIGCONT, SIGHUP, SIGINT, SIGTERM, SIGTSTP, SIGWINCH, c_int, termios};
use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, PipeReader, PipeWriter, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};
use std::{mem, panic, process, ptr};

/// The second screen without a cursor, and a mark at both ends of a text that somebody pastes.
const BEGIN: &str = "\u{1b}[?1049h\u{1b}[?25l\u{1b}[?2004h";
/// No open picture, no colors and no marks, the cursor and the first screen.
const END: &str = "\u{1b}[?2026l\u{1b}[0m\u{1b}[?2004l\u{1b}[?25h\u{1b}[?1049l";
const SIGNALS: [c_int; 6] = [SIGWINCH, SIGINT, SIGTERM, SIGHUP, SIGTSTP, SIGCONT];
/// So long after the first byte of an arrow its rest can come. Then it was the key Esc.
const REST: Duration = Duration::from_millis(50);
/// So long after its last byte a paste has ended, also without its mark. Else no key would do anything any more.
const PASTE: Duration = Duration::from_secs(1);

/// For the handler of the signals, the hook of a panic and the thread that asks the hub.
struct Shared {
    /// Opened here, because no read or write waits on this file, and that is not so for the files of the shell.
    tty: File,
    /// The numbers of the signals that have come, and 0 for news.
    signals: PipeReader,
    wake: PipeWriter,
}

static SHARED: OnceLock<Shared> = OnceLock::new();
/// The modes of the shell, while the terminal has others.
static BEFORE: Mutex<Option<termios>> = Mutex::new(None);

fn before() -> MutexGuard<'static, Option<termios>> {
    BEFORE.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Letter(char),
    Up,
    Down,
    Enter,
    Esc,
}

#[derive(Debug, PartialEq)]
pub enum Event {
    Key(Key),
    /// There is news, room for the next picture, or the time is over.
    Look,
    /// Nobody knows what stands on the screen: at the start, after a pause and in a new size.
    Fresh,
    /// With the exit code.
    End(u8),
}

/// Goes back to the shell when it goes away, also after a panic.
pub struct Terminal {
    shared: &'static Shared,
    is_taken: bool,
    /// The rest of a picture for which the line had no room.
    waiting: Vec<u8>,
    typed: Typed,
    /// When the last byte of it came.
    typed_at: Instant,
}

impl Terminal {
    /// Changes nothing on the screen. The first `next` does that.
    pub fn open() -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.read(true).write(true);
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
        let tty = options.open("/dev/tty")?;
        let (signals, wake) = io::pipe()?;
        for end in [signals.as_raw_fd(), wake.as_raw_fd()] {
            // SAFETY: both files are open.
            check(unsafe { libc::fcntl(end, libc::F_SETFL, libc::O_NONBLOCK) })?;
        }
        let shared = Shared { tty, signals, wake };
        let shared = SHARED.get_or_init(|| shared);
        for signal in SIGNALS {
            handle(signal, on_signal as *const () as _);
        }
        let print = panic::take_hook();
        panic::set_hook(Box::new(move |panic| {
            give_back();
            print(panic);
            // The other thread cannot go on alone.
            process::exit(101);
        }));
        Ok(Self {
            shared,
            is_taken: false,
            waiting: Vec::new(),
            typed: Typed::default(),
            typed_at: Instant::now(),
        })
    }

    /// Columns and rows.
    pub fn size(&self) -> (usize, usize) {
        // Nobody has a larger window, and a picture has a cell for each place.
        let size =
            size(&self.shared.tty).map(|(columns, rows)| (columns.min(1000), rows.min(1000)));
        size.unwrap_or((80, 24))
    }

    /// Whether the last picture has gone out, and each key was taken. The next picture has to wait for that, and is
    /// then the newest.
    pub fn is_free(&self) -> bool {
        self.is_taken && self.waiting.is_empty() && self.typed.bytes.is_empty()
    }

    /// Writes a picture as one, so that nobody sees half of it. Terminals that do not know these two codes ignore them.
    pub fn show(&mut self, codes: &str) {
        self.waiting = format!("\u{1b}[?2026h{codes}\u{1b}[?2026l").into();
        // An error comes again in `next`.
        let _ = self.flush();
    }

    fn flush(&mut self) -> io::Result<()> {
        // After a panic in the other thread the shell has its terminal back. Nothing may follow then.
        let before = before();
        while before.is_some() && !self.waiting.is_empty() {
            match (&self.shared.tty).write(&self.waiting) {
                Ok(size) => drop(self.waiting.drain(..size)),
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Waits until something happens, at most until this time.
    pub fn next(&mut self, until: Instant) -> Event {
        const CTRL_C: Key = Key::Letter('\u{3}');
        const CTRL_Z: Key = Key::Letter('\u{1a}');
        let (mut can_read, mut can_write, mut is_quiet) = (false, false, false);
        loop {
            // Before each look at the keys, because after a signal this can be in the background, and there such a look
            // stops the program.
            if let Some(event) = self.next_signal() {
                return event;
            }
            if !self.is_taken {
                match self.take() {
                    Ok(()) => return Event::Fresh,
                    // By a signal, which can be the end.
                    Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                    Err(_) => return Event::End(1),
                }
            }
            if can_write {
                if self.flush().is_err() {
                    return Event::End(1);
                }
                if self.waiting.is_empty() {
                    return Event::Look;
                }
            }
            // The window can be closed, or the connection of ssh.
            if can_read && self.read().is_err() {
                return Event::End(1);
            }
            // Not before a look, because the rest can be there already.
            let quiet = match is_quiet {
                true => self.typed_at.elapsed(),
                false => Duration::ZERO,
            };
            match self.typed.next_key(quiet) {
                Some(CTRL_C) => return Event::End(0),
                Some(CTRL_Z) => {
                    self.pause();
                    (can_read, can_write) = (false, false);
                    continue;
                }
                Some(key) => return Event::Key(key),
                None => {}
            }
            let now = Instant::now();
            if now >= until {
                return Event::Look;
            }
            let rest = self.typed.rest();
            let until = rest.map_or(until, |rest| until.min(self.typed_at + rest));
            (can_read, can_write) = self.wait(until.saturating_duration_since(now));
            is_quiet = !can_read;
        }
    }

    fn read(&mut self) -> io::Result<()> {
        let mut bytes = [0; 1024];
        match (&self.shared.tty).read(&mut bytes) {
            Ok(0) => Err(ErrorKind::UnexpectedEof.into()),
            Ok(size) => {
                self.typed.bytes.extend(&bytes[..size]);
                self.typed_at = Instant::now();
                Ok(())
            }
            Err(error) => match error.kind() {
                ErrorKind::Interrupted | ErrorKind::WouldBlock => Ok(()),
                _ => Err(error),
            },
        }
    }

    /// Whether the terminal can be read, and whether it has room for the rest of a picture. `poll` does not know this
    /// file on a Mac.
    fn wait(&self, most: Duration) -> (bool, bool) {
        let tty = self.shared.tty.as_raw_fd();
        let signals = self.shared.signals.as_raw_fd();
        let mut most = libc::timeval {
            tv_sec: most.as_secs() as _,
            tv_usec: most.subsec_micros() as _,
        };
        // SAFETY: zeros are two empty sets, both files are open, and all of it lives until the end of the call.
        unsafe {
            let mut read: libc::fd_set = mem::zeroed();
            let mut write: libc::fd_set = mem::zeroed();
            libc::FD_SET(tty, &mut read);
            libc::FD_SET(signals, &mut read);
            if !self.waiting.is_empty() {
                libc::FD_SET(tty, &mut write);
            }
            let end = tty.max(signals) + 1;
            let count = libc::select(end, &mut read, &mut write, ptr::null_mut(), &mut most);
            // Less than 0 after a signal.
            let is_in = |set| count > 0 && libc::FD_ISSET(tty, set);
            (is_in(&read), is_in(&write))
        }
    }

    fn next_signal(&mut self) -> Option<Event> {
        let mut bytes = [0; 64];
        let size = (&self.shared.signals).read(&mut bytes).ok()?;
        let has = |signal: &c_int| bytes[..size].contains(&(*signal as u8));
        if let Some(signal) = [SIGTERM, SIGHUP, SIGINT].iter().find(|signal| has(signal)) {
            return Some(Event::End(128 + *signal as u8));
        }
        if has(&SIGTSTP) {
            self.pause();
            // `kill` sends the end to a program that waits, and then lets it go on.
            return self.next_signal();
        }
        if has(&SIGCONT) {
            // The shell has had the terminal, also after a stop that this program did not notice.
            self.is_taken = false;
            return None;
        }
        Some(match has(&SIGWINCH) {
            true => Event::Fresh,
            false => Event::Look,
        })
    }

    /// Raw modes, in which each key comes at once, and the second screen.
    fn take(&mut self) -> io::Result<()> {
        let tty = self.shared.tty.as_raw_fd();
        let mut before = before();
        let is_new = before.is_none();
        let modes = match *before {
            Some(modes) => modes,
            None => {
                // SAFETY: zeros are a valid value, and the call fills them.
                let mut modes = unsafe { mem::zeroed() };
                // SAFETY: the file is open, and the value lives until the end of the call.
                check(unsafe { libc::tcgetattr(tty, &mut modes) })?;
                modes
            }
        };
        let mut raw = modes;
        // SAFETY: it only changes the value.
        unsafe { libc::cfmakeraw(&mut raw) };
        // In the background, where the shell has the terminal, this stops the program. After `fg` it is an error, and the
        // next try finds the modes that have to come back.
        // SAFETY: the file is open, and the call only reads the value.
        check(unsafe { libc::tcsetattr(tty, libc::TCSANOW, &raw) })?;
        *before = Some(modes);
        self.is_taken = true;
        if is_new {
            self.waiting = BEGIN.into();
        }
        drop(before);
        self.flush()
    }

    /// What Ctrl-Z does with other programs. It comes back after `fg`.
    fn pause(&mut self) {
        give_back();
        self.is_taken = false;
        handle(SIGTSTP, libc::SIG_DFL);
        // SAFETY: it has no pointers. 0 is this program with the others of its line in the shell.
        unsafe { libc::kill(0, SIGTSTP) };
        handle(SIGTSTP, on_signal as *const () as _);
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        give_back();
    }
}

/// Does nothing if the shell has its terminal already.
fn give_back() {
    let mut before = before();
    let (Some(shared), Some(modes)) = (SHARED.get(), before.take()) else {
        return;
    };
    let tty = shared.tty.as_raw_fd();
    let write = || {
        (&shared.tty)
            .write(END.as_bytes())
            .is_ok_and(|size| size == END.len())
    };
    if !write() {
        // The line is full of a picture that nobody needs any more.
        // SAFETY: the file is open.
        unsafe { libc::tcflush(tty, libc::TCOFLUSH) };
        write();
    }
    // In the background the shell has its own modes already, and this call would stop the program there.
    // SAFETY: the file is open, and the calls only read the modes.
    unsafe {
        if libc::tcgetpgrp(tty) == libc::getpgrp() {
            libc::tcsetattr(tty, libc::TCSANOW, &modes);
        }
    }
}

/// Columns and rows of the terminal that has this file. None if it is something else or does not know them.
pub fn size(file: &impl AsRawFd) -> Option<(usize, usize)> {
    // SAFETY: zeros are a valid value.
    let mut size: libc::winsize = unsafe { mem::zeroed() };
    // SAFETY: the file is open, and the call fills the value.
    check(unsafe { libc::ioctl(file.as_raw_fd(), libc::TIOCGWINSZ, &mut size) }).ok()?;
    let size = (usize::from(size.ws_col), usize::from(size.ws_row));
    (size.0 > 0 && size.1 > 0).then_some(size)
}

/// Tells the thread of the screen that there is news.
pub fn wake() {
    send(0);
}

/// One call of the system and nothing else, because a handler of a signal must not do more.
fn send(byte: u8) {
    if let Some(shared) = SHARED.get() {
        // If there is no room, there is enough in it to wake somebody.
        let _ = (&shared.wake).write(&[byte]);
    }
}

extern "C" fn on_signal(signal: c_int) {
    // SAFETY: each thread has its own error number. What the signal has interrupted can still need it.
    unsafe {
        let error = *libc::__error();
        send(signal as u8);
        *libc::__error() = error;
    }
}

/// Without SA_RESTART, so that a signal ends a call that waits.
fn handle(signal: c_int, handler: libc::sighandler_t) {
    // SAFETY: zeros are a valid value, and the handler does only what is allowed in one.
    unsafe {
        let mut action: libc::sigaction = mem::zeroed();
        action.sa_sigaction = handler;
        libc::sigaction(signal, &action, ptr::null_mut());
    }
}

/// For a thread that does not draw. Then all signals go to the one that does, and Ctrl-Z stops it at the right place.
pub fn block_signals() {
    // SAFETY: zeros are a valid value, and the calls only fill and read it.
    unsafe {
        let mut signals = mem::zeroed();
        libc::sigemptyset(&mut signals);
        for signal in SIGNALS {
            libc::sigaddset(&mut signals, signal);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &signals, ptr::null_mut());
    }
}

fn check(result: c_int) -> io::Result<()> {
    match result {
        -1 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// What was typed and is no key yet.
#[derive(Default)]
struct Typed {
    bytes: Vec<u8>,
    /// Whether it is a text that somebody pastes. A letter in it would end the program, and the shell would run the
    /// lines after it.
    is_paste: bool,
}

impl Typed {
    /// How long after the last byte it ends without its rest. None if there is nothing to end.
    fn rest(&self) -> Option<Duration> {
        match self.is_paste {
            true => Some(PASTE),
            false => (!self.bytes.is_empty()).then_some(REST),
        }
    }

    /// Takes the first key out of it. None if there is no more, or if its rest can still come. It was `quiet` since the
    /// last byte.
    fn next_key(&mut self, quiet: Duration) -> Option<Key> {
        const ESC: u8 = 0x1b;
        const PASTE_END: &[u8] = b"\x1b[201~";
        let is_late = quiet >= REST;
        loop {
            if self.is_paste {
                let mut parts = self.bytes.windows(PASTE_END.len());
                if let Some(place) = parts.position(|part| part == PASTE_END) {
                    self.bytes.drain(..place + PASTE_END.len());
                } else if quiet >= PASTE {
                    self.bytes.clear();
                } else {
                    // The rest of its mark can still come.
                    let mut sizes = (0..PASTE_END.len()).rev();
                    let start = sizes.find(|size| self.bytes.ends_with(&PASTE_END[..*size]));
                    let size = self.bytes.len() - start.unwrap_or(0);
                    self.bytes.drain(..size);
                    return None;
                }
                self.is_paste = false;
            }
            let (key, size) = match &*self.bytes {
                [] => return None,
                [ESC] | [ESC, b'O'] if !is_late => return None,
                [ESC, b'O', last, ..] => (arrow(*last), 3),
                [ESC, b'[', code @ ..] => {
                    match code.iter().position(|byte| (0x40..=0x7e).contains(byte)) {
                        Some(last) => {
                            self.is_paste = code[..=last] == *b"200~";
                            (arrow(code[last]), last + 3)
                        }
                        None if is_late => (Some(Key::Esc), 1),
                        None => return None,
                    }
                }
                [ESC, ..] => (Some(Key::Esc), 1),
                [b'\r' | b'\n', ..] => (Some(Key::Enter), 1),
                // No key here has another letter.
                [letter, ..] => (
                    letter
                        .is_ascii()
                        .then_some(Key::Letter(char::from(*letter))),
                    1,
                ),
            };
            self.bytes.drain(..size);
            if key.is_some() {
                return key;
            }
        }
    }
}

fn arrow(last: u8) -> Option<Key> {
    match last {
        b'A' => Some(Key::Up),
        b'B' => Some(Key::Down),
        // Another key with a code, such as F5.
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::pty::Pty;
    use super::*;
    use std::env;
    use std::process::Command;
    use std::thread::{sleep, spawn};

    const NOW: Duration = Duration::ZERO;

    fn typed(text: &[u8]) -> Typed {
        Typed {
            bytes: text.to_vec(),
            is_paste: false,
        }
    }

    fn keys(typed: &mut Typed, quiet: Duration) -> Vec<Key> {
        std::iter::from_fn(|| typed.next_key(quiet)).collect()
    }

    #[test]
    fn keys_come_whole_or_in_pieces() {
        use Key::{Down, Enter, Esc, Letter, Up};
        for (text, expected) in [
            ("q", vec![Letter('q')]),
            ("\r\n", vec![Enter, Enter]),
            ("m?\u{3}", vec![Letter('m'), Letter('?'), Letter('\u{3}')]),
            ("\u{1b}[A\u{1b}[B", vec![Up, Down]),
            // Some terminals send this in another mode, or with Shift.
            ("\u{1b}OA\u{1b}OB\u{1b}[1;2B", vec![Up, Down, Down]),
            // F5, Delete, F1 and what a mouse would send.
            (
                "\u{1b}[15~\u{1b}[3~\u{1b}OP\u{1b}[<0;1;1Mq",
                vec![Letter('q')],
            ),
            ("é書q", vec![Letter('q')]),
            // Esc and another key at once.
            ("\u{1b}q", vec![Esc, Letter('q')]),
            ("\u{1b}\u{1b}[A", vec![Esc, Up]),
            // A paste, with another code in it, and with a copy of its own mark.
            (
                "m\u{1b}[200~q\n\u{3}\u{1b}[A\u{1b}[20\u{1b}[201~?",
                vec![Letter('m'), Letter('?')],
            ),
            ("\u{1b}[200~\u{1b}[201~\u{1b}[200~q\u{1b}[201~", vec![]),
        ] {
            let mut left = typed(text.as_bytes());
            assert_eq!(keys(&mut left, NOW), expected, "{text:?}");
            assert!(left.bytes.is_empty() && !left.is_paste);
            // The same cut in two at each place.
            for place in 1..text.len() {
                let (one, two) = text.as_bytes().split_at(place);
                let mut left = typed(one);
                let mut all = keys(&mut left, NOW);
                left.bytes.extend(two);
                all.extend(keys(&mut left, NOW));
                assert_eq!(all, expected, "{text:?} at {place}");
            }
        }
        // Without a rest it was the key.
        for (text, expected) in [
            ("\u{1b}", vec![Esc]),
            ("\u{1b}[", vec![Esc, Letter('[')]),
            ("\u{1b}O", vec![Esc, Letter('O')]),
        ] {
            let mut left = typed(text.as_bytes());
            assert_eq!(keys(&mut left, NOW), []);
            assert_eq!(keys(&mut left, REST), expected, "{text:?}");
        }
        // A paste whose end does not come.
        let mut left = typed(b"\x1b[200~q");
        assert_eq!(left.rest(), Some(REST));
        assert_eq!(keys(&mut left, NOW), []);
        assert!(left.is_paste && left.bytes.is_empty());
        // Nothing is left of it, and it still has to end.
        assert_eq!(left.rest(), Some(PASTE));
        left.bytes.extend(b"\x1b[20");
        assert_eq!(keys(&mut left, REST), []);
        assert!(left.is_paste);
        assert_eq!(keys(&mut left, PASTE), []);
        assert_eq!(left.rest(), None);
        left.bytes.push(b'q');
        assert_eq!(keys(&mut left, NOW), [Letter('q')]);
    }

    const PANICS: &str = "T3TH3R_TEST_PANICS";

    /// The program of the next test.
    #[test]
    #[ignore = "takes the terminal in which it runs"]
    fn a_program_that_panics() {
        if env::var_os(PANICS).is_none() {
            return;
        }
        // Time enough for the other thread to draw once more.
        panic::set_hook(Box::new(|panic| {
            sleep(Duration::from_millis(200));
            eprintln!("{panic}");
        }));
        let mut terminal = Terminal::open().unwrap();
        assert_eq!(terminal.next(Instant::now()), Event::Fresh);
        spawn(|| {
            sleep(Duration::from_millis(200));
            panic!("an invented fault")
        });
        loop {
            if terminal.is_free() {
                terminal.show("\u{1b}[1;1Hpicture");
            }
            terminal.next(Instant::now() + Duration::from_millis(1));
        }
    }

    #[test]
    fn a_panic_gives_the_terminal_back_before_its_text() {
        let mut command = Command::new(env::current_exe().unwrap());
        let test = module_path!().split_once("::").unwrap().1;
        command.args(["--ignored", "--nocapture", "--exact"]);
        command.arg(format!("{test}::a_program_that_panics"));
        command.env(PANICS, "1");
        let mut program = Pty::start(command, (80, 24));
        assert_eq!(program.end(), 101);
        assert!(program.text().contains("picture\u{1b}[?2026l"));
        let rest = program.rest();
        assert!(rest.ends_with("an invented fault\r\n"), "{rest:?}");
        assert!(!rest.contains("picture"), "{rest:?}");
        program.assert_modes();
    }
}
