//! What runs all the time, the agent or the hub: the lock, the log and the pause of the agent.

mod files;
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub mod hub;
pub mod install;
mod job;
mod log;
mod timing;

use crate::sampling::{self, Event};
use files::{Files, create_folder, private_file};
use job::{Native, User};
use log::Log;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::process;
use std::thread;
use std::time::{Duration, Instant};
use t3th3r_proto::v2::Collector;
use timing::Timing;

/// The two roles of this program. Each has its own process, files and job.
pub const AGENT: &str = "agent";
pub const HUB: &str = "hub";

/// Samples without an end. Only one process at a time does that for one role.
pub fn run(role: &str, collector: &mut impl Collector) -> Result<(), &'static str> {
    let (files, _lock, log) = start(role)?;
    sample(&files, &log, collector, Instant::now, thread::sleep)
}

/// What every role does first. The caller keeps the lock.
fn start(role: &str) -> Result<(Files, File, Log), &'static str> {
    let files = own_files(role)?;
    let lock = lock(role, &files).map_err(|_| "Could not lock the data folder.")?;
    let log = Log::new(&files.log);
    log.watch_panics();
    Ok((files, lock, log))
}

/// The files of the user who runs this program. On a Mac that must not be root.
fn own_files(role: &str) -> Result<Files, &'static str> {
    let files = Files::of_user(role)?;
    if cfg!(target_os = "macos") {
        // Root would own the new files and folders, and then this user could not use them.
        User::read(&mut Native, false)?;
    }
    Ok(files)
}

/// Waits until no other process holds the lock. Then this one holds it as long as the file is
/// open. Nobody writes into the file, and nobody deletes it: then two agents could each hold one.
fn lock(role: &str, files: &Files) -> io::Result<File> {
    create_folder(&files.data)?;
    let lock = private_file().write(true).open(&files.lock)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            eprintln!("Another {role} is running. Waiting for it to end.");
            lock.lock()?;
        }
        Err(TryLockError::Error(error)) => return Err(error),
    }
    Ok(lock)
}

/// Whether a process holds the lock now.
pub fn is_locked(files: &Files) -> io::Result<bool> {
    let lock = match OpenOptions::new().write(true).open(&files.lock) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        lock => lock?,
    };
    match lock.try_lock() {
        // Closing it is not enough: a tool that starts now can keep the file open for a moment.
        Ok(()) => lock.unlock().map(|()| false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

fn sample(
    files: &Files,
    log: &Log,
    collector: &mut impl Collector,
    now: impl Fn() -> Instant,
    wait: impl Fn(Duration),
) -> Result<(), &'static str> {
    let mut timing = Timing::new();
    let result = sampling::run(
        collector,
        1..,
        || (),
        now,
        wait,
        || files.pause.exists(),
        |event| {
            match event {
                Event::Started { run_id } => {
                    let version = env!("CARGO_PKG_VERSION");
                    let pid = process::id();
                    log.write(&format!(
                        "started version={version} run_id={run_id} pid={pid}"
                    ));
                }
                Event::Paused => log.write("paused"),
                Event::Resumed { paused_ms } => {
                    log.write("resumed");
                    timing.resumed(paused_ms);
                }
                // The hub gets the samples later. Until then only the log looks at them.
                Event::Sample(snapshot) => {
                    if let Some(line) = timing.sample(&snapshot) {
                        log.write(&line);
                    }
                }
            }
            Ok(())
        },
    );
    if let Err(problem) = result {
        log.write(&format!("error {problem}"));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::files::tests::TestHome;
    use super::*;
    use std::cell::Cell;
    use std::fs;
    use t3th3r_proto::v2::{Clocks, Collected, Platform};

    #[test]
    fn a_held_lock_is_seen_from_outside_and_ends_with_the_file() {
        let home = TestHome::new("lock");
        let files = home.files();
        assert!(!is_locked(&files).unwrap(), "no file yet");
        assert!(!files.lock.exists());
        for _ in 0..2 {
            let held = lock(AGENT, &files).unwrap();
            assert!(is_locked(&files).unwrap());
            drop(held);
            // A tool that another test starts can keep the file open for a moment.
            let start = Instant::now();
            while is_locked(&files).unwrap() {
                assert!(start.elapsed() < Duration::from_secs(5));
                thread::sleep(Duration::from_millis(1));
            }
        }
        assert_eq!(fs::metadata(&files.lock).unwrap().len(), 0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(&files.lock), mode(&files.data)), (0o600, 0o700));
        }
    }

    /// A collector without readings, with a clock that only the loop moves.
    struct Fake<'a> {
        now_ms: &'a Cell<u64>,
        slept_ms: &'a Cell<u64>,
        collected_ms: Vec<u64>,
    }

    impl Collector for Fake<'_> {
        const PLATFORM: Platform = Platform::Linux;

        /// The clocks fail after 90 seconds. Nothing else ends the loop.
        fn clocks(&self) -> Option<Clocks> {
            let now = self.now_ms.get();
            (now < 90_000).then_some(Clocks {
                boot_ms: now + self.slept_ms.get(),
                awake_ms: now,
            })
        }

        fn collect(&mut self) -> Collected {
            self.collected_ms.push(self.now_ms.get());
            Collected::default()
        }
    }

    #[test]
    fn the_pause_file_stops_the_samples_and_the_log_tells_it() {
        let home = TestHome::new("pause");
        let files = home.files();
        create_folder(&files.data).unwrap();
        let (now_ms, slept_ms) = (Cell::new(0), Cell::new(0));
        let mut collector = Fake {
            now_ms: &now_ms,
            slept_ms: &slept_ms,
            collected_ms: Vec::new(),
        };
        let start = Instant::now();
        let result = sample(
            &files,
            &Log::new(&files.log),
            &mut collector,
            || start + Duration::from_millis(now_ms.get()),
            |time| {
                now_ms.set(now_ms.get() + time.as_millis() as u64);
                match now_ms.get() {
                    5_000 => fs::write(&files.pause, "").unwrap(),
                    // An hour of sleep during the pause.
                    10_000 => slept_ms.set(3_600_000),
                    25_000 => fs::remove_file(&files.pause).unwrap(),
                    _ => {}
                }
            },
        );
        assert_eq!(result, Err("Could not read the system clocks."));
        let ticks = (0..5).chain(25..=90).map(|second| second * 1_000);
        assert!(collector.collected_ms.into_iter().eq(ticks));

        let text = fs::read_to_string(&files.log).unwrap();
        let lines: Vec<_> = text
            .lines()
            .map(|line| line.split_once(' ').unwrap().1)
            .collect();
        let started: Vec<_> = lines[0].split(' ').collect();
        assert_eq!(started.len(), 4);
        assert_eq!(started[0], "started");
        assert_eq!(started[1], concat!("version=", env!("CARGO_PKG_VERSION")));
        assert_eq!(started[2].strip_prefix("run_id=").unwrap().len(), 32);
        assert_eq!(started[3], format!("pid={}", process::id()));
        assert_eq!(
            lines[1..],
            [
                "paused",
                "resumed",
                "timing awake_ms=60000 slept_ms=3600000 paused_ms=20000 samples=60 \
                 median_ms=1000 min_ms=1000 max_ms=1000 cpu_usage=0 memory_used=0",
                "error Could not read the system clocks.",
            ]
        );
    }
}
