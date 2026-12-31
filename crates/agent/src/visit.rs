//! One visit to a port of this computer: who answers there, and which models are loaded.

use t3th3r_adapters::http::Local;
use t3th3r_adapters::ollama::Ollama;
use t3th3r_adapters::{Allowed, Failure, Found, Http, InferenceAdapter};
use t3th3r_proto::v2::{self, Collector, Server, ServerKind, ServerState};

/// The kinds of servers that it knows.
const ADAPTERS: &[&dyn InferenceAdapter] = &[&Ollama];
/// So long after its last answer nobody knows whether a server is still up.
const OLD_MS: u64 = 30_000;
/// The names of models are private, so nobody repeats those of a list that is older than this.
const FORGET_MS: u64 = 120_000;

/// The clock and the ports of this computer. Tests use invented ones.
pub trait System {
    /// The boot clock. An `Instant` would leave out the sleep of a Mac.
    fn boot_ms(&self) -> u64;
    fn open(&self, port: u16, allowed: &'static [Allowed]) -> Box<dyn Http>;
}

/// The collector is only there for the time.
pub struct Native<'a, C>(pub &'a C);

impl<C: Collector> System for Native<'_, C> {
    fn boot_ms(&self) -> u64 {
        // Without its clocks the agent has no sample anyway.
        self.0.clocks().expect("the system has clocks").boot_ms
    }

    fn open(&self, port: u16, allowed: &'static [Allowed]) -> Box<dyn Http> {
        Box::new(Local::new(port, allowed))
    }
}

/// Each port to ask: the usual ones, and then the others that somebody added. A usual one can be on that list too.
pub fn ports(added: &[u16]) -> Vec<Port> {
    let usual = ADAPTERS.iter().flat_map(|adapter| {
        let ports = adapter.ports().iter();
        ports.map(|number| Port::new(*number, *adapter, added.contains(number)))
    });
    let mut ports: Vec<_> = usual.collect();
    for number in added {
        if ports.iter().all(|port| port.number != *number) {
            // So far there is only one kind of server that could be there.
            ports.push(Port::new(*number, ADAPTERS[0], true));
        }
    }
    ports
}

/// One visit to each of these ports, for a command. It asks without a rest, as `agent servers` does.
pub fn once(system: &impl System, ports: Vec<Port>) -> Vec<Seen> {
    let seen = ports.into_iter().filter_map(|mut port| {
        let outcome = port.visit(system, true);
        port.settle(outcome);
        port.seen()
    });
    seen.collect()
}

/// What T3TH3R knows about a port, with the times of the boot clock.
#[derive(Clone)]
pub struct Seen {
    server: Server,
    /// When the server last said which models are loaded.
    listed_ms: Option<u64>,
    /// When it last did that, or at least said who it is.
    answered_ms: u64,
}

impl Seen {
    /// Before the first answer.
    fn new(port: u16) -> Self {
        let server = Server {
            kind: ServerKind::UNKNOWN,
            port,
            state: ServerState::NO_ANSWER,
            is_added: false,
            version: None,
            on_disk: None,
            observed_at_unix_ms: None,
            models: Vec::new(),
        };
        Self {
            server,
            listed_ms: None,
            answered_ms: 0,
        }
    }

    /// As it goes into a snapshot of this moment. Nobody can change an age with the wall clock.
    pub fn at(&self, unix_ms: u64, boot_ms: u64) -> Server {
        let age_ms = |then| boot_ms.saturating_sub(then);
        let listed_ms = self.listed_ms.map(age_ms);
        let mut server = self.server.clone();
        server.observed_at_unix_ms = listed_ms.map(|age_ms| unix_ms.saturating_sub(age_ms));
        if listed_ms.is_some_and(|age_ms| age_ms > FORGET_MS) {
            server.models.clear();
        }
        let is_good = [ServerState::UP, ServerState::LOADING].contains(&server.state);
        if is_good && age_ms(self.answered_ms) > OLD_MS {
            server.state = ServerState::NO_ANSWER;
        }
        server
    }
}

