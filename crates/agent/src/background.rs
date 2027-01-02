//! What runs all the time, the agent or the hub: the lock, the log and the pause of the agent.

mod asking;
mod buckets;
pub mod client;
pub mod files;
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub mod hub;
pub mod install;
mod job;
mod log;
mod outbox;
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub mod pair;
pub mod ports;
mod sender;
mod timing;
pub mod token;
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub mod usage;

use crate::sampling::{self, Event};
use asking::Asking;
use files::{Files, create_folder, is_surely_missing, private_file};
use job::{Native, User};
use log::Log;
use sender::Sending;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::process;
use std::time::{Duration, Instant};
use t3th3r_proto::v2::{Collector, Reason};
use timing::Timing;

/// The two roles of this program. Each has its own process, files and job.
pub const AGENT: &str = "agent";
pub const HUB: &str = "hub";

/// Runs the agent. It takes samples without an end, and only one process at a time does that.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn run() -> Result<(), &'static str> {
    use crate::{NativeCollector, net::own_tailscale};
    let (files, _lock, log) = start(AGENT)?;
    // The two threads have a collector of their own, but only for the time.
    let system = || sender::Native {
        clock: NativeCollector::default(),
        own_tailscale,
    };
    let sending = Sending::start(files.token.clone(), log.clone(), system);
    let ports = files.ports.clone();
    let asking = Asking::start(|| asking::Native {
        clock: NativeCollector::default(),
        ports,
        home: std::env::home_dir(),
    });
    let collector = &mut NativeCollector::default();
    let wait = std::thread::sleep;
    sample(&files, &log, collector, sending, asking, Instant::now, wait)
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
pub fn lock(role: &str, files: &Files) -> io::Result<File> {
    create_folder(&files.data)?;
    let lock = private_file().write(true).open(&files.lock)?;
    wait_for_lock(&lock, role)?;
    Ok(lock)
}

