use super::*;
use crate::visit::fake::{Answer, FakeServer, answer};
use Acts::*;
use std::cell::RefCell;
use std::panic;
use std::sync::mpsc;
use std::time::Instant;
use t3th3r_adapters::http::Local;
use t3th3r_proto::v2::{Server, ServerKind, ServerState};

/// The usual port of Ollama, and the one of LM Studio.
const USUAL: u16 = 11434;
const STUDIO: u16 = 1234;
const ADDED: u16 = 8080;
const HOUR: u64 = 3_600;
/// The wall clock of the invented computer is so much ahead of its boot clock.
const UNIX_MS: u64 = 1_800_000_000_000;
/// Enough also for a slow computer.
const LONG: Duration = Duration::from_secs(60);

const VERSION: &str = "/api/version";
const PS: &str = "/api/ps";
const TAGS: &str = "/api/tags";
/// The only path of LM Studio.
const LIST: &str = "/api/v1/models";
/// Version 0.40 does not say this size reliably, and 0.41 does.
const ONE: &str = r#"{"models":[
    {"name":"a","size":6549825126,"context_length":40960,"details":{"format":"gguf"}}
]}"#;
const STORED: &str = r#"{"models":[{"name":"a"},{"name":"b"}]}"#;
const LOADED: &str = r#"{"models":[
    {"key":"b","loaded_instances":[{"id":"b","config":{"context_length":4096}}]},
    {"key":"c","loaded_instances":[]}
]}"#;

/// What is on a port.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Acts {
    /// An Ollama that answers at once.
    Good,
    /// The same one on a very busy computer.
    Slow,
    /// The same one after an update.
    Updated,
    /// Its list does not come, because a model loads.
    Loads,
    /// Its list breaks off.
    Breaks,
    /// It has a list that nobody can read.
    Changed,
    /// Its models on the disk do not come.
    Counts,
    /// It has an error for each question.
    Fails,
    /// It takes a connection and says nothing.
    Hangs,
    /// An LM Studio that answers at once.
    Studio,
    /// The same one after somebody switched its key on.
    Locked,
    Stranger,
    Closed,
    /// Something swallows the connections.
    SlowlyClosed,
}

