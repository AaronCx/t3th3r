//! Asks the model servers on a thread of its own, each one at its time.

use super::ports;
use crate::visit::{self, Outcome, Port, Seen};
use std::cell::Cell;
use std::io;
use std::mem;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use t3th3r_adapters::{Allowed, Failure, Http, Reply};
use t3th3r_proto::v2::{Collector, Reason, Servers};

/// Between the beginnings of two questions, whatever servers they go to.
const APART_MS: u64 = 500;
/// A visit may come so much before its time. Otherwise 10 seconds could become 11.
const EARLY_MS: u64 = 500;
/// From one list of a server to the next.
const LIST_MS: u64 = 10_000;
/// How often a server has to say again who it is and how many models are on the disk.
const LOOK_MS: u64 = 300_000;
/// So long a server may load without a list. Ollama itself gives up a load that does not move for so long.
const LOADING_MS: u64 = 300_000;
/// Another port goes before a good server only if it has been due for so much longer.
const BEHIND_MS: u64 = 30_000;
/// How long another program has its peace.
const STRANGER_MS: u64 = 600_000;
/// So long after it was closed, a server leaves the list, unless somebody added its port.
const GONE_MS: u64 = 600_000;
/// With so much time between two samples the computer slept.
const GAP_MS: u64 = 10_000;

/// The clock and the ports of the computer. Tests use invented ones.
pub trait System: visit::System {
    fn wait(&self, time: Duration);
    /// The ports that somebody added. None if there is no file.
    fn added(&self) -> io::Result<Option<Vec<u16>>>;
    /// The usual ports of the servers that can be here. See `visit::usual`.
    fn usual(&self) -> Vec<u16>;
}

/// The collector only gives the time. Nobody opens it.
pub struct Native<C> {
    pub clock: C,
    /// The file with the added ports.
    pub ports: PathBuf,
    pub home: Option<PathBuf>,
}

impl<C: Collector> visit::System for Native<C> {
    fn boot_ms(&self) -> u64 {
        visit::Native(&self.clock).boot_ms()
    }

    fn open(&self, port: u16, allowed: &'static [Allowed]) -> Box<dyn Http> {
        visit::Native(&self.clock).open(port, allowed)
    }
}

impl<C: Collector> System for Native<C> {
    fn wait(&self, time: Duration) {
        thread::sleep(time);
    }

    fn added(&self) -> io::Result<Option<Vec<u16>>> {
        ports::read(&self.ports)
    }

    fn usual(&self) -> Vec<u16> {
        visit::usual(self.home.as_deref())
    }
}

/// What the sampling thread needs. None of its calls waits for a server.
pub struct Asking {
    board: Arc<Board>,
    thread: JoinHandle<()>,
}

impl Asking {
    /// Starts the thread. It makes its system itself, because a collector stays on one thread.
    pub fn start<S: System + 'static>(system: impl FnOnce() -> S + Send + 'static) -> Self {
        let board = Arc::<Board>::default();
        let own = board.clone();
        let thread = thread::spawn(move || {
            let mut asker = Asker::new(system(), own.clone());
            loop {
                own.wait();
                while asker.step() {}
            }
        });
        Self { board, thread }
    }

    /// The newest list, for a snapshot with these two times. `may` says whether the thread may ask, or what stands in
    /// the snapshot instead.
    pub fn sample(&self, unix_ms: u64, boot_ms: u64, may: Result<(), Reason>) -> Servers {
        let is_over = self.thread.is_finished();
        self.board.sample(is_over, unix_ms, boot_ms, may)
    }

    /// Call it at each second of a pause.
    pub fn paused(&self) {
        self.board.pause();
    }
}

/// What lies between the two threads. Nobody holds the lock during a question.
#[derive(Default)]
struct Board {
    state: Mutex<State>,
    news: Condvar,
}

struct State {
    may: Result<(), Reason>,
    era: Era,
    /// The boot clock of the last sample. None in a pause.
    sampled_ms: Option<u64>,
    /// The newest list of this era.
    seen: Option<Vec<Seen>>,
    has_news: bool,
}

