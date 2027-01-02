//! Sends the newest sample and the waiting buckets to the hub, on a thread of its own.

use super::buckets::{Buckets, Closed};
use super::client::{Connection, Failure, Reply};
use super::log::Log;
use super::outbox::Outbox;
use super::token::Pairing;
use crate::net::in_tailscale_range;
use std::mem;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use t3th3r_proto::v2::{Collector, Ingest, Problem, Snapshot, Stored, unix_ms};

/// The waits after a failure begin with the first one and double up to the second.
const WAITS_MS: [u64; 2] = [1_000, 10_000];
/// A try may come so much before its time. Otherwise a sample that is a little early would leave it
/// to the next one, a whole second later.
const EARLY_MS: u64 = 500;
/// After so much time without an answer the hub has probably closed the connection.
const SILENCE_MS: u64 = 15_000;
/// The limits for the body of a request. It begins with the larger one.
const BODY: [usize; 2] = [64_000, 1_000_000];
/// No request has room for more buckets, not even without a series in them.
const MOST: usize = 6_000;
/// The log says nothing about a shorter failure.
const PATIENCE_MS: u64 = 10_000;
/// How long a line that can repeat waits for the next time.
const PAUSE_MS: u64 = 600_000;

/// The clock and the network of the system. Tests use invented ones.
pub trait System {
    type Connection;

    /// The boot clock. An `Instant` would leave out the sleep of a Mac.
    fn boot_ms(&self) -> u64;
    fn own_tailscale(&self) -> Vec<Ipv4Addr>;
    /// Connects from this address of the machine and from no other.
    fn connect(&mut self, hub: SocketAddrV4, own: Ipv4Addr) -> Result<Self::Connection, Failure>;
    fn post(
        &mut self,
        hub: &mut Self::Connection,
        token: &str,
        body: &[u8],
    ) -> Result<Reply, Failure>;
}

/// The collector only gives the time. Nobody opens it.
pub struct Native<C> {
    pub clock: C,
    pub own_tailscale: fn() -> Vec<Ipv4Addr>,
}

impl<C: Collector> System for Native<C> {
    type Connection = Connection;

    fn boot_ms(&self) -> u64 {
        // Without its clocks the agent ends anyway.
        self.clock.clocks().expect("the system has clocks").boot_ms
    }

    fn own_tailscale(&self) -> Vec<Ipv4Addr> {
        (self.own_tailscale)()
    }

    fn connect(&mut self, hub: SocketAddrV4, own: Ipv4Addr) -> Result<Connection, Failure> {
        Connection::open(hub, |address| address == own)
    }

    fn post(&mut self, hub: &mut Connection, token: &str, body: &[u8]) -> Result<Reply, Failure> {
        hub.post("/v1/ingest", Some(token), body)
    }
}

/// What the sampling thread needs. None of its calls waits for the network.
pub struct Sending {
    buckets: Buckets,
    outbox: Arc<Outbox>,
    thread: JoinHandle<()>,
}

impl Sending {
    /// Starts the thread. It makes its system itself, because a collector stays on one thread.
    pub fn start<S: System>(
        token_file: PathBuf,
        log: Log,
        system: impl FnOnce() -> S + Send + 'static,
    ) -> Self {
        let outbox = Arc::new(Outbox::default());
        let own = outbox.clone();
        let thread = thread::spawn(move || {
            let mut sender = Sender::new(system(), own.clone(), token_file, log);
            // Only news wakes it, and in a pause that is each second too. So a computer that hangs in a
            // driver looks offline.
            loop {
                own.wait();
                sender.turn();
            }
        });
        Self {
            buckets: Buckets::default(),
            outbox,
            thread,
        }
    }

    /// An error means that nobody sends any more. Then the process should end, and the system
    /// starts it again.
    pub fn sample(&mut self, snapshot: Box<Snapshot>) -> Result<(), &'static str> {
        let closed = self.buckets.sample(&snapshot);
        self.put(Some(snapshot), closed)
    }

    /// Call it at each second of a pause, so that the hub knows why no sample comes. An error is the same
    /// as for a sample.
    pub fn paused(&mut self) -> Result<(), &'static str> {
        // Only the first one has a bucket.
        let closed = self.buckets.close();
        self.put(None, closed)
    }

    fn put(&self, live: Option<Box<Snapshot>>, closed: Option<Closed>) -> Result<(), &'static str> {
        self.outbox.put(live, closed);
        if self.thread.is_finished() {
            return Err("The part that sends to the hub has stopped.");
        }
        Ok(())
    }

    /// Whether this machine has a hub. The thread finds it out with each sample.
    pub fn is_paired(&self) -> bool {
        self.outbox.is_paired()
    }

    /// Call it at the end of a pause, before the next sample.
    pub fn resumed(&mut self, paused_ms: u64) {
        self.buckets.resumed(paused_ms);
    }
}

