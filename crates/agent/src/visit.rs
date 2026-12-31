//! One visit to a port of this computer: who answers there, and which models are loaded.

use t3th3r_adapters::http::Local;
use t3th3r_adapters::{Allowed, Failure, Found, Http, InferenceAdapter};
use t3th3r_proto::v2::{self, Collector, Server, ServerState};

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

/// One visit to each of these ports, for a command. It asks without a rest, as `agent servers` does.
pub fn once(
    system: &impl System,
    ports: impl IntoIterator<Item = (u16, &'static dyn InferenceAdapter)>,
) -> Vec<Seen> {
    let seen = ports.into_iter().filter_map(|(port, adapter)| {
        let mut port = Port::new(port, adapter);
        let outcome = port.visit(system);
        port.settle(outcome);
        port.known.map(|known| known.seen)
    });
    seen.collect()
}

/// What a server said.
pub struct Seen {
    server: Server,
    /// When it said which models are loaded, by the boot clock.
    listed_ms: Option<u64>,
}

impl Seen {
    /// As it goes into a snapshot of this moment. Nobody can change the age with the wall clock.
    pub fn at(&self, unix_ms: u64, boot_ms: u64) -> Server {
        let mut server = self.server.clone();
        let age_ms = self.listed_ms.map(|then| boot_ms.saturating_sub(then));
        server.observed_at_unix_ms = age_ms.map(|age| unix_ms.saturating_sub(age));
        server
    }
}

/// How a visit ended.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Outcome {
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
    seen: Seen,
}

/// One port, and the server on it.
struct Port {
    port: u16,
    adapter: &'static dyn InferenceAdapter,
    known: Option<Known>,
}

impl Port {
    fn new(port: u16, adapter: &'static dyn InferenceAdapter) -> Self {
        Self {
            port,
            adapter,
            known: None,
        }
    }

    /// Recognizes the server, and asks for its loaded models and for the number of those on the disk.
    fn visit(&mut self, system: &impl System) -> Outcome {
        let known = match self.look(system) {
            Ok(known) => self.known.insert(known),
            Err(outcome) => return outcome,
        };
        match self.adapter.models(&mut *known.http, &known.found) {
            Ok(models) => {
                known.seen.listed_ms = Some(system.boot_ms());
                let models = models.into_iter().map(|model| v2::LoadedModel {
                    name: model.name,
                    memory_bytes: model.memory_bytes.ok(),
                    context: model.context,
                });
                known.seen.server.models = models.collect();
                let on_disk = self.adapter.on_disk(&mut *known.http).ok();
                known.seen.server.on_disk = on_disk.map(|on_disk| on_disk.models as u32);
                Outcome::Listed
            }
            // From version 0.32.4 on the list of Ollama waits while a model loads. Its other answers do not.
            Err(Failure::Timeout) => match self.adapter.discover(&mut *known.http) {
                Ok(Some(_)) => Outcome::Loading,
                _ => Outcome::NoAnswer,
            },
            Err(failure) => failure.into(),
        }
    }

    fn look(&self, system: &impl System) -> Result<Known, Outcome> {
        let mut http = system.open(self.port, self.adapter.allowed());
        let found = self.adapter.discover(&mut *http)?;
        let found = found.ok_or(Outcome::Stranger)?;
        let server = Server {
            kind: self.adapter.kind(),
            port: self.port,
            state: ServerState::UP,
            version: Some(found.version.clone()),
            on_disk: None,
            observed_at_unix_ms: None,
            models: Vec::new(),
        };
        let seen = Seen {
            server,
            listed_ms: None,
        };
        Ok(Known { found, http, seen })
    }

    /// Writes down how the visit ended.
    fn settle(&mut self, outcome: Outcome) {
        let Some(known) = &mut self.known else { return };
        known.seen.server.state = match outcome {
            Outcome::Listed => ServerState::UP,
            Outcome::Loading => ServerState::LOADING,
            Outcome::BadAnswer => ServerState::BAD_ANSWER,
            _ => ServerState::NO_ANSWER,
        };
    }
}

#[cfg(test)]
#[allow(dead_code)]
#[path = "../../adapters/tests/fake/mod.rs"]
mod fake;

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
    use t3th3r_adapters::ollama::Ollama;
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
    fn visit(table: Table, most: usize) -> (Outcome, Value, Vec<String>) {
        let world = World {
            most,
            ..World::new([(1, table)])
        };
        let mut port = Port::new(1, &Ollama);
        let outcome = port.visit(&world);
        port.settle(outcome);
        let seen = port.known.map(|known| known.seen.at(2_000, 1_000));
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
            assert_eq!(visit(table, 9), (Outcome::Listed, server, asked));
        }
    }

    #[test]
    fn a_visit_without_a_list_says_how_it_ended() {
        use Outcome::*;
        let failing = |path, failure| (ollama().failing(path, failure), 9);
        let with = |path, status, body| (ollama().with(path, status, body), 9);
        let hanging = |most| (ollama(), most);
        // The state in a snapshot, if the server has said who it is, and the number of questions.
        for ((table, most), outcome, state, count) in [
            (failing(PS, Failure::Timeout), Loading, "loading", 5),
            (hanging(2), NoAnswer, "no_answer", 4),
            (hanging(1), NoAnswer, "", 2),
            (hanging(0), NoAnswer, "", 1),
            (failing(PS, Failure::NoAnswer), NoAnswer, "no_answer", 3),
            (failing("/", Failure::NoAnswer), NoAnswer, "", 1),
            (failing(PS, Failure::NoConnection), Nobody, "no_answer", 3),
            (failing("/", Failure::NoConnection), Nobody, "", 1),
            (with(PS, 500, ""), BadAnswer, "bad_answer", 3),
            (with(PS, 404, ""), BadAnswer, "bad_answer", 3),
            (with(PS, 200, "{}"), BadAnswer, "bad_answer", 3),
            (with("/", 500, ""), BadAnswer, "", 1),
            (with("/", 404, ""), Stranger, "", 1),
            (with(VERSION, 404, ""), Stranger, "", 2),
        ] {
            let server = match state {
                "" => Value::Null,
                state => quiet(state),
            };
            let asked = ["/", VERSION, PS, "/", VERSION][..count].iter();
            let asked = asked.map(|path| String::from(*path)).collect();
            assert_eq!(visit(table, most), (outcome, server, asked));
        }
    }

    #[test]
    fn once_visits_each_port_in_its_order_and_lists_only_what_it_knows() {
        let world = World::new([
            (5, ollama()),
            (4, ollama().failing("/", Failure::NoConnection)),
            (3, ollama().failing(PS, Failure::Timeout)),
            (2, ollama().with("/", 200, "Another program")),
            (1, ollama()),
        ]);
        let seen = once(&world, [3, 5, 2, 4, 1].map(|port| (port, &Ollama as _)));
        let servers = seen.iter().map(|one| one.at(0, 0));
        let servers: Vec<_> = servers.map(|one| (one.port, one.state)).collect();
        let up = |port| (port, ServerState::UP);
        assert_eq!(servers, [(3, ServerState::LOADING), up(5), up(1)]);
    }

    #[test]
    fn a_new_date_does_not_change_the_age_of_a_list() {
        let world = World::new([(1, ollama())]);
        let seen = once(&world, [(1, &Ollama as _)]);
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
            let seen = once(&Native(&clock), [(port, &Ollama as _)]);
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