/// In a new one everything is asked again, and no list of the old one counts.
#[derive(Clone, Copy, Default, PartialEq)]
struct Era {
    /// Counts how often `may` has changed. After that no server of before is known any more.
    starts: u64,
    /// Counts the times that the computer slept. The servers stay known.
    sleeps: u64,
}

impl Default for State {
    fn default() -> Self {
        Self {
            may: Err(Reason::NOT_YET),
            era: Era::default(),
            sampled_ms: None,
            seen: None,
            has_news: false,
        }
    }
}

impl Board {
    fn sample(
        &self,
        is_over: bool,
        unix_ms: u64,
        boot_ms: u64,
        may: Result<(), Reason>,
    ) -> Servers {
        let state = self.tell(may, Some(boot_ms));
        let reason = match (&state.may, &state.seen) {
            (Err(reason), _) => reason.clone(),
            _ if is_over => Reason::READ_FAILED,
            (_, None) => Reason::NOT_YET,
            (_, Some(seen)) => return Servers::of(seen.iter().map(|one| one.at(unix_ms, boot_ms))),
        };
        Servers::Unavailable { reason }
    }

    fn pause(&self) {
        drop(self.tell(Err(Reason::NOT_YET), None));
    }

    /// Writes down what the sampling thread knows, and wakes the other one.
    fn tell(&self, may: Result<(), Reason>, sampled_ms: Option<u64>) -> MutexGuard<'_, State> {
        let mut state = self.state.lock().unwrap();
        let times = sampled_ms.zip(state.sampled_ms);
        let slept = times.is_some_and(|(now, then)| now.saturating_sub(then) > GAP_MS);
        let era = Era {
            starts: state.era.starts + u64::from(state.may != may),
            sleeps: state.era.sleeps + u64::from(slept),
        };
        if state.era != era {
            state.era = era;
            state.seen = None;
        }
        state.may = may;
        state.sampled_ms = sampled_ms;
        state.has_news = true;
        self.news.notify_one();
        state
    }

    /// Waits until the sampling thread has said something new.
    fn wait(&self) {
        let state = self.state.lock().unwrap();
        let state = self.news.wait_while(state, |state| !state.has_news);
        state.unwrap().has_news = false;
    }

    /// None if nobody may ask.
    fn era(&self) -> Option<Era> {
        let state = self.state.lock().unwrap();
        state.may.is_ok().then_some(state.era)
    }

    fn publish(&self, era: Era, seen: Vec<Seen>) {
        let mut state = self.state.lock().unwrap();
        if state.era == era {
            state.seen = Some(seen);
        }
    }
}

/// The only way to the servers. Every question of the thread goes through it.
struct Line<S> {
    system: S,
    board: Arc<Board>,
    /// The era in which the last step began. None if nobody might ask then.
    era: Cell<Option<Era>>,
    /// When the last question began.
    asked_ms: Cell<Option<u64>>,
}

impl<S: System + 'static> visit::System for Rc<Line<S>> {
    fn boot_ms(&self) -> u64 {
        self.system.boot_ms()
    }

    fn open(&self, port: u16, allowed: &'static [Allowed]) -> Box<dyn Http> {
        Box::new(Paced {
            line: self.clone(),
            http: self.system.open(port, allowed),
        })
    }
}

/// A connection that keeps the distance to the last question.
struct Paced<S> {
    line: Rc<Line<S>>,
    http: Box<dyn Http>,
}

impl<S: System> Http for Paced<S> {
    fn get(&mut self, path: &str) -> Result<Reply, Failure> {
        let line = &self.line;
        let next_ms = line.asked_ms.get().map_or(0, |last| last + APART_MS);
        let rest_ms = next_ms.saturating_sub(line.system.boot_ms());
        if rest_ms > 0 {
            line.system.wait(Duration::from_millis(rest_ms));
        }
        // The switch, a pause or sleep can come between two questions of a visit.
        if line.board.era() != line.era.get() {
            return Err(Failure::NotAllowed);
        }
        line.asked_ms.set(Some(line.system.boot_ms()));
        self.http.get(path)
    }
}

