//! The model servers of the machines: what the hub says about each one, what they do together, and when one that
//! somebody has added is down. The names of models are private, so they are only in the newest sample of a machine
//! and in the answer.

use super::{Age, MAX_TEXT, MEASURED, Now, PATIENCE_MS, UNAVAILABLE, cut, visible, word};
use std::collections::BTreeMap;
use t3th3r_proto::api::{Count, Model, Server, ServerSum, Servers, Word};
use t3th3r_proto::v2::{
    self, LoadedModel, MAX_MODELS, MAX_SERVERS, MAX_WHOLE, Reason, ServerKind, ServerState,
    Snapshot,
};

/// The words of `ServerKind` and `ServerState` in the answer.
const UNKNOWN: &str = "unknown";
const UP: &str = "up";
/// So long the hub repeats what a server last said. After that nobody knows what it does.
const GONE_MS: u64 = 60_000;
/// An added server is down after so much time without an answer. A restart or an update needs less. The agent asks
/// a port on which it never found a server only once a minute.
const DOWN_MS: u64 = 300_000;

/// What one sample says about the servers of its machine.
pub(super) struct Seen {
    reason: Option<Word>,
    /// Each one with all that the agent sent, and the age of its list of models.
    list: Vec<(Server, Option<Age>)>,
}

impl Seen {
    /// `age` is the one of the sample. None if it has no list and no reason. The reader of the request has checked
    /// all numbers and names, and each word except the reason.
    pub fn of(live: &Snapshot, age: Age) -> Option<Self> {
        let list = match live.servers.as_ref()? {
            v2::Servers::Measured { list } => list,
            v2::Servers::Unavailable { reason } => {
                let reason = Some(visible(reason));
                let list = Vec::new();
                return Some(Self { reason, list });
            }
        };
        let model = |one: &LoadedModel| Model {
            name: one.name.clone(),
            memory_bytes: one.memory_bytes,
            context: one.context,
        };
        let read = |one: &v2::Server| {
            // Ollama changes the order with each answer, and no name on a screen may change its place for that.
            let mut models: Vec<_> = one.models.iter().map(model).collect();
            models.sort_by_cached_key(|one| (one.name.to_lowercase(), one.name.clone()));
            let server = Server {
                kind: word(&one.kind),
                port: one.port,
                state: word(&one.state),
                is_added: one.is_added,
                attention: [ServerState::NO_ANSWER, ServerState::BAD_ANSWER].contains(&one.state),
                is_silent: false,
                version: one.version.as_ref().map(|text| cut(text, MAX_TEXT)),
                more_from: more_from(one),
                age_ms: None,
                on_disk: one.on_disk.map(u64::from),
                // No agent sends it yet.
                streams: None,
                models: Some(models),
            };
            (server, listed(one, live, age))
        };
        let list = list.iter().map(read).collect();
        Some(Self { reason: None, list })
    }

    pub fn at(&self, now: Now) -> Servers {
        let list = self.list.iter().map(|(server, age)| {
            let mut server = server.clone();
            server.age_ms = age.map(|age| age.at(now).min(MAX_WHOLE));
            let is_up = server.state == UP;
            let is_known = server.age_ms.is_some_and(|ms| is_up || ms < GONE_MS);
            if !is_known {
                (server.on_disk, server.streams) = (None, None);
            }
            // Only a server that is up says with an empty list that nothing is loaded.
            let says = |models: &Vec<Model>| is_known && (is_up || !models.is_empty());
            server.models = server.models.filter(says);
            server.more_from = server.more_from.filter(|_| server.models.is_some());
            // Without a model nothing can run, so it does not matter that such a server says nothing about it.
            server.is_silent =
                is_server(&server) && server.streams.is_none() && loaded(&server) != Some(0);
            server
        });
        let list: Vec<_> = list.collect();
        let status = if self.reason.is_none() {
            MEASURED
        } else {
            UNAVAILABLE
        };
        Servers {
            status: status.into(),
            reason: self.reason.clone(),
            sum: sum([&*list].into_iter()),
            list,
        }
    }
}

/// The age of the list of models.
fn listed(one: &v2::Server, live: &Snapshot, age: Age) -> Option<Age> {
    Some(age.of_part(live.taken_at_unix_ms, one.observed_at_unix_ms?))
}