/// Says so if it has to wait. `holder` is what can hold the lock.
fn wait_for_lock(file: &File, holder: &str) -> io::Result<()> {
    match file.try_lock() {
        Ok(()) => Ok(()),
        Err(TryLockError::WouldBlock) => {
            eprintln!("Another {holder} is running. Waiting for it to end.");
            file.lock()
        }
        Err(TryLockError::Error(error)) => Err(error),
    }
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
    mut sending: Sending,
    asking: Asking,
    now: impl Fn() -> Instant,
    wait: impl Fn(Duration),
) -> Result<(), &'static str> {
    let mut timing = Timing::new();
    let result = sampling::run(
        collector,
        1..,
        || (),
        (now, wait),
        || files.pause.exists(),
        || Some(is_surely_missing(&files.no_programs)),
        |event| {
            match event {
                Event::Started { run_id } => {
                    let version = env!("CARGO_PKG_VERSION");
                    let pid = process::id();
                    log.write(&format!(
                        "started version={version} run_id={run_id} pid={pid}"
                    ));
                }
                Event::Paused { is_new } => {
                    if is_new {
                        log.write("paused");
                    }
                    asking.paused();
                    sending.paused()?;
                }
                Event::Resumed { paused_ms } => {
                    log.write("resumed");
                    timing.resumed(paused_ms);
                    sending.resumed(paused_ms);
                }
                Event::Sample(mut snapshot) => {
                    if let Some(line) = timing.sample(&snapshot) {
                        log.write(&line);
                    }
                    let may = if !is_surely_missing(&files.no_servers) {
                        Err(Reason::SWITCHED_OFF)
                    } else if !sending.is_paired() {
                        // Nobody gets this snapshot, or it is the first one after a start.
                        Err(Reason::NOT_YET)
                    } else {
                        Ok(())
                    };
                    let (unix_ms, boot_ms) = (snapshot.taken_at_unix_ms, snapshot.boot_ms);
                    snapshot.servers = Some(asking.sample(unix_ms, boot_ms, may));
                    sending.sample(snapshot)?;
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
    use super::asking::tests::rest;
    use super::client::tests::{Answer, FakeHub, answer};
    use super::files::{Replacement, tests::TestHome};
    use super::token::Pairing;
    use super::*;
    use crate::servers::table::Table;
    use crate::visit;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
    use std::sync::mpsc::{self, Receiver};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use t3th3r_adapters::{Allowed, Failure, Http, Reply};
    use t3th3r_proto::v2::{
        Clocks, Collected, Ingest, Moment, Pass, Platform, Process, ProgramList, Programs, Scope,
        ServerState, Servers, Source,
    };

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

    /// The name of the only program that `Fake` can list.
    const PROGRAM: &str = "Markerword";

    /// A collector without readings. Only the loop moves its clock.
    #[derive(Default)]
    struct Fake {
        now_ms: Arc<AtomicU64>,
        slept_ms: Arc<AtomicU64>,
        /// The clocks fail at this time. Nothing else ends the loop.
        end_ms: u64,
        collected_ms: Vec<u64>,
        /// The real rules for the list of the programs. Without them there is none, as on Linux.
        programs: Option<ProgramList>,
        /// When it read the processes.
        read_ms: Vec<u64>,
        servers: FakeServers,
    }

    /// The name of the only model that `OnPort::Ollama` has loaded.
    const MODEL: &str = "Markermodel";

    /// The ports of an invented computer, so that no agent here asks a real server.
    #[derive(Clone, Default)]
    struct FakeServers {
        now_ms: Arc<AtomicU64>,
        on_port: OnPort,
        /// The second of each question, and its path.
        asked: Arc<Mutex<Vec<(u64, String)>>>,
    }

    /// What is on the usual port of Ollama. Nobody is on the one of LM Studio.
    #[derive(Clone, Default)]
    enum OnPort {
        #[default]
        Nobody,
        Ollama,
        /// Each question waits for the end of the test.
        Hangs(Arc<Mutex<Receiver<()>>>),
    }

    impl visit::System for FakeServers {
        fn boot_ms(&self) -> u64 {
            self.now_ms.load(SeqCst)
        }

        fn open(&self, port: u16, _: &'static [Allowed]) -> Box<dyn Http> {
            let mut servers = self.clone();
            if port != 11434 {
                assert_eq!(port, 1234);
                servers.on_port = OnPort::Nobody;
            }
            Box::new(servers)
        }
    }

    impl asking::System for FakeServers {
        fn wait(&self, _: Duration) {}

        fn added(&self) -> io::Result<Option<Vec<u16>>> {
            Ok(None)
        }

        fn usual(&self) -> Vec<u16> {
            vec![11434, 1234]
        }
    }

    impl Http for FakeServers {
        fn get(&mut self, path: &str) -> Result<Reply, Failure> {
            let second = self.now_ms.load(SeqCst) / 1_000;
            self.asked.lock().unwrap().push((second, path.into()));
            match &self.on_port {
                OnPort::Nobody => Err(Failure::NoConnection),
                OnPort::Ollama => {
                    let models = format!("{{\"models\":[{{\"name\":\"{MODEL}\"}}]}}");
                    Table::ollama("0.40.26", &models, &models).get(path)
                }
                OnPort::Hangs(end) => {
                    let _ = end.lock().unwrap().recv_timeout(Duration::from_secs(60));
                    Err(Failure::Timeout)
                }
            }
        }
    }

    impl Collector for Fake {
        const PLATFORM: Platform = Platform::Linux;

        fn clocks(&self) -> Option<Clocks> {
            let now = self.now_ms.load(SeqCst);
            (now < self.end_ms).then_some(Clocks {
                boot_ms: now + self.slept_ms.load(SeqCst),
                awake_ms: now,
            })
        }

        fn collect(&mut self) -> Collected {
            self.collected_ms.push(self.now_ms.load(SeqCst));
            Collected::default()
        }

        fn programs(&mut self, now: Moment, wanted: bool) -> Option<Programs> {
            let list = self.programs.as_mut()?;
            // The real wall clock does not follow the invented ones.
            let unix_ms = 1_800_000_000_000 + now.clocks.boot_ms;
            let read = || {
                self.read_ms.push(now.clocks.awake_ms);
                Some(Pass {
                    processes: vec![Process {
                        number: 1,
                        start: 1,
                        name: Some(PROGRAM.into()),
                        cpu_time: Duration::ZERO,
                        memory_bytes: 1,
                    }],
                    took: Duration::ZERO,
                    logical_cpus: 1,
                })
            };
            Some(list.sample(Moment { unix_ms, ..now }, wanted, read))
        }
    }

    impl Fake {
        fn with_programs(end_ms: u64) -> Self {
            Self {
                end_ms,
                programs: Some(ProgramList::new(Source::MACOS_LIBPROC, Scope::ACCOUNT)),
                ..Self::default()
            }
        }

        fn with_servers(on_port: OnPort, end_ms: u64) -> Self {
            let mut fake = Self {
                end_ms,
                ..Self::default()
            };
            fake.servers.on_port = on_port;
            fake
        }

        /// The seconds in which somebody asked a model server, each with its paths.
        fn asked(&self) -> Vec<(u64, String)> {
            let asked = self.servers.asked.lock().unwrap();
            let seconds = asked.chunk_by(|one, next| one.0 == next.0);
            let paths = |asked: &[(u64, String)]| asked.iter().map(|one| &*one.1).collect();
            seconds.map(|asked| (asked[0].0, paths(asked))).collect()
        }

        /// Samples until the clocks fail. `at` hears each new time before the loop goes on. Until then the thread
        /// that asks the model servers has done what it had to do in the last second, unless one hangs.
        fn run(&mut self, files: &Files, at: impl Fn(u64)) -> Result<(), &'static str> {
            let clock = Self {
                now_ms: self.now_ms.clone(),
                slept_ms: self.slept_ms.clone(),
                end_ms: u64::MAX,
                ..Self::default()
            };
            let log = Log::new(&files.log);
            let sending = Sending::start(files.token.clone(), log.clone(), || sender::Native {
                clock,
                own_tailscale: Vec::new,
            });
            self.servers.now_ms = self.now_ms.clone();
            let servers = self.servers.clone();
            let hangs = matches!(servers.on_port, OnPort::Hangs(_));
            let asking = Asking::start(|| servers);
            let rest = rest(&asking);
            let (start, now_ms) = (Instant::now(), self.now_ms.clone());
            sample(
                files,
                &log,
                self,
                sending,
                asking,
                || start + Duration::from_millis(now_ms.load(SeqCst)),
                |time| {
                    if !hangs {
                        rest();
                    }
                    let time = time.as_millis() as u64;
                    at(now_ms.fetch_add(time, SeqCst) + time);
                },
            )
        }
    }

    /// What the log says, without the times.
    fn lines(files: &Files) -> Vec<String> {
        let text = fs::read_to_string(&files.log).unwrap();
        let lines = text.lines().map(|line| line.split_once(' ').unwrap().1);
        lines.map(String::from).collect()
    }

    #[test]
    fn the_pause_file_stops_the_samples_and_the_log_tells_it() {
        let home = TestHome::new("pause");
        let files = home.files();
        create_folder(&files.data).unwrap();
        let mut collector = Fake {
            end_ms: 90_000,
            ..Fake::default()
        };
        let slept_ms = collector.slept_ms.clone();
        let result = collector.run(&files, |now_ms| match now_ms {
            5_000 => fs::write(&files.pause, "").unwrap(),
            // An hour of sleep during the pause.
            10_000 => slept_ms.store(3_600_000, SeqCst),
            25_000 => fs::remove_file(&files.pause).unwrap(),
            _ => {}
        });
        assert_eq!(result, Err("Could not read the system clocks."));
        let ticks = (0..5).chain(25..=90).map(|second| second * 1_000);
        assert!(collector.collected_ms.into_iter().eq(ticks));

        let lines = lines(&files);
        let started: Vec<_> = lines[0].split(' ').collect();
        assert_eq!(started.len(), 4);
        assert_eq!(started[0], "started");
        assert_eq!(started[1], concat!("version=", env!("CARGO_PKG_VERSION")));
        assert_eq!(started[2].strip_prefix("run_id=").unwrap().len(), 32);
        assert_eq!(started[3], format!("pid={}", process::id()));
        // It is not paired, so there is no word about a hub.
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

    /// An invented hub that stores everything, with which the agent is paired.
    fn paired_hub(files: &Files) -> FakeHub {
        create_folder(&files.data).unwrap();
        let hub = FakeHub::start(|_| Answer::Bytes(answer(200, r#"{"rejected":0}"#)));
        let pairing = Pairing {
            hub: hub.address,
            own: *hub.address.ip(),
            token: "a".repeat(64),
        };
        let file = Replacement::new(&files.token).unwrap();
        pairing.write(file).unwrap();
        hub
    }

    /// Waits until so many requests are there.
    fn arrive(hub: &FakeHub, count: usize) {
        wait_until(|| hub.requests().len() >= count);
    }

    /// Until then the invented time stands still.
    fn wait_until(is_there: impl Fn() -> bool) {
        let start = Instant::now();
        while !is_there() {
            assert!(start.elapsed() < Duration::from_secs(20), "it never came");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_paired_agent_sends_each_sample_and_the_last_bucket_before_a_pause() {
        let home = TestHome::new("sends");
        let files = home.files();
        let hub = paired_hub(&files);
        let mut collector = Fake {
            end_ms: 13_000,
            ..Fake::default()
        };
        // The samples come at 1 to 4, 9 and 10 seconds, and the pauses begin at 5 and 11. The end
        // of a pause needs the clocks. Each second has one request.
        let result = collector.run(&files, |now_ms| {
            arrive(&hub, now_ms as usize / 1_000 - 1);
            match now_ms {
                5_000 | 11_000 => fs::write(&files.pause, "").unwrap(),
                9_000 | 13_000 => fs::remove_file(&files.pause).unwrap(),
                _ => {}
            }
        });
        assert_eq!(result, Err("Could not read the system clocks."));
        // The first reading, and then only the samples.
        let seconds = [0, 1, 2, 3, 4, 9, 10];
        assert_eq!(collector.collected_ms, seconds.map(|second| second * 1_000));

        let requests = hub.requests();
        let requests = requests.iter().map(|one| Ingest::read(&one.body).unwrap());
        let requests: Vec<_> = requests.map(|(ingest, _)| ingest).collect();
        let newest: Vec<_> = requests.iter().map(|one| one.live.seq).collect();
        assert_eq!(newest, [1, 2, 3, 4, 4, 4, 4, 4, 5, 6, 6, 6]);
        let paused = (1..).zip(&requests).filter(|(_, one)| one.paused);
        assert!(paused.map(|(second, _)| second).eq([5, 6, 7, 8, 11, 12]));
        // The samples and the pauses. The end of 10 seconds can lie between two samples, so there
        // can be one more bucket.
        let sums = |range: std::ops::Range<usize>| {
            let buckets = requests[range].iter().flat_map(|one| &one.buckets);
            buckets.fold((0, 0), |(n, ms), one| (n + one.n, ms + one.paused_ms))
        };
        assert_eq!([sums(0..5), sums(5..8)], [(4, 0), (0, 0)]);
        assert_eq!([sums(8..11), sums(11..12)], [(2, 4_000), (0, 0)]);
        assert_eq!(hub.connections(), 1);
        assert_eq!(
            lines(&files)[1..],
            [
                "hub connected waiting=0",
                "paused",
                "resumed",
                "paused",
                "error Could not read the system clocks.",
            ]
        );
    }

    #[test]
    fn a_file_stops_the_names_of_programs_and_no_pause_has_them() {
        let home = TestHome::new("programs");
        let files = home.files();
        let hub = paired_hub(&files);
        let mut collector = Fake::with_programs(22_000);
        fs::write(&files.no_programs, "").unwrap();
        let result = collector.run(&files, |now_ms| {
            arrive(&hub, now_ms as usize / 1_000 - 1);
            match now_ms {
                // In the second pause somebody creates it.
                7_000 | 16_000 => fs::write(&files.no_programs, "").unwrap(),
                3_000 | 9_000 | 20_000 => fs::remove_file(&files.no_programs).unwrap(),
                _ => {}
            }
            match now_ms {
                11_000 | 15_000 => fs::write(&files.pause, "").unwrap(),
                13_000 | 18_000 => fs::remove_file(&files.pause).unwrap(),
                _ => {}
            }
        });
        assert_eq!(result, Err("Could not read the system clocks."));
        let requests = hub.requests();
        let said = requests.iter().map(|request| {
            let (ingest, _) = Ingest::read(&request.body).unwrap();
            let said = match ingest.live.programs {
                None => "nothing".into(),
                Some(Programs::Measured { .. }) => "a list".into(),
                Some(Programs::Unavailable { reason, .. }) => reason.to_string(),
            };
            let body = str::from_utf8(&request.body).unwrap();
            assert_eq!(body.contains(PROGRAM), said == "a list");
            assert_eq!(ingest.paused, said == "nothing");
            said
        });
        let expected = [
            (2, "switched_off"),
            (1, "no_window"),
            (3, "a list"),
            (2, "switched_off"),
            (1, "no_window"),
            (1, "a list"),
            (2, "nothing"),
            // The pause was short, so the list goes on.
            (2, "a list"),
            (3, "nothing"),
            (2, "switched_off"),
            (1, "no_window"),
            (1, "a list"),
        ];
        let expected = expected.map(|(count, said)| vec![said; count]).concat();
        assert_eq!(said.collect::<Vec<_>>(), expected);
        // While nobody wants a list, the agent looks at no process.
        let seconds = [3, 4, 9, 10, 20, 21];
        assert_eq!(collector.read_ms, seconds.map(|second| second * 1_000));

        // The name was in both lists.
        assert_in_no_file(&home, PROGRAM);
    }

    fn assert_in_no_file(home: &TestHome, name: &str) {
        let (mut folders, mut searched) = (vec![home.0.clone()], Vec::new());
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                let text = String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned();
                assert!(!text.contains(name), "{path:?}");
                searched.push(path);
            }
        }
        let files = home.files();
        assert!(searched.contains(&files.log) && searched.contains(&files.token));
    }

    /// What each request says about the model servers.
    fn said_of_servers(hub: &FakeHub) -> Vec<String> {
        let requests = hub.requests();
        let said = requests.iter().map(|request| {
            let (ingest, _) = Ingest::read(&request.body).unwrap();
            let said = match ingest.live.servers {
                None => "nothing".into(),
                Some(Servers::Unavailable { reason }) => reason.to_string(),
                Some(Servers::Measured { list }) => {
                    let states: Vec<_> = list.iter().map(|server| &server.state).collect();
                    assert_eq!(states, [&ServerState::UP]);
                    "a list".into()
                }
            };
            let body = str::from_utf8(&request.body).unwrap();
            assert_eq!(body.contains(MODEL), said == "a list");
            assert_eq!(ingest.paused, said == "nothing");
            said
        });
        said.collect()
    }

    /// Each word so many times.
    fn times(parts: &[(usize, &str)]) -> Vec<String> {
        let words = parts.iter().map(|(count, word)| vec![*word; *count]);
        words.flatten().map(String::from).collect()
    }

    /// A visit to an Ollama that says everything, and then the question for an LM Studio.
    const WHOLE: &str = "//api/version/api/ps/api/tags/api/v1/models";
    /// Both visits if nobody is there.
    #[cfg(unix)]
    const NOBODY: &str = "//api/v1/models";

    #[test]
    fn an_agent_asks_the_model_servers_from_the_moment_in_which_it_has_a_hub() {
        let home = TestHome::new("first servers");
        let files = home.files();
        let hub = paired_hub(&files);
        let aside = home.0.join("aside");
        fs::rename(&files.token, &aside).unwrap();
        let mut collector = Fake::with_servers(OnPort::Ollama, 25_000);
        let result = collector.run(&files, |now_ms| {
            arrive(&hub, (now_ms as usize / 1_000).saturating_sub(21));
            if now_ms == 21_000 {
                fs::rename(&aside, &files.token).unwrap();
            }
        });
        assert_eq!(result, Err("Could not read the system clocks."));
        // The agent knows only after its first sample that it has a hub. If that said nothing about the servers, the
        // machine would look like one with an old agent.
        assert_eq!(
            said_of_servers(&hub),
            times(&[(2, "not_yet"), (2, "a list")])
        );
        assert_eq!(collector.asked(), [(22, WHOLE.into())]);
    }

    #[test]
    fn a_file_and_a_pause_stop_the_questions_and_the_names_of_models() {
        let home = TestHome::new("servers");
        let files = home.files();
        let hub = paired_hub(&files);
        let mut collector = Fake::with_servers(OnPort::Ollama, 23_000);
        fs::write(&files.no_servers, "").unwrap();
        let result = collector.run(&files, |now_ms| {
            arrive(&hub, now_ms as usize / 1_000 - 1);
            match now_ms {
                // In the second pause somebody creates it.
                6_000 | 17_000 => fs::write(&files.no_servers, "").unwrap(),
                3_000 | 8_000 | 21_000 => fs::remove_file(&files.no_servers).unwrap(),
                11_000 | 16_000 => fs::write(&files.pause, "").unwrap(),
                13_000 | 19_000 => fs::remove_file(&files.pause).unwrap(),
                _ => {}
            }
        });
        assert_eq!(result, Err("Could not read the system clocks."));
        let expected = times(&[
            (2, "switched_off"),
            (1, "not_yet"),
            (2, "a list"),
            (2, "switched_off"),
            (1, "not_yet"),
            (2, "a list"),
            (2, "nothing"),
            (1, "not_yet"),
            (2, "a list"),
            (3, "nothing"),
            (2, "switched_off"),
            (1, "not_yet"),
            (1, "a list"),
        ]);
        assert_eq!(said_of_servers(&hub), expected);
        // Each time it begins anew.
        let seconds = [3, 8, 13, 21];
        assert_eq!(
            collector.asked(),
            seconds.map(|second| (second, WHOLE.into()))
        );
        assert_in_no_file(&home, MODEL);
    }

    #[test]
    fn a_model_server_that_hangs_holds_up_no_sample() {
        let home = TestHome::new("hangs");
        let files = home.files();
        let hub = paired_hub(&files);
        let (end, ended) = mpsc::channel::<()>();
        let hangs = OnPort::Hangs(Arc::new(Mutex::new(ended)));
        let mut collector = Fake::with_servers(hangs, 40_000);
        let asked = collector.servers.asked.clone();
        let result = collector.run(&files, |now_ms| {
            arrive(&hub, now_ms as usize / 1_000 - 1);
            if now_ms == 3_000 {
                wait_until(|| !asked.lock().unwrap().is_empty());
            }
        });
        assert_eq!(result, Err("Could not read the system clocks."));
        let requests = hub.requests();
        let samples = requests.iter().map(|one| Ingest::read(&one.body).unwrap());
        assert!(samples.map(|(ingest, _)| ingest.live.seq).eq(1..=39));
        assert_eq!(said_of_servers(&hub), times(&[(39, "not_yet")]));
        let asked: Vec<_> = collector.asked().into_iter().map(|one| one.1).collect();
        assert_eq!(asked, ["/"]);
        drop(end);
    }

    /// The other tests here invent the waits and the files, and only the CI lets a real agent ask.
    #[test]
    fn the_real_system_waits_reads_the_added_ports_and_looks_for_lm_studio() {
        use asking::System;
        let home = TestHome::new("real system");
        let files = home.files();
        create_folder(&files.data).unwrap();
        let system = asking::Native {
            clock: Fake::default(),
            ports: files.ports.clone(),
            home: Some(home.0.clone()),
        };
        assert_eq!(system.added().unwrap(), None);
        fs::write(&files.ports, "8080\n").unwrap();
        assert_eq!(system.added().unwrap(), Some(vec![8080]));
        assert_eq!(system.usual(), [11434]);
        fs::create_dir(home.0.join(".lmstudio")).unwrap();
        assert_eq!(system.usual(), [11434, 1234]);
        let start = Instant::now();
        system.wait(Duration::from_millis(100));
        assert!(start.elapsed() >= Duration::from_millis(50));
    }

    /// The target of the link can be on a disk that is away.
    #[cfg(unix)]
    #[test]
    fn a_link_to_a_missing_file_stops_the_names_too() {
        let home = TestHome::new("link");
        let files = home.files();
        let hub = paired_hub(&files);
        let switches = [&files.no_programs, &files.no_servers];
        for switch in switches {
            std::os::unix::fs::symlink(home.0.join("missing"), switch).unwrap();
        }
        let mut collector = Fake::with_programs(6_000);
        let result = collector.run(&files, |now_ms| {
            arrive(&hub, now_ms as usize / 1_000 - 1);
            if now_ms == 4_000 {
                for switch in switches {
                    fs::remove_file(switch).unwrap();
                }
            }
        });
        assert_eq!(result, Err("Could not read the system clocks."));
        assert_eq!(collector.read_ms, [4_000, 5_000]);
        assert_eq!(collector.asked(), [(4, NOBODY.into())]);
    }

    /// The agent sends names and asks for them only if the file is surely not there. For root this test fails, because
    /// root can read every folder.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_read_stops_the_names_too() {
        use std::os::unix::fs::PermissionsExt;
        let home = TestHome::new("closed");
        let files = home.files();
        let hub = paired_hub(&files);
        let mut collector = Fake::with_programs(12_000);
        let rights = |mode| {
            let rights = fs::Permissions::from_mode(mode);
            fs::set_permissions(&files.data, rights).unwrap();
        };
        let result = collector.run(&files, |now_ms| {
            // Without the token nobody can send.
            arrive(&hub, (now_ms as usize / 1_000 - 1).min(2));
            match now_ms {
                3_000 => rights(0o000),
                10_000 => rights(0o700),
                _ => {}
            }
        });
        assert_eq!(result, Err("Could not read the system clocks."));
        let seconds = [0, 1, 10, 11];
        assert_eq!(collector.read_ms, seconds.map(|second| second * 1_000));
        assert_eq!(
            collector.asked(),
            [2, 10].map(|second| (second, NOBODY.into()))
        );
    }

    #[test]
    fn without_the_sender_the_agent_ends() {
        ends_without_the_sender("no sender", "started");
    }

    /// Otherwise a machine would look offline until the end of the pause.
    #[test]
    fn without_the_sender_the_agent_ends_in_a_pause_too() {
        ends_without_the_sender("no sender in a pause", "paused");
    }

    /// `last` is the last line of the log before that.
    fn ends_without_the_sender(test: &str, last: &str) {
        let home = TestHome::new(test);
        let files = home.files();
        create_folder(&files.data).unwrap();
        if last == "paused" {
            fs::write(&files.pause, "").unwrap();
        }
        let log = Log::new(&files.log);
        // This ends the thread like a panic, but another test watches the messages of panics.
        let system = || -> sender::Native<Fake> { std::panic::resume_unwind(Box::new(())) };
        let sending = Sending::start(files.token.clone(), log.clone(), system);
        let asking = Asking::start(FakeServers::default);
        let mut collector = Fake {
            end_ms: 1_000_000,
            ..Fake::default()
        };
        let (start, now_ms) = (Instant::now(), collector.now_ms.clone());
        let now = || start + Duration::from_millis(now_ms.load(SeqCst));
        let wait = |time: Duration| {
            assert!(start.elapsed() < Duration::from_secs(20), "it never ended");
            thread::sleep(Duration::from_millis(1));
            now_ms.fetch_add(time.as_millis() as u64, SeqCst);
        };
        let result = sample(&files, &log, &mut collector, sending, asking, now, wait);
        let problem = "The part that sends to the hub has stopped.";
        assert_eq!(result, Err(problem));
        let mut lines = lines(&files);
        // On a slow computer this takes more than a minute of the invented clock.
        lines.retain(|line| !line.starts_with("timing"));
        let [.., before, end] = &lines[..] else {
            panic!("{lines:?}");
        };
        assert!(before.starts_with(last), "{before}");
        assert_eq!(*end, format!("error {problem}"));
    }
}