impl Acts {
    /// The answer, and how long it takes.
    fn answer(self, path: &str) -> (u64, Result<(u16, &'static str), Failure>) {
        match (self, path) {
            (Hangs, _) | (Loads, PS) | (Counts, TAGS) => (2_000, Err(Failure::Timeout)),
            (Slow, _) => (1_900, Good.answer(path).1),
            (Breaks, PS) => (10, Err(Failure::NoAnswer)),
            (Closed, _) => (1, Err(Failure::NoConnection)),
            (SlowlyClosed, _) => (600, Err(Failure::NoConnection)),
            (Fails, _) => (10, Ok((500, ""))),
            (Stranger, _) => (10, Ok((404, ""))),
            (Changed, PS) => (10, Ok((200, "{}"))),
            (Studio, LIST) => (10, Ok((200, LOADED))),
            (Studio, _) => (
                10,
                Ok((200, r#"{"error":"Unexpected endpoint or method."}"#)),
            ),
            (Locked, _) => (10, Ok((401, r#"{"error":{"code":"invalid_api_key"}}"#))),
            (_, "/") => (10, Ok((200, "Ollama is running"))),
            (Updated, VERSION) => (10, Ok((200, r#"{"version":"0.41.0"}"#))),
            (_, VERSION) => (10, Ok((200, r#"{"version":"0.40.26"}"#))),
            (_, PS) => (10, Ok((200, ONE))),
            (_, TAGS) => (10, Ok((200, STORED))),
            (_, LIST) => (10, Ok((404, "404 page not found"))),
            _ => panic!("nobody may ask for {path}"),
        }
    }
}

type At<T> = Box<dyn Fn(u64) -> T>;

/// An invented computer. Only its questions and its waits move the clock. Each full second that passes has a sample,
/// also in the middle of a question. So a test sees what a hub gets each second. The functions get that second.
struct World {
    board: Arc<Board>,
    now_ms: Cell<u64>,
    /// Nobody is on any other port.
    ports: Vec<(u16, At<Acts>)>,
    /// What the file says. Without it, it has all ports but the usual ones.
    file: Option<At<io::Result<Option<Vec<u16>>>>>,
    /// Whether LM Studio is installed for this account.
    installed: At<bool>,
    /// None in a pause.
    may: At<Option<Result<(), Reason>>>,
    /// The first second in which the computer sleeps, and the one in which it wakes up.
    asleep: (u64, u64),
    /// A port with a real server.
    real: Option<u16>,
    /// The second of each sample, and what it says. None in a pause.
    samples: RefCell<Vec<(u64, Option<Servers>)>>,
    /// When each question began, with its port and path.
    asked: RefCell<Vec<(u64, u16, String)>>,
    read_ms: RefCell<Vec<u64>>,
    /// When somebody looked for LM Studio.
    looked_ms: RefCell<Vec<u64>>,
}

impl World {
    /// With this on the usual port of Ollama.
    fn new(usual: impl Fn(u64) -> Acts + 'static) -> Self {
        Self {
            board: Arc::default(),
            now_ms: Cell::default(),
            ports: Vec::new(),
            file: None,
            installed: Box::new(|_| true),
            may: Box::new(|_| Some(Ok(()))),
            asleep: (0, 0),
            real: None,
            samples: RefCell::default(),
            asked: RefCell::default(),
            read_ms: RefCell::default(),
            looked_ms: RefCell::default(),
        }
        .with(USUAL, usual)
    }

    /// With this on the usual port of LM Studio, or on one that somebody added.
    fn with(mut self, port: u16, acts: impl Fn(u64) -> Acts + 'static) -> Self {
        self.ports.push((port, Box::new(acts)));
        self
    }

    fn file(mut self, file: impl Fn(u64) -> io::Result<Option<Vec<u16>>> + 'static) -> Self {
        self.file = Some(Box::new(file));
        self
    }

    fn installed(mut self, installed: impl Fn(u64) -> bool + 'static) -> Self {
        self.installed = Box::new(installed);
        self
    }

    fn may(mut self, may: impl Fn(u64) -> Option<Result<(), Reason>> + 'static) -> Self {
        self.may = Box::new(may);
        self
    }

    fn asleep(mut self, from: u64, to: u64) -> Self {
        self.asleep = (from, to);
        self
    }

    fn second(&self) -> u64 {
        self.now_ms.get() / 1_000
    }

    /// Lets so much time pass.
    fn go(&self, ms: u64) {
        let mut end = self.now_ms.get() + ms;
        loop {
            let second = self.second() + 1;
            if second * 1_000 > end {
                break;
            }
            let (from, to) = self.asleep;
            if (from..to).contains(&second) {
                // Nobody runs, but the boot clock goes on.
                end += (to - from) * 1_000;
                self.now_ms.set(to * 1_000 - 1);
                continue;
            }
            let boot_ms = second * 1_000;
            self.now_ms.set(boot_ms);
            let may = (self.may)(second);
            let said = may.map(|may| self.board.sample(false, UNIX_MS + boot_ms, boot_ms, may));
            if said.is_none() {
                self.board.pause();
            }
            self.samples.borrow_mut().push((second, said));
        }
        self.now_ms.set(end);
    }

    fn start(self) -> Run {
        let world = Rc::new(self);
        let asker = Asker::new(world.clone(), world.board.clone());
        Run { world, asker }
    }

    fn run(self, end: u64) -> Run {
        let mut run = self.start();
        run.until(end);
        run
    }
}

impl visit::System for Rc<World> {
    fn boot_ms(&self) -> u64 {
        self.now_ms.get()
    }

    fn open(&self, port: u16, allowed: &'static [Allowed]) -> Box<dyn Http> {
        if self.real == Some(port) {
            return Box::new(Local::new(port, allowed));
        }
        let world = self.clone();
        Box::new(Wire { world, port })
    }
}

impl System for Rc<World> {
    fn wait(&self, time: Duration) {
        self.go(time.as_millis() as u64);
    }

    fn added(&self) -> io::Result<Option<Vec<u16>>> {
        self.read_ms.borrow_mut().push(self.now_ms.get());
        match &self.file {
            Some(file) => file(self.second()),
            None => {
                let ports = self.ports.iter().map(|(port, _)| *port);
                let added = ports.filter(|port| ![USUAL, STUDIO].contains(port));
                Ok(Some(added.collect()))
            }
        }
    }

    fn usual(&self) -> Vec<u16> {
        self.looked_ms.borrow_mut().push(self.now_ms.get());
        let usual = [USUAL, STUDIO].into_iter();
        let usual = usual.filter(|port| *port == USUAL || (self.installed)(self.second()));
        usual.collect()
    }
}

struct Wire {
    world: Rc<World>,
    port: u16,
}

impl Http for Wire {
    fn get(&mut self, path: &str) -> Result<Reply, Failure> {
        let Self { world, port } = self;
        let question = (world.now_ms.get(), *port, path.into());
        world.asked.borrow_mut().push(question);
        let acts = world.ports.iter().find(|(number, _)| number == port);
        let acts = acts.map_or(Closed, |(_, acts)| acts(world.second()));
        let (ms, answer) = acts.answer(path);
        world.go(ms);
        answer.map(|(status, body)| Reply {
            status,
            body: body.into(),
        })
    }
}

struct Run {
    world: Rc<World>,
    asker: Asker<Rc<World>>,
}

impl Run {
    /// Up to this second, as the thread would do it. Then looks at the rules that always count.
    fn until(&mut self, end: u64) {
        while self.world.second() < end {
            self.world.go(1_000 - self.world.now_ms.get() % 1_000);
            // With enough slow servers there is always one that is due.
            while self.asker.step() && self.world.second() < end {}
        }
        let asked = self.world.asked.borrow();
        let is_apart = |pair: &[(u64, u16, String)]| pair[1].0 - pair[0].0 >= 500;
        assert!(asked.windows(2).all(is_apart), "two questions too close");
        let read_ms = self.world.read_ms.borrow();
        assert!(read_ms.windows(2).all(|pair| pair[1] - pair[0] >= 500));
        assert_eq!(*self.world.looked_ms.borrow(), *read_ms);
        for (second, said) in &*self.world.samples.borrow() {
            let Some(Servers::Measured { list }) = said else {
                continue;
            };
            for server in list {
                let taken_ms = UNIX_MS + second * 1_000;
                let age_ms = server.observed_at_unix_ms.map(|then| taken_ms - then);
                assert!(server.models.is_empty() || age_ms.unwrap() <= 120_000);
                assert!(server.state != ServerState::UP || age_ms.unwrap() <= 30_000);
            }
        }
    }

    /// What the samples say, each time that it changes, with the second. With a port only what they say about it.
    fn story_of(&self, only: Option<u16>) -> Vec<(u64, String)> {
        let mut story: Vec<(u64, String)> = Vec::new();
        for (second, said) in &*self.world.samples.borrow() {
            let text = match said {
                None => "paused".into(),
                Some(Servers::Unavailable { reason }) => reason.to_string(),
                Some(Servers::Measured { list }) => {
                    let list = list.iter();
                    let list = list.filter(|server| only.is_none_or(|port| server.port == port));
                    let list: Vec<_> = list.map(tell).collect();
                    match &list[..] {
                        [] => "none".into(),
                        list => list.join(", "),
                    }
                }
            };
            if story.last().is_none_or(|(_, last)| *last != text) {
                story.push((*second, text));
            }
        }
        story
    }

    #[track_caller]
    fn assert_story(&self, expected: &[(u64, &str)]) {
        let expected = expected
            .iter()
            .map(|(second, text)| (*second, text.to_string()));
        assert_eq!(self.story_of(None), expected.collect::<Vec<_>>());
    }

    /// The seconds in which somebody asked this port for this path.
    fn asked(&self, port: u16, path: &str) -> Vec<u64> {
        let asked = self.world.asked.borrow();
        let asked = asked.iter().filter(|one| one.1 == port && one.2 == path);
        asked.map(|(ms, ..)| ms / 1_000).collect()
    }

    /// The only server in the sample of this second.
    fn server(&self, second: u64) -> Server {
        let samples = self.world.samples.borrow();
        let (_, said) = samples.iter().find(|(at, _)| *at == second).unwrap();
        match said {
            Some(Servers::Measured { list }) if list.len() == 1 => list[0].clone(),
            said => panic!("{said:?}"),
        }
    }
}

/// Such as "+8080 up [a] 2": somebody added the port, `a` is loaded, and two models are on the disk.
fn tell(server: &Server) -> String {
    let added = if server.is_added { "+" } else { "" };
    let kind = match &server.kind {
        kind if *kind == ServerKind::OLLAMA => String::new(),
        kind => format!(" {kind}"),
    };
    let names: Vec<_> = server.models.iter().map(|model| &*model.name).collect();
    let on_disk = server.on_disk.map_or("-".into(), |count| count.to_string());
    let (port, state, names) = (server.port, &server.state, names.join(" "));
    format!("{added}{port}{kind} {state} [{names}] {on_disk}")
}

/// Whatever a port does, it does it for good.
fn always(acts: Acts) -> impl Fn(u64) -> Acts {
    move |_| acts
}

/// Each of these up to its second, and then the last one.
fn first<const N: usize>(parts: [(Acts, u64); N], last: Acts) -> impl Fn(u64) -> Acts {
    move |second| {
        let part = parts.iter().find(|(_, end)| second < *end);
        part.map_or(last, |(acts, _)| *acts)
    }
}

/// For a test with the real thread. Waits until it has done everything that there was to do.
pub fn rest(asking: &Asking) -> impl Fn() + use<> {
    let board = asking.board.clone();
    move || {
        // It takes news only when it is done with the last ones. The first time that can be older ones.
        for _ in 0..2 {
            board.state.lock().unwrap().has_news = true;
            board.news.notify_one();
            let start = Instant::now();
            while board.state.lock().unwrap().has_news {
                assert!(start.elapsed() < LONG, "the thread hangs");
                thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

#[test]
fn a_failure_is_asked_again_soon_and_then_each_minute() {
    use Outcome::*;
    let failures = [1, 2, 3, 9];
    for (outcome, known, unknown) in [
        (Listed, [10; 4], [10; 4]),
        (Loading, [10; 4], [10; 4]),
        (Nobody, [10, 30, 60, 60], [60; 4]),
        (NoAnswer, [10, 30, 60, 60], [10, 30, 60, 60]),
        (BadAnswer, [10, 30, 60, 60], [10, 30, 60, 60]),
        (Outcome::Stranger, [600; 4], [600; 4]),
    ] {
        let rests = |is_known| failures.map(|count| rest_ms(outcome, is_known, count) / 1_000);
        assert_eq!((rests(true), rests(false)), (known, unknown), "{outcome:?}");
    }
    assert_eq!(rest_ms(Listed, true, 0), 10_000);
}

/// Otherwise an agent that has run for weeks would show each short break for a whole minute.
#[test]
fn only_failures_in_a_row_make_the_rest_longer() {
    let breaks = [
        (Good, 100),
        (Closed, 105),
        (Good, 200),
        (Closed, 205),
        (Good, 300),
        (Closed, 305),
    ];
    World::new(first(breaks, Good)).run(HOUR).assert_story(&[
        (1, "not_yet"),
        (3, "11434 up [a] 2"),
        (102, "11434 no_answer [a] 2"),
        (113, "11434 up [a] 2"),
        (202, "11434 no_answer [a] 2"),
        (213, "11434 up [a] 2"),
        (302, "11434 no_answer [a] 2"),
        (313, "11434 up [a] 2"),
    ]);
}

/// An added port has the same timetable as a usual one, also if nobody ever answers there.
#[test]
fn a_whole_day_has_so_many_questions() {
    const ALL: [&str; 5] = ["/", VERSION, PS, TAGS, LIST];
    let assert_counts = |acts, port, added: Vec<u16>, counts: [usize; 5]| {
        let world = match port {
            USUAL => World::new(always(acts)),
            port => World::new(always(Closed)).with(port, always(acts)),
        };
        let world = world.file(move |_| Ok(Some(added.clone())));
        let run = world.run(24 * HOUR);
        let asked = ALL.map(|path| run.asked(port, path).len());
        assert_eq!(asked, counts, "{acts:?} on {port}");
    };
    // On a usual port only its own kind is asked.
    for (acts, port, counts) in [
        (Good, USUAL, [288, 288, 8_640, 288, 0]),
        (Studio, STUDIO, [0, 0, 0, 0, 9_216]),
        (Closed, USUAL, [1_440, 0, 0, 0, 0]),
        (Closed, STUDIO, [0, 0, 0, 0, 1_440]),
        // After 1, 11, 41 and 101 seconds, and then once a minute.
        (Hangs, USUAL, [1_442, 0, 0, 0, 0]),
        (Hangs, STUDIO, [0, 0, 0, 0, 1_442]),
        (Fails, USUAL, [1_442, 0, 0, 0, 0]),
        (Fails, STUDIO, [0, 0, 0, 0, 1_442]),
        (Acts::Stranger, USUAL, [144, 0, 0, 0, 0]),
        (Acts::Stranger, STUDIO, [0, 0, 0, 0, 144]),
        // There each of them is another program too.
        (Studio, USUAL, [144, 0, 0, 0, 0]),
        (Good, STUDIO, [0, 0, 0, 0, 144]),
    ] {
        assert_counts(acts, port, Vec::new(), counts);
    }
    // On an added one every kind, but a server that is known only its own questions.
    for (acts, port, counts) in [
        (Good, ADDED, [288, 288, 8_640, 288, 0]),
        (Good, STUDIO, [288, 288, 8_640, 288, 1]),
        (Studio, ADDED, [1, 0, 0, 0, 9_216]),
        (Studio, USUAL, [1, 0, 0, 0, 9_216]),
        (Closed, ADDED, [1_440, 0, 0, 0, 0]),
        (Hangs, ADDED, [1_442, 0, 0, 0, 0]),
        (Fails, ADDED, [1_442, 0, 0, 0, 0]),
        (Acts::Stranger, ADDED, [144, 0, 0, 0, 144]),
        (Acts::Stranger, USUAL, [144, 0, 0, 0, 144]),
        (Acts::Stranger, STUDIO, [144, 0, 0, 0, 144]),
    ] {
        assert_counts(acts, port, vec![port], counts);
    }
}

#[test]
fn an_ollama_and_an_lm_studio_have_their_own_lists_and_times() {
    const OLLAMA: &str = "11434 up [a] 2";
    const LM_STUDIO: &str = "1234 lm_studio up [b] 2";
    let both = |ollama: [(Acts, u64); 1], studio: [(Acts, u64); 1], last: [Acts; 2]| {
        let world = World::new(first(ollama, last[0]));
        world.with(STUDIO, first(studio, last[1])).run(HOUR)
    };
    // No list comes later than it should, whatever the other one does.
    let assert_lists = |run: &Run, port, path, most| {
        let lists = run.asked(port, path);
        let mut pairs = lists.windows(2);
        assert!(lists.len() >= 300, "{}", lists.len());
        assert!(pairs.all(|pair| pair[1] - pair[0] <= most), "{lists:?}");
    };
    let run = both([(Good, 0)], [(Studio, 0)], [Good, Studio]);
    let all = format!("{OLLAMA}, {LM_STUDIO}");
    run.assert_story(&[(1, "not_yet"), (3, OLLAMA), (5, &all)]);
    // Every five minutes the recognition comes before the list.
    assert_lists(&run, USUAL, PS, 11);
    assert_lists(&run, STUDIO, LIST, 11);

    let story = |run: &Run, port| run.story_of(Some(port)).last().unwrap().clone();
    let run = both([(Good, 100)], [(Studio, 0)], [Hangs, Studio]);
    assert_eq!(story(&run, STUDIO), (5, LM_STUDIO.into()));
    assert_lists(&run, STUDIO, LIST, 14);
    let run = both([(Good, 0)], [(Studio, 100)], [Good, Hangs]);
    assert_eq!(story(&run, USUAL), (3, OLLAMA.into()));
    assert_lists(&run, USUAL, PS, 14);
}

/// Each question without the key writes an error into its log.
#[test]
fn an_lm_studio_with_a_new_key_leaves_the_list_and_has_its_peace() {
    let acts = first([(Studio, 100)], Locked);
    let run = World::new(always(Closed)).with(STUDIO, acts).run(HOUR);
    run.assert_story(&[
        (1, "not_yet"),
        (3, "1234 lm_studio up [b] 2"),
        (102, "1234 lm_studio bad_answer [b] 2"),
        (142, "none"),
    ]);
    let asked = run.asked(STUDIO, LIST).into_iter();
    let asked: Vec<_> = asked.filter(|second| *second >= 100).collect();
    assert_eq!(asked, [101, 111, 141, 741, 1_341, 1_941, 2_541, 3_141]);
    assert_eq!(run.asked(STUDIO, "/"), [0; 0]);

    // One that somebody closes leaves the list after the same time as an Ollama.
    let acts = first([(Studio, 100)], Closed);
    let run = World::new(always(Closed)).with(STUDIO, acts).run(HOUR);
    run.assert_story(&[
        (1, "not_yet"),
        (3, "1234 lm_studio up [b] 2"),
        (102, "1234 lm_studio no_answer [b] 2"),
        (212, "1234 lm_studio no_answer [] 2"),
        (742, "none"),
    ]);
}

/// The list of ports from 1,000 seconds on, and then without this one again.
fn added_for_a_while(port: u16) -> impl Fn(u64) -> io::Result<Option<Vec<u16>>> {
    move |second| match second {
        1_000..2_000 => Ok(Some(vec![port])),
        _ => Ok(Some(Vec::new())),
    }
}

#[test]
fn a_server_on_the_usual_port_of_another_kind_counts_as_soon_as_somebody_adds_that_port() {
    for (port, acts, path, others, text, found) in [
        (
            STUDIO,
            Good,
            LIST,
            &["/", VERSION, PS, TAGS][..],
            "+1234 up [a] 2",
            1_003,
        ),
        (
            USUAL,
            Studio,
            "/",
            &[LIST],
            "+11434 lm_studio up [b] 2",
            1_002,
        ),
    ] {
        let run = World::new(move |_| if port == USUAL { acts } else { Closed });
        let run = run.with(STUDIO, move |_| if port == STUDIO { acts } else { Closed });
        let run = run.file(added_for_a_while(port)).run(HOUR);
        run.assert_story(&[(1, "not_yet"), (2, "none"), (found, text), (2_001, "none")]);
        // The question of the kind that is at home there comes every 10 minutes, and once after the command.
        assert_eq!(run.asked(port, path), [1, 601, 1_000, 2_000, 2_600, 3_200]);
        for other in others {
            let asked = run.asked(port, other);
            assert!(asked.len() > 1, "{other}");
            assert!(asked.iter().all(|second| (1_000..2_000).contains(second)));
        }
    }
}

#[test]
fn whoever_adds_a_port_hears_at_once_of_the_server_that_took_the_place_of_another_one() {
    let acts = first([(Studio, 990)], Good);
    let run = World::new(always(Closed)).with(STUDIO, acts);
    let run = run.file(|second| Ok((second >= 1_005).then(|| vec![STUDIO])));
    run.run(HOUR).assert_story(&[
        (1, "not_yet"),
        (3, "1234 lm_studio up [b] 2"),
        (992, "1234 lm_studio bad_answer [b] 2"),
        (1_008, "+1234 up [a] 2"),
    ]);
}

#[test]
fn a_server_on_its_own_port_keeps_everything_if_somebody_adds_that_port() {
    for (port, acts, text) in [
        (USUAL, Good, "11434 up [a] 2"),
        (STUDIO, Studio, "1234 lm_studio up [b] 2"),
    ] {
        let world = || {
            let world = World::new(move |_| if port == USUAL { acts } else { Closed });
            world.with(STUDIO, move |_| if port == STUDIO { acts } else { Closed })
        };
        let run = world().file(added_for_a_while(port)).run(HOUR);
        let added = format!("+{text}");
        run.assert_story(&[(1, "not_yet"), (3, text), (1_001, &added), (2_001, text)]);
        let without = world().run(HOUR);
        assert_eq!(*run.world.asked.borrow(), *without.world.asked.borrow());
    }
}

/// All questions to the port of LM Studio, in seconds.
fn to_studio(run: &Run) -> Vec<u64> {
    let asked = run.world.asked.borrow();
    let asked = asked.iter().filter(|one| one.1 == STUDIO);
    asked.map(|one| one.0 / 1_000).collect()
}

/// A mere connection stops a virtual machine of QEMU that waits for gdb there.
#[test]
fn nobody_asks_the_port_of_lm_studio_if_that_is_not_installed() {
    for acts in [Studio, Good, Hangs, Acts::Stranger, Closed] {
        let world = World::new(always(Good)).with(STUDIO, always(acts));
        let run = world.installed(|_| false).run(HOUR);
        run.assert_story(&[(1, "not_yet"), (3, "11434 up [a] 2")]);
        assert_eq!(to_studio(&run), [0; 0], "{acts:?}");
    }
    let run = World::new(always(Closed)).with(STUDIO, always(Studio));
    let run = run.installed(|_| false).run(HOUR);
    run.assert_story(&[(1, "not_yet"), (2, "none")]);
    assert_eq!(to_studio(&run), [0; 0]);
    assert_eq!(run.asked(USUAL, "/").len(), 60);
}

#[test]
fn an_lm_studio_that_somebody_installs_or_removes_counts_at_once() {
    const UP: &str = "1234 lm_studio up [b] 2";
    let run = World::new(always(Closed)).with(STUDIO, always(Studio));
    let run = run.installed(|second| matches!(second, 1_000..2_000 | 3_000..));
    let run = run.run(HOUR);
    run.assert_story(&[
        (1, "not_yet"),
        (2, "none"),
        (1_002, UP),
        // After the second look without it.
        (2_002, "none"),
        (3_002, UP),
    ]);
    let asked = to_studio(&run);
    assert_eq!(asked[0], 1_000);
    assert!(asked.contains(&1_990) && asked.contains(&3_000));
    assert!(asked.iter().all(|second| !(2_000..3_000).contains(second)));
    // Ollama has the questions of before.
    let without = World::new(always(Closed)).run(HOUR);
    assert_eq!(run.asked(USUAL, "/"), without.asked(USUAL, "/"));

    // It is gone while nobody looks: in a pause, while the switch is on, and in a sleep.
    let may = [None, Some(Err(Reason::SWITCHED_OFF)), Some(Ok(()))];
    for (number, may) in may.into_iter().enumerate() {
        let run = World::new(always(Closed)).with(STUDIO, always(Studio));
        let run = run.installed(|second| second < 110);
        let run = run.may(move |second| match second {
            100..200 => may.clone(),
            _ => Some(Ok(())),
        });
        let run = if number == 2 {
            run.asleep(100, 200)
        } else {
            run
        };
        let run = run.run(HOUR);
        assert_eq!(to_studio(&run).last(), Some(&91), "{number}");
        assert_eq!(run.story_of(None).last().unwrap().1, "none");
    }
}

/// Windows can miss a file for a moment.
#[test]
fn an_lm_studio_that_is_missing_for_a_moment_stays_but_has_no_question_then() {
    let world = || World::new(always(Closed)).with(STUDIO, always(Studio));
    for missing in 100..120 {
        let run = world().installed(move |second| second != missing).run(HOUR);
        run.assert_story(&[(1, "not_yet"), (3, "1234 lm_studio up [b] 2")]);
        let asked = to_studio(&run);
        assert!(!asked.contains(&missing), "{missing}");
        // Each recognition would have two questions more.
        let without = to_studio(&world().run(HOUR)).len();
        assert_eq!(asked.len(), without, "{missing}");
    }
}

#[test]
fn an_added_port_is_asked_without_an_lm_studio_too() {
    let world = || World::new(always(Good)).with(STUDIO, always(Studio));
    let all = |run: &Run| run.world.asked.borrow().clone();
    let added = || world().file(|_| Ok(Some(vec![STUDIO])));
    let expected = added().run(HOUR);
    assert!(to_studio(&expected).len() > 300);
    for installed in [|_| false, |second: u64| second % 2_000 < 1_000] {
        let run = added().installed(installed).run(HOUR);
        assert_eq!(all(&run), all(&expected));
        assert_eq!(run.story_of(None), expected.story_of(None));
    }

    let run = world().file(added_for_a_while(STUDIO));
    let run = run.installed(|_| false).run(HOUR);
    const OLLAMA: &str = "11434 up [a] 2";
    let both = format!("{OLLAMA}, +1234 lm_studio up [b] 2");
    run.assert_story(&[(1, "not_yet"), (3, OLLAMA), (1_002, &both), (2_001, OLLAMA)]);
    let asked = to_studio(&run);
    assert!(asked.iter().all(|second| (1_000..2_000).contains(second)));
}

/// A good server and so many others. Up to this second they are good too.
fn beside(count: u16, acts: Acts, good_until: u64) -> World {
    let mut world = World::new(always(Good));
    for port in 1..=count {
        world = world.with(port, first([(Good, good_until)], acts));
    }
    world
}

#[test]
fn no_neighbor_holds_up_a_good_server() {
    const UP: &str = "11434 up [a] 2";
    let assert_story = |run: &Run, expected: &[(u64, &str)]| {
        let story = run.story_of(Some(USUAL));
        let story: Vec<_> = story.iter().map(|(at, text)| (*at, &**text)).collect();
        assert_eq!(story, expected);
    };
    // The 10 seconds between two lists, and the longest visit to one of the others.
    let assert_lists = |run: &Run, after: u64| {
        let lists = run.asked(USUAL, PS);
        let mut pairs = lists.windows(2).filter(|pair| pair[0] >= after);
        assert!(pairs.all(|pair| pair[1] - pair[0] <= 14), "{lists:?}");
    };
    for count in [1, 3, 5, 8] {
        for acts in [
            Hangs,
            Loads,
            Good,
            Fails,
            Closed,
            SlowlyClosed,
            Acts::Stranger,
        ] {
            println!("{count} {acts:?}");
            let run = beside(count, acts, 0).run(HOUR);
            assert_story(&run, &[(1, "not_yet"), (3, UP)]);
            assert_lists(&run, 0);
        }
    }

    // They all come at once, first with a command and then after sleep. The question that the sleep broke off ends
    // first. So the time after the sleep depends on when that one began, and 2,102 or 2,104 would be as good.
    let run = beside(8, Loads, 0).asleep(2_000, 2_100);
    let run = run.file(|second| Ok(Some((1..9).filter(|_| second >= 1_000).collect())));
    let expected = [(1, "not_yet"), (3, UP), (2_100, "not_yet"), (2_103, UP)];
    assert_story(&run.run(HOUR), &expected);

    // Nobody can know before the next visit that a server is not good any more.
    assert_lists(&beside(8, Loads, 100).run(HOUR), 140);
}

/// These servers need so long for a visit that one of them is always due.
#[test]
fn slow_servers_hold_up_no_other_port() {
    for (count, acts) in [(3, Loads), (8, Loads), (5, Slow), (8, Slow)] {
        let mut world = World::new(always(acts));
        for port in 1..count {
            world = world.with(port, always(acts));
        }
        let run = world.with(ADDED, always(Closed)).run(HOUR);
        let story = run.story_of(Some(ADDED));
        let (second, last) = story.last().unwrap();
        assert_eq!(last, "+8080 unknown no_answer [] -");
        assert!(*second <= 90, "{second} beside {count} {acts:?}");
    }
}

/// An empty list would say that there is no server.
#[test]
fn the_first_list_waits_for_a_server_or_for_the_last_port() {
    World::new(always(Closed))
        .run(HOUR)
        .assert_story(&[(1, "not_yet"), (2, "none")]);

    let mut world = World::new(always(Closed));
    for port in 1..8 {
        world = world.with(port, always(Hangs));
    }
    let run = world.with(8, always(Good)).run(HOUR);
    let silent = (1..8).map(|port| format!("+{port} unknown no_answer [] -, "));
    let all = silent.collect::<String>() + "+8 up [a] 2";
    run.assert_story(&[(1, "not_yet"), (18, &all)]);
}

/// Otherwise nobody would hear of an added server that did not come back with the computer.
#[test]
fn an_added_port_is_in_the_list_before_anybody_has_answered() {
    // Then there is an Ollama on the port.
    const THEN: u64 = 300;
    for (acts, added, state, usual) in [
        (Closed, (3, 304), "no_answer", (2, 303)),
        (SlowlyClosed, (3, 304), "no_answer", (2, 303)),
        (Hangs, (5, 344), "no_answer", (4, 343)),
        (Fails, (3, 344), "bad_answer", (2, 343)),
        (Acts::Stranger, (3, 604), "bad_answer", (2, 603)),
    ] {
        let run = World::new(always(Closed)).with(ADDED, first([(acts, THEN)], Good));
        run.run(HOUR).assert_story(&[
            (1, "not_yet"),
            (added.0, &format!("+8080 unknown {state} [] -")),
            (added.1, "+8080 up [a] 2"),
        ]);
        // Nobody added this one.
        let run = World::new(first([(acts, THEN)], Good)).run(HOUR);
        run.assert_story(&[
            (1, "not_yet"),
            (usual.0, "none"),
            (usual.1, "11434 up [a] 2"),
        ]);
    }

    // A usual port can be on the list too. It has no more questions than before.
    let usual = || World::new(first([(Closed, THEN)], Good));
    let run = usual().file(|_| Ok(Some(vec![USUAL]))).run(HOUR);
    run.assert_story(&[
        (1, "not_yet"),
        (2, "+11434 unknown no_answer [] -"),
        (303, "+11434 up [a] 2"),
    ]);
    assert_eq!(
        *run.world.asked.borrow(),
        *usual().run(HOUR).world.asked.borrow()
    );
}

#[test]
fn a_server_can_load_for_five_minutes() {
    let loads = |end| first([(Good, 100), (Loads, end)], Good);
    let begin = [
        (1, "not_yet"),
        (3, "11434 up [a] 2"),
        (104, "11434 loading [a] 2"),
        (212, "11434 loading [] 2"),
    ];
    let run = World::new(loads(270)).run(HOUR);
    run.assert_story(&[&begin[..], &[(272, "11434 up [a] 2")]].concat());

    // Every question leaves another one behind that waits in Ollama. After five minutes they come once a minute.
    let run = World::new(loads(3 * HOUR)).run(4 * HOUR);
    let end = [
        (405, "11434 no_answer [] 2"),
        (3 * HOUR + 23, "11434 up [a] 2"),
    ];
    run.assert_story(&[&begin[..], &end].concat());
    let asked = run.asked(USUAL, PS);
    assert_eq!(
        asked
            .iter()
            .filter(|second| (HOUR..2 * HOUR).contains(second))
            .count(),
        60
    );

    // A hang between two loads does not end them, because the old questions still wait.
    let hangs = first(
        [(Good, 100), (Loads, 130), (Hangs, 1_000), (Loads, 1_200)],
        Good,
    );
    let end = [
        (136, "11434 no_answer [a] 2"),
        (212, "11434 no_answer [] 2"),
        (1_253, "11434 up [a] 2"),
    ];
    let run = World::new(hangs).run(HOUR);
    run.assert_story(&[&begin[..3], &end].concat());

    // Another load has its own five minutes.
    let twice = first([(Good, 10), (Loads, 250), (Good, 270), (Loads, 500)], Good);
    let story = World::new(twice).run(HOUR).story_of(None);
    assert!(
        story.iter().all(|(_, text)| !text.contains("no_answer")),
        "{story:?}"
    );
}

#[test]
fn a_closed_server_leaves_the_list_after_ten_minutes_and_an_added_one_stays() {
    let closes = || first([(Good, 100), (Closed, 2_000)], Good);
    World::new(closes()).run(HOUR).assert_story(&[
        (1, "not_yet"),
        (3, "11434 up [a] 2"),
        (102, "11434 no_answer [a] 2"),
        (212, "11434 no_answer [] 2"),
        (742, "none"),
        (2_003, "11434 up [a] 2"),
    ]);
    let run = World::new(closes()).file(|_| Ok(Some(vec![USUAL])));
    run.run(HOUR).assert_story(&[
        (1, "not_yet"),
        (3, "+11434 up [a] 2"),
        (102, "+11434 no_answer [a] 2"),
        (212, "+11434 no_answer [] 2"),
        (2_003, "+11434 up [a] 2"),
    ]);
    // Once nobody wants to hear of it any more, it goes too.
    let file = |second| Ok((second < 1_000).then(|| vec![USUAL]));
    let story = World::new(closes()).file(file).run(HOUR).story_of(None);
    let end = |second, text: &str| (second, text.to_string());
    assert_eq!(
        story[4..],
        [
            end(1_002, "11434 no_answer [] 2"),
            end(1_042, "none"),
            end(2_003, "11434 up [a] 2"),
        ]
    );
}

/// The server says who it is after the first failure, but its list breaks off again.
#[test]
fn a_new_recognition_keeps_the_models_and_their_time() {
    let run = World::new(first([(Good, 100), (Breaks, 135)], Good)).run(200);
    run.assert_story(&[
        (1, "not_yet"),
        (3, "11434 up [a] 2"),
        (102, "11434 no_answer [a] 2"),
        (143, "11434 up [a] 2"),
    ]);
    assert_eq!(run.asked(USUAL, "/"), [1, 111, 141]);
    for second in 102..143 {
        let server = run.server(second);
        assert_eq!(server.observed_at_unix_ms, Some(UNIX_MS + 91_010));
        assert_eq!(server.version.as_deref(), Some("0.40.26"));
    }
}

#[test]
fn a_night_of_sleep_removes_no_server() {
    const WAKE: u64 = 100 + 8 * HOUR;
    let closed_then = first([(Good, 100), (Closed, WAKE + 5)], Good);
    let run = World::new(closed_then).asleep(100, WAKE).run(WAKE + HOUR);
    run.assert_story(&[
        (1, "not_yet"),
        (3, "11434 up [a] 2"),
        (WAKE, "not_yet"),
        (WAKE + 1, "11434 no_answer [] 2"),
        (WAKE + 12, "11434 up [a] 2"),
    ]);

    // Before that it hung for 20 minutes. That is not the same as nobody.
    const LATER: u64 = 1_300 + 8 * HOUR;
    let hung = first([(Good, 100), (Hangs, 1_300), (Closed, LATER + 5)], Good);
    let run = World::new(hung).asleep(1_300, LATER).run(LATER + HOUR);
    run.assert_story(&[
        (1, "not_yet"),
        (3, "11434 up [a] 2"),
        (106, "11434 no_answer [a] 2"),
        (212, "11434 no_answer [] 2"),
        (LATER, "not_yet"),
        (LATER + 1, "11434 no_answer [] 2"),
        (LATER + 12, "11434 up [a] 2"),
    ]);

    // The ten minutes of a closed one begin again.
    let run = World::new(first([(Good, 85)], Closed));
    run.asleep(100, WAKE).run(WAKE + HOUR).assert_story(&[
        (1, "not_yet"),
        (3, "11434 up [a] 2"),
        (92, "11434 no_answer [a] 2"),
        (WAKE, "not_yet"),
        (WAKE + 1, "11434 no_answer [] 2"),
        (WAKE + 641, "none"),
    ]);
}

#[test]
fn a_server_is_another_program_only_after_two_strange_answers_in_a_row() {
    const UP: [(u64, &str); 2] = [(1, "not_yet"), (3, "11434 up [a] 2")];
    for (acts, state) in [
        (Breaks, "no_answer"),
        (Closed, "no_answer"),
        (Fails, "bad_answer"),
    ] {
        let one = first([(Good, 100), (acts, 105), (Acts::Stranger, 120)], Good);
        let state = format!("11434 {state} [a] 2");
        let mut expected = UP.to_vec();
        expected.push((102, &state));
        if acts != Fails {
            expected.push((112, "11434 bad_answer [a] 2"));
        }
        expected.push((143, "11434 up [a] 2"));
        World::new(one).run(HOUR).assert_story(&expected);
    }

    // The first strange answer is not the one of a recognition.
    let strange = || first([(Good, 100), (Acts::Stranger, 150)], Good);
    let end = [
        (102, "11434 bad_answer [a] 2"),
        (142, "none"),
        (743, "11434 up [a] 2"),
    ];
    let run = World::new(strange()).run(HOUR);
    run.assert_story(&[&UP[..], &end].concat());

    // On an added port the entry stays, but nobody knows any more what was there.
    let run = World::new(strange()).file(|_| Ok(Some(vec![USUAL])));
    run.run(HOUR).assert_story(&[
        (1, "not_yet"),
        (3, "+11434 up [a] 2"),
        (102, "+11434 bad_answer [a] 2"),
        (142, "+11434 unknown bad_answer [] -"),
        (743, "+11434 up [a] 2"),
    ]);

    let not_in_a_row = first(
        [
            (Good, 100),
            (Closed, 105),
            (Acts::Stranger, 120),
            (Closed, 150),
            (Acts::Stranger, 210),
        ],
        Good,
    );
    let end = [
        (102, "11434 no_answer [a] 2"),
        (112, "11434 bad_answer [a] 2"),
        (142, "11434 no_answer [a] 2"),
        (202, "11434 bad_answer [a] 2"),
        (212, "11434 bad_answer [] 2"),
        (263, "11434 up [a] 2"),
    ];
    let run = World::new(not_in_a_row).run(HOUR);
    run.assert_story(&[&UP[..], &end].concat());

    // A server that answers in a new way is still a server.
    let end = [
        (102, "11434 bad_answer [a] 2"),
        (212, "11434 bad_answer [] 2"),
        (HOUR + 23, "11434 up [a] 2"),
    ];
    for acts in [Changed, Fails] {
        let run = World::new(first([(Good, 100), (acts, HOUR)], Good));
        let run = run.run(2 * HOUR);
        run.assert_story(&[&UP[..], &end].concat());
    }
}

#[test]
fn the_list_of_ports_counts_at_once_and_a_broken_file_changes_nothing() {
    let unreadable = || Err(io::Error::other("invented"));
    let two = || World::new(always(Good)).with(ADDED, always(Good));
    const ONE_UP: &str = "11434 up [a] 2";
    const BOTH_UP: &str = "11434 up [a] 2, +8080 up [a] 2";
    const BOTH: [(u64, &str); 3] = [(1, "not_yet"), (3, ONE_UP), (6, BOTH_UP)];

    let run = two().file(move |_| unreadable()).run(HOUR);
    run.assert_story(&BOTH[..2]);

    // Also after a pause, although nobody could read it since then.
    let run = two().file(move |second| match second {
        ..50 => Ok(Some(vec![ADDED])),
        _ => unreadable(),
    });
    let pause = |second| (!(100..110).contains(&second)).then_some(Ok(()));
    let end = [
        (100, "paused"),
        (110, "not_yet"),
        (112, ONE_UP),
        (115, BOTH_UP),
    ];
    let run = run.may(pause).run(HOUR);
    run.assert_story(&[&BOTH[..], &end].concat());

    // Missing for a moment, also twice with an error in between, and then for good.
    let run = two().file(move |second| match second {
        60 | 70 | 72 | 80.. => Ok(None),
        71 => unreadable(),
        _ => Ok(Some(vec![ADDED])),
    });
    let run = run.run(HOUR);
    run.assert_story(&[&BOTH[..], &[(82, ONE_UP)]].concat());
    // It did not begin anew.
    assert_eq!(run.asked(ADDED, "/").len(), 1);

    let run = World::new(always(Closed)).with(ADDED, always(Good));
    let run = run.file(|second| match second {
        // Another port, this one, both and none.
        ..60 => Ok(Some(vec![9])),
        60..70 => Ok(Some(vec![ADDED])),
        70..80 => Ok(Some(vec![9, ADDED])),
        _ => Ok(Some(vec![])),
    });
    run.run(HOUR).assert_story(&[
        (1, "not_yet"),
        (3, "+9 unknown no_answer [] -"),
        (62, "+8080 up [a] 2"),
        (71, "+9 unknown no_answer [] -, +8080 up [a] 2"),
        (81, "none"),
    ]);
}

#[test]
fn the_switch_and_a_pause_stop_every_question_and_forget_every_server() {
    // In the middle of the first visit.
    let off = || Some(Err(Reason::SWITCHED_OFF));
    let run = World::new(always(Good)).may(move |second| match second {
        2..10 => off(),
        _ => Some(Ok(())),
    });
    let run = run.run(12);
    run.assert_story(&[
        (1, "not_yet"),
        (2, "switched_off"),
        (10, "not_yet"),
        (12, "11434 up [a] 2"),
    ]);
    let asked = |run: &Run| -> Vec<_> {
        let asked = run.world.asked.borrow();
        let asked = asked.iter().map(|(ms, _, path)| (*ms, path.clone()));
        asked.collect()
    };
    let questions = |questions: &[(u64, &str)]| -> Vec<_> {
        let questions = questions.iter();
        questions
            .map(|(ms, path)| (*ms, path.to_string()))
            .collect()
    };
    let expected = questions(&[
        (1_000, "/"),
        (1_500, VERSION),
        (10_000, "/"),
        (10_500, VERSION),
        (11_000, PS),
        (11_500, TAGS),
        (12_000, LIST),
    ]);
    assert_eq!(asked(&run), expected);

    // Off and on again, all in one question. The visit does not go on.
    let run = World::new(always(Loads)).may(move |second| match second {
        3 => off(),
        _ => Some(Ok(())),
    });
    let run = run.run(8);
    run.assert_story(&[
        (1, "not_yet"),
        (3, "switched_off"),
        (4, "not_yet"),
        (8, "11434 loading [] -"),
    ]);
    let expected = questions(&[
        (1_000, "/"),
        (1_500, VERSION),
        (2_000, PS),
        (4_000, "/"),
        (4_500, VERSION),
        (5_000, PS),
        (7_000, "/"),
        (7_500, VERSION),
        (8_000, LIST),
    ]);
    assert_eq!(asked(&run), expected);

    // Nobody shows the models of before, also if the server does not answer any more.
    let run = World::new(first([(Good, 20)], Hangs)).may(move |second| match second {
        22 => off(),
        _ => Some(Ok(())),
    });
    run.run(HOUR).assert_story(&[
        (1, "not_yet"),
        (3, "11434 up [a] 2"),
        (22, "switched_off"),
        (23, "not_yet"),
        (26, "none"),
    ]);

    // An agent that is not paired asks nothing. An added port without an answer goes with the others.
    let run = World::new(always(Closed)).with(ADDED, always(Closed));
    let run = run.file(|second| Ok(Some((second < 50).then_some(ADDED).into_iter().collect())));
    let run = run.may(move |second| match second {
        ..10 => Some(Err(Reason::NOT_YET)),
        20..25 => off(),
        30..40 => None,
        _ => Some(Ok(())),
    });
    let run = run.run(HOUR);
    const SILENT: &str = "+8080 unknown no_answer [] -";
    run.assert_story(&[
        (1, "not_yet"),
        (12, SILENT),
        (20, "switched_off"),
        (25, "not_yet"),
        (27, SILENT),
        (30, "paused"),
        (40, "not_yet"),
        (42, SILENT),
        (51, "none"),
    ]);
    assert_eq!(run.asked(USUAL, "/")[..4], [10, 25, 40, 100]);
}

/// The switch comes in each second of the first visits, and of some later ones.
#[test]
fn no_server_gets_a_question_after_the_switch() {
    for added in [vec![], vec![STUDIO]] {
        for off in 2..=40 {
            let ports = added.clone();
            let run = World::new(always(Good))
                .with(STUDIO, always(Studio))
                .file(move |_| Ok(Some(ports.clone())))
                .may(move |second| Some((second < off).then_some(()).ok_or(Reason::SWITCHED_OFF)))
                .run(60);
            let asked = run.world.asked.borrow();
            let late: Vec<_> = asked.iter().filter(|one| one.0 >= off * 1_000).collect();
            assert!(late.is_empty(), "{off}: {late:?}");
        }
    }
}

#[test]
fn after_a_sleep_each_server_comes_back_with_its_first_answer() {
    let two = || World::new(always(Good)).with(ADDED, always(Good));
    const ONE_UP: &str = "11434 up [a] 2";
    const BOTH_UP: &str = "11434 up [a] 2, +8080 up [a] 2";
    const BOTH: [(u64, &str); 3] = [(1, "not_yet"), (3, ONE_UP), (6, BOTH_UP)];
    let end = [(110, "not_yet"), (112, ONE_UP), (115, BOTH_UP)];
    let run = two().asleep(100, 110).run(HOUR);
    run.assert_story(&[&BOTH[..], &end].concat());
    // Ten seconds between two samples are no sleep.
    two().asleep(100, 109).run(HOUR).assert_story(&BOTH);

    // So does an added port on which nobody has ever answered.
    let run = World::new(always(Closed)).with(ADDED, always(Closed));
    const SILENT: &str = "+8080 unknown no_answer [] -";
    run.asleep(100, 110).run(HOUR).assert_story(&[
        (1, "not_yet"),
        (3, SILENT),
        (110, "not_yet"),
        (112, SILENT),
    ]);

    // In the middle of a visit.
    let run = World::new(always(Good)).asleep(2, 60).run(HOUR);
    run.assert_story(&[(1, "not_yet"), (62, ONE_UP)]);
    assert_eq!(run.asked(USUAL, "/")[..2], [1, 60]);
}

#[test]
fn a_list_and_an_update_change_what_was_known() {
    let run = World::new(first([(Loads, 30)], Good)).run(HOUR);
    run.assert_story(&[
        (1, "not_yet"),
        (5, "11434 loading [] -"),
        (33, "11434 up [a] 2"),
    ]);
    // The number belongs to the last recognition.
    let run = World::new(first([(Good, 290)], Counts)).run(HOUR);
    run.assert_story(&[
        (1, "not_yet"),
        (3, "11434 up [a] 2"),
        (305, "11434 up [a] -"),
    ]);

    // Without a failure the new version comes with the next recognition, and with one after 10 seconds.
    let quietly = first([(Good, 100)], Updated);
    let restarted = first([(Good, 100), (Closed, 105)], Updated);
    let said = |run: &Run, second| {
        let server = run.server(second);
        (server.version.unwrap(), server.models[0].memory_bytes)
    };
    let quietly = (World::new(quietly).run(400), 303);
    let restarted = (World::new(restarted).run(400), 113);
    for (run, second) in [quietly, restarted] {
        assert_eq!(said(&run, second - 1), ("0.40.26".into(), None));
        let new = ("0.41.0".into(), Some(6_549_825_126));
        assert_eq!(said(&run, second), new);
    }
}

/// The thread hangs, and nobody knows why.
#[test]
fn without_new_answers_a_list_gets_old() {
    let run = World::new(always(Good)).run(10);
    run.world.go(600_000);
    // The only list came at 2.01 seconds.
    run.assert_story(&[
        (1, "not_yet"),
        (3, "11434 up [a] 2"),
        (33, "11434 no_answer [a] 2"),
        (123, "11434 no_answer [] 2"),
    ]);
}

/// An Ollama on a real port.
fn ollama(request: &str) -> Answer {
    let path = request.split(' ').nth(1).unwrap_or_default();
    let (_, reply) = Good.answer(path);
    let (status, body) = reply.unwrap();
    answer(status, body)
}

/// The paths that somebody asked there.
fn paths(server: &FakeServer) -> Vec<String> {
    let requests = server.requests().into_iter();
    let path = |request: String| request.split(' ').nth(1).unwrap().to_string();
    requests.map(path).collect()
}

/// With the real connection.
#[test]
fn a_server_is_found_again_at_the_other_place_of_its_port() {
    let both = (0..20).find_map(|_| {
        let old = FakeServer::start("127.0.0.1", ollama);
        let place = format!("[::1]:{}", old.place.port());
        let new = FakeServer::at(&place, ollama).ok()?;
        Some((old, new))
    });
    let (old, new) = both.expect("a port that is free at both places");
    let port = old.place.port();
    let mut world = World::new(always(Closed)).with(port, always(Closed));
    world.real = Some(port);
    let mut run = world.start();
    let start = Instant::now();
    let mut wait_for = |state: ServerState| {
        let is_there = |text: &str| text.contains(&format!("+{port} {state}"));
        while !run
            .story_of(None)
            .last()
            .is_some_and(|(_, text)| is_there(text))
        {
            assert!(start.elapsed() < LONG, "never {state}");
            run.until(run.world.second() + 1);
        }
    };
    wait_for(ServerState::UP);
    // On a computer that is very busy it can already be the second one.
    let (old, new) = if paths(&new).is_empty() {
        (old, new)
    } else {
        (new, old)
    };
    assert!(!paths(&new).contains(&PS.into()));
    drop(old);
    wait_for(ServerState::NO_ANSWER);
    wait_for(ServerState::UP);
    // No list without a recognition of this place.
    let paths = paths(&new);
    let list = paths.iter().position(|path| path == PS).unwrap();
    assert!(paths[..list].contains(&"/".into()) && paths[..list].contains(&VERSION.into()));
}

/// A port that does this with the first question, and then the thread ends. That is like a panic, but another test
/// watches the messages of panics.
#[derive(Clone)]
struct Once(Rc<dyn Fn()>);

impl visit::System for Once {
    fn boot_ms(&self) -> u64 {
        0
    }

    fn open(&self, _: u16, _: &'static [Allowed]) -> Box<dyn Http> {
        Box::new(self.clone())
    }
}

impl System for Once {
    fn wait(&self, _: Duration) {}

    fn added(&self) -> io::Result<Option<Vec<u16>>> {
        Ok(None)
    }

    fn usual(&self) -> Vec<u16> {
        vec![USUAL]
    }
}

impl Http for Once {
    fn get(&mut self, _: &str) -> Result<Reply, Failure> {
        (self.0)();
        panic::resume_unwind(Box::new(()))
    }
}

/// If a sample waited for the thread, this test would never end.
#[test]
fn a_question_that_hangs_holds_up_no_sample() {
    let (asks, asked) = mpsc::channel();
    let (end, ended) = mpsc::channel::<()>();
    let asking = Asking::start(move || {
        Once(Rc::new(move || {
            let _ = asks.send(());
            // Ends with the test, also after a failure.
            let _ = ended.recv();
        }))
    });
    let not_yet = Servers::Unavailable {
        reason: Reason::NOT_YET,
    };
    assert_eq!(asking.sample(1, 1, Ok(())), not_yet);
    asked.recv_timeout(LONG).expect("a question");
    for _ in 0..10_000 {
        assert_eq!(asking.sample(1, 1, Ok(())), not_yet);
    }
    asking.paused();
    assert!(!asking.thread.is_finished());
    drop(end);
    assert!(asking.thread.join().is_err());
}

/// A strange answer must not cost the other readings.
#[test]
fn the_samples_go_on_without_the_thread() {
    let asking = Asking::start(|| Once(Rc::new(|| ())));
    let reason = |may| match asking.sample(1, 1, may) {
        Servers::Unavailable { reason } => reason,
        list => panic!("{list:?}"),
    };
    assert_eq!(reason(Err(Reason::SWITCHED_OFF)), Reason::SWITCHED_OFF);
    let start = Instant::now();
    while reason(Ok(())) != Reason::READ_FAILED {
        assert!(start.elapsed() < LONG, "the thread never ended");
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(reason(Err(Reason::SWITCHED_OFF)), Reason::SWITCHED_OFF);
    asking.paused();
    assert_eq!(reason(Ok(())), Reason::READ_FAILED);
}

/// How long this thread has used a processor.
#[cfg(target_os = "macos")]
fn own_time() -> Duration {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let result = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    assert_eq!(result, 0);
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

/// It finds a loop without a rest or an answer that is read byte by byte, not a small change.
#[cfg(target_os = "macos")]
#[test]
fn a_question_costs_little() {
    let server = FakeServer::start("127.0.0.1", ollama);
    let port = server.place.port();
    let mut world = World::new(always(Closed)).with(port, always(Closed));
    world.real = Some(port);
    let mut run = world.start();
    let mut used = Duration::ZERO;
    let start = Instant::now();
    let lists = loop {
        let lists = paths(&server).iter().filter(|path| *path == PS).count();
        if lists >= 300 {
            break lists;
        }
        assert!(start.elapsed() < 3 * LONG, "only {lists} lists");
        run.world.go(10_000);
        let before = own_time();
        while run.asker.step() {}
        used += own_time() - before;
    };
    let each = used / lists as u32;
    println!("{each:?} for each of {lists} lists");
    assert!(each < Duration::from_millis(2), "{each:?}");
}
