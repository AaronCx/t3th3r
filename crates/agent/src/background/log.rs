//! The log of one role. It never holds a reading, a name or a path.

use super::files::{create_folder, private_file};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::panic;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use t3th3r_proto::v2::unix_ms;

/// The most bytes in the log. Before it grows longer, it becomes the old log.
const LIMIT: u64 = 1_000_000;

/// A thread holds this while it writes. Otherwise two of them could begin a new log at once, and
/// the old one would be lost.
static WRITING: Mutex<()> = Mutex::new(());

#[derive(Clone)]
pub struct Log(PathBuf);

impl Log {
    pub fn new(file: &Path) -> Self {
        Self(file.into())
    }

    /// Adds one line. Nobody could read an error here, and it must not stop the sampling.
    pub fn write(&self, line: &str) {
        let line = format!("{} {line}\n", utc(unix_ms()));
        let _ = self.append(line.as_bytes());
    }

    fn append(&self, line: &[u8]) -> io::Result<()> {
        let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(folder) = self.0.parent() {
            create_folder(folder)?;
        }
        let length = fs::metadata(&self.0).map_or(0, |file| file.len());
        if length + line.len() as u64 > LIMIT
            && fs::rename(&self.0, self.0.with_extension("old.log")).is_err()
        {
            // Then begin again in the same file.
            let mut options = OpenOptions::new();
            options.write(true).truncate(true).open(&self.0)?;
        }
        private_file().append(true).open(&self.0)?.write_all(line)
    }

    /// Logs where the program panics, but not the message, because that can hold a reading.
    pub fn watch_panics(&self) {
        let log = self.clone();
        let before = panic::take_hook();
        panic::set_hook(Box::new(move |panic| {
            if let Some(place) = panic.location() {
                // Without the folder, which can name the user who built the program.
                let file = Path::new(place.file()).file_name().unwrap_or_default();
                log.write(&format!("panic at {}:{}", file.display(), place.line()));
            }
            before(panic);
        }));
    }
}

/// The time in UTC, such as `2026-01-31T23:59:59Z`.
fn utc(unix_ms: u64) -> String {
    let seconds = unix_ms / 1_000;
    let mut day = seconds / 86_400;
    let mut year = 1970;
    let lengths = loop {
        let leap = year % 4 == 0 && year % 100 != 0 || year % 400 == 0;
        let february = 28 + u64::from(leap);
        if day < 337 + february {
            break [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
        }
        day -= 337 + february;
        year += 1;
    };
    let mut month = 0;
    while day >= lengths[month] {
        day -= lengths[month];
        month += 1;
    }
    let [hour, minute, second] = [seconds / 3_600 % 24, seconds / 60 % 60, seconds % 60];
    let (month, day) = (month + 1, day + 1);
    format!("{year}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

#[cfg(test)]
mod tests {
    use super::super::files::tests::TestHome;
    use super::*;
    use std::sync::Barrier;
    use std::thread;

    fn read(file: &Path) -> String {
        fs::read_to_string(file).unwrap()
    }

    #[test]
    fn times_are_utc_text() {
        for (seconds, text) in [
            (0, "1970-01-01T00:00:00Z"),
            (951_782_399, "2000-02-28T23:59:59Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (951_868_800, "2000-03-01T00:00:00Z"),
            (1_798_761_599, "2026-12-31T23:59:59Z"),
            (1_798_761_600, "2027-01-01T00:00:00Z"),
            (1_835_442_245, "2028-02-29T13:04:05Z"),
            (4_107_542_400, "2100-03-01T00:00:00Z"),
        ] {
            assert_eq!(utc(seconds * 1000 + 999), text);
        }
    }

    #[test]
    fn a_line_begins_with_the_time_and_follows_the_last_one() {
        let home = TestHome::new("lines");
        let files = home.files();
        let before = utc(unix_ms());
        for line in ["paused", "resumed"] {
            Log::new(&files.log).write(line);
        }
        let after = utc(unix_ms());
        let text = read(&files.log);
        assert!(text.ends_with('\n'));
        let lines: Vec<_> = text
            .lines()
            .map(|line| line.split_once(' ').unwrap())
            .collect();
        assert_eq!([lines[0].1, lines[1].1], ["paused", "resumed"]);
        assert_eq!(lines.len(), 2);
        for (time, _) in lines {
            assert!((&*before..=&*after).contains(&time));
        }
    }

    #[test]
    fn the_log_never_passes_its_limit() {
        let home = TestHome::new("limit");
        let files = home.files();
        let log = Log::new(&files.log);
        let old = files.log.with_file_name("agent.old.log");
        log.write("paused");
        let line = read(&files.log).len();
        let full = "x".repeat(LIMIT as usize - line);

        // Up to the limit there is one file.
        fs::write(&files.log, &full).unwrap();
        log.write("paused");
        assert_eq!(fs::metadata(&files.log).unwrap().len(), LIMIT);
        assert!(!old.exists());

        // The next line begins a new one, and the old one is replaced.
        for _ in 0..2 {
            fs::write(&files.log, format!("{full}y")).unwrap();
            log.write("paused");
            assert!(read(&files.log).ends_with(" paused\n"));
            assert_eq!(read(&files.log).len(), line);
            assert!(read(&old).ends_with('y'));
            assert_eq!(read(&old).len(), full.len() + 1);
        }

        // If the old log cannot be replaced, the text is lost instead.
        fs::remove_file(&old).unwrap();
        fs::create_dir_all(old.join("folder")).unwrap();
        fs::write(&files.log, format!("{full}y")).unwrap();
        log.write("paused");
        assert_eq!(read(&files.log).len(), line);
    }

    #[test]
    fn threads_that_meet_at_the_limit_lose_nothing() {
        let home = TestHome::new("threads");
        let files = home.files();
        let log = Log::new(&files.log);
        log.write("paused");
        let full = "x".repeat(LIMIT as usize);
        for _ in 0..20 {
            fs::write(&files.log, &full).unwrap();
            let start = Barrier::new(8);
            thread::scope(|scope| {
                for _ in 0..8 {
                    scope.spawn(|| {
                        start.wait();
                        log.write("paused");
                    });
                }
            });
            assert_eq!(read(&files.log).lines().count(), 8);
            // Only one of them began a new log. A second one would replace the old log.
            assert!(read(&files.log.with_extension("old.log")) == full);
        }
    }

    #[test]
    fn a_failed_write_is_silent() {
        let home = TestHome::new("failed write");
        let file = home.0.join("file");
        fs::write(&file, "text").unwrap();
        Log::new(&file.join("agent.log")).write("paused");
        assert_eq!(read(&file), "text");
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_can_read_the_log() {
        use std::os::unix::fs::PermissionsExt;
        let home = TestHome::new("rights");
        let files = home.files();
        Log::new(&files.log).write("paused");
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&files.log), 0o600);
        assert_eq!(mode(files.log.parent().unwrap()), 0o700);
    }

    #[test]
    fn a_panic_leaves_its_place_and_not_its_message() {
        let home = TestHome::new("panic");
        let files = home.files();
        Log::new(&files.log).watch_panics();
        let line = line!() + 1;
        let result = panic::catch_unwind(|| panic!("synthetic message"));
        let _ = panic::take_hook();
        assert!(result.is_err());
        let text = read(&files.log);
        assert!(text.ends_with(&format!(" panic at log.rs:{line}\n")));
        assert_eq!(text.lines().count(), 1);
    }
}
