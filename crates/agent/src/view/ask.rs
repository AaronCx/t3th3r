//! Asks the hub on this computer. Its lock says whether it runs, and its file has the address and the token.

use super::past;
use crate::background::client::{Connection, Failure, Reply};
use crate::background::files::Files;
use crate::background::token::Pairing;
use std::fs::{File, TryLockError};
use std::io::{self, ErrorKind};
use std::path::Path;
use std::time::{Duration, Instant};
use t3th3r_proto::api::{Devices, History};

/// The most bytes of one answer. Three machines have about 10,000.
const MOST: usize = 2 * 1024 * 1024;

/// Why there is no answer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Problem {
    /// There has never been one.
    NoHub,
    NotRunning,
    NoAnswer,
    /// The hub is from another build, or it has not written its file. An install helps against both.
    OtherVersion,
}

impl Problem {
    pub fn text(self) -> &'static str {
        match self {
            Self::NoHub => "No hub on this computer",
            Self::NotRunning => "Hub not running",
            Self::NoAnswer => "Hub does not answer",
            Self::OtherVersion => "Install the hub again",
        }
    }
}

/// The hub on this computer, for one question after the other.
pub struct Hub<'a> {
    files: &'a Files,
    connect: Duration,
    /// The time for one question, with the connecting.
    whole: Duration,
    /// The connection of the last question and its token.
    open: Option<(Connection, String)>,
}

impl<'a> Hub<'a> {
    pub fn new(files: &'a Files) -> Self {
        Self {
            files,
            connect: Duration::from_millis(300),
            whole: Duration::from_millis(700),
            open: None,
        }
    }

    pub fn devices(&mut self) -> Result<Devices, Problem> {
        let reply = self.ask("/v1/devices", self.whole)?;
        serde_json::from_slice(&reply.body).map_err(|_| Problem::OtherVersion)
    }

    /// The last 5 minutes of a machine. None if the hub refuses the question, because the machine has too many sources.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn history(&mut self, id: &str, limit: Duration) -> Result<Option<History>, Problem> {
        let letter = |byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' => char::from(byte).to_string(),
            _ => format!("%{byte:02X}"),
        };
        let id: String = id.bytes().map(letter).collect();
        let path = format!("/v1/history?device={id}&{}", past::QUESTION);
        let reply = self.ask(&path, limit)?;
        if reply.status == 400 {
            return Ok(None);
        }
        let history = serde_json::from_slice(&reply.body);
        history.map(Some).map_err(|_| Problem::OtherVersion)
    }

    fn ask(&mut self, path: &str, limit: Duration) -> Result<Reply, Problem> {
        let end = Instant::now() + limit;
        match is_held(&self.files.lock) {
            Ok(Some(true)) => {}
            Ok(Some(false)) => return Err(Problem::NotRunning),
            Ok(None) => return Err(Problem::NoHub),
            Err(_) => return Err(Problem::NoAnswer),
        }
        // The hub ends a connection that was quiet for 30 seconds, and a new hub does not know the old token.
        // A new connection helps against both.
        if let Some((connection, token)) = self.open.take()
            && let Ok(reply) = self.ask_on(connection, token, path, end)
        {
            return Ok(reply);
        }
        let mut result = Err(Failure::NoAnswer);
        for _ in 0..2 {
            let known = Pairing::read(&self.files.viewer).ok().flatten();
            let Pairing { hub, own, token } = known.ok_or(Problem::OtherVersion)?;
            let left = end.saturating_duration_since(Instant::now());
            let connection =
                Connection::open_within(hub, |address| address == own, self.connect.min(left));
            result = connection.and_then(|open| self.ask_on(open, token, path, end));
            // The hub can have started again since the look into the file.
            if !matches!(result, Err(Failure::Unauthorized)) {
                break;
            }
        }
        result.map_err(|failure| match failure {
            // A hub writes its file before its first answer, so this file is not from the one that runs.
            Failure::Unauthorized => Problem::OtherVersion,
            _ => Problem::NoAnswer,
        })
    }

    /// Keeps the connection after a good answer.
    fn ask_on(
        &mut self,
        mut connection: Connection,
        token: String,
        path: &str,
        end: Instant,
    ) -> Result<Reply, Failure> {
        let left = end.saturating_duration_since(Instant::now());
        let reply = connection.get(path, &token, MOST, left)?;
        match reply.status {
            // The connection is still good after a question that the hub refuses.
            200 | 400 => {
                self.open = Some((connection, token));
                Ok(reply)
            }
            401 => Err(Failure::Unauthorized),
            _ => Err(Failure::HubError),
        }
    }
}