/// How long a port has its peace after a visit. `failures` are those in a row, this one included.
fn rest_ms(outcome: Outcome, is_known: bool, failures: usize) -> u64 {
    match outcome {
        Outcome::Listed | Outcome::Loading => LIST_MS,
        Outcome::Stranger => STRANGER_MS,
        Outcome::Nobody if !is_known => 60_000,
        _ => [10_000, 30_000, 60_000][failures.clamp(1, 3) - 1],
    }
}

/// A port and its times, all of the boot clock.
struct Seat {
    port: Port,
    /// Whether it had a visit in this era.
    is_visited: bool,
    /// Whether the last one brought a list.
    is_good: bool,
    next_ms: u64,
    /// The last time that the server said everything. None after a failure.
    looked_ms: Option<u64>,
    /// How many visits in a row failed.
    failures: usize,
    /// Since when every visit found nobody.
    nobody_ms: Option<u64>,
    /// Since when the server loads without a list in between.
    loading_ms: Option<u64>,
    /// Whether the last visit found another program.
    is_strange: bool,
}

impl Seat {
    /// It is due at once.
    fn new(port: Port, now: u64) -> Self {
        Self {
            port,
            is_visited: false,
            is_good: false,
            next_ms: now,
            looked_ms: None,
            failures: 0,
            nobody_ms: None,
            loading_ms: None,
            is_strange: false,
        }
    }

    fn visit(&mut self, system: &impl visit::System) {
        let now = system.boot_ms();
        let is_look = self.looked_ms.is_none_or(|then| now - then >= LOOK_MS);
        let outcome = self.port.visit(system, is_look);
        self.settle(outcome, is_look, now);
    }

    /// `now` is the beginning of the visit.
    fn settle(&mut self, outcome: Outcome, is_look: bool, now: u64) {
        self.is_visited = true;
        self.nobody_ms = (outcome == Outcome::Nobody).then(|| self.nobody_ms.unwrap_or(now));
        self.loading_ms = match outcome {
            Outcome::Listed | Outcome::Nobody | Outcome::Stranger => None,
            Outcome::Loading => self.loading_ms.or(Some(now)),
            Outcome::NoAnswer | Outcome::BadAnswer => self.loading_ms,
        };
        let was_strange = mem::replace(&mut self.is_strange, outcome == Outcome::Stranger);
        let since = |then: Option<u64>, ms| then.is_some_and(|then| now - then >= ms);
        let outcome = match outcome {
            // One strange answer of a server is not enough.
            Outcome::Stranger if self.port.is_known() && !was_strange => Outcome::BadAnswer,
            // It hangs. Each question leaves another one behind that waits in Ollama.
            Outcome::Loading if since(self.loading_ms, LOADING_MS) => Outcome::NoAnswer,
            outcome => outcome,
        };
        self.is_good = outcome == Outcome::Listed;
        self.port.settle(outcome);
        // Closing a server is normal. But whoever added its port wants to know that it does not answer.
        if since(self.nobody_ms, GONE_MS) && !self.port.is_added {
            self.port.forget();
        }
        if matches!(outcome, Outcome::Listed | Outcome::Loading) {
            self.failures = 0;
            // Without a list nobody has counted the models on the disk.
            if is_look && outcome == Outcome::Listed {
                self.looked_ms = Some(now);
            }
        } else {
            self.failures += 1;
            self.looked_ms = None;
        }
        self.next_ms = now + rest_ms(outcome, self.port.is_known(), self.failures);
    }
}

/// The timetable. It belongs to the thread.
struct Asker<S> {
    line: Rc<Line<S>>,
    /// In the order of the list: the usual ports, and then the added ones.
    seats: Vec<Seat>,
    /// What the file said the last time that somebody could read it.
    added: Vec<u16>,
    /// The answers of the last two looks at the home folder, the newest one first.
    usual: [Vec<u16>; 2],
    read_ms: Option<u64>,
    /// Whether the file was missing the last time.
    is_missing: bool,
}