/// How a visit ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    Listed,
    /// The list does not come, but the server still says who it is.
    Loading,
    /// No connection.
    Nobody,
    /// Another program.
    Stranger,
    /// No answer in time, or it broke off.
    NoAnswer,
    /// An error, or an answer that the adapter cannot read.
    BadAnswer,
}

impl From<Failure> for Outcome {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::NoConnection => Self::Nobody,
            Failure::Timeout | Failure::NoAnswer => Self::NoAnswer,
            Failure::ServerError | Failure::BadReply | Failure::NotAllowed => Self::BadAnswer,
        }
    }
}

/// A server that has said who it is.
struct Known {
    found: Found,
    /// Goes only to the place that was recognized.
    http: Box<dyn Http>,
}

/// One port, and the server on it.
pub struct Port {
    pub number: u16,
    pub is_added: bool,
    adapter: &'static dyn InferenceAdapter,
    known: Option<Known>,
    seen: Seen,
}

impl Port {
    fn new(number: u16, adapter: &'static dyn InferenceAdapter, is_added: bool) -> Self {
        Self {
            number,
            is_added,
            adapter,
            known: None,
            seen: Seen::new(number),
        }
    }

    /// Whether a server here has said who it is.
    pub fn is_known(&self) -> bool {
        self.known.is_some()
    }

    /// For a list. None if nobody has said who he is, unless somebody added the port.
    pub fn seen(&self) -> Option<Seen> {
        let mut seen = self.seen.clone();
        seen.server.is_added = self.is_added;
        (self.is_known() || self.is_added).then_some(seen)
    }

    /// Asks for the loaded models. With `is_look` it recognizes the server first, and also asks for the number of
    /// models on the disk. What the server said before stays, however this ends.
    pub fn visit(&mut self, system: &impl System, is_look: bool) -> Outcome {
        let known = match &mut self.known {
            Some(known) if !is_look => known,
            old => match recognize(system, self.number, self.adapter) {
                Ok(new) => old.insert(new),
                Err(outcome) => return outcome,
            },
        };
        let server = &mut self.seen.server;
        server.kind = self.adapter.kind();
        server.version = Some(known.found.version.clone());
        match self.adapter.models(&mut *known.http, &known.found) {
            Ok(models) => {
                self.seen.answered_ms = system.boot_ms();
                self.seen.listed_ms = Some(self.seen.answered_ms);
                let models = models.into_iter().map(|model| v2::LoadedModel {
                    name: model.name,
                    memory_bytes: model.memory_bytes.ok(),
                    context: model.context,
                });
                server.models = models.collect();
                if is_look {
                    let on_disk = self.adapter.on_disk(&mut *known.http).ok();
                    server.on_disk = on_disk.map(|on_disk| on_disk.models as u32);
                }
                Outcome::Listed
            }
            // From version 0.32.4 on the list of Ollama waits while a model loads. Its other answers do not.
            Err(Failure::Timeout) => match self.adapter.discover(&mut *known.http) {
                Ok(Some(_)) => {
                    self.seen.answered_ms = system.boot_ms();
                    Outcome::Loading
                }
                _ => Outcome::NoAnswer,
            },
            Err(failure) => failure.into(),
        }
    }

    /// Writes down how the visit ended. A stranger is no server.
    pub fn settle(&mut self, outcome: Outcome) {
        if outcome == Outcome::Stranger {
            self.forget();
        }
        self.seen.server.state = match outcome {
            Outcome::Listed => ServerState::UP,
            Outcome::Loading => ServerState::LOADING,
            Outcome::Nobody | Outcome::NoAnswer => ServerState::NO_ANSWER,
            Outcome::Stranger | Outcome::BadAnswer => ServerState::BAD_ANSWER,
        };
    }

    /// As if no server had ever said who it is.
    pub fn forget(&mut self) {
        self.known = None;
        self.seen = Seen::new(self.number);
    }
}

/// Always begins with a new connection, because the server can have moved to the other place.
fn recognize(
    system: &impl System,
    port: u16,
    adapter: &dyn InferenceAdapter,
) -> Result<Known, Outcome> {
    let mut http = system.open(port, adapter.allowed());
    let found = adapter.discover(&mut *http)?;
    let found = found.ok_or(Outcome::Stranger)?;
    Ok(Known { found, http })
}