/// Whether a hub holds this lock now. None if there is no such file. `is_locked` would not do, because of two of
/// its looks at the same moment one takes the other for a hub.
fn is_held(lock: &Path) -> io::Result<Option<bool>> {
    let lock = match File::open(lock) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        lock => lock?,
    };
    match lock.try_lock_shared() {
        Ok(()) => lock.unlock().map(|()| Some(false)),
        Err(TryLockError::WouldBlock) => Ok(Some(true)),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::background::client::tests::{Answer, FakeHub, answer};
    use crate::background::files::{Replacement, tests::TestHome};
    use crate::background::{HUB, lock};
    use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::{fs, mem, thread};

    /// What the real hub says about four machines.
    const DEVICES: &str = include_str!("../../../hub/tests/fixtures/devices.json");
    /// Enough also for a slow computer.
    const LONG: Duration = Duration::from_secs(20);
    /// Less than the 10 seconds that the agent waits for an answer.
    const SOON: Duration = Duration::from_secs(5);

    fn write_token(files: &Files, hub: SocketAddrV4, digit: &str) {
        let pairing = Pairing {
            hub,
            own: *hub.ip(),
            token: digit.repeat(64),
        };
        let file = Replacement::new(&files.viewer).unwrap();
        pairing.write(file).unwrap();
    }

    fn patient(files: &Files) -> Hub<'_> {
        Hub {
            whole: LONG,
            connect: LONG,
            ..Hub::new(files)
        }
    }

    /// Asks a hub that gives these answers, one after the other. Its lock is held.
    fn ask(test: &str, answers: Vec<Answer>, whole: Duration) -> Result<usize, Problem> {
        let home = TestHome::new(test);
        let files = Files::new(HUB, &home.0);
        let _lock = lock(HUB, &files).unwrap();
        let mut answers = answers.into_iter();
        let hub = FakeHub::start(move |_| answers.next().unwrap());
        write_token(&files, hub.address, "a");
        let mut hub = Hub {
            whole,
            ..patient(&files)
        };
        hub.devices().map(|all| all.devices.len())
    }

    #[test]
    fn the_lock_and_the_file_say_what_is_wrong_before_any_question() {
        let home = TestHome::new("no hub");
        let files = Files::new(HUB, &home.0);
        let ask = || patient(&files).devices().unwrap_err();
        assert_eq!(ask(), Problem::NoHub);
        // An agent uses the same folder.
        fs::create_dir_all(&files.data).unwrap();
        assert_eq!(ask(), Problem::NoHub);
        assert_eq!(fs::read_dir(&files.data).unwrap().count(), 0);

        let held = lock(HUB, &files).unwrap();
        assert_eq!(ask(), Problem::OtherVersion, "an older hub has no file");
        fs::write(&files.viewer, "something else").unwrap();
        assert_eq!(ask(), Problem::OtherVersion);
        // Nobody listens on this port, and nobody else can get it.
        let other = TcpListener::bind("127.0.0.1:0").unwrap();
        let taken = TcpStream::connect(other.local_addr().unwrap()).unwrap();
        let address = taken.local_addr().unwrap().to_string();
        write_token(&files, address.parse().unwrap(), "a");
        assert_eq!(ask(), Problem::NoAnswer);
        // After a crash the file is still there. A tool that another test starts could keep a closed lock for a moment.
        held.unlock().unwrap();
        assert_eq!(ask(), Problem::NotRunning);
    }

    #[test]
    fn a_question_has_the_token_of_the_file_and_keeps_its_connection() {
        let home = TestHome::new("question");
        let files = Files::new(HUB, &home.0);
        let _lock = lock(HUB, &files).unwrap();
        let fake = FakeHub::start(|_| Answer::Bytes(answer(200, DEVICES)));
        write_token(&files, fake.address, "a");
        let mut hub = patient(&files);
        for _ in 0..3 {
            assert_eq!(hub.devices().unwrap().devices.len(), 4);
        }
        assert_eq!(fake.connections(), 1);
        for request in fake.requests() {
            let mut lines = request.head.lines();
            assert_eq!(lines.next(), Some("GET /v1/devices HTTP/1.1"));
            let token = format!("Authorization: Bearer {}", "a".repeat(64));
            assert!(lines.any(|line| line == token));
        }
    }

    #[test]
    fn a_history_comes_over_the_same_connection_or_is_refused() {
        const HISTORY: &str = include_str!("../../../hub/tests/fixtures/history.json");
        let home = TestHome::new("history");
        let files = Files::new(HUB, &home.0);
        let _lock = lock(HUB, &files).unwrap();
        let fake = FakeHub::start(|request| {
            let has = |text: &str| request.head.contains(text);
            Answer::Bytes(match () {
                () if has("/v1/devices ") => answer(200, DEVICES),
                () if has("device=good&") => answer(200, HISTORY),
                () if has("device=many&") => answer(400, "{}"),
                () if has("device=broken&") => answer(200, "{\"device\":1}"),
                () if has("device=old&") => answer(401, "{}"),
                () => answer(404, "{}"),
            })
        });
        write_token(&files, fake.address, "a");
        let mut hub = patient(&files);
        assert!(hub.devices().is_ok());
        let history = hub.history("good", LONG).unwrap().unwrap();
        assert_eq!(history.series.len(), 2);
        assert_eq!(hub.history("many", LONG), Ok(None));
        assert_eq!(hub.history("broken", LONG), Err(Problem::OtherVersion));
        assert!(hub.devices().is_ok());
        assert_eq!(fake.connections(), 1);
        // Each of these needs a new connection, and the next question gets its answer.
        assert_eq!(hub.history("gone", LONG), Err(Problem::NoAnswer));
        assert_eq!(hub.history("old", LONG), Err(Problem::OtherVersion));
        assert_eq!(hub.history("a b\r\nX: é", LONG), Err(Problem::NoAnswer));
        assert!(hub.devices().is_ok());
        let requests = fake.requests();
        let lines = requests.iter().map(|one| one.head.lines().next().unwrap());
        let lines: Vec<_> = lines.collect();
        assert_eq!(
            lines[1],
            format!("GET /v1/history?device=good&{} HTTP/1.1", past::QUESTION)
        );
        assert!(
            lines[lines.len() - 2]
                .starts_with("GET /v1/history?device=a%20b%0D%0AX%3A%20%C3%A9&metric=")
        );
    }

    #[test]
    fn a_history_that_hangs_ends_with_its_time_and_holds_up_no_number() {
        let home = TestHome::new("history hangs");
        let files = Files::new(HUB, &home.0);
        let _lock = lock(HUB, &files).unwrap();
        let fake = FakeHub::start(|request| match request.head.contains("/v1/devices ") {
            true => Answer::Bytes(answer(200, DEVICES)),
            false => Answer::Silence,
        });
        write_token(&files, fake.address, "a");
        let mut hub = patient(&files);
        for _ in 0..2 {
            assert!(hub.devices().is_ok());
            let start = Instant::now();
            let short = Duration::from_millis(200);
            assert_eq!(hub.history("one", short), Err(Problem::NoAnswer));
            assert!(start.elapsed() < SOON);
        }
        assert!(hub.devices().is_ok());
    }

    #[test]
    fn a_connection_that_the_hub_has_closed_costs_nothing() {
        let home = TestHome::new("closed");
        let files = Files::new(HUB, &home.0);
        let _lock = lock(HUB, &files).unwrap();
        // The hub does this after 30 quiet seconds.
        let fake = FakeHub::start(|_| Answer::Last(answer(200, DEVICES)));
        write_token(&files, fake.address, "a");
        let mut hub = patient(&files);
        for questions in 1..=3 {
            assert!(hub.devices().is_ok());
            assert_eq!(fake.connections(), questions);
        }
    }

    #[test]
    fn a_new_hub_is_found_through_its_new_file() {
        let home = TestHome::new("new hub");
        let files = Files::new(HUB, &home.0);
        let _lock = lock(HUB, &files).unwrap();
        // It takes only the token `b`.
        let fake = |good: Vec<u8>| {
            FakeHub::start(move |request| {
                let is_new = request.head.contains(&"b".repeat(64));
                Answer::Bytes(if is_new {
                    good.clone()
                } else {
                    answer(401, "{}")
                })
            })
        };
        let (first, second) = (fake(answer(200, DEVICES)), fake(answer(200, DEVICES)));
        // The file is from the hub before, and it stays so.
        write_token(&files, first.address, "a");
        // Another question would not help.
        assert_eq!(
            patient(&files).devices().unwrap_err(),
            Problem::OtherVersion
        );
        assert_eq!(first.requests().len(), 2);

        // The new hub writes its file while somebody asks. It has the same address.
        let new = files.viewer.clone();
        let (address, mut asked) = (first.address, 0);
        let slow = FakeHub::start(move |_| {
            asked += 1;
            if asked == 1 {
                let home = new.parent().unwrap();
                let text = format!("{address}\n127.0.0.1\n{}\n", "b".repeat(64));
                fs::write(home.join("new"), text).unwrap();
                fs::rename(home.join("new"), &new).unwrap();
            }
            Answer::Bytes(answer(401, "{}"))
        });
        write_token(&files, slow.address, "a");
        let mut hub = patient(&files);
        assert!(hub.devices().is_ok());
        // With the next start it has another address too, and the old connection is still open.
        write_token(&files, second.address, "b");
        hub.open.as_mut().unwrap().1 = "a".repeat(64);
        assert!(hub.devices().is_ok());
        assert_eq!(second.requests().len(), 1);
    }

    #[test]
    fn a_hub_that_hangs_or_gives_no_good_answer_is_a_problem() {
        let part = |text: &str| Answer::Bytes(text.into());
        let short = Duration::from_millis(200);
        let half = "HTTP/1.1 200 X\r\ncontent-length: 9000\r\n\r\n{\"now_ms\":1";
        for (name, reply) in [
            ("silent", Answer::Silence),
            ("half a head", part("HTTP/1.1 200 X\r\ncontent-le")),
            ("half a body", part(half)),
        ] {
            let start = Instant::now();
            assert_eq!(
                ask(name, vec![reply], short),
                Err(Problem::NoAnswer),
                "{name}"
            );
            assert!(start.elapsed() < SOON, "{name}");
        }
        let large = format!("HTTP/1.1 200 X\r\ncontent-length: {}\r\n\r\n", MOST + 1);
        for (name, reply) in [
            ("closed", Answer::Last(Vec::new())),
            ("cut off", Answer::Last(half.into())),
            ("too large", part(&large)),
            ("503", Answer::Bytes(answer(503, "{}"))),
            ("500", Answer::Bytes(answer(500, "{\"error\":\"fault\"}"))),
            ("no hub", part("SSH-2.0-invented\r\n")),
        ] {
            assert_eq!(
                ask(name, vec![reply], LONG),
                Err(Problem::NoAnswer),
                "{name}"
            );
        }
        // The hub is there, but this program does not understand it.
        for (name, body) in [
            ("broken", "{\"now_ms\":"),
            (
                "other",
                r#"{"now_ms":1,"hub_version":"9.0.0","devices":{}}"#,
            ),
        ] {
            let reply = Answer::Bytes(answer(200, body));
            assert_eq!(
                ask(name, vec![reply], LONG),
                Err(Problem::OtherVersion),
                "{name}"
            );
        }
        let full = DEVICES.to_string() + &" ".repeat(MOST - DEVICES.len());
        let reply = Answer::Bytes(answer(200, &full));
        assert_eq!(ask("full", vec![reply], LONG), Ok(4));
    }

    #[test]
    fn the_program_ends_within_a_second() {
        let home = TestHome::new("limits");
        let files = Files::new(HUB, &home.0);
        let mut hub = Hub::new(&files);
        let ms = Duration::from_millis;
        assert_eq!((hub.connect, hub.whole), (ms(300), ms(700)));
        let _lock = lock(HUB, &files).unwrap();
        let silent = FakeHub::start(|_| Answer::Silence);
        write_token(&files, silent.address, "a");
        let start = Instant::now();
        assert_eq!(hub.devices().unwrap_err(), Problem::NoAnswer);
        assert!(start.elapsed() < SOON);

        // A second question gets only the time that is left.
        let (late, whole) = (Duration::from_secs(2), Duration::from_secs(4));
        let mut is_first = true;
        let silent = FakeHub::start(move |_| {
            if !mem::take(&mut is_first) {
                return Answer::Silence;
            }
            thread::sleep(late);
            Answer::Bytes(answer(401, "{}"))
        });
        write_token(&files, silent.address, "a");
        hub = Hub {
            whole,
            ..patient(&files)
        };
        let start = Instant::now();
        assert_eq!(hub.devices().unwrap_err(), Problem::NoAnswer);
        assert!(start.elapsed() < late + whole);
        assert_eq!(silent.requests().len(), 2);
    }

    /// The hub can listen on an address that this computer loses. Then somebody else can have it.
    #[test]
    fn a_hub_on_another_computer_does_not_get_the_token() {
        let home = TestHome::new("other computer");
        let files = Files::new(HUB, &home.0);
        let _lock = lock(HUB, &files).unwrap();
        let other = FakeHub::start(|_| Answer::Bytes(answer(200, DEVICES)));
        let pairing = Pairing {
            hub: other.address,
            own: Ipv4Addr::new(127, 0, 0, 2),
            token: "a".repeat(64),
        };
        let file = Replacement::new(&files.viewer).unwrap();
        pairing.write(file).unwrap();
        assert_eq!(patient(&files).devices().unwrap_err(), Problem::NoAnswer);
        assert_eq!(other.requests().len(), 0);
    }

    #[test]
    fn many_looks_do_not_stop_a_hub_and_take_nobody_for_one() {
        let home = TestHome::new("looks");
        let files = Files::new(HUB, &home.0);
        assert_eq!(is_held(&files.lock).unwrap(), None);
        lock(HUB, &files).unwrap().unlock().unwrap();
        let look = || is_held(&files.lock).unwrap().unwrap();
        // Two programs look at the same moments, and there is no hub.
        let (together, wrong) = (Barrier::new(2), AtomicUsize::new(0));
        thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    for _ in 0..1_000 {
                        together.wait();
                        wrong.fetch_add(look().into(), SeqCst);
                    }
                });
            }
        });
        assert_eq!(wrong.into_inner(), 0);
        // A hub starts again and again, and it always gets its lock.
        thread::scope(|scope| {
            let hub = scope.spawn(|| {
                for _ in 0..200 {
                    let held = lock(HUB, &files).unwrap();
                    assert!(look());
                    held.unlock().unwrap();
                }
            });
            for _ in 0..2_000 {
                look();
            }
            hub.join().unwrap();
        });
        assert!(!look());
    }
}