impl<S: System + 'static> Asker<S> {
    fn new(system: S, board: Arc<Board>) -> Self {
        let line = Line {
            system,
            board,
            era: Cell::default(),
            asked_ms: Cell::default(),
        };
        Self {
            line: Rc::new(line),
            seats: Vec::new(),
            added: Vec::new(),
            usual: Default::default(),
            read_ms: None,
            is_missing: false,
        }
    }

    /// Visits one port if one is due, and shows the new list. Then says whether another one can be due too. So a server
    /// that hangs does not hold up the list of a good one.
    fn step(&mut self) -> bool {
        let now = self.line.system.boot_ms();
        let era = self.line.board.era();
        let old = self.line.era.replace(era);
        if era != old {
            let seats = mem::take(&mut self.seats).into_iter();
            // The names of the models must not come back after a pause or the switch.
            if era.map(|era| era.starts) == old.map(|era| era.starts) {
                self.seats = seats.map(|seat| Seat::new(seat.port, now)).collect();
            }
        }
        let Some(era) = era else { return false };
        self.read_disk(now);
        self.set_seats(now);

        let due = self.seats.iter_mut();
        let due = due.filter(|seat| seat.next_ms <= now + EARLY_MS);
        // Nobody connects to the port of a server that was not there a moment ago.
        let due =
            due.filter(|seat| seat.port.is_added || self.usual[0].contains(&seat.port.number));
        // The good servers first, because a visit to another port can take four seconds. But no port waits for ever.
        let due = due.min_by_key(|seat| seat.next_ms + if seat.is_good { 0 } else { BEHIND_MS });
        let is_due = due.is_some();
        if let Some(seat) = due {
            seat.visit(&self.line);
        }

        // A list without a server says that there is none, and that is known only after the last port.
        let visited = || self.seats.iter().filter(|seat| seat.is_visited);
        let has_server = visited().any(|seat| seat.port.is_known());
        if has_server || visited().count() == self.seats.len() {
            let seen = visited().filter_map(|seat| seat.port.seen());
            self.line.board.publish(era, seen.collect());
        }
        is_due
    }

    /// Looks at the home folder and reads the file, at most twice a second. If nobody can read the file, its ports of
    /// before stay.
    fn read_disk(&mut self, now: u64) {
        if self.read_ms.is_some_and(|then| now - then < APART_MS) {
            return;
        }
        self.read_ms = Some(now);
        self.usual.swap(0, 1);
        self.usual[0] = self.line.system.usual();
        let added = self.line.system.added();
        // Windows can miss a file for a moment while it is replaced. So it is gone only if it is missing twice in a
        // row. In the home folder it is the same.
        let was_missing = mem::replace(&mut self.is_missing, matches!(added, Ok(None)));
        match added {
            Ok(Some(ports)) => self.added = ports,
            Ok(None) if was_missing => self.added.clear(),
            Ok(None) | Err(_) => {}
        }
    }

    /// Makes one for each port of now. Those that were there keep their times, unless others are asked there now.
    fn set_seats(&mut self, now: u64) {
        let mut old = mem::take(&mut self.seats);
        for port in visit::ports(&self.usual.concat(), &self.added) {
            let place = old.iter().position(|seat| seat.port.number == port.number);
            self.seats.push(match place {
                Some(place) => {
                    let mut seat = old.swap_remove(place);
                    let is_new = port.is_added && !seat.port.is_added;
                    if seat.port.set_added(port.is_added) {
                        seat = Seat::new(seat.port, now);
                    } else if is_new && !seat.is_good {
                        // Another server can have taken the place of the one that it knows.
                        seat.next_ms = now;
                    }
                    seat
                }
                None => Seat::new(port, now),
            });
        }
    }
}

#[cfg(test)]
pub mod tests;
