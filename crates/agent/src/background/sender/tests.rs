use super::super::buckets::tests::Machine;
use super::super::client::tests::{Answer, FakeHub, answer, within};
use super::super::files::{Replacement, tests::TestHome};
use super::*;
use std::alloc::{GlobalAlloc, Layout};
use std::cell::Cell;
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};
use t3th3r_proto::api::Program;
use t3th3r_proto::v2::{
    Clocks, Collected, Fact, Gpu, GpuMetrics, MAX_GPUS, MAX_PROGRAMS, MAX_SNAPSHOT_BYTES,
    MAX_WHOLE, Metric, Metrics, Moment, Platform, Programs, SampleWindow, Scope, Source, Unit,
    violations,
};

const LOCAL: &str = "127.0.0.1";
const HUB: &str = "100.64.0.1";
const OWN: &str = "100.64.0.2";
const STORED: &str = r#"{"rejected":0}"#;

/// One request that arrived.
#[derive(Clone, Debug)]
struct Got {
    at_ms: u64,
    connection: usize,
    token: String,
    bytes: usize,
    sent_boot_ms: u64,
    paused: bool,
    /// The number of the newest sample.
    live: u64,
    /// The first and the last sample of each bucket.
    buckets: Vec<Seqs>,
}

type Seqs = (u64, u64);
type Reaction = Box<dyn FnMut(&Got) -> Result<Reply, Failure> + Send>;
type Interruption = Box<dyn FnMut() + Send>;

/// An invented network with one hub.
struct Network {
    is_up: bool,
    tailscale: Vec<Ipv4Addr>,
    /// How often somebody wanted to connect.
    tries: usize,
    /// Where to and from where, the last time.
    last_try: Option<(SocketAddrV4, Ipv4Addr)>,
    connections: usize,
    got: Vec<Got>,
    reaction: Reaction,
}

#[derive(Clone)]
struct Fake {
    clock: Arc<AtomicU64>,
    /// What happens right after each look at the clock.
    after_clock: Arc<Mutex<Option<Interruption>>>,
    network: Arc<Mutex<Network>>,
}

fn reply(status: u16, body: &str) -> Result<Reply, Failure> {
    let body = body.into();
    Ok(Reply { status, body })
}

impl Fake {
    /// A hub that stores everything.
    fn new(clock: Arc<AtomicU64>) -> Self {
        let network = Arc::new(Mutex::new(Network {
            is_up: true,
            tailscale: vec![OWN.parse().unwrap()],
            tries: 0,
            last_try: None,
            connections: 0,
            got: Vec::new(),
            reaction: Box::new(|_| reply(200, STORED)),
        }));
        Self {
            clock,
            after_clock: Arc::default(),
            network,
        }
    }

    fn react(&self, reaction: impl FnMut(&Got) -> Result<Reply, Failure> + Send + 'static) {
        self.network.lock().unwrap().reaction = Box::new(reaction);
    }

    fn got(&self) -> Vec<Got> {
        self.network.lock().unwrap().got.clone()
    }
}

impl System for Fake {
    type Connection = usize;

    fn boot_ms(&self) -> u64 {
        let now = self.clock.load(SeqCst);
        if let Some(next) = &mut *self.after_clock.lock().unwrap() {
            next();
        }
        now
    }

    fn own_tailscale(&self) -> Vec<Ipv4Addr> {
        self.network.lock().unwrap().tailscale.clone()
    }

    fn connect(&mut self, hub: SocketAddrV4, own: Ipv4Addr) -> Result<usize, Failure> {
        let mut network = self.network.lock().unwrap();
        network.tries += 1;
        network.last_try = Some((hub, own));
        if !network.is_up {
            return Err(Failure::NoConnection);
        }
        network.connections += 1;
        Ok(network.connections)
    }

    fn post(&mut self, hub: &mut usize, token: &str, body: &[u8]) -> Result<Reply, Failure> {
        if !self.network.lock().unwrap().is_up {
            return Err(Failure::NoAnswer);
        }
        let (ingest, broken) = Ingest::read(body).unwrap();
        assert_eq!(broken, 0);
        let got = Got {
            at_ms: self.boot_ms(),
            connection: *hub,
            token: token.into(),
            bytes: body.len(),
            sent_boot_ms: ingest.sent_boot_ms,
            paused: ingest.paused,
            live: ingest.live.seq,
            buckets: ingest
                .buckets
                .iter()
                .map(|one| (one.first_seq, one.last_seq))
                .collect(),
        };
        // A bucket never ends after its request.
        for bucket in &ingest.buckets {
            assert!(bucket.last_boot_ms <= ingest.sent_boot_ms);
        }
        let mut network = self.network.lock().unwrap();
        network.got.push(got.clone());
        (network.reaction)(&got)
    }
}

/// A collector that has only an invented boot clock.
struct Clock(Arc<AtomicU64>);

impl Collector for Clock {
    const PLATFORM: Platform = Platform::Macos;

    fn clocks(&self) -> Option<Clocks> {
        let boot_ms = self.0.load(SeqCst);
        Some(Clocks {
            boot_ms,
            awake_ms: 0,
        })
    }

    fn collect(&mut self) -> Collected {
        panic!("the sender only needs the time")
    }
}

/// The real network with an invented clock.
struct OverNetwork {
    native: Native<Clock>,
    /// For one request.
    limit: Duration,
}

impl OverNetwork {
    fn new(clock: Arc<AtomicU64>, limit: Duration) -> Self {
        let native = Native {
            clock: Clock(clock),
            own_tailscale: Vec::new,
        };
        Self { native, limit }
    }
}

/// Enough also for a slow computer.
const LONG: Duration = Duration::from_secs(20);

impl System for OverNetwork {
    type Connection = Connection;

    fn boot_ms(&self) -> u64 {
        self.native.boot_ms()
    }

    fn own_tailscale(&self) -> Vec<Ipv4Addr> {
        self.native.own_tailscale()
    }

    fn connect(&mut self, hub: SocketAddrV4, own: Ipv4Addr) -> Result<Connection, Failure> {
        assert!(hub.ip().is_loopback());
        let connection = self.native.connect(hub, own)?;
        Ok(within(connection, self.limit))
    }