struct Sender<S: System> {
    system: S,
    outbox: Arc<Outbox>,
    token_file: PathBuf,
    log: Log,
    /// What the file said the last time.
    pairing: Result<Option<Pairing>, Failure>,
    connection: Option<S::Connection>,
    /// When the last answer came. All times here are of the boot clock.
    answered_ms: u64,
    next_try_ms: u64,
    wait_ms: u64,
    max_body: usize,
    failing_since_ms: Option<u64>,
    /// The failures since the last delivery or pairing that are in the log.
    logged: Vec<Failure>,
    /// Whether the log should say when the hub takes something again.
    is_news: bool,
    dropped: Rare,
    rejected: Rare,
}

/// A number that the log shows at most every 10 minutes.
#[derive(Default)]
struct Rare {
    count: u64,
    logged_ms: Option<u64>,
}

impl Rare {
    /// Gives the number if it is time for a line.
    fn add(&mut self, count: u64, now_ms: u64) -> Option<u64> {
        self.count += count;
        let is_due = self.logged_ms.is_none_or(|last| now_ms - last >= PAUSE_MS);
        if self.count == 0 || !is_due {
            return None;
        }
        self.logged_ms = Some(now_ms);
        Some(mem::take(&mut self.count))
    }
}

impl<S: System> Sender<S> {
    fn new(system: S, outbox: Arc<Outbox>, token_file: PathBuf, log: Log) -> Self {
        Self {
            system,
            outbox,
            token_file,
            log,
            pairing: Ok(None),
            connection: None,
            answered_ms: 0,
            next_try_ms: 0,
            wait_ms: 0,
            max_body: BODY[1],
            failing_since_ms: None,
            logged: Vec::new(),
            is_news: true,
            dropped: Rare::default(),
            rejected: Rare::default(),
        }
    }

    /// Sends one request, if it is time for one. Call it after each news.
    fn turn(&mut self) {
        let now = self.system.boot_ms();
        if let Some(count) = self.dropped.add(self.outbox.take_dropped(), now) {
            self.log.write(&format!("hub dropped buckets={count}"));
        }
        let was_gone = self.pairing == Ok(None);
        let pairing = Pairing::read(&self.token_file);
        if pairing != self.pairing {
            self.pairing = pairing.clone();
            self.connection = None;
            self.next_try_ms = 0;
            self.wait_ms = 0;
            self.failing_since_ms = None;
            self.logged.clear();
        }
        // Without a file there is no hub. But Windows can miss it for a moment while it is
        // replaced, and that must not cost the buckets.
        let pairing = pairing.transpose();
        self.outbox.set_paired(pairing.is_some() || !was_gone);
        let Some(pairing) = pairing else {
            return;
        };
        if now + EARLY_MS < self.next_try_ms {
            return;
        }
        if now - self.answered_ms > SILENCE_MS {
            self.connection = None;
        }
        let mut sent = None;
        let answer = pairing.and_then(|pairing| self.send(&pairing, &mut sent));
        // The request can have taken a long time.
        let now = self.system.boot_ms();
        match answer {
            Ok(rejected) => {
                self.answered_ms = now;
                if let Some(count) = self.rejected.add(rejected, now) {
                    self.log.write(&format!("hub rejected buckets={count}"));
                }
                if let Some(sent) = sent {
                    self.outbox.forget(sent);
                }
                // An empty request says nothing about the buckets that still wait.
                if sent.is_some() || self.outbox.waiting() == 0 {
                    self.delivered();
                }
            }
            Err(problem) => self.failed(problem, sent.is_some(), now),
        }
    }