/// The version from which on such a server says more: Ollama then measures the memory of all its models. `measures`
/// in `crates/adapters/src/ollama.rs` has the same number.
fn more_from(one: &v2::Server) -> Option<Word> {
    let mut parts = one.version.as_ref()?.split('.').map(str::parse::<u32>);
    let numbers = (parts.next()?.ok()?, parts.next()?.ok()?);
    // 0.0.0 is a build without a number.
    let is_older = one.kind == ServerKind::OLLAMA && ((0, 1)..(0, 41)).contains(&numbers);
    // It measures MLX models before that.
    let is_missing = one.models.iter().any(|one| one.memory_bytes.is_none());
    (is_older && is_missing).then(|| "0.41".into())
}

/// Nobody knows whether there is a server on a port where none has said who it is.
fn is_server(one: &Server) -> bool {
    one.kind != UNKNOWN
}

fn loaded(one: &Server) -> Option<u64> {
    Some(one.models.as_ref()?.len() as u64)
}

/// What these servers do together: those of one machine, or those of all. Each machine has a list.
pub(super) fn sum<'a>(lists: impl Iterator<Item = &'a [Server]> + Clone) -> ServerSum {
    // The agent of such a machine has no room for one more model.
    let is_full =
        |list: &[Server]| list.iter().filter_map(loaded).sum::<u64>() >= MAX_MODELS as u64;
    let has_full = lists.clone().any(is_full);
    let servers = lists.flatten().filter(|one| is_server(one));
    let can_work = |one: &&Server| one.is_silent || one.streams.is_some();
    let streams = count(servers.clone().filter(can_work).map(|one| one.streams));
    let silent = servers.clone().filter(|one| one.is_silent);
    let mut silent_kinds: Vec<Word> = Vec::new();
    for server in silent.clone() {
        if !silent_kinds.contains(&server.kind) {
            silent_kinds.push(server.kind.clone());
        }
    }
    let work = match streams {
        Some(Count { value: 1.., .. }) => "busy",
        Some(_) => "idle",
        None => "unknown",
    };
    let mut models = count(servers.clone().map(loaded));
    if let Some(models) = &mut models {
        models.at_least |= has_full;
    }
    ServerSum {
        work: work.into(),
        streams,
        models,
        on_disk: count(servers.map(|one| one.on_disk)),
        silent: silent.count() as u64,
        silent_kinds,
    }
}

/// None if nobody says anything, and for "at least 0", which says nothing.
fn count(parts: impl Iterator<Item = Option<u64>>) -> Option<Count> {
    let (mut said, mut at_least) = (None, false);
    for part in parts {
        match part {
            Some(part) => said = Some(said.unwrap_or(0) + part),
            None => at_least = true,
        }
    }
    let value = said.filter(|value| *value > 0 || !at_least)?;
    Some(Count { value, at_least })
}

/// The added servers of a machine by their ports, because the kind of one can change from `unknown` to the real one.
#[derive(Default)]
pub(super) struct Down(BTreeMap<u16, Added>);

#[derive(Clone, Copy)]
struct Added {
    /// The last sample with this port in its list.
    last: Age,
    /// None if it answered then.
    unanswered: Option<Unanswered>,
}

#[derive(Clone, Copy)]
struct Unanswered {
    /// The first sample in which it did not answer.
    first: Age,
    /// When it last gave a list, or that sample if it never did. None if it can have begun before.
    since: Option<Age>,
}

impl Added {
    /// After so much time nobody knows whether it is still true. The machine or the hub slept, or somebody has taken
    /// the port away.
    fn is_known(&self, now: Now) -> bool {
        self.last.at(now) < PATIENCE_MS
    }
}

impl Down {
    /// The next sample. One without a list says nothing. An agent that has just started, or is back from a sleep, puts
    /// a port into its list only after it has asked it. So one that is missing says nothing either.
    pub fn add(&mut self, live: &Snapshot, age: Age) {
        let list = match &live.servers {
            Some(v2::Servers::Measured { list }) => list,
            Some(v2::Servers::Unavailable { reason }) if *reason == Reason::SWITCHED_OFF => {
                self.0.clear();
                return;
            }
            _ => return,
        };
        self.0.retain(|_, one| one.is_known(age.arrived));
        for one in list {
            let before = self.0.remove(&one.port);
            // A machine that lies could send other ports each time.
            if !one.is_added || self.0.len() == MAX_SERVERS {
                continue;
            }
            // If it answers only while no sample comes, for less than a minute, the hub overlooks that.
            let unanswered = (one.state == ServerState::NO_ANSWER).then(|| {
                let first = || Unanswered {
                    first: age,
                    since: listed(one, live, age).or(before.map(|_| age)),
                };
                before.and_then(|one| one.unanswered).unwrap_or_else(first)
            });
            let last = age;
            self.0.insert(one.port, Added { last, unanswered });
        }
    }