    fn post(&mut self, hub: &mut Connection, token: &str, body: &[u8]) -> Result<Reply, Failure> {
        self.native.post(hub, token, body)
    }
}

/// An agent on one thread. Its clock moves only with its samples.
struct Agent<S: System> {
    home: TestHome,
    machine: Machine,
    clock: Arc<AtomicU64>,
    buckets: Buckets,
    outbox: Arc<Outbox>,
    /// The last sample in a closed bucket.
    last: u64,
    sender: Sender<S>,
}

/// The home folder and the token file in it.
fn new_home(test: &str) -> (TestHome, PathBuf) {
    let home = TestHome::new(test);
    let file = home.0.join("agent.token");
    (home, file)
}

fn pair(file: &std::path::Path, hub: SocketAddrV4, own: &str, digit: char) {
    let pairing = Pairing {
        hub,
        own: own.parse().unwrap(),
        token: digit.to_string().repeat(64),
    };
    pairing.write(Replacement::new(file).unwrap()).unwrap();
}

fn hub() -> SocketAddrV4 {
    SocketAddrV4::new(HUB.parse().unwrap(), 7433)
}

fn log_lines(home: &TestHome) -> Vec<String> {
    let text = fs::read_to_string(home.files().log).unwrap_or_default();
    let lines = text.lines().map(|line| line.split_once(' ').unwrap().1);
    lines.map(String::from).collect()
}

impl Agent<Fake> {
    /// With a hub that stores everything.
    fn start(test: &str) -> (Self, Fake) {
        let clock = Arc::new(AtomicU64::new(0));
        let fake = Fake::new(clock.clone());
        let agent = Self::new(test, clock, fake.clone());
        agent.pair(hub(), OWN, 'a');
        (agent, fake)
    }
}

impl<S: System> Agent<S> {
    /// Not paired yet.
    fn new(test: &str, clock: Arc<AtomicU64>, system: S) -> Self {
        let (home, file) = new_home(test);
        let outbox = Arc::new(Outbox::default());
        let log = Log::new(&home.files().log);
        Self {
            machine: Machine::new(),
            clock,
            buckets: Buckets::default(),
            sender: Sender::new(system, outbox.clone(), file, log),
            outbox,
            last: 0,
            home,
        }
    }

    fn pair(&self, hub: SocketAddrV4, own: &str, digit: char) {
        pair(&self.sender.token_file, hub, own, digit);
    }

    /// Takes the next sample. The sender does not see it yet.
    fn sample(&mut self, awake_ms: u64, slept_ms: u64) {
        let sample = self.machine.after(awake_ms, slept_ms);
        self.clock.store(sample.boot_ms, SeqCst);
        let closed = self.buckets.sample(sample);
        if let Some(closed) = &closed {
            self.last = closed.to_wire().last_seq;
        }
        self.outbox.put(Some(Box::new(sample.clone())), closed);
    }

    /// So many seconds of a pause, with what the sampling thread does in each.
    fn pause(&mut self, count: u64) {
        for _ in 0..count {
            self.clock.fetch_add(1_000, SeqCst);
            let closed = self.buckets.close();
            if let Some(closed) = &closed {
                self.last = closed.to_wire().last_seq;
            }
            self.outbox.put(None, closed);
            self.turn();
        }
    }

    fn turn(&mut self) {
        self.outbox.wait();
        self.sender.turn();
    }

    fn seconds(&mut self, count: u64) {
        for _ in 0..count {
            self.sample(1_000, 0);
            self.turn();
        }
    }

    /// A long time with only two samples in a bucket and one turn after them, so that the test
    /// is quick. A bucket needs the same memory with any number of samples.
    fn hours(&mut self, count: u64) {
        for _ in 0..count * 360 {
            self.sample(5_000, 0);
            self.sample(5_000, 0);
            self.turn();
        }
    }

    /// Goes on until no bucket waits, and gives the number of seconds.
    fn until_empty(&mut self, most: u64) -> u64 {
        for second in 1..=most {
            self.seconds(1);
            if self.outbox.waiting() == 0 {
                return second;
            }
        }
        panic!("{} buckets still wait", self.outbox.waiting());
    }

    fn log(&self) -> Vec<String> {
        log_lines(&self.home)
    }
}

/// Joins the buckets without a hole between them. Fails if one comes twice.
fn joined(got: &[Got]) -> Vec<Seqs> {
    let mut all: Vec<Seqs> = Vec::new();
    for bucket in got.iter().flat_map(|one| &one.buckets) {
        match all.last_mut() {
            Some(last) if last.1 + 1 == bucket.0 => last.1 = bucket.1,
            last => {
                assert!(last.is_none_or(|last| last.1 < bucket.0));
                all.push(*bucket);
            }
        }
    }
    all
}

fn times(got: &[Got]) -> Vec<u64> {
    let first = got[0].at_ms;
    got.iter().map(|one| (one.at_ms - first) / 1_000).collect()
}

#[test]
fn each_second_has_one_request_and_each_bucket_goes_once() {
    let (mut agent, fake) = Agent::start("normal");
    agent.seconds(45);
    let got = fake.got();
    assert!(times(&got).into_iter().eq(0..45));
    for (seq, one) in (1..).zip(&got) {
        assert_eq!(
            (one.live, one.sent_boot_ms, one.connection),
            (seq, one.at_ms, 1)
        );
        assert_eq!(one.token, "a".repeat(64));
        // The bucket goes together with the sample that closed it.
        let closed = (seq > 1 && seq % 10 == 1).then(|| (seq - 10, seq - 1));
        assert_eq!(one.buckets, Vec::from_iter(closed));
    }
    let network = fake.network.lock().unwrap();
    assert_eq!(network.tries, 1);
    assert_eq!(network.last_try, Some((hub(), OWN.parse().unwrap())));
    assert_eq!(agent.log(), ["hub connected waiting=0"]);
}

