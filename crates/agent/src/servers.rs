//! `agent servers`: one look at the model servers on this computer. It sends nothing to anybody else.

use crate::background::ports;
use crate::view::words::{count, size};
use crate::visit;
use t3th3r_adapters::http::Local;
use t3th3r_adapters::{Allowed, Failure, Found, Http, InferenceAdapter, LoadedModel, NoSize};
use t3th3r_proto::v2::ServerKind;

/// Whether `agent servers add` works on this system.
const HAS_LIST: bool = cfg!(any(target_os = "macos", target_os = "windows"));
/// The window of LM Studio can be open while nobody listens on its port. Only for a computer that has it.
const SWITCH: &str = "Is one running? In LM Studio also switch on\n\
                      its server (Developer tab, \"Start server\").";

/// What one port gives.
enum Said {
    /// A server, and whether it gave all answers.
    Server(String, bool),
    /// A program that did not say what it is.
    Failed(String),
    Stranger(String),
    Nobody(String),
}

/// What it prints, and whether every question got its answer. Without a port it asks the usual ones of the servers that
/// can be here, and then those that somebody added.
pub fn look(port: Option<u16>) -> (String, bool) {
    let usual = visit::usual(std::env::home_dir().as_deref());
    look_at(port, &usual, &ports::added(), Local::new)
}