    /// The ports of those that are down, and since when the first of them is. None instead of a time if that can have
    /// begun before the hub could know it.
    pub fn at(&self, now: Now) -> Option<(Vec<u16>, Option<Age>)> {
        let known = self.0.iter().filter(|(_, one)| one.is_known(now));
        let down = known.filter_map(|(port, one)| {
            let Unanswered { first, since } = one.unanswered?;
            // Nobody knows what came after the last sample.
            let down_ms = first.at(now).saturating_sub(one.last.at(now));
            (down_ms >= DOWN_MS).then_some((*port, since))
        });
        let (ports, since): (Vec<_>, Vec<_>) = down.unzip();
        let since: Option<Vec<_>> = since.into_iter().collect();
        let since = since.and_then(|all| all.into_iter().max_by_key(|since| since.at(now)));
        (!ports.is_empty()).then_some((ports, since))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value as Json, json};

    const EXAMPLE: &str = include_str!("../../../proto/tests/fixtures/snapshot-v2-macos.json");
    /// When the example was taken.
    const TAKEN: u64 = 1_700_000_000_000;

    /// What the hub says about these servers in the moment of their sample. No agent sends streams yet, so they come
    /// separately.
    fn shown(list: &Json, streams: &[Option<u64>]) -> Servers {
        let mut live: Json = serde_json::from_str(EXAMPLE).unwrap();
        live["servers"] = json!({"status": "measured", "list": list});
        let live = Snapshot::read(live.to_string().as_bytes()).unwrap();
        let now = Now {
            unix_ms: TAKEN,
            boot_ms: 7_000_000,
        };
        let age = Age {
            arrived: now,
            ms: 0,
        };
        let mut seen = Seen::of(&live, age).unwrap();
        for ((server, _), streams) in seen.list.iter_mut().zip(streams) {
            server.streams = *streams;
        }
        let shown = seen.at(now);
        assert_eq!(shown.list.len(), list.as_array().unwrap().len());
        shown
    }

    /// `-` is null, and a plus means "at least".
    fn said(count: Option<Count>) -> String {
        let plus = |at_least| if at_least { "+" } else { "" };
        count.map_or("-".into(), |one| {
            format!("{}{}", one.value, plus(one.at_least))
        })
    }

    #[test]
    fn a_sum_never_takes_a_silent_server_for_a_0() {
        // Each server has its kind, its state, the age of its list in seconds, the number of its loaded models and
        // its streams, and 5 models on the disk. One without an age has never given a list. The sum has `work`, the
        // streams, the models, those on the disks, and how many are silent, with their kinds.
        for (servers, expected) in [
            ("", "unknown - - - 0"),
            ("ollama up 4 0", "unknown - 0 5 0"),
            ("ollama up 4 2", "unknown - 2 5 1 ollama"),
            ("ollama no_answer 20 3", "unknown - 3 5 1 ollama"),
            ("ollama no_answer 60 3", "unknown - - - 1 ollama"),
            ("ollama no_answer 12 0", "unknown - - 5 1 ollama"),
            ("ollama loading 61 1", "unknown - - - 1 ollama"),
            ("llama_cpp up 4 1 2", "busy 2 1 5 0"),
            ("llama_cpp no_answer 300 1 2", "unknown - - - 1 llama_cpp"),
            ("llama_cpp up 4 1 0", "idle 0 1 5 0"),
            ("llama_cpp up 4 1 0, ollama up 4 0", "idle 0 1 10 0"),
            ("llama_cpp up 4 1 2, ollama up 4 1", "busy 2+ 2 10 1 ollama"),
            (
                "llama_cpp up 4 1 0, ollama up 4 1",
                "unknown - 2 10 1 ollama",
            ),
            (
                "ollama up 4 0, ollama no_answer 300 0, ollama no_answer 300 0, lm_studio up 4 3",
                "unknown - 3+ 10+ 3 ollama lm_studio",
            ),
            (
                "ollama up 4 0, ollama no_answer 300 0",
                "unknown - - 5+ 1 ollama",
            ),
            ("ollama up 4 0, unknown no_answer", "unknown - 0 5 0"),
            ("unknown no_answer", "unknown - - - 0"),
            // The kinds are in the order of the list.
            (
                "lm_studio up 4 3, llama_cpp up 4 1 2, llama_cpp up 4 1 3, ollama up 4 1",
                "busy 5+ 6 20 2 lm_studio ollama",
            ),
        ] {
            let read = |(port, one): (usize, &str)| {
                let words: Vec<_> = one.split(' ').collect();
                let number = |place: usize| words.get(place)?.parse::<u64>().ok();
                let names = (0..number(3).unwrap_or(0)).map(|one| json!({"name": one.to_string()}));
                let names: Vec<_> = names.collect();
                let server = json!({"kind": words[0], "port": port + 1, "state": words[1], "models": names,
                    "on_disk": number(2).map(|_| 5),
                    "observed_at_unix_ms": number(2).map(|seconds| TAKEN - seconds * 1_000)});
                (server, number(4))
            };
            let all = servers.split(", ").filter(|one| !one.is_empty());
            let (list, streams): (Vec<_>, Vec<_>) = all.enumerate().map(read).unzip();
            let sum = shown(&json!(list), &streams).sum;
            let counts = [sum.streams, sum.models, sum.on_disk].map(said).join(" ");
            let mut own = format!("{} {counts} {}", sum.work, sum.silent);
            for kind in &sum.silent_kinds {
                own += &format!(" {kind}");
            }
            assert_eq!(own, expected, "{servers}");
        }
    }

