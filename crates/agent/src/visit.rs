//! One visit to a port of this computer: who answers there, and which models are loaded.

use std::fs;
use std::path::Path;
use t3th3r_adapters::http::Local;
use t3th3r_adapters::lm_studio::LmStudio;
use t3th3r_adapters::ollama::Ollama;
use t3th3r_adapters::{Allowed, Failure, Found, Http, InferenceAdapter};
use t3th3r_proto::v2::{self, Collector, Server, ServerKind, ServerState};

type Adapter = &'static dyn InferenceAdapter;

/// The kinds of servers that it knows.
pub const ADAPTERS: &[Adapter] = &[&Ollama, &LmStudio];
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

/// Who is asked on this port, in this order: first the kind whose usual port it is. If nobody has added the port, only
/// that one, because many other programs use the usual ports too.
pub fn adapters(port: u16, is_added: bool) -> Vec<Adapter> {
    let is_usual = |one: &Adapter| one.ports().contains(&port);
    let mut all = ADAPTERS.to_vec();
    all.sort_by_key(|one| !is_usual(one));
    if !is_added {
        all.retain(is_usual);
    }
    all
}

/// The usual ports that are asked without a word of the user: of each kind that is installed for the account with this
/// home folder, or that leaves nothing there.
pub fn usual(home: Option<&Path>) -> Vec<u16> {
    let home = home.filter(|home| home.is_absolute());
    // Only the name counts, and nobody opens it.
    let is_there = |name| home.is_some_and(|home| fs::symlink_metadata(home.join(name)).is_ok());
    let may_be_here = |one: &&Adapter| {
        let names = one.in_home();
        names.is_empty() || names.iter().any(is_there)
    };
    let ports = ADAPTERS.iter().filter(may_be_here);
    ports.flat_map(|one| one.ports()).copied().collect()
}

/// Each port to ask: these usual ones, and then the others that somebody added. A usual one can be on that list too.
pub fn ports(usual: &[u16], added: &[u16]) -> Vec<Port> {
    let mut numbers = Vec::new();
    for number in usual.iter().chain(added) {
        if !numbers.contains(&number) {
            numbers.push(number);
        }
    }
    let port = |number: &u16| {
        let is_added = added.contains(number);
        Port::new(*number, adapters(*number, is_added), is_added)
    };
    numbers.into_iter().map(port).collect()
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
    adapter: Adapter,
    found: Found,
    /// Goes only to the place that was recognized.
    http: Box<dyn Http>,
}

/// One port, and the server on it.
pub struct Port {
    pub number: u16,
    pub is_added: bool,
    /// Who is asked here, in this order.
    adapters: Vec<Adapter>,
    known: Option<Known>,
    seen: Seen,
}

impl Port {
    fn new(number: u16, adapters: Vec<Adapter>, is_added: bool) -> Self {
        Self {
            number,
            is_added,
            adapters,
            known: None,
            seen: Seen::new(number),
        }
    }