#[cfg(test)]
#[allow(dead_code)]
#[path = "../../adapters/tests/fake/mod.rs"]
pub mod fake;

#[cfg(test)]
mod tests {
    use super::fake::{FakeServer, answer};
    use super::*;
    use crate::print_samples;
    use crate::servers::table::Table;
    use serde_json::{Value, json};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::time::{Duration, Instant};
    use t3th3r_adapters::Reply;
    use t3th3r_proto::v2::{Clocks, Collected, Platform};

    const VERSION: &str = "/api/version";
    const PS: &str = "/api/ps";
    const TAGS: &str = "/api/tags";
    /// Two loaded models. In this version only the size of the second one is right.
    const TWO: &str = include_str!("../../adapters/tests/fixtures/ollama/0.40.26/ps.json");
    /// Two on the disk and two in the cloud.
    const STORED: &str = include_str!("../../adapters/tests/fixtures/ollama/0.40.26/tags.json");

    fn ollama() -> Table {
        Table::ollama("0.40.26", TWO, STORED)
    }

    /// An invented computer with a table on each port. Its clock begins at 0, and each question takes 10 ms.
    #[derive(Clone)]
    struct World {
        now: Rc<Cell<u64>>,
        ports: Rc<RefCell<Vec<(u16, Table)>>>,
        /// After so many questions nobody gets an answer any more.
        most: usize,
    }

    struct Line {
        world: World,
        port: u16,
    }

    impl World {
        fn new(ports: impl IntoIterator<Item = (u16, Table)>) -> Self {
            Self {
                now: Rc::default(),
                ports: Rc::new(RefCell::new(ports.into_iter().collect())),
                most: usize::MAX,
            }
        }
    }

    impl System for World {
        fn boot_ms(&self) -> u64 {
            self.now.get()
        }

        fn open(&self, port: u16, _: &'static [Allowed]) -> Box<dyn Http> {
            let world = self.clone();
            Box::new(Line { world, port })
        }
    }

    impl Http for Line {
        fn get(&mut self, path: &str) -> Result<Reply, Failure> {
            self.world.now.set(self.world.now.get() + 10);
            let mut ports = self.world.ports.borrow_mut();
            let (_, table) = ports
                .iter_mut()
                .find(|(port, _)| *port == self.port)
                .unwrap();
            let reply = table.get(path);
            if table.asked.len() > self.world.most {
                return Err(Failure::Timeout);
            }
            reply
        }
    }

    /// Visits a port with this table. Gives how that ended, what a snapshot says one second after the first question
    /// about it, and what was asked.
    fn visit(table: Table, most: usize, is_added: bool) -> (Outcome, Value, Vec<String>) {
        let world = World {
            most,
            ..World::new([(1, table)])
        };
        let mut port = Port::new(1, &Ollama, is_added);
        let outcome = port.visit(&world, true);
        port.settle(outcome);
        let seen = port.seen().map(|seen| seen.at(2_000, 1_000));
        let asked = world.ports.borrow()[0].1.asked.clone();
        (outcome, json!(seen), asked)
    }

    /// An Ollama on port 1 in this state, without a list.
    fn quiet(state: &str) -> Value {
        json!({"kind": "ollama", "port": 1, "state": state, "version": "0.40.26", "models": []})
    }

    #[test]
    fn a_visit_lists_the_loaded_models_and_counts_those_on_the_disk() {
        let mut good = quiet("up");
        // The third question brought the list.
        good["observed_at_unix_ms"] = json!(1_030);
        good["models"] = json!([
            {"name": "llama3.2:3b", "context": 4_096},
            {"name": "gemma3:4b-mlx", "memory_bytes": 4_509_715_660_u64, "context": 131_072},
        ]);
        let without_disk = good.clone();
        good["on_disk"] = json!(2);
        for (table, server) in [
            (ollama(), good),
            (
                ollama().failing(TAGS, Failure::Timeout),
                without_disk.clone(),
            ),
            (ollama().with(TAGS, 500, ""), without_disk),
        ] {
            let asked = ["/", VERSION, PS, TAGS].map(String::from).to_vec();
            assert_eq!(visit(table, 9, false), (Outcome::Listed, server, asked));
        }
    }