    #[test]
    fn a_model_keeps_its_place_and_32_are_not_all() {
        let server = |port: u16, names: &[String]| {
            let models: Vec<_> = names.iter().map(|name| json!({"name": name})).collect();
            json!({"kind": "ollama", "port": port, "state": "up", "models": models,
                "observed_at_unix_ms": TAKEN})
        };
        let names = ["b:8b", "B:3b", "a:8b", "Z:1b", "b:8B"].map(String::from);
        let mut other = names.clone();
        other.rotate_left(2);
        for names in [names, other] {
            let shown = shown(&json!([server(1, &names)]), &[]);
            let models = shown.list[0].models.as_ref().unwrap();
            let own: Vec<_> = models.iter().map(|one| &*one.name).collect();
            assert_eq!(own, ["a:8b", "B:3b", "b:8B", "b:8b", "Z:1b"]);
        }
        // The limit is for all servers of one machine together.
        let many = |count: usize| (0..count).map(|one| one.to_string()).collect::<Vec<_>>();
        for (first, second, expected) in [(31, 0, "31"), (32, 0, "32+"), (20, 12, "32+")] {
            let list = json!([server(1, &many(first)), server(2, &many(second))]);
            assert_eq!(said(shown(&list, &[]).sum.models), expected);
        }
    }

    #[test]
    fn an_update_is_only_for_a_server_that_would_say_more_then() {
        let with = json!({"name": "example-chat:8b", "memory_bytes": 1024});
        let without = json!({"name": "example-small:3b"});
        let both = json!([with, without]);
        for (kind, version, models, more) in [
            ("ollama", json!("0.21.2"), &both, true),
            ("ollama", json!("0.40.26"), &both, true),
            ("ollama", json!("0.1.0"), &json!([without]), true),
            // It measures these models.
            ("ollama", json!("0.40.26"), &json!([with]), false),
            ("ollama", json!("0.40.26"), &json!([]), false),
            ("ollama", json!("0.41.0-rc1"), &both, false),
            ("ollama", json!("1.0.0"), &both, false),
            ("ollama", json!("1.40.0"), &both, false),
            ("ollama", json!("0.0.0"), &both, false),
            ("ollama", json!("x.y"), &both, false),
            ("ollama", json!("7"), &both, false),
            ("ollama", Json::Null, &both, false),
            ("lm_studio", json!("0.21.2"), &both, false),
        ] {
            let more = more.then(|| Word::from("0.41"));
            // After a minute without an answer nobody knows which models it has.
            for (state, seconds, more) in [
                ("up", 4, &more),
                ("no_answer", 59, &more),
                ("no_answer", 60, &None),
            ] {
                let list = json!([{"kind": kind, "port": 1, "state": state, "version": version,
                    "observed_at_unix_ms": TAKEN - seconds * 1_000, "models": models}]);
                let shown = shown(&list, &[]);
                let text = format!("{kind} {version} {models} {state} {seconds}");
                assert_eq!(&shown.list[0].more_from, more, "{text}");
                assert_eq!(shown.list[0].version.as_deref(), version.as_str());
            }
        }
    }
}