fn look_at<H: Http>(
    named: Option<u16>,
    usual: &[u16],
    added: &[u16],
    open: impl Fn(u16, &'static [Allowed]) -> H,
) -> (String, bool) {
    let ports: Vec<_> = match named {
        // Whoever names a port wants to know what is there, so every kind is asked.
        Some(port) => vec![(port, true)],
        None => {
            let ports = visit::ports(usual, added).into_iter();
            ports.map(|port| (port.number, port.is_added)).collect()
        }
    };
    let said = ports.iter().map(|one| ask(one.0, one.1, &open));
    let said: Vec<_> = said.collect();
    let has_server = said.iter().any(|one| matches!(one, Said::Server(..)));
    let has_failed = said.iter().any(|one| matches!(one, Said::Failed(_)));
    let has_gap = said.iter().any(|one| matches!(one, Said::Server(_, false)));

    let (mut texts, mut silent) = (Vec::new(), Vec::new());
    for (said, (_, is_added)) in said.into_iter().zip(ports) {
        match said {
            Said::Server(text, _) | Said::Failed(text) | Said::Stranger(text) => texts.push(text),
            // Otherwise everybody with one server would read each time that the other kind is not there.
            Said::Nobody(text) if is_added || !has_server => silent.push(text),
            Said::Nobody(_) => {}
        }
    }
    if !silent.is_empty() {
        texts.push(silent.join("\n"));
    }
    if !has_server && !has_failed {
        texts[0].insert_str(0, "No model server found.\n");
        let has_switch =
            |port: &u16| usual.contains(port) && has_lm_studio(&visit::adapters(*port, false));
        match named {
            None => {
                let all = visit::ADAPTERS.iter();
                let all = all.flat_map(|one| one.ports().iter().map(|port| (*port, one.name())));
                let away = all.filter(|(port, _)| !usual.contains(port) && !added.contains(port));
                texts.extend(away.map(|(port, name)| not_asked(port, name)));
                texts.push(help(usual.iter().any(has_switch)));
            }
            Some(port) if !silent.is_empty() && has_switch(&port) => texts.push(SWITCH.into()),
            Some(_) => {}
        }
    }
    (texts.join("\n\n"), !has_failed && !has_gap)
}

fn not_asked(port: u16, name: &str) -> String {
    format!(
        "Port {port} was not asked, because {name}\n\
         is not installed for this account. If it is\n\
         somewhere else, name the port:\n  t3th3r agent servers {port}"
    )
}

fn help(has_switch: bool) -> String {
    let begin = if has_switch {
        SWITCH
    } else {
        "Is one running?"
    };
    let mut text =
        format!("{begin}\nIf yours uses another port, name it:\n  t3th3r agent servers PORT");
    if HAS_LIST {
        text += "\nOr keep the port on a list:\n  t3th3r agent servers add PORT";
    }
    text
}

fn has_lm_studio(servers: &[&dyn InferenceAdapter]) -> bool {
    let mut kinds = servers.iter().map(|one| one.kind());
    kinds.any(|kind| kind == ServerKind::LM_STUDIO)
}

/// Asks one kind after the other, as long as another program answers.
fn ask<H: Http>(port: u16, is_added: bool, open: impl Fn(u16, &'static [Allowed]) -> H) -> Said {
    let servers = visit::adapters(port, is_added);
    for server in &servers {
        let mut http = open(port, server.allowed());
        let problem = match server.discover(&mut http) {
            Ok(Some(found)) => {
                let (text, is_complete) = tell(*server, &mut http, port, found);
                return Said::Server(text, is_complete);
            }
            Ok(None) => continue,
            Err(Failure::NoConnection) => {
                let usual = servers.iter().find(|one| one.ports().contains(&port));
                let usual = usual.map(|one| format!(" ({})", one.name()));
                let usual = usual.unwrap_or_default();
                return Said::Nobody(format!("Nothing answers on port {port}{usual}."));
            }
            Err(Failure::Timeout) => "it did not\nanswer within 2 seconds",
            Err(Failure::ServerError) => "it answered\nwith an error",
            Err(_) => "its answer\nbroke off",
        };
        let text = format!("Port {port} has a program, but {problem}. Try again.");
        return Said::Failed(text);
    }

    let names: Vec<_> = servers.iter().map(|one| one.name()).collect();
    let asked = names.join(" or ");
    let mut text = format!("Port {port} has a program that does not\nanswer like {asked}.");
    if has_lm_studio(&servers) {
        text += "\nIf it is LM Studio: it needs version 0.4.0\n\
                 or later, at least one model, and\nRequire Authentication off.";
    }
    let all = visit::adapters(port, true);
    let others = all.iter().map(|one| one.name());
    let others: Vec<_> = others.filter(|name| !names.contains(name)).collect();
    if !others.is_empty() {
        let (does, command) = if HAS_LIST {
            ("add", "servers add")
        } else {
            ("name", "servers")
        };
        let others = others.join(" or ");
        text += &format!("\nIf it is {others}, {does} the port:\n  t3th3r agent {command} {port}");
    }
    Said::Stranger(text)
}

/// What a server says, and whether it gave all answers.
fn tell(
    server: &dyn InferenceAdapter,
    http: &mut dyn Http,
    port: u16,
    found: Found,
) -> (String, bool) {
    let name = server.name();
    let loaded = server.models(http, &found);
    let on_disk = server.on_disk(http);
    let is_complete = loaded.is_ok() && on_disk.is_ok();
    let loaded = match loaded {
        Ok(models) => number(models.len()) + &list(name, &models),
        Err(Failure::Timeout) => {
            format!(
                "not known.\n{name} did not answer within 2 seconds.\n\
                 It can be busy with loading a model.\nTry again later."
            )
        }
        Err(failure) => not_known(name, failure),
    };
    let on_disk = match on_disk {
        Ok(on_disk) if on_disk.cloud > 0 => {
            let cloud = number(on_disk.cloud);
            format!("{}\nIn the cloud: {cloud}", number(on_disk.models))
        }
        Ok(on_disk) => number(on_disk.models),
        Err(failure) => not_known(name, failure),
    };
    let version = found.version.map(|version| format!(" {version}"));
    let version = version.unwrap_or_default();
    let text = format!("{name}{version}, port {port}\n\nLoaded now: {loaded}\nOn disk: {on_disk}");
    (text, is_complete)
}

fn number(models: usize) -> String {
    match models {
        0 => "none".into(),
        models => count(models as f64, "model"),
    }
}

/// The lines below "Loaded now".
fn list(server: &str, models: &[LoadedModel]) -> String {
    let mut text = String::new();
    for model in models {
        let memory = match model.memory_bytes {
            Ok(bytes) => {
                let (value, unit) = size(bytes as f64);
                format!("{value} {unit}")
            }
            Err(NoSize::Unreliable) => "—".into(),
            Err(NoSize::NotReported) => "not reported".into(),
        };
        let context = match model.context {
            Some(tokens) => format!("up to {}", count(tokens as f64, "token")),
            None => "not reported".into(),
        };
        let name = &model.name;
        text += &format!("\n  {name}\n    Memory:  {memory}\n    Context: {context}");
    }
    let mut sizes = models.iter().map(|model| model.memory_bytes);
    if sizes.any(|size| size == Err(NoSize::Unreliable)) {
        text += &format!("\n\"—\": this version of {server} does not say\n");
        text += "reliably how much memory that model takes.";
    }
    text
}

fn not_known(server: &str, failure: Failure) -> String {
    let why = match failure {
        Failure::Timeout => {
            format!("{server} did not answer within 2 seconds.\nTry again later.")
        }
        Failure::NoAnswer | Failure::NoConnection => {
            format!("The answer of {server} broke off.\nTry again.")
        }
        Failure::ServerError => format!("{server} answered with an error.\nTry again later."),
        Failure::NotAllowed | Failure::BadReply => {
            format!("This command cannot read the answer of\n{server}.")
        }
    };
    format!("not known.\n{why}")
}

#[cfg(test)]
#[path = "../../adapters/tests/table/mod.rs"]
pub mod table;

#[cfg(test)]
mod tests {
    use super::table::Table;
    use super::*;
    use std::cell::RefCell;
    use t3th3r_adapters::Reply;

    const PS: &str = "/api/ps";
    const TAGS: &str = "/api/tags";
    /// The only path of LM Studio.
    const LIST: &str = "/api/v1/models";
    /// Four loaded instances and five models on the disk.
    const FOUR: &str = include_str!("../../adapters/tests/fixtures/lm_studio/0.4.32/models.json");
    const NONE: &str = r#"{"models":[]}"#;

    /// So many models on the disk and in the cloud.
    fn stored(models: usize, cloud: usize) -> String {
        let here = vec![r#"{"name":"a"}"#; models];
        let there = vec![r#"{"name":"a","remote_host":"https://example.com"}"#; cloud];
        format!("{{\"models\":[{}]}}", [here, there].concat().join(","))
    }

    /// Two loaded models.
    const TWO: &str = r#"{"models":[
        {"name":"llama3.2:3b","size":3650722201,"context_length":4096,"details":{"format":"gguf"}},
        {"name":"qwen3:8b","size":6549825126,"context_length":40960,"details":{"format":"gguf"}}
    ]}"#;
    /// In version 0.40 only the size of the second one is right.
    const MIXED: &str = r#"{"models":[
        {"name":"llama3.2:3b","size":301234567,"context_length":4096,"details":{"format":"gguf"}},
        {"name":"gemma3:4b-mlx","size":4509715660,"context_length":131072,"details":{"format":"safetensors"}}
    ]}"#;

    /// The ports of an invented computer. On all others is `nobody`.
    struct World {
        ports: Vec<(u16, RefCell<Table>)>,
        nobody: RefCell<Table>,
        has_lm_studio: bool,
        /// Each port to which the command connects.
        opened: RefCell<Vec<u16>>,
    }

    /// Each question for a kind has a connection of its own, but they all go to the same table.
    struct Shared<'a>(&'a RefCell<Table>);

    impl Http for Shared<'_> {
        fn get(&mut self, path: &str) -> Result<Reply, Failure> {
            self.0.borrow_mut().get(path)
        }
    }

    impl World {
        fn new(ports: impl IntoIterator<Item = (u16, Table)>) -> Self {
            let ports = ports.into_iter();
            Self {
                ports: ports.map(|(port, table)| (port, table.into())).collect(),
                nobody: failing(Failure::NoConnection).into(),
                has_lm_studio: true,
                opened: RefCell::default(),
            }
        }

        fn look(&self, port: Option<u16>, added: &[u16]) -> (String, bool) {
            let usual = [11434, 1234];
            let usual = &usual[..if self.has_lm_studio { 2 } else { 1 }];
            let seen = look_at(port, usual, added, |port, _| {
                self.opened.borrow_mut().push(port);
                let table = self.ports.iter().find(|one| one.0 == port);
                Shared(table.map_or(&self.nobody, |one| &one.1))
            });
            // It also has to fit on a phone.
            for line in seen.0.lines() {
                assert!(line.chars().count() <= 45, "{line}");
            }
            seen
        }
    }

    /// A port that fails in this way, whoever asks.
    fn failing(failure: Failure) -> Table {
        let table = Table::default().failing("/", failure);
        table.failing(LIST, failure)
    }

    /// Compares the output for a port that somebody names. `code` is the one with which the command ends.
    fn check_on(port: u16, http: Table, expected: &str, code: i32) {
        let (text, is_complete) = World::new([(port, http)]).look(Some(port), &[]);
        assert_eq!(text, expected.trim_start_matches('\n'));
        assert_eq!(is_complete, code == 0, "{expected}");
    }

    fn check(http: Table, expected: &str, code: i32) {
        check_on(11434, http, expected, code);
    }

    #[test]
    fn the_loaded_models_come_with_their_memory_and_context() {
        check(
            Table::ollama("0.41.0", TWO, &stored(5, 0)),
            "
Ollama 0.41.0, port 11434

Loaded now: 2 models
  llama3.2:3b
    Memory:  3.4 GB
    Context: up to 4,096 tokens
  qwen3:8b
    Memory:  6.1 GB
    Context: up to 40,960 tokens
On disk: 5 models",
            0,
        );
        check(
            Table::ollama("0.40.26", NONE, &stored(4, 0)),
            "
Ollama 0.40.26, port 11434

Loaded now: none
On disk: 4 models",
            0,
        );
        check(
            Table::ollama("0.40.26", NONE, &stored(0, 1)),
            "
Ollama 0.40.26, port 11434

Loaded now: none
On disk: none
In the cloud: 1 model",
            0,
        );
    }

    #[test]
    fn a_size_that_is_not_reliable_has_one_reason_after_the_last_model() {
        check(
            Table::ollama("0.40.26", MIXED, &stored(5, 0)),
            "
Ollama 0.40.26, port 11434

Loaded now: 2 models
  llama3.2:3b
    Memory:  —
    Context: up to 4,096 tokens
  gemma3:4b-mlx
    Memory:  4.2 GB
    Context: up to 131,072 tokens
\"—\": this version of Ollama does not say
reliably how much memory that model takes.
On disk: 5 models",
            0,
        );
        let two = World::new([(1, Table::ollama("0.40.26", TWO, NONE))]);
        let (two, _) = two.look(Some(1), &[]);
        assert_eq!(two.matches("Memory:  —").count(), 2);
        assert_eq!(two.matches("reliably").count(), 1);
        // A number that is only missing needs no other version.
        check(
            Table::ollama("0.41.0", r#"{"models":[{"name":"a","size":0}]}"#, NONE),
            "
Ollama 0.41.0, port 11434

Loaded now: 1 model
  a
    Memory:  not reported
    Context: not reported
On disk: none",
            0,
        );
    }

    #[test]
    fn an_lm_studio_has_no_version_and_reports_no_memory() {
        check_on(
            1234,
            Table::lm_studio(FOUR),
            "
LM Studio, port 1234

Loaded now: 4 models
  example/example-chat-8b
    Memory:  not reported
    Context: up to 16,384 tokens
  example/example-chat-8b:2
    Memory:  not reported
    Context: up to 4,096 tokens
  desk-helper
    Memory:  not reported
    Context: up to 32,768 tokens
  text-embedding-example-v1
    Memory:  not reported
    Context: up to 2,048 tokens
On disk: 5 models",
            0,
        );
        check_on(
            65_535,
            Table::lm_studio(r#"{"models":[{"key":"a","loaded_instances":[]}]}"#),
            "
LM Studio, port 65535

Loaded now: none
On disk: 1 model",
            0,
        );
    }

    /// Every mix of what can be on the two usual ports and on one that somebody has added or named.
    #[test]
    fn the_ports_come_in_their_order_and_then_those_without_anybody() {
        // What is on the ports 11434, 1234 and 8080, a "+" if somebody has added the port, and the port that somebody
        // names. Then the parts of the text with their ports, and the exit code. With a "?" LM Studio is not installed
        // for this account, whatever is on its port.
        let cases = "
            nobody  nobody   -        -     none silent-11434 silent-1234 / switch help = 0
            ollama  nobody   -        -     ollama-11434 = 0
            nobody  studio   -        -     studio-1234 = 0
            ollama  studio   -        -     ollama-11434 / studio-1234 = 0
            other   nobody   -        -     none other-11434 / silent-1234 / switch help = 0
            other   studio   -        -     other-11434 / studio-1234 = 0
            late    nobody   -        -     late-11434 / silent-1234 = 1
            late    studio   -        -     late-11434 / studio-1234 = 1
            nobody  nobody   +nobody  -     none silent-11434 silent-1234 silent-8080 / switch help = 0
            ollama  nobody   +nobody  -     ollama-11434 / silent-8080 = 0
            nobody  nobody   +ollama  -     ollama-8080 = 0
            +nobody studio   -        -     studio-1234 / silent-11434 = 0
            nobody  nobody   +late    -     late-8080 / silent-11434 silent-1234 = 1
            ollama  +nobody  ollama   8080  ollama-8080 = 0
            ollama  studio   nobody   8080  none silent-8080 = 0
            ollama  nobody   +ollama  1234  none silent-1234 / switch = 0
            nobody  studio   -        11434 none silent-11434 = 0
            ollama  other    -        1234  none neither-1234 = 0
            ollama  studio   other    8080  none other-8080 = 0
            ollama  studio   late     8080  late-8080 = 1
            nobody  ollama   -        -     none other-1234 / silent-11434 / switch help = 0
            nobody  +ollama  -        -     ollama-1234 = 0
            nobody  ollama   -        1234  ollama-1234 = 0
            ollama  studio   +other   -     ollama-11434 / studio-1234 / other-8080 = 0
            ollama  +nobody  +late    -     ollama-11434 / late-8080 / silent-1234 = 1
            gap     studio   -        -     gap-11434 / studio-1234 = 1
            nobody  ?nobody  -        -     none silent-11434 / away / plain help = 0
            nobody  ?studio  -        -     none silent-11434 / away / plain help = 0
            ollama  ?studio  -        -     ollama-11434 = 0
            gap     ?studio  -        -     gap-11434 = 1
            other   ?studio  -        -     none other-11434 / away / plain help = 0
            late    ?studio  -        -     late-11434 = 1
            nobody  ?studio  +nobody  -     none silent-11434 silent-8080 / away / plain help = 0
            nobody  ?studio  +ollama  -     ollama-8080 = 0
            ollama  ?studio  +nobody  -     ollama-11434 / silent-8080 = 0
            nobody  ?+studio -        -     studio-1234 = 0
            nobody  ?+ollama -        -     ollama-1234 = 0
            nobody  ?+nobody -        -     none silent-11434 silent-1234 / plain help = 0
            nobody  ?studio  -        1234  studio-1234 = 0
            nobody  ?nobody  -        1234  none silent-1234 = 0
            nobody  ?studio  -        11434 none silent-11434 = 0
        ";
        // Nobody can keep a list on Linux, but everybody can name a port.
        let (keep, add) = match cfg!(target_os = "linux") {
            true => ("", "name the port:\n  t3th3r agent servers"),
            false => (
                "\nOr keep the port on a list:\n  t3th3r agent servers add PORT",
                "add the port:\n  t3th3r agent servers add",
            ),
        };
        let needs = "\nIf it is LM Studio: it needs version 0.4.0
or later, at least one model, and
Require Authentication off.";
        let strange = |port: &str, who: &str, end: &str| {
            format!("Port {port} has a program that does not\nanswer like {who}.{end}")
        };
        let part = |word: &str| match word.split_once('-').unwrap_or((word, "")) {
            ("none", _) => "No model server found.".into(),
            ("switch", _) => "Is one running? In LM Studio also switch on
its server (Developer tab, \"Start server\")."
                .into(),
            ("plain", _) => "Is one running?".into(),
            ("away", _) => "Port 1234 was not asked, because LM Studio
is not installed for this account. If it is
somewhere else, name the port:
  t3th3r agent servers 1234"
                .into(),
            ("help", _) => {
                format!("If yours uses another port, name it:\n  t3th3r agent servers PORT{keep}")
            }
            ("silent", "11434") => "Nothing answers on port 11434 (Ollama).".into(),
            ("silent", "1234") => "Nothing answers on port 1234 (LM Studio).".into(),
            ("silent", port) => format!("Nothing answers on port {port}."),
            ("ollama", port) => {
                format!("Ollama 0.40.26, port {port}\n\nLoaded now: none\nOn disk: 4 models")
            }
            ("gap", port) => format!(
                "Ollama 0.40.26, port {port}\n\nLoaded now: none\nOn disk: not known.
Ollama answered with an error.\nTry again later."
            ),
            ("studio", port) => {
                format!("LM Studio, port {port}\n\nLoaded now: none\nOn disk: 1 model")
            }
            ("late", port) => format!(
                "Port {port} has a program, but it did not\nanswer within 2 seconds. Try again."
            ),
            ("other", "11434") => {
                let add = format!("\nIf it is LM Studio, {add} 11434");
                strange("11434", "Ollama", &add)
            }
            ("other", "1234") => {
                let add = format!("{needs}\nIf it is Ollama, {add} 1234");
                strange("1234", "LM Studio", &add)
            }
            ("neither", port) => strange(port, "LM Studio or Ollama", needs),
            (_, port) => strange(port, "Ollama or LM Studio", needs),
        };
        let ollama = || Table::ollama("0.40.26", NONE, &stored(4, 0));
        let on = |what: &str| match what.trim_start_matches(['?', '+']) {
            "ollama" => ollama(),
            "gap" => ollama().with(TAGS, 500, ""),
            "studio" => Table::lm_studio(r#"{"models":[{"key":"a","loaded_instances":[]}]}"#),
            // Another program, or an LM Studio that asks for a key.
            "other" => failing(Failure::NoConnection)
                .with("/", 401, "")
                .with(LIST, 401, ""),
            "late" => failing(Failure::Timeout),
            _ => failing(Failure::NoConnection),
        };
        for case in cases.trim().lines() {
            let (before, code) = case.split_once(" = ").unwrap();
            let words: Vec<_> = before.split_whitespace().collect();
            let ports = || [11434, 1234, 8080].into_iter().zip(&words);
            let mut world = World::new(ports().map(|(port, what)| (port, on(what))));
            world.has_lm_studio = !words[1].starts_with('?');
            let added = ports().filter(|(_, what)| what.contains('+'));
            let added: Vec<_> = added.map(|(port, _)| port).collect();
            let named = words[3].parse().ok();
            let (text, is_complete) = world.look(named, &added);
            let is_asked = match named {
                Some(port) => port == 1234,
                None => world.has_lm_studio || added.contains(&1234),
            };
            assert_eq!(world.opened.borrow().contains(&1234), is_asked, "{case}");

            let parts = words[4..].split(|word| *word == "/");
            let parts = parts.map(|words| words.iter().copied().map(part).collect::<Vec<_>>());
            let expected = parts.map(|lines| lines.join("\n")).collect::<Vec<_>>();
            assert_eq!(text, expected.join("\n\n"), "{case}");
            assert_eq!(is_complete, code == "0", "{case}");
        }
    }

    #[test]
    fn a_program_that_does_not_answer_can_be_tried_again() {
        for path in ["/", "/api/version"] {
            let failing = |failure| Table::ollama("0.40.26", NONE, NONE).failing(path, failure);
            check(
                failing(Failure::Timeout),
                "
Port 11434 has a program, but it did not
answer within 2 seconds. Try again.",
                1,
            );
            check(
                failing(Failure::NoAnswer),
                "
Port 11434 has a program, but its answer
broke off. Try again.",
                1,
            );
            check(
                Table::ollama("0.40.26", NONE, NONE).with(path, 500, "private"),
                "
Port 11434 has a program, but it answered
with an error. Try again.",
                1,
            );
        }
    }

    #[test]
    fn a_missing_list_has_its_reason_and_the_other_one_is_still_shown() {
        let busy = "Ollama did not answer within 2 seconds.
It can be busy with loading a model.
Try again later.";
        let late = "Ollama did not answer within 2 seconds.
Try again later.";
        let ended = "The answer of Ollama broke off.
Try again.";
        let error = "Ollama answered with an error.
Try again later.";
        let strange = "This command cannot read the answer of
Ollama.";
        for (failure, loaded, on_disk) in [
            (Failure::Timeout, busy, late),
            (Failure::NoAnswer, ended, ended),
            (Failure::NoConnection, ended, ended),
            (Failure::ServerError, error, error),
            (Failure::BadReply, strange, strange),
        ] {
            let ollama = || Table::ollama("0.40.26", NONE, &stored(4, 0));
            check(
                ollama().failing(PS, failure),
                &format!(
                    "Ollama 0.40.26, port 11434\n\nLoaded now: not known.\n{loaded}\nOn disk: 4 models"
                ),
                1,
            );
            check(
                ollama().failing(TAGS, failure),
                &format!(
                    "Ollama 0.40.26, port 11434\n\nLoaded now: none\nOn disk: not known.\n{on_disk}"
                ),
                1,
            );
        }
    }

    #[test]
    fn an_lm_studio_without_an_answer_has_the_same_words() {
        for (failure, text) in [
            (Failure::Timeout, "it did not\nanswer within 2 seconds"),
            (Failure::NoAnswer, "its answer\nbroke off"),
            (Failure::ServerError, "it answered\nwith an error"),
        ] {
            let text = format!("Port 1234 has a program, but {text}. Try again.");
            let lm_studio = Table::lm_studio(FOUR).failing(LIST, failure);
            check_on(1234, lm_studio, &text, 1);
        }
        // The first entry says what it is, but nobody can read the second one.
        check_on(
            1234,
            Table::lm_studio(r#"{"models":[{"key":"a","loaded_instances":[]},{"key":"b"}]}"#),
            "
LM Studio, port 1234

Loaded now: not known.
This command cannot read the answer of
LM Studio.
On disk: not known.
This command cannot read the answer of
LM Studio.",
            1,
        );
    }

    #[test]
    fn a_whole_look_asks_each_question_once_and_repeats_no_text_of_an_error() {
        let all = ["/", "/api/version", PS, TAGS];
        let ollama = || Table::ollama("0.24.0", TWO, &stored(5, 0));
        let error = r#"{"error":"open /home/example/private: no such file"}"#;
        let check = |port, http: Table, asked: &[&str], added: &[u16]| {
            let world = World::new([(port, http)]);
            let (text, _) = world.look(None, added);
            assert_eq!(world.ports[0].1.borrow().asked, asked, "{text}");
            for part in ["/home", "private", "file"] {
                assert!(!text.contains(part), "{text}");
            }
        };
        for (http, asked) in [
            (Table::ollama("0.24.0", NONE, NONE), &all[..]),
            (ollama(), &all),
            (ollama().failing(PS, Failure::Timeout), &all),
            (ollama().with(PS, 401, error), &all),
            (ollama().with(PS, 200, error), &all),
            (ollama().with(TAGS, 500, error), &all),
            (ollama().with("/", 500, error), &all[..1]),
            (ollama().with("/api/version", 200, error), &all[..2]),
            (ollama().failing("/", Failure::NoConnection), &all[..1]),
        ] {
            check(11434, http, asked, &[]);
        }
        let lm_studio = || Table::lm_studio(FOUR);
        let key = r#"{"error":{"code":"invalid_api_key","message":"private"}}"#;
        for (http, asked) in [
            (lm_studio(), &[LIST; 3][..]),
            (lm_studio().with(LIST, 401, key), &[LIST]),
            (lm_studio().with(LIST, 200, error), &[LIST]),
            (lm_studio().with(LIST, 404, error), &[LIST]),
            (lm_studio().with(LIST, 500, error), &[LIST]),
            (lm_studio().failing(LIST, Failure::Timeout), &[LIST]),
            (lm_studio().failing(LIST, Failure::NoConnection), &[LIST]),
        ] {
            check(1234, http, asked, &[]);
        }

        // On an added port every kind is asked, but only as long as another program answers.
        let strange = || ollama().with("/", 401, error).with(LIST, 401, key);
        check(8080, strange(), &["/", LIST], &[8080]);
        check(1234, strange(), &[LIST, "/"], &[1234]);
        check(8080, ollama(), &all, &[8080]);
        check(8080, lm_studio(), &["/", LIST, LIST, LIST], &[8080]);
        let late = strange().failing("/", Failure::Timeout);
        check(8080, late, &["/"], &[8080]);
    }

    #[test]
    fn large_numbers_still_fit() {
        let model = r#"{"name":"a","size":4000000000000,"context_length":10000000}"#;
        let many = format!("{{\"models\":[{}]}}", vec![model; 1_000].join(","));
        let version = "0.41.0-rc1";
        let http = Table::ollama(version, &many, &stored(1_234, 1_234));
        let (many, _) = World::new([(65_535, http)]).look(Some(65_535), &[]);
        for line in [
            "Ollama 0.41.0-rc1, port 65535",
            "Loaded now: 1,000 models",
            "    Memory:  3.6 TB",
            "    Context: up to 10,000,000 tokens",
            "On disk: 1,234 models",
            "In the cloud: 1,234 models",
        ] {
            assert!(many.lines().any(|one| one == line), "{line}");
        }
        for failure in [
            Failure::NoConnection,
            Failure::Timeout,
            Failure::NoAnswer,
            Failure::ServerError,
            Failure::BadReply,
        ] {
            for path in ["/", PS, TAGS] {
                let http = Table::ollama(version, NONE, NONE).failing(path, failure);
                World::new([(65_535, http)]).look(Some(65_535), &[]);
            }
        }
    }
}