    #[test]
    fn a_visit_without_a_list_says_how_it_ended() {
        use Outcome::*;
        let failing = |path, failure| (ollama().failing(path, failure), 9);
        let with = |path, status, body| (ollama().with(path, status, body), 9);
        let hanging = |most| (ollama(), most);
        // The state in a snapshot, and the number of questions.
        for ((table, most), outcome, state, count) in [
            (failing(PS, Failure::Timeout), Loading, "loading", 5),
            (hanging(2), NoAnswer, "no_answer", 4),
            (hanging(1), NoAnswer, "no_answer", 2),
            (hanging(0), NoAnswer, "no_answer", 1),
            (failing(PS, Failure::NoAnswer), NoAnswer, "no_answer", 3),
            (failing("/", Failure::NoAnswer), NoAnswer, "no_answer", 1),
            (failing(PS, Failure::NoConnection), Nobody, "no_answer", 3),
            (failing("/", Failure::NoConnection), Nobody, "no_answer", 1),
            (with(PS, 500, ""), BadAnswer, "bad_answer", 3),
            (with(PS, 404, ""), BadAnswer, "bad_answer", 3),
            (with(PS, 200, "{}"), BadAnswer, "bad_answer", 3),
            (with("/", 500, ""), BadAnswer, "bad_answer", 1),
            (with("/", 404, ""), Stranger, "bad_answer", 1),
            (with(VERSION, 404, ""), Stranger, "bad_answer", 2),
        ] {
            let asked = ["/", VERSION, PS, "/", VERSION][..count].iter();
            let asked: Vec<_> = asked.map(|path| String::from(*path)).collect();
            // Two answers say who it is.
            let known = (count > 2).then(|| quiet(state));
            let mut added = known.clone().unwrap_or_else(
                || json!({"kind": "unknown", "port": 1, "state": state, "models": []}),
            );
            added["is_added"] = json!(true);
            for (server, is_added) in [(json!(known), false), (added, true)] {
                let expected = (outcome, server, asked.clone());
                assert_eq!(visit(table.clone(), most, is_added), expected);
            }
        }
    }