#[test]
fn a_bucket_that_closes_while_a_request_is_made_waits_for_the_next_one() {
    let (mut agent, fake) = Agent::start("race");
    agent.seconds(2);
    let (outbox, clock) = (agent.outbox.clone(), agent.clock.clone());
    let mut machine = Machine(agent.machine.0.clone());
    *fake.after_clock.lock().unwrap() = Some(Box::new(move || {
        clock.store(machine.next().boot_ms, SeqCst);
        let mut buckets = Buckets::default();
        buckets.sample(&machine.0);
        outbox.put(None, buckets.close());
    }));
    // `post` checks that no bucket ends after the clock of its request. The hub would reject it.
    for _ in 0..3 {
        agent.sender.turn();
    }
    let got = fake.got();
    assert!(got[2..].iter().all(|one| !one.buckets.is_empty()));
    assert_eq!(joined(&got).len(), 1);
}

#[test]
fn an_unpaired_agent_keeps_nothing_and_says_nothing_until_it_is_paired() {
    let clock = Arc::new(AtomicU64::new(0));
    let fake = Fake::new(clock.clone());
    let mut agent = Agent::new("unpaired", clock, fake.clone());
    agent.seconds(35);
    assert_eq!((agent.outbox.waiting(), agent.log()), (0, vec![]));
    assert_eq!(fake.network.lock().unwrap().tries, 0);

    // The hub does not know this token.
    fake.react(|got| match got.token.starts_with('b') {
        true => reply(200, STORED),
        false => reply(401, r#"{"error":"unauthorized"}"#),
    });
    agent.pair(hub(), OWN, 'a');
    agent.seconds(30);
    assert_eq!(times(&fake.got()), [0, 1, 3, 7, 15, 25]);
    // A new pairing does not have to wait.
    agent.pair(hub(), OWN, 'b');
    agent.seconds(2);
    let got = fake.got();
    assert_eq!(times(&got)[6..], [30, 31]);
    // Only the buckets since the first pairing.
    assert_eq!(joined(&got), [(31, 60)]);

    // Without the file nobody sends, and no bucket stays for the next hub.
    agent.seconds(3);
    agent.sample(1_000, 0);
    assert_eq!(agent.outbox.waiting(), 1);
    fs::remove_file(&agent.sender.token_file).unwrap();
    agent.turn();
    // It could be back in a moment.
    assert_eq!(agent.outbox.waiting(), 1);
    agent.seconds(1);
    assert_eq!(agent.outbox.waiting(), 0);
    agent.seconds(17);
    assert_eq!((fake.got().len(), agent.outbox.waiting()), (11, 0));
    agent.pair(hub(), OWN, 'b');
    agent.seconds(2);
    assert_eq!(joined(&fake.got()), [(31, 60), (81, 90)]);
    assert_eq!(
        agent.log(),
        [
            "hub failed reason=unauthorized waiting=2",
            "hub connected waiting=0",
        ]
    );
}

#[test]
fn a_new_pairing_begins_without_the_old_failures() {
    let (mut agent, fake) = Agent::start("old failures");
    fake.react(|_| Err(Failure::Timeout));
    agent.seconds(16);
    assert_eq!(agent.log(), ["hub failed reason=timeout waiting=1"]);
    agent.pair(hub(), OWN, 'b');
    agent.seconds(15);
    // The waits begin again with the first one, and the log again waits for 10 seconds.
    assert_eq!(times(&fake.got()), [0, 1, 3, 7, 15, 16, 17, 19, 23]);
    assert_eq!(agent.log().len(), 1);
    agent.seconds(1);
    assert_eq!(agent.log()[1..], ["hub failed reason=timeout waiting=3"]);
}

#[test]
fn a_new_pairing_closes_also_a_connection_that_works() {
    let (mut agent, fake) = Agent::start("other hub");
    agent.seconds(5);
    // The old hub must not see the new token.
    let other = SocketAddrV4::new("100.64.0.9".parse().unwrap(), 7433);
    agent.pair(other, OWN, 'b');
    agent.seconds(1);
    let got = fake.got();
    let got: Vec<_> = got
        .iter()
        .map(|one| (one.connection, &one.token[..1]))
        .collect();
    assert_eq!(got[4..], [(1, "a"), (2, "b")]);
    let last_try = fake.network.lock().unwrap().last_try;
    assert_eq!(last_try, Some((other, OWN.parse().unwrap())));
}

#[test]
fn the_waits_begin_at_the_end_of_a_request_and_do_not_miss_a_sample() {
    // A refusal needs a few milliseconds. A hub that hangs holds each request for 10 seconds.
    for (takes_ms, tries) in [
        (10, [0, 1, 3, 7, 15, 25, 35]),
        (10_000, [0, 11, 23, 37, 55, 75, 95]),
    ] {
        let (mut agent, fake) = Agent::start(&format!("takes {takes_ms}"));
        let clock = agent.clock.clone();
        fake.react(move |_| {
            clock.fetch_add(takes_ms, SeqCst);
            Err(Failure::Timeout)
        });
        while fake.got().len() < tries.len() {
            // The samples go on during the request. After it the sender sees only the newest.
            let end_ms = agent.clock.load(SeqCst);
            agent.sample(1_000, 0);
            while agent.machine.0.boot_ms < end_ms {
                agent.sample(1_000, 0);
            }
            agent.turn();
        }
        assert_eq!(times(&fake.got()), tries);
    }
}

#[test]
fn a_hub_that_was_away_for_30_hours_gets_every_bucket_once() {
    let (mut agent, fake) = Agent::start("30 hours");
    fake.network.lock().unwrap().is_up = false;
    agent.hours(30);
    assert_eq!(agent.outbox.waiting(), 30 * 360 - 1);
    {
        // One try every 10 seconds, and not one byte of JSON.
        let mut network = fake.network.lock().unwrap();
        assert_eq!((network.tries, network.got.len()), (30 * 360, 0));
        network.is_up = true;
    }
    let seconds = agent.until_empty(60);
    let got = fake.got();
    assert!(got[0].buckets.is_empty());
    assert!(got.iter().all(|one| one.bytes <= BODY[1]));
    assert_eq!(joined(&got), [(1, agent.last)]);
    assert!(seconds < 40, "{seconds}");
    let log = agent.log();
    assert_eq!(log.len(), 2, "{log:?}");
    assert_eq!(log[0], "hub failed reason=no_connection waiting=1");
    // The first request with buckets has already taken some.
    assert!(log[1].starts_with("hub connected waiting="), "{log:?}");
    assert_ne!(log[1], "hub connected waiting=0");
}

thread_local! {
    /// The heap of this thread. Other tests run at the same time.
    static HEAP: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
}

struct Counting;

fn count(bytes: isize) {
    let now = HEAP.get() + bytes;
    HEAP.set(now);
    PEAK.set(PEAK.get().max(now));
}

// SAFETY: The system does the work. The numbers are plain cells, which need no memory.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size() as isize);
        unsafe { std::alloc::System.alloc(layout) }
    }

    unsafe fn dealloc(&self, memory: *mut u8, layout: Layout) {
        count(-(layout.size() as isize));
        unsafe { std::alloc::System.dealloc(memory, layout) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// The most bytes of heap since the last call, above `base`.
fn peak(base: isize) -> isize {
    PEAK.replace(HEAP.get()) - base
}

#[test]
fn after_60_hours_the_memory_is_small_and_there_is_one_hole() {
    let (mut agent, fake) = Agent::start("60 hours");
    // A PC with two graphics cards has 15 series.
    let pc = largest().0;
    agent.machine.0.metrics = pc.metrics;
    agent.machine.0.gpus = pc.gpus[..2].to_vec();
    agent.seconds(100);
    let base = HEAP.get();
    peak(base);

    fake.network.lock().unwrap().is_up = false;
    agent.hours(60);
    let outage = peak(base);
    assert!((7_000_000..9_000_000).contains(&outage), "{outage}");
    fake.network.lock().unwrap().is_up = true;
    let waiting = agent.outbox.waiting();
    agent.until_empty(60);
    let sending = peak(base);
    // The JSON of one request comes on top.
    assert!(sending < outage + 4_000_000, "{sending}");

    let found = joined(&fake.got());
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!((found[0].0, found[1].1), (1, agent.last));
    // In the outage a bucket had two samples.
    let lost = (found[1].0 - found[0].1 - 1) / 2;
    // The first line names a single one, and the later ones cover 10 minutes each.
    let log = agent.log();
    let dropped = log
        .iter()
        .filter_map(|line| line.strip_prefix("hub dropped buckets="));
    let dropped: Vec<u64> = dropped.map(|count| count.parse().unwrap()).collect();
    assert_eq!(dropped[..3], [1, 60, 60]);
    assert_eq!(dropped.len() as u64, lost.div_ceil(60));
    assert!(dropped.iter().sum::<u64>() <= lost);
    println!(
        "heap: {outage} bytes in the outage, {sending} while sending. {waiting} buckets waited, {lost} are lost"
    );
}

#[test]
fn buckets_that_go_while_a_request_is_out_do_not_take_others_along() {
    let (mut agent, fake) = Agent::start("by number");
    agent.seconds(1);
    // One sample for each bucket, until the oldest one has to go.
    let oldest = |outbox: &Outbox| outbox.look(1).2.first().map(|one| one.first_seq());
    while oldest(&agent.outbox).is_none_or(|first| first == 1) {
        agent.sample(10_000, 0);
    }
    // While the hub thinks, the sampling thread adds three buckets, so three old ones go.
    let outbox = agent.outbox.clone();
    let mut more = {
        let mut machine = Machine::new();
        machine.0.seq = 10_000_000;
        move || {
            for _ in 0..3 {
                let mut buckets = Buckets::default();
                buckets.sample(machine.next());
                outbox.put(None, buckets.close());
            }
        }
    };
    fake.react(move |got| {
        if !got.buckets.is_empty() {
            more();
        }
        reply(200, STORED)
    });
    agent.seconds(3);
    // The second to fourth bucket were already on their way.
    assert_eq!(agent.log()[1..], ["hub dropped buckets=1"]);
    assert_eq!(agent.sender.dropped.count, 3);
    let got = fake.got();
    assert!(got[1].buckets.is_empty());
    assert_eq!(got[2].buckets[0].0, 2);
    assert_eq!(got[3].buckets[0].0, got[2].buckets.last().unwrap().1 + 1);
}

#[test]
fn a_hub_that_refuses_everything_loses_nothing_and_is_asked_less_and_less() {
    // The log must not show any of this.
    let gossip = format!("{} {LOCAL} invented-name", "a".repeat(64));
    let error = |status, error: &str| {
        let body = format!(r#"{{"error":"{error}","more":"{gossip}"}}"#);
        Some(answer(status, &body))
    };
    let html = format!("<html>{gossip}</html>");
    let half = format!("HTTP/1.1 200 {gossip}\r\ncontent-length: 14\r\n\r\n{{\"rej");
    for (reason, bytes, is_last) in [
        ("unauthorized", error(401, "unauthorized"), false),
        ("too_large", error(413, "too_large"), false),
        ("hub_error", error(500, "failed"), false),
        ("hub_error", error(503, "failed"), false),
        (
            "unsupported_version",
            error(400, "unsupported_version"),
            false,
        ),
        ("bad_request", error(400, "bad_request"), false),
        ("bad_request", error(421, "wrong_host"), false),
        ("bad_reply", Some(answer(200, &html)), false),
        ("bad_reply", Some(answer(200, r#"{"rejected":-1}"#)), false),
        // The request had no bucket.
        ("bad_reply", Some(answer(200, r#"{"rejected":1}"#)), false),
        ("bad_reply", Some(answer(302, STORED)), false),
        ("bad_reply", Some(answer(204, "")), false),
        ("no_answer", Some(half.into()), true),
        ("no_answer", Some(Vec::new()), true),
        ("timeout", None, false),
    ] {
        let hub = FakeHub::start(move |_| match (&bytes, is_last) {
            (Some(bytes), false) => Answer::Bytes(bytes.clone()),
            (Some(bytes), true) => Answer::Last(bytes.clone()),
            (None, _) => Answer::Silence,
        });
        let clock = Arc::new(AtomicU64::new(0));
        let limit = match reason {
            // Even a busy computer has to bring the request to the hub in that time.
            "timeout" => Duration::from_millis(300),
            _ => LONG,
        };
        let system = OverNetwork::new(clock.clone(), limit);
        let mut agent = Agent::new(&format!("refuses {reason}"), clock, system);
        agent.pair(hub.address, LOCAL, 'a');
        agent.seconds(41);
        // Every try is a new connection, and its first request never has a bucket.
        let requests = hub.requests();
        let mut starts = requests.iter().map(|request| {
            let (ingest, _) = Ingest::read(&request.body).unwrap();
            assert!(ingest.buckets.is_empty());
            assert_eq!(ingest.sent_boot_ms, ingest.live.boot_ms);
            ingest.live.seq - 1
        });
        assert!(starts.by_ref().eq([0, 1, 3, 7, 15, 25, 35]), "{reason}");
        assert_eq!(hub.connections(), 7);
        assert_eq!(
            (agent.outbox.waiting(), agent.outbox.take_dropped()),
            (4, 0)
        );
        assert_eq!(agent.sender.max_body, BODY[1]);
        let line = format!("hub failed reason={reason} waiting=1");
        assert_eq!(agent.log(), [line]);
        fs::remove_dir_all(&agent.home.0).unwrap();
    }
}

#[test]
fn a_hub_that_takes_only_empty_requests_is_no_success() {
    let refusals: [fn() -> Result<Reply, Failure>; 5] = [
        || reply(500, r#"{"error":"failed"}"#),
        || reply(413, r#"{"error":"too_large"}"#),
        || Err(Failure::NoAnswer),
        || Err(Failure::Timeout),
        // More than the request had.
        || reply(200, r#"{"rejected":18446744073709551615}"#),
    ];
    let reasons = [
        "hub_error",
        "too_large",
        "no_answer",
        "timeout",
        "bad_reply",
    ];
    for (refuse, reason) in refusals.into_iter().zip(reasons) {
        let (mut agent, fake) = Agent::start(&format!("empty {reason}"));
        fake.network.lock().unwrap().is_up = false;
        agent.hours(10);
        fake.react(move |got| match got.buckets.is_empty() {
            true => reply(200, STORED),
            false => refuse(),
        });
        fake.network.lock().unwrap().is_up = true;
        // A new start for the waits and for the log.
        let log = Log::new(&agent.home.files().log);
        let (outbox, file) = (agent.outbox.clone(), agent.sender.token_file.clone());
        agent.sender = Sender::new(fake.clone(), outbox, file, log);
        fs::remove_file(agent.home.files().log).unwrap();
        let waiting = agent.outbox.waiting();
        agent.seconds(80);

        let got = fake.got();
        let (empty, full): (Vec<_>, Vec<_>) =
            got.into_iter().partition(|one| one.buckets.is_empty());
        // The second request on each connection has the buckets, a second after the first.
        assert_eq!(times(&empty), [0, 2, 5, 10, 19, 30, 41, 52, 63, 74]);
        assert!(full.iter().zip(&empty).all(|(full, empty)| {
            full.at_ms == empty.at_ms + 1_000 && full.connection == empty.connection
        }));
        // The limit halves each time down to the lowest one.
        let limits = [1_000_000, 500_000, 250_000, 125_000, 64_000, 64_000];
        for (one, limit) in full.iter().zip(limits) {
            assert!(
                (limit - 1_000..=limit).contains(&one.bytes),
                "{} {limit}",
                one.bytes
            );
            assert_eq!(one.buckets[0], (1, 2));
        }
        assert_eq!(agent.sender.max_body, BODY[0]);
        assert_eq!(agent.outbox.waiting(), waiting + 8);
        let log = agent.log();
        assert_eq!(log.len(), 1, "{log:?}");
        let start = format!("hub failed reason={reason} waiting=");
        assert!(log[0].starts_with(&start), "{log:?}");
    }
}

#[test]
fn a_hub_that_fails_with_long_requests_still_gets_everything() {
    let (mut agent, fake) = Agent::start("long requests");
    fake.network.lock().unwrap().is_up = false;
    agent.hours(24);
    fake.react(|got| match got.bytes > 200_000 {
        true => Err(Failure::Timeout),
        false => reply(200, STORED),
    });
    fake.network.lock().unwrap().is_up = true;
    agent.until_empty(600);
    let taken = fake.got().into_iter().filter(|got| got.bytes <= 200_000);
    let taken: Vec<_> = taken.collect();
    assert_eq!(joined(&taken), [(1, agent.last)]);
}

#[test]
fn one_bucket_goes_also_above_the_limit() {
    let (mut agent, fake) = Agent::start("one bucket");
    agent.seconds(9);
    agent.sender.max_body = 10;
    agent.sample(2_000, 0);
    agent.sample(10_000, 0);
    assert_eq!(agent.outbox.waiting(), 2);
    agent.turn();
    assert_eq!(joined(&fake.got()), [(1, 9)]);
    assert_eq!(agent.sender.max_body, 20);
    agent.seconds(1);
    assert_eq!(joined(&fake.got()), [(1, 10)]);
}

#[test]
fn a_wrong_own_address_sends_nothing() {
    let changed: &[&str] = &["100.64.0.3", "100.64.0.4"];
    for (reason, at, own, tailscale) in [
        ("address_changed", HUB, OWN, changed),
        ("no_tailscale", HUB, OWN, &[]),
        // A file that somebody changed. Agents use only the two normal addresses of a hub.
        ("bad_token_file", "192.0.2.1", OWN, &[OWN]),
        ("bad_token_file", "127.0.0.2", LOCAL, &[OWN]),
    ] {
        let (mut agent, fake) = Agent::start(&format!("address {reason}"));
        let tailscale = tailscale.iter().map(|one| one.parse().unwrap()).collect();
        fake.network.lock().unwrap().tailscale = tailscale;
        agent.pair(SocketAddrV4::new(at.parse().unwrap(), 7433), own, 'a');
        agent.seconds(20);
        assert_eq!(fake.network.lock().unwrap().tries, 0, "{reason}");
        let line = format!("hub failed reason={reason} waiting=1");
        assert_eq!(agent.log(), [line]);
        // Tailscale is back as it was.
        fake.network.lock().unwrap().tailscale = vec![OWN.parse().unwrap()];
        agent.pair(hub(), OWN, 'a');
        agent.seconds(10);
        assert_eq!(agent.log()[1..], ["hub connected waiting=0"]);
        fs::remove_dir_all(&agent.home.0).unwrap();
    }

    // Here only the connection itself shows its own address.
    let hub = FakeHub::start(|_| Answer::Silence);
    let clock = Arc::new(AtomicU64::new(0));
    let system = OverNetwork::new(clock.clone(), LONG);
    let mut agent = Agent::new("address after", clock, system);
    agent.pair(hub.address, "127.0.0.2", 'a');
    agent.seconds(20);
    // The hub sees a connection a little later than its caller.
    eventually(|| hub.connections() == 5);
    assert_eq!(hub.requests().len(), 0);
    assert_eq!(agent.log(), ["hub failed reason=wrong_network waiting=1"]);
}

#[test]
fn a_broken_token_file_is_a_failure_and_a_good_one_ends_it_at_once() {
    let (mut agent, fake) = Agent::start("broken file");
    fs::write(&agent.sender.token_file, "invented").unwrap();
    agent.seconds(16);
    assert_eq!(fake.network.lock().unwrap().tries, 0);
    agent.pair(hub(), OWN, 'a');
    agent.seconds(2);
    assert_eq!(joined(&fake.got()), [(1, 10)]);
    assert_eq!(
        agent.log(),
        [
            "hub failed reason=bad_token_file waiting=1",
            "hub connected waiting=0",
        ]
    );
}

#[test]
fn after_a_sleep_the_request_has_the_new_clock_and_a_new_connection() {
    let (mut agent, fake) = Agent::start("sleep");
    agent.seconds(3);
    // Sleep between a failure and the next try.
    fake.react(|_| Err(Failure::NoAnswer));
    agent.seconds(1);
    agent.sample(500, 600_000);
    agent.turn();
    let got = fake.got();
    assert_eq!(got[4].sent_boot_ms, got[3].sent_boot_ms + 600_500);
    // The bucket from before the sleep waits for the second request.
    assert!(got[4].buckets.is_empty());

    // Sleep while everything is fine.
    fake.react(|_| reply(200, STORED));
    agent.seconds(4);
    let before = fake.got();
    agent.sample(1_000, 14_000);
    agent.turn();
    agent.sample(1_000, 14_001);
    agent.turn();
    agent.seconds(1);
    let got = fake.got();
    let connection = before.last().unwrap().connection;
    let after: Vec<_> = got[before.len()..]
        .iter()
        .map(|one| one.connection)
        .collect();
    assert_eq!(after, [connection, connection + 1, connection + 1]);
    assert!(got[before.len() + 1].buckets.is_empty());
    let last = agent.outbox.waiting();
    assert_eq!(last, 0);
    assert_eq!(joined(&got).len(), 1);
}

#[test]
fn the_log_counts_rejected_buckets_and_repeats_itself_rarely() {
    let (mut agent, fake) = Agent::start("rejected");
    fake.react(|got| match got.buckets.is_empty() {
        true => reply(200, STORED),
        false => reply(200, r#"{"rejected":1}"#),
    });
    // The buckets close at 11, 21 and so on.
    agent.seconds(611);
    assert_eq!(
        agent.log(),
        [
            "hub connected waiting=0",
            "hub rejected buckets=1",
            "hub rejected buckets=60"
        ]
    );
    // Sending them again would not help.
    assert_eq!(agent.outbox.waiting(), 0);
}

#[test]
fn a_short_failure_is_not_in_the_log_and_each_reason_of_a_long_one_is_there_once() {
    let (mut agent, fake) = Agent::start("log");
    agent.seconds(5);
    fake.react(|_| Err(Failure::NoAnswer));
    // The tries come after 0, 1, 3 and 7 seconds.
    agent.seconds(9);
    fake.react(|_| reply(200, STORED));
    agent.seconds(10);
    assert_eq!(agent.log(), ["hub connected waiting=0"]);

    let mut tries = 0;
    fake.react(move |_| {
        tries += 1;
        Err([Failure::NoAnswer, Failure::Timeout][tries % 2])
    });
    agent.seconds(100);
    fake.react(|_| reply(200, STORED));
    agent.seconds(30);
    let log = agent.log();
    let words: Vec<_> = log
        .iter()
        .map(|line| line.split(" waiting").next().unwrap())
        .collect();
    assert_eq!(
        words,
        [
            "hub connected",
            "hub failed reason=timeout",
            "hub failed reason=no_answer",
            "hub connected",
        ]
    );
}

fn eventually(mut look: impl FnMut() -> bool) {
    let start = Instant::now();
    while !look() {
        assert!(start.elapsed() < Duration::from_secs(20), "it never came");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_hub_that_hangs_never_stops_the_samples() {
    let (home, file) = new_home("hangs");
    pair(&file, hub(), OWN, 'a');
    let fake = Fake::new(Arc::default());
    let (release, held) = mpsc::channel::<()>();
    fake.react(move |_| {
        // Until the test drops the other end.
        let _ = held.recv();
        reply(200, STORED)
    });
    let system = fake.clone();
    let mut sending = Sending::start(file, Log::new(&home.files().log), move || system);
    let mut machine = Machine::new();
    let mut sample = || {
        let sample = machine.next();
        fake.clock.store(sample.boot_ms, SeqCst);
        sending.sample(Box::new(sample.clone())).unwrap();
        sample.seq
    };
    // The request goes out and holds the network. If a sample waited for it, the test would
    // hang too.
    sample();
    eventually(|| fake.network.try_lock().is_err());
    for _ in 0..1_000 {
        sample();
    }
    assert!(fake.network.try_lock().is_err());
    drop(release);
    let mut last = 0;
    eventually(|| {
        last = sample();
        let buckets = joined(&fake.got());
        buckets.len() == 1 && buckets[0].0 == 1 && buckets[0].1 > 1_000
    });
    assert!(last > 1_001);
}

#[test]
fn a_pause_sends_the_last_bucket_and_then_only_that_it_lasts() {
    let (home, file) = new_home("pause");
    pair(&file, hub(), OWN, 'a');
    let fake = Fake::new(Arc::default());
    let system = fake.clone();
    let mut sending = Sending::start(file, Log::new(&home.files().log), move || system);
    let mut machine = Machine::new();
    let mut requests = 0;
    let mut arrives = || {
        requests += 1;
        eventually(|| fake.got().len() == requests);
        fake.got().pop().unwrap()
    };
    // A pause before the first sample is nothing for the hub. If it were, its request would be the first
    // one, without a sample or with the wrong one.
    for _ in 0..3 {
        sending.paused().unwrap();
    }
    sending.resumed(5_000);
    for seq in 1..=15 {
        let sample = machine.next();
        fake.clock.store(sample.boot_ms, SeqCst);
        sending.sample(Box::new(sample.clone())).unwrap();
        let got = arrives();
        assert_eq!((got.live, got.paused), (seq, false));
    }
    // One request for each second, all over the same connection and only the first one with a bucket.
    for second in 0..30 {
        fake.clock.fetch_add(1_000, SeqCst);
        sending.paused().unwrap();
        let got = arrives();
        assert_eq!((got.live, got.paused, got.connection), (15, true, 1));
        assert_eq!(got.sent_boot_ms, fake.clock.load(SeqCst));
        assert_eq!(got.buckets.is_empty(), second > 0);
        assert_eq!(joined(&fake.got()), [(1, 15)]);
    }
    thread::sleep(Duration::from_millis(100));
    assert_eq!(fake.got().len(), 45);

    sending.resumed(30_000);
    let sample = machine.after(31_000, 0);
    fake.clock.store(sample.boot_ms, SeqCst);
    sending.sample(Box::new(sample.clone())).unwrap();
    let got = arrives();
    assert_eq!((got.live, got.paused, got.connection), (16, false, 1));
    assert_eq!(log_lines(&home), ["hub connected waiting=0"]);
}

#[test]
fn a_hub_that_is_away_gets_the_last_bucket_still_in_the_pause() {
    let (mut agent, fake) = Agent::start("away in a pause");
    agent.seconds(15);
    let last = agent.machine.0.seq;
    fake.network.lock().unwrap().is_up = false;
    agent.pause(60);
    let (tries, before) = {
        let network = fake.network.lock().unwrap();
        (network.tries, network.got.len())
    };
    // The waits are 1, 2, 4, 8 and then 10 seconds, as without a pause.
    assert!((7..=9).contains(&tries), "{tries}");
    assert_eq!((before, agent.outbox.waiting()), (15, 1));
    fake.network.lock().unwrap().is_up = true;
    agent.pause(15);
    assert_eq!((agent.last, agent.outbox.waiting()), (last, 0));
    let got = fake.got();
    assert_eq!(joined(&got), [(1, last)]);
    assert!(got.len() > 17);
    assert!(got[15..].iter().all(|one| one.paused && one.live == last));
}

#[test]
fn the_samples_end_with_the_sender() {
    let (home, file) = new_home("ended");
    let log = Log::new(&home.files().log);
    // This ends the thread like a panic, but another test watches the messages of panics.
    let system = || -> Fake { std::panic::resume_unwind(Box::new(())) };
    let mut sending = Sending::start(file, log, system);
    let mut machine = Machine::new();
    eventually(|| {
        let result = sending.sample(Box::new(machine.next().clone()));
        result == Err("The part that sends to the hub has stopped.")
    });
}

/// The most that an honest agent can send: 64 graphics cards, texts that fill the buffers of
/// the collectors with the letters that need the most room in JSON, and long numbers.
fn largest() -> Machine {
    const AT: u64 = MAX_WHOLE;
    // 16 digits and an exponent.
    const LONG: f64 = 1.234_567_890_123_456_7e-100;
    let window = SampleWindow::between(moment(AT - 1_000), moment(AT)).unwrap();
    let text = |units, source| Fact {
        value: "\u{1}".repeat(units),
        source,
    };
    let whole = |unit, source| Some(Metric::measured(MAX_WHOLE, unit, source, AT));
    let mut machine = Machine::new();
    machine.0.platform = Platform::Windows;
    machine.0.run_id = "0123456789abcdef".repeat(2);
    machine.0.device.os_version = Some(text(32, Source::WINDOWS_SYSTEM_INFO));
    // The registry gives up to 255 letters, and the driver of a card up to 259.
    machine.0.device.model = Some(text(255, Source::WINDOWS_REGISTRY));
    machine.0.device.cpu_name = Some(text(255, Source::WINDOWS_REGISTRY));
    let estimated = Some(Metric::estimated_over(
        LONG,
        Unit::Watts,
        Source::WINDOWS_PDH,
        window,
    ));
    machine.0.metrics = Metrics {
        cpu_usage: Some(Metric::measured_over(
            LONG,
            Unit::Percent,
            Source::WINDOWS_PDH,
            window,
        )),
        cpu_logical_cores: whole(Unit::Count, Source::WINDOWS_SYSTEM_INFO),
        cpu_physical_cores: whole(Unit::Count, Source::WINDOWS_SYSTEM_INFO),
        cpu_power: estimated.clone(),
        memory_total: whole(Unit::Bytes, Source::WINDOWS_MEMORY),
        memory_used: whole(Unit::Bytes, Source::WINDOWS_MEMORY),
        uptime: whole(Unit::Seconds, Source::WINDOWS_TICK_COUNT),
        gpu_count: Some(Metric::measured(
            64,
            Unit::Count,
            Source::WINDOWS_D3DKMT,
            AT,
        )),
        processor_power: estimated,
        page_file_used: whole(Unit::Bytes, Source::WINDOWS_PAGE_FILE),
        ..Metrics::default()
    };
    let gpu = |number| Gpu {
        key: format!("0000:{number:02x}:1f.7#4294967295"),
        name: Some(text(259, Source::WINDOWS_D3DKMT)),
        metrics: GpuMetrics {
            busiest_engine_usage: Some(Metric::measured_over(
                LONG,
                Unit::Percent,
                Source::WINDOWS_PDH,
                window,
            )),
            vram_used: whole(Unit::Bytes, Source::WINDOWS_PDH),
            vram_total: whole(Unit::Bytes, Source::WINDOWS_D3DKMT),
            temperature: Some(Metric::measured(
                1.0 / 3.0,
                Unit::Celsius,
                Source::WINDOWS_D3DKMT,
                AT,
            )),
            fan_speed: Some(Metric::measured(
                u16::MAX.into(),
                Unit::Rpm,
                Source::WINDOWS_D3DKMT,
                AT,
            )),
            board_power: Some(Metric::measured(
                LONG,
                Unit::Watts,
                Source::WINDOWS_NVML,
                AT,
            )),
            ..GpuMetrics::default()
        },
    };
    machine.0.gpus = (0..MAX_GPUS).map(gpu).collect();
    // A name has no control characters, so no letter in it needs more than four bytes.
    let program = |number: usize| Program {
        name: "\u{10348}".repeat(63) + &number.to_string(),
        cpu_percent: LONG,
        memory_bytes: MAX_WHOLE,
    };
    let programs: Vec<_> = (0..MAX_PROGRAMS).map(program).collect();
    machine.0.programs = Some(Programs::Measured {
        source: Source::WINDOWS_PROCESS_LIST,
        scope: Scope::MACHINE,
        window_start_unix_ms: AT - 1_000,
        observed_at_unix_ms: AT,
        by_cpu: programs.clone(),
        by_memory: programs,
    });
    machine
}

fn moment(ms: u64) -> Moment {
    Moment {
        unix_ms: ms,
        clocks: Clocks {
            boot_ms: ms,
            awake_ms: ms,
        },
    }
}

#[test]
fn the_largest_honest_bucket_and_sample_stay_below_the_limit_of_the_hub() {
    let mut machine = largest();
    let mut buckets = Buckets::default();
    let mut closed = None;
    // The numbers are as long as they can get.
    let boot_ms = MAX_WHOLE - 1_000_000;
    (machine.0.boot_ms, machine.0.awake_ms) = (boot_ms, boot_ms);
    machine.0.seq = boot_ms;
    while closed.is_none() {
        closed = buckets.sample(machine.after(1_000, 0));
    }
    assert_eq!(violations(&machine.0), [""; 0]);
    let closed = Arc::new(closed.unwrap());
    assert_eq!(closed.to_wire().series.len(), 5 + 5 * MAX_GPUS);
    let ingest = Ingest {
        sent_at_unix_ms: unix_ms(),
        sent_boot_ms: machine.0.boot_ms,
        paused: true,
        live: machine.0.clone(),
        buckets: Vec::new(),
    };
    let (body, count) = write_body(&ingest, &[closed.clone(), closed.clone()], BODY[0]);
    assert_eq!(count, 1);
    let bucket = serde_json::to_vec(&closed.to_wire()).unwrap().len();
    let sample = serde_json::to_vec(&machine.0).unwrap().len();
    println!("largest bucket: {bucket} bytes, largest sample: {sample} bytes");
    assert!(bucket < MAX_SNAPSHOT_BYTES && sample < MAX_SNAPSHOT_BYTES);
    // The hub reads both and drops nothing.
    let (read, broken) = Ingest::read(&body).unwrap();
    assert_eq!((read.buckets, broken), (vec![closed.to_wire()], 0));
    assert!(read.live == machine.0);
}

/// The real hub, the real network and the real boot clock of the test.
#[cfg(any(target_os = "macos", target_os = "windows"))]
#[test]
fn the_real_hub_stores_the_buckets_of_the_sender() {
    use super::super::files::private_file;
    use t3th3r_hub::database::{self, open_and_migrate};
    use t3th3r_hub::pairing::new_code;
    use t3th3r_hub::server::{Listen, run};
    use t3th3r_proto::v2::{PairRequest, Paired};

    let clock = Arc::new(AtomicU64::new(0));
    let system = OverNetwork::new(clock.clone(), LONG);
    let mut agent = Agent::new("real hub", clock, system);
    let database = agent.home.0.join("hub.db");
    drop(private_file().write(true).open(&database).unwrap());
    let db = open_and_migrate(&database).unwrap();
    let (line, lines) = mpsc::channel();
    // It never ends by itself. The end of the test process also ends this thread.
    thread::spawn(move || {
        let listen = Listen::Only(vec![format!("{LOCAL}:0").parse().unwrap()]);
        run(
            db,
            listen,
            || 0,
            move |text| drop(line.send(text.to_string())),
            |_, _| (),
        )
    });
    let next_line = || lines.recv_timeout(Duration::from_secs(20)).unwrap();
    assert!(next_line().starts_with("started "));
    let listening = next_line();
    let port = listening.strip_prefix("listening port=").unwrap();
    let port = port.strip_suffix(" tailscale=no").unwrap();
    let address: SocketAddrV4 = format!("{LOCAL}:{port}").parse().unwrap();

    // As `agent pair` does it.
    let mut db = database::open(&database).unwrap();
    let request = PairRequest {
        code: new_code(&mut db, false, unix_ms()).unwrap(),
        node_id: "0123456789abcdef".repeat(2),
        name: "Invented".into(),
    };
    let request = serde_json::to_vec(&request).unwrap();
    let mut connection = Connection::open(address, |own| own.is_loopback())
        .ok()
        .unwrap();
    let reply = connection.post("/v1/pair", None, &request).ok().unwrap();
    assert_eq!(reply.status, 200);
    let paired: Paired = serde_json::from_slice(&reply.body).unwrap();
    let pairing = Pairing {
        hub: address,
        own: connection.own,
        token: paired.token,
    };
    let file = Replacement::new(&agent.sender.token_file).unwrap();
    pairing.write(file).unwrap();

    agent.seconds(35);
    assert_eq!(agent.outbox.waiting(), 0);
    assert_eq!(agent.log(), ["hub connected waiting=0"]);
    let text = |query: &str| -> String { db.query_row(query, [], |row| row.get(0)).unwrap() };
    assert_eq!(
        text(
            "SELECT group_concat(first_seq || '-' || last_seq || ' ' || run_id, ', ') FROM buckets"
        ),
        "1-10 invented-run, 11-20 invented-run, 21-30 invented-run"
    );
    for table in ["p10", "p300"] {
        assert_eq!(
            text(&format!(
                "SELECT metric || ' ' || source || ' ' || sum(n) || ' ' || sum(sum)
                 FROM {table} JOIN series ON id = series GROUP BY series"
            )),
            "cpu_usage mach_cpu 30 750.0"
        );
    }
    // The hub does not know this token, and it says so.
    agent.pair(address, LOCAL, 'c');
    agent.seconds(20);
    assert_eq!(
        agent.log()[1..],
        ["hub failed reason=unauthorized waiting=2"]
    );
}