    /// For a port that somebody put on the list or took off. That changes who is asked here. Says whether the port
    /// begins anew, because no server is known here that is still asked.
    pub fn set_added(&mut self, is_added: bool) -> bool {
        if self.is_added == is_added {
            return false;
        }
        self.is_added = is_added;
        self.adapters = adapters(self.number, is_added);
        let is_asked = |known: &Known| {
            let mut adapters = self.adapters.iter();
            adapters.any(|one| one.kind() == known.adapter.kind())
        };
        if self.known.as_ref().is_some_and(is_asked) {
            return false;
        }
        self.forget();
        true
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
    /// models on the disk. What the server said before stays, however this ends, unless another kind of server is there
    /// now.
    pub fn visit(&mut self, system: &impl System, is_look: bool) -> Outcome {
        let known = match &mut self.known {
            Some(known) if !is_look => known,
            old => match recognize(system, self.number, &self.adapters) {
                Ok(new) => old.insert(new),
                Err(outcome) => return outcome,
            },
        };
        let adapter = known.adapter;
        if self.seen.server.kind != adapter.kind() {
            // What was here before says nothing about this server.
            self.seen = Seen::new(self.number);
            self.seen.server.kind = adapter.kind();
            // The next time it is asked first.
            self.adapters
                .sort_by_key(|one| one.kind() != adapter.kind());
        }
        let server = &mut self.seen.server;
        server.version = known.found.version.clone();
        match adapter.models(&mut *known.http, &known.found) {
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
                    let on_disk = adapter.on_disk(&mut *known.http).ok();
                    server.on_disk = on_disk.map(|on_disk| on_disk.models as u32);
                }
                Outcome::Listed
            }
            // From version 0.32.4 on the list of Ollama waits while a model loads. Its other answers do not.
            Err(Failure::Timeout) => match adapter.discover(&mut *known.http) {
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

/// Always begins with a new connection, because the server can have moved to the other place. Only if another program
/// answers, the next kind is asked.
fn recognize(system: &impl System, port: u16, adapters: &[Adapter]) -> Result<Known, Outcome> {
    for &adapter in adapters {
        let mut http = system.open(port, adapter.allowed());
        if let Some(found) = adapter.discover(&mut *http)? {
            return Ok(Known {
                adapter,
                found,
                http,
            });
        }
    }
    Err(Outcome::Stranger)
}

#[cfg(test)]
#[allow(dead_code)]
#[path = "../../adapters/tests/fake/mod.rs"]
pub mod fake;

#[cfg(test)]
mod tests {
    use super::fake::{FakeServer, answer};
    use super::*;
    use crate::background::files::tests::TestHome;
    use crate::print_samples;
    use crate::servers::table::Table;
    use serde_json::{Value, json};
    use std::cell::{Cell, RefCell};
    use std::mem;
    use std::ops::Range;
    use std::rc::Rc;
    use std::time::{Duration, Instant};
    use t3th3r_adapters::Reply;
    use t3th3r_proto::v2::{Clocks, Collected, Platform};

    const VERSION: &str = "/api/version";
    const PS: &str = "/api/ps";
    const TAGS: &str = "/api/tags";
    const OLLAMA: [&str; 4] = ["/", VERSION, PS, TAGS];
    /// The only path of LM Studio.
    const LIST: &str = "/api/v1/models";
    /// Two loaded models. In this version only the size of the second one is right.
    const TWO: &str = include_str!("../../adapters/tests/fixtures/ollama/0.40.26/ps.json");
    /// Two on the disk and two in the cloud.
    const STORED: &str = include_str!("../../adapters/tests/fixtures/ollama/0.40.26/tags.json");
    /// Four loaded instances and five models on the disk.
    const FOUR: &str = include_str!("../../adapters/tests/fixtures/lm_studio/0.4.32/models.json");

    fn ollama() -> Table {
        Table::ollama("0.40.26", TWO, STORED)
    }

    fn lm_studio() -> Table {
        Table::lm_studio(FOUR)
    }

    /// An invented computer with a table on each port. Its clock begins at 0, and each question takes 10 ms.
    #[derive(Clone)]
    struct World {
        now: Rc<Cell<u64>>,
        ports: Rc<RefCell<Vec<(u16, Table)>>>,
        /// The questions without an answer in time. The first one is 1.
        late: Range<usize>,
        /// The paths that each connection may ask.
        opened: Rc<RefCell<Vec<Vec<&'static str>>>>,
    }

    struct Line {
        world: World,
        port: u16,
        allowed: &'static [Allowed],
    }

    impl World {
        fn new(ports: impl IntoIterator<Item = (u16, Table)>) -> Self {
            Self {
                now: Rc::default(),
                ports: Rc::new(RefCell::new(ports.into_iter().collect())),
                late: 0..0,
                opened: Rc::default(),
            }
        }

        /// What somebody asked on this port since the last call.
        fn asked(&self, port: u16) -> Vec<String> {
            let mut ports = self.ports.borrow_mut();
            let (_, table) = ports.iter_mut().find(|one| one.0 == port).unwrap();
            mem::take(&mut table.asked)
        }
    }

    impl System for World {
        fn boot_ms(&self) -> u64 {
            self.now.get()
        }

        fn open(&self, port: u16, allowed: &'static [Allowed]) -> Box<dyn Http> {
            let paths = allowed.iter().map(|one| one.path).collect();
            self.opened.borrow_mut().push(paths);
            let world = self.clone();
            Box::new(Line {
                world,
                port,
                allowed,
            })
        }
    }

    impl Http for Line {
        fn get(&mut self, path: &str) -> Result<Reply, Failure> {
            if self.allowed.iter().all(|one| one.path != path) {
                return Err(Failure::NotAllowed);
            }
            self.world.now.set(self.world.now.get() + 10);
            let mut ports = self.world.ports.borrow_mut();
            let (_, table) = ports
                .iter_mut()
                .find(|(port, _)| *port == self.port)
                .unwrap();
            let reply = table.get(path);
            if self.world.late.contains(&table.asked.len()) {
                return Err(Failure::Timeout);
            }
            reply
        }
    }

    /// Visits a port with this table. Gives how that ended, what a snapshot says one second after the first question
    /// about it, and what was asked. After `most` questions nobody gets an answer any more.
    fn visit(table: Table, most: usize, is_added: bool) -> (Outcome, Value, Vec<String>) {
        let world = World {
            late: most + 1..usize::MAX,
            ..World::new([(1, table)])
        };
        let mut port = Port::new(1, vec![&Ollama], is_added);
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
            let asked = OLLAMA.map(String::from).to_vec();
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
        let mut port = Port::new(1, vec![&Ollama], false);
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
        let mut port = Port::new(1, vec![&Ollama], false);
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
        const BOTH: [u16; 2] = [11434, 1234];
        let all = |usual: &[u16], added: &[u16]| {
            let ports = ports(usual, added).into_iter();
            let kinds = |port: &Port| port.adapters.iter().map(|one| one.name()).collect();
            ports
                .map(|port| (port.number, port.is_added, kinds(&port)))
                .collect::<Vec<(_, _, Vec<_>)>>()
        };
        // On a port that somebody added every kind is asked, but first the one whose usual port it is.
        let usual = [
            (11434, false, vec!["Ollama"]),
            (1234, false, vec!["LM Studio"]),
        ];
        let added = [
            (11434, true, vec!["Ollama", "LM Studio"]),
            (1234, true, vec!["LM Studio", "Ollama"]),
        ];
        let other = |port| (port, true, vec!["Ollama", "LM Studio"]);
        assert_eq!(all(&BOTH, &[]), usual);
        assert_eq!(all(&[11434], &[]), usual[..1]);
        let [ollama, lm_studio] = usual;
        let both = [ollama.clone(), lm_studio.clone(), other(9), other(8)];
        assert_eq!(all(&BOTH, &[9, 8]), both);
        let [added_ollama, added_lm_studio] = added;
        assert_eq!(
            all(&BOTH, &[9, 11434, 8]),
            [added_ollama.clone(), lm_studio, other(9), other(8)]
        );
        assert_eq!(
            all(&BOTH, &[9, 1234]),
            [ollama.clone(), added_lm_studio.clone(), other(9)]
        );
        assert_eq!(
            all(&BOTH, &[1234, 11434]),
            [added_ollama, added_lm_studio.clone()]
        );
        // Without LM Studio.
        assert_eq!(
            all(&[11434], &[9, 1234]),
            [ollama, other(9), added_lm_studio]
        );
    }

    /// What `usual` says about the port of LM Studio. The one of Ollama is always there.
    fn is_usual(home: &Path) -> bool {
        match usual(Some(home))[..] {
            [11434, 1234] => true,
            [11434] => false,
            ref ports => panic!("{ports:?}"),
        }
    }

    #[test]
    fn the_port_of_lm_studio_is_asked_only_if_that_is_installed_for_this_account() {
        let home = TestHome::new("installed");
        assert_eq!(usual(None), [11434]);
        assert!(!is_usual(&home.0));
        assert!(!is_usual(&home.0.join("missing")));
        for name in ["lmstudio", ".lmstudio2", ".ollama"] {
            fs::create_dir(home.0.join(name)).unwrap();
            assert!(!is_usual(&home.0), "{name}");
        }
        for name in [".lmstudio", ".lmstudio-home-pointer"] {
            let path = home.0.join(name);
            fs::create_dir(&path).unwrap();
            assert!(is_usual(&home.0), "{name}");
            fs::remove_dir(&path).unwrap();
            assert!(!is_usual(&home.0), "{name}");
            fs::write(&path, "").unwrap();
            assert!(is_usual(&home.0), "{name}");
            fs::remove_file(&path).unwrap();
        }
    }

    /// For root this test fails, because root can read every folder.
    #[cfg(unix)]
    #[test]
    fn only_the_name_counts_and_every_error_means_that_it_is_not_installed() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let home = TestHome::new("only the name");
        let folder = home.0.join(".lmstudio");
        let is_usual_with = |place: &Path, mode| {
            let rights = |mode| fs::set_permissions(place, fs::Permissions::from_mode(mode));
            rights(mode).unwrap();
            let is_usual = is_usual(&home.0);
            rights(0o700).unwrap();
            is_usual
        };
        fs::create_dir(&folder).unwrap();
        // Nobody can look into the folder, and nobody can list what is in the home folder.
        assert!(is_usual_with(&folder, 0o000));
        assert!(is_usual_with(&home.0, 0o100));
        assert!(!is_usual_with(&home.0, 0o000));
        assert!(is_usual(&home.0));

        // The same home folder, but not with its full path.
        let here = std::env::current_dir().unwrap();
        let up = "../".repeat(here.components().count());
        let relative = Path::new(&up).join(home.0.strip_prefix("/").unwrap());
        assert!(relative.join(".lmstudio").exists());
        assert!(!is_usual(&relative));

        // The folder can be on a disk that is away.
        fs::remove_dir(&folder).unwrap();
        symlink(home.0.join("missing"), &folder).unwrap();
        assert!(is_usual(&home.0));
    }

    /// As `--once --servers` does it.
    #[test]
    fn once_connects_to_the_port_of_lm_studio_only_if_it_is_installed_or_added() {
        let home = TestHome::new("once");
        let look = |added: &[u16]| {
            let world = World::new([(11434, ollama()), (1234, lm_studio())]);
            let seen = once(&world, ports(&usual(Some(&home.0)), added));
            let found: Vec<_> = seen.iter().map(|one| one.server.port).collect();
            assert_eq!(world.asked(11434), OLLAMA);
            (found, world.asked(1234).len(), world.opened.take().len())
        };
        assert_eq!(look(&[]), (vec![11434], 0, 1));
        assert_eq!(look(&[1234]), (vec![11434, 1234], 3, 2));
        fs::create_dir(home.0.join(".lmstudio")).unwrap();
        assert_eq!(look(&[]), (vec![11434, 1234], 3, 2));
        assert_eq!(look(&[1234]), (vec![11434, 1234], 3, 2));
    }

    /// A port with those who are asked there.
    fn port(number: u16, is_added: bool) -> Port {
        Port::new(number, adapters(number, is_added), is_added)
    }

    /// Recognizes the server on this port. Gives how the visit ended, and what a snapshot says then.
    fn look(world: &World, port: &mut Port) -> (Outcome, Value) {
        let outcome = port.visit(world, true);
        port.settle(outcome);
        (outcome, json!(port.seen().map(|seen| seen.at(1_000, 0))))
    }

    /// An LM Studio on this port, in this state and without a list.
    fn quiet_studio(port: u16, state: &str) -> Value {
        json!({"kind": "lm_studio", "port": port, "state": state, "models": []})
    }

    #[test]
    fn a_visit_to_lm_studio_says_no_version_and_no_memory() {
        let world = World::new([(1234, lm_studio())]);
        let mut port = port(1234, false);
        let mut good = quiet_studio(1234, "up");
        // The clock of the snapshot stands at its beginning.
        good["observed_at_unix_ms"] = json!(1_000);
        good["on_disk"] = json!(5);
        good["models"] = json!([
            {"name": "example/example-chat-8b", "context": 16_384},
            {"name": "example/example-chat-8b:2", "context": 4_096},
            {"name": "desk-helper", "context": 32_768},
            {"name": "text-embedding-example-v1", "context": 2_048},
        ]);
        assert_eq!(look(&world, &mut port), (Outcome::Listed, good));
        assert_eq!(world.asked(1234), [LIST; 3]);
        assert_eq!(port.visit(&world, false), Outcome::Listed);
        assert_eq!(world.asked(1234), [LIST]);
    }

    /// Nobody was told that his program on a usual port gets the questions for other servers too.
    #[test]
    fn a_server_on_another_port_than_usual_is_found_only_if_somebody_added_that() {
        // On some ports the kind that is asked first is another one. This is its question.
        for (number, table, first) in [
            (11434, ollama(), None),
            (1234, lm_studio(), None),
            (11434, lm_studio(), Some("/")),
            (1234, ollama(), Some(LIST)),
            (1, ollama(), None),
            (1, lm_studio(), Some("/")),
        ] {
            let is_ollama = table.clone().get("/").unwrap().body.starts_with(b"Ollama");
            let (kind, own) = match is_ollama {
                true => ("ollama", OLLAMA.to_vec()),
                false => ("lm_studio", vec![LIST; 3]),
            };
            let world = World::new([(number, table)]);
            let what = format!("{kind} on {number}");
            if number != 1 {
                let seen = look(&world, &mut port(number, false));
                match first {
                    Some(first) => {
                        assert_eq!(seen, (Outcome::Stranger, Value::Null), "{what}");
                        assert_eq!(world.asked(number), [first], "{what}");
                    }
                    None => {
                        assert_eq!(seen.1["kind"], kind, "{what}");
                        assert_eq!(world.asked(number), own, "{what}");
                    }
                }
            }

            let mut port = port(number, true);
            let all: Vec<_> = first.into_iter().chain(own.iter().copied()).collect();
            // The next time the server that was there is asked first.
            for asked in [all, own.clone(), own] {
                let (outcome, server) = look(&world, &mut port);
                assert_eq!(outcome, Outcome::Listed, "{what}");
                assert_eq!(server["kind"], kind, "{what}");
                let count = if is_ollama { 2 } else { 4 };
                assert_eq!(server["models"].as_array().unwrap().len(), count);
                assert_eq!(world.asked(number), asked, "{what}");
            }
        }
    }

    /// Otherwise the models of the old one would stand below the name of the new one.
    #[test]
    fn another_kind_of_server_has_nothing_of_the_one_before() {
        let mut quiet = quiet("no_answer");
        let mut quiet_studio = quiet_studio(1, "no_answer");
        for server in [&mut quiet, &mut quiet_studio] {
            server["is_added"] = json!(true);
        }
        // Each list fails after the recognition. Before that an LM Studio here has two questions, because the kind of
        // before comes first.
        let broken = ollama().failing(PS, Failure::NoAnswer);
        for (before, after, late, expected) in [
            (ollama(), lm_studio(), 3..9, quiet_studio),
            (lm_studio(), broken, 0..0, quiet),
        ] {
            let mut port = port(1, true);
            let (outcome, server) = look(&World::new([(1, before.clone())]), &mut port);
            assert_eq!(outcome, Outcome::Listed);
            assert!(server["on_disk"].is_number() && server["observed_at_unix_ms"].is_number());
            let world = World {
                late,
                ..World::new([(1, after.clone())])
            };
            assert_eq!(look(&world, &mut port), (Outcome::NoAnswer, expected));

            // With its list it says the same as on a port that had nobody before.
            let mut new = self::port(1, true);
            look(&World::new([(1, before)]), &mut port);
            let world = World::new([(1, after.with(PS, 200, TWO))]);
            assert_eq!(look(&world, &mut port).1, look(&world, &mut new).1);
        }
    }

    #[test]
    fn each_connection_may_ask_only_the_paths_of_its_own_kind() {
        let world = World::new([(1, lm_studio()), (1234, ollama())]);
        for number in [1, 1234] {
            assert_eq!(look(&world, &mut port(number, true)).0, Outcome::Listed);
        }
        let (ollama, lm_studio) = (OLLAMA.to_vec(), vec![LIST]);
        let expected = [ollama.clone(), lm_studio.clone(), lm_studio, ollama];
        assert_eq!(*world.opened.borrow(), expected);
    }

    /// A port that hangs costs two seconds for each question.
    #[test]
    fn a_port_that_fails_is_not_asked_for_the_next_kind() {
        for (number, table, asked) in [
            (1, ollama(), &["/"][..]),
            (1, ollama(), &["/", VERSION]),
            (1234, lm_studio(), &[LIST]),
            // The kind that is asked second.
            (1, lm_studio(), &["/", LIST]),
            (1234, ollama(), &[LIST, "/"]),
        ] {
            let path = asked.last().unwrap();
            let failures = [Failure::NoConnection, Failure::Timeout, Failure::NoAnswer];
            let failing = failures.map(|failure| table.clone().failing(path, failure));
            for table in [&failing[..], &[table.with(path, 500, "")]].concat() {
                let world = World::new([(number, table)]);
                let (outcome, server) = look(&world, &mut port(number, true));
                assert!(![Outcome::Listed, Outcome::Stranger].contains(&outcome));
                assert_eq!(server["kind"], "unknown");
                assert_eq!(world.asked(number), asked);
            }
        }
    }

    #[test]
    fn an_lm_studio_whose_list_is_late_only_once_is_busy() {
        for (late, outcome, state) in [
            (2..3, Outcome::Loading, "loading"),
            (2..9, Outcome::NoAnswer, "no_answer"),
        ] {
            let world = World {
                late,
                ..World::new([(1234, lm_studio())])
            };
            let seen = look(&world, &mut port(1234, false));
            assert_eq!(seen, (outcome, quiet_studio(1234, state)));
            assert_eq!(world.asked(1234), [LIST; 3]);
        }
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
        let port = |(number, is_added)| Port::new(number, vec![&Ollama], is_added);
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
        let seen = once(&world, vec![Port::new(1, vec![&Ollama], false)]);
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
            let seen = once(&Native(&clock), vec![Port::new(port, vec![&Ollama], false)]);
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