    /// So a server that is closed for a moment keeps its models and the time of its list.
    #[test]
    fn a_failure_takes_nothing_away_and_a_stranger_everything() {
        let world = World::new([(1, ollama())]);
        let mut port = Port::new(1, &Ollama, false);
        // Gives how the visit ended, and what a snapshot of the invented time 1,000 says then.
        let mut visit = |table: Table, is_look, settle: fn(Outcome) -> Outcome| {
            world.ports.borrow_mut()[0].1 = table;
            let outcome = port.visit(&world, is_look);
            port.settle(settle(outcome));
            let asked = world.ports.borrow()[0].1.asked.len();
            (
                outcome,
                asked,
                json!(port.seen().map(|seen| seen.at(1_000, 1_000))),
            )
        };
        let same = |outcome| outcome;
        let (_, _, first) = visit(ollama(), true, same);
        assert_eq!(first["models"].as_array().unwrap().len(), 2);
        assert_eq!(
            (&first["on_disk"], &first["state"]),
            (&json!(2), &json!("up"))
        );
        let with = |field: &str, value: Value| {
            let mut server = first.clone();
            server[field] = value;
            server
        };
        for (table, asked, outcome, state) in [
            (
                ollama().failing(PS, Failure::NoAnswer),
                3,
                Outcome::NoAnswer,
                "no_answer",
            ),
            (
                ollama().failing(PS, Failure::Timeout),
                5,
                Outcome::Loading,
                "loading",
            ),
            (
                ollama().with("/", 500, ""),
                1,
                Outcome::BadAnswer,
                "bad_answer",
            ),
            (
                ollama().failing("/", Failure::NoConnection),
                1,
                Outcome::Nobody,
                "no_answer",
            ),
        ] {
            let expected = (outcome, asked, with("state", json!(state)));
            assert_eq!(visit(table, true, same), expected);
        }

        // Without a look it asks only for the list, and everything else is the one of before.
        let newer = || Table::ollama("0.41.0", r#"{"models":[]}"#, r#"{"models":[]}"#);
        let (outcome, asked, server) = visit(newer(), false, same);
        assert_eq!((outcome, asked), (Outcome::Listed, 1));
        assert_eq!(server["models"], json!([]));
        assert_ne!(server["observed_at_unix_ms"], first["observed_at_unix_ms"]);
        assert_eq!(
            (&server["version"], &server["on_disk"]),
            (&json!("0.40.26"), &json!(2))
        );
        let (_, asked, server) = visit(newer(), true, same);
        assert_eq!(
            (asked, &server["version"], &server["on_disk"]),
            (4, &json!("0.41.0"), &json!(0))
        );

        // Whoever visits decides whether one strange answer is enough.
        let stranger = || ollama().with("/", 404, "");
        let (outcome, _, server) = visit(stranger(), true, |_| Outcome::BadAnswer);
        assert_eq!(
            (outcome, &server["state"]),
            (Outcome::Stranger, &json!("bad_answer"))
        );
        assert_eq!(server["version"], "0.41.0");
        assert_eq!(
            visit(stranger(), true, same),
            (Outcome::Stranger, 1, Value::Null)
        );
        let (_, _, server) = visit(ollama().failing(PS, Failure::NoAnswer), true, same);
        assert_eq!(server, quiet("no_answer"), "nothing of before comes back");
    }

    #[test]
    fn what_is_too_old_does_not_go_into_a_snapshot() {
        let mut port = Port::new(1, &Ollama, false);
        let mut at = |table: Table, age_ms: u64| {
            let world = World::new([(1, table)]);
            let outcome = port.visit(&world, true);
            port.settle(outcome);
            // The list is the third answer. While a model loads, the fifth one is the last.
            let answered_ms = if outcome == Outcome::Loading { 50 } else { 30 };
            let server = port.seen().unwrap().at(1_000_000, answered_ms + age_ms);
            (server.state, server.models.len())
        };
        use ServerState as State;
        assert_eq!(at(ollama(), 30_000), (State::UP, 2));
        assert_eq!(at(ollama(), 30_001), (State::NO_ANSWER, 2));
        assert_eq!(at(ollama(), 120_000), (State::NO_ANSWER, 2));
        assert_eq!(at(ollama(), 120_001), (State::NO_ANSWER, 0));
        // The clock of each world begins at 0, so this list is from 30 too.
        let loading = || ollama().failing(PS, Failure::Timeout);
        assert_eq!(at(loading(), 30_000), (State::LOADING, 2));
        assert_eq!(at(loading(), 30_001), (State::NO_ANSWER, 2));
        assert_eq!(at(loading(), 119_981), (State::NO_ANSWER, 0));
        let broken = || ollama().with(PS, 500, "");
        assert_eq!(at(broken(), 60_000), (State::BAD_ANSWER, 2));
    }

    #[test]
    fn a_usual_port_can_be_on_the_list_too_and_comes_only_once() {
        let all = |added: &[u16]| {
            let ports = ports(added).into_iter();
            ports
                .map(|port| (port.number, port.is_added))
                .collect::<Vec<_>>()
        };
        assert_eq!(all(&[]), [(11434, false)]);
        assert_eq!(all(&[9, 8]), [(11434, false), (9, true), (8, true)]);
        assert_eq!(all(&[9, 11434, 8]), [(11434, true), (9, true), (8, true)]);
    }

    #[test]
    fn once_visits_each_port_in_its_order_and_lists_what_it_knows_or_what_somebody_added() {
        let nobody = || ollama().failing("/", Failure::NoConnection);
        let another = || ollama().with("/", 200, "Another program");
        let world = World::new([
            (7, another()),
            (6, nobody()),
            (5, ollama()),
            (4, nobody()),
            (3, ollama().failing(PS, Failure::Timeout)),
            (2, another()),
            (1, ollama()),
        ]);
        let port = |(number, is_added)| Port::new(number, &Ollama, is_added);
        let found = [3, 5, 2, 4].map(|number| (number, false));
        let added = [7, 6, 1].map(|number| (number, true));
        let seen = once(&world, found.into_iter().chain(added).map(port).collect());
        let servers = seen.iter().map(|one| one.at(0, 0));
        let servers = servers.map(|one| (one.port, one.kind, one.state, one.is_added));
        assert_eq!(
            servers.collect::<Vec<_>>(),
            [
                (3, ServerKind::OLLAMA, ServerState::LOADING, false),
                (5, ServerKind::OLLAMA, ServerState::UP, false),
                (7, ServerKind::UNKNOWN, ServerState::BAD_ANSWER, true),
                (6, ServerKind::UNKNOWN, ServerState::NO_ANSWER, true),
                (1, ServerKind::OLLAMA, ServerState::UP, true),
            ]
        );
    }

    #[test]
    fn a_new_date_does_not_change_the_age_of_a_list() {
        let world = World::new([(1, ollama())]);
        let seen = once(&world, vec![Port::new(1, &Ollama, false)]);
        // The list came with the third question.
        const DAY: u64 = 86_400_000;
        for (unix_ms, boot_ms, observed) in [
            (DAY, 30, DAY),
            (DAY, 1_030, DAY - 1_000),
            (2 * DAY, 1_030, 2 * DAY - 1_000),
            // A date before 1970 cannot be written.
            (500, 1_030, 0),
        ] {
            let server = seen[0].at(unix_ms, boot_ms);
            assert_eq!(server.observed_at_unix_ms, Some(observed));
        }
    }

    /// A clock that goes on by a second each time that somebody looks at it.
    #[derive(Default)]
    struct Clock(Cell<u64>);

    impl Collector for Clock {
        const PLATFORM: Platform = Platform::Linux;

        fn clocks(&self) -> Option<Clocks> {
            self.0.set(self.0.get() + 1_000);
            let boot_ms = self.0.get();
            Some(Clocks {
                boot_ms,
                awake_ms: boot_ms,
            })
        }

        fn collect(&mut self) -> Collected {
            Collected::default()
        }
    }

    /// With the real connection and the text that the program prints.
    #[test]
    fn a_snapshot_shows_an_ollama_on_this_computer() {
        let server = FakeServer::start("127.0.0.1", |request| {
            let path = request.split(' ').nth(1).unwrap_or_default();
            let body = match path {
                "/" => "Ollama is running",
                VERSION => r#"{"version":"0.40.26"}"#,
                PS => TWO,
                TAGS => STORED,
                _ => return answer(404, "404 page not found"),
            };
            answer(200, body)
        });
        let port = server.place.port();
        let mut clock = Clock::default();
        // A busy computer can need more than the time limits of the connection.
        let start = Instant::now();
        let (seen, listed_ms) = loop {
            let seen = once(&Native(&clock), vec![Port::new(port, &Ollama, false)]);
            if let [one] = &seen[..]
                && let (Some(listed_ms), Some(_)) = (one.listed_ms, one.server.on_disk)
            {
                break (seen, listed_ms);
            }
            assert!(start.elapsed() < Duration::from_secs(60), "never a list");
        };

        let mut line = Vec::new();
        print_samples(&mut line, &mut clock, 1, false, Some(seen), || ()).unwrap();
        let snapshot: Value = serde_json::from_slice(&line).unwrap();
        let time = |name: &str| snapshot[name].as_u64().unwrap();
        let age_ms = time("boot_ms") - listed_ms;
        assert!(age_ms > 0);
        let expected = json!({"status": "measured", "list": [{
            "kind": "ollama",
            "port": port,
            "state": "up",
            "version": "0.40.26",
            "on_disk": 2,
            "observed_at_unix_ms": time("taken_at_unix_ms") - age_ms,
            "models": [
                {"name": "llama3.2:3b", "context": 4_096},
                {"name": "gemma3:4b-mlx", "memory_bytes": 4_509_715_660_u64, "context": 131_072},
            ],
        }]});
        assert_eq!(snapshot["servers"], expected);

        // Nobody found, and nobody asked.
        let nobody = json!({"status": "measured", "list": []});
        for (seen, servers) in [(Some(Vec::new()), Some(nobody)), (None, None)] {
            let mut line = Vec::new();
            print_samples(&mut line, &mut clock, 1, false, seen, || ()).unwrap();
            let snapshot: Value = serde_json::from_slice(&line).unwrap();
            assert_eq!(snapshot.get("servers"), servers.as_ref());
        }
    }
}