    /// Sends one request and gives the number of rejected buckets. `sent` gets the first sample of
    /// the last bucket in the request, also if it fails.
    fn send(&mut self, pairing: &Pairing, sent: &mut Option<u64>) -> Result<u64, Failure> {
        let (connection, most) = match &mut self.connection {
            Some(open) => (open, MOST),
            // The first request has no buckets. So the answer to a bad token cannot get lost behind
            // a long body, and a hub that is not there costs no work.
            none => (none.insert(connect(&mut self.system, pairing)?), 0),
        };
        let (live, paused, buckets) = self.outbox.look(most);
        // The hub rejects a bucket that ends after this clock, so read it after the buckets.
        let ingest = Ingest {
            sent_at_unix_ms: unix_ms(),
            sent_boot_ms: self.system.boot_ms(),
            paused,
            live: (*live).clone(),
            buckets: Vec::new(),
        };
        let (body, count) = write_body(&ingest, &buckets, self.max_body);
        *sent = buckets[..count].last().map(|one| one.first_seq());
        let reply = self.system.post(connection, &pairing.token, &body)?;
        read_answer(&reply, count)
    }

    fn delivered(&mut self) {
        self.wait_ms = 0;
        self.max_body = (self.max_body * 2).min(BODY[1]);
        self.failing_since_ms = None;
        self.logged.clear();
        if mem::take(&mut self.is_news) {
            let waiting = self.outbox.waiting();
            self.log.write(&format!("hub connected waiting={waiting}"));
        }
    }

    fn failed(&mut self, problem: Failure, had_buckets: bool, now: u64) {
        self.connection = None;
        self.wait_ms = (self.wait_ms * 2).clamp(WAITS_MS[0], WAITS_MS[1]);
        self.next_try_ms = now + self.wait_ms;
        if had_buckets {
            self.max_body = (self.max_body / 2).max(BODY[0]);
        }
        let since = *self.failing_since_ms.get_or_insert(now);
        if now - since >= PATIENCE_MS && !self.logged.contains(&problem) {
            let waiting = self.outbox.waiting();
            self.log
                .write(&format!("hub failed reason={problem} waiting={waiting}"));
            self.logged.push(problem);
            self.is_news = true;
        }
    }
}

/// Connects only to a hub on this computer, or to one in the Tailscale network in which this
/// machine paired. Another network can use the same addresses, and it must not get the token.
pub fn connect<S: System>(system: &mut S, pairing: &Pairing) -> Result<S::Connection, Failure> {
    let hub = *pairing.hub.ip();
    if in_tailscale_range(hub) {
        let own = system.own_tailscale();
        if own.is_empty() {
            return Err(Failure::NoTailscale);
        }
        if !own.contains(&pairing.own) {
            return Err(Failure::AddressChanged);
        }
    } else if hub != Ipv4Addr::LOCALHOST {
        return Err(Failure::BadTokenFile);
    }
    system.connect(pairing.hub, pairing.own)
}

/// Adds the oldest buckets as long as the body stays within the limit, but at least one. Also gives
/// their number.
fn write_body(ingest: &Ingest, buckets: &[Arc<Closed>], limit: usize) -> (Vec<u8>, usize) {
    let json = "a sample and a bucket are plain JSON";
    let mut body = serde_json::to_vec(ingest).expect(json);
    // The list of the buckets comes last and is still empty.
    body.truncate(body.len() - "]}".len());
    let mut count = 0;
    for closed in buckets {
        let bucket = serde_json::to_vec(&closed.to_wire()).expect(json);
        if count > 0 {
            if body.len() + ",".len() + bucket.len() + "]}".len() > limit {
                break;
            }
            body.push(b',');
        }
        body.extend(bucket);
        count += 1;
    }
    body.extend(b"]}");
    (body, count)
}

/// The number of buckets that the hub rejected. It cannot be more than the request had.
fn read_answer(reply: &Reply, count: usize) -> Result<u64, Failure> {
    let is_version = || {
        let problem = serde_json::from_slice::<Problem>(&reply.body);
        problem.is_ok_and(|problem| problem.error == "unsupported_version")
    };
    Err(match reply.status {
        200 => match serde_json::from_slice::<Stored>(&reply.body) {
            Ok(stored) if stored.rejected <= count as u64 => return Ok(stored.rejected),
            _ => Failure::BadReply,
        },
        400 if is_version() => Failure::UnsupportedVersion,
        401 => Failure::Unauthorized,
        413 => Failure::TooLarge,
        400..=499 => Failure::BadRequest,
        500..=599 => Failure::HubError,
        _ => Failure::BadReply,
    })
}

#[cfg(test)]
mod tests;
