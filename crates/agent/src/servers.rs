//! `agent servers`: one look at the model servers on this computer. It sends nothing to anybody else.

use crate::view::words::{count, size};
use t3th3r_adapters::http::Local;
use t3th3r_adapters::ollama::Ollama;
use t3th3r_adapters::{Failure, Http, InferenceAdapter, LoadedModel, NoSize};

/// What it prints, and whether every question got its answer. Without a port it asks on the usual one.
pub fn look(port: Option<u16>) -> (String, bool) {
    let usual = Ollama.ports()[0];
    let mut http = Local::new(port.unwrap_or(usual), Ollama.allowed());
    text(&Ollama, &mut http, port.unwrap_or(usual), port.is_none())
}

fn text(
    server: &dyn InferenceAdapter,
    http: &mut dyn Http,
    port: u16,
    is_usual: bool,
) -> (String, bool) {
    let name = server.name();
    let found = match server.discover(http) {
        Ok(Some(found)) => found,
        Ok(None) => {
            let text = format!(
                "No model server found.\nPort {port} has another program. It does not\nanswer like {name}."
            );
            return (text, true);
        }
        Err(Failure::NoConnection) => {
            let mut text =
                format!("No model server found.\nNothing answers on port {port} ({name}).");
            if is_usual {
                text += &format!("\n\nIs {name} running? If it uses another port,\n");
                text += "name it:\n  t3th3r agent servers PORT";
            }
            return (text, true);
        }
        Err(failure) => {
            let problem = match failure {
                Failure::Timeout => "it did not\nanswer within 2 seconds",
                Failure::ServerError => "it answered\nwith an error",
                _ => "its answer\nbroke off",
            };
            let text = format!("Port {port} has a program, but {problem}. Try again.");
            return (text, false);
        }
    };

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
    let version = found.version;
    let text = format!("{name} {version}, port {port}\n\nLoaded now: {loaded}\nOn disk: {on_disk}");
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

    const PS: &str = "/api/ps";
    const TAGS: &str = "/api/tags";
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

    /// Compares the output for the usual port. `code` is the one with which the command ends.
    fn check(mut http: Table, expected: &str, code: i32) {
        let (text, is_complete) = text(&Ollama, &mut http, 11434, true);
        assert_eq!(text, expected.trim_start_matches('\n'));
        assert_eq!(is_complete, code == 0, "{expected}");
        assert_narrow(&text);
    }

    fn assert_narrow(text: &str) {
        for line in text.lines() {
            assert!(line.chars().count() <= 45, "{line}");
        }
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
        let (two, _) = text(&Ollama, &mut Table::ollama("0.40.26", TWO, NONE), 1, false);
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
    fn a_port_without_a_model_server_is_a_complete_answer() {
        let ollama = || Table::ollama("0.40.26", NONE, NONE);
        check(
            ollama().failing("/", Failure::NoConnection),
            "
No model server found.
Nothing answers on port 11434 (Ollama).

Is Ollama running? If it uses another port,
name it:
  t3th3r agent servers PORT",
            0,
        );
        let mut nobody = ollama().failing("/", Failure::NoConnection);
        assert_eq!(
            text(&Ollama, &mut nobody, 65_535, false),
            (
                "No model server found.\nNothing answers on port 65535 (Ollama).".into(),
                true
            )
        );
        check(
            ollama().with("/", 401, "private"),
            "
No model server found.
Port 11434 has another program. It does not
answer like Ollama.",
            0,
        );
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
    fn a_whole_look_asks_each_question_once_and_repeats_no_text_of_an_error() {
        let all = ["/", "/api/version", PS, TAGS];
        let ollama = || Table::ollama("0.24.0", TWO, &stored(5, 0));
        let error = r#"{"error":"open /home/example/private: no such file"}"#;
        for (mut http, asked) in [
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
            let (text, _) = text(&Ollama, &mut http, 11434, true);
            assert_eq!(http.asked, asked, "{text}");
            for part in ["example", "private", "file"] {
                assert!(!text.contains(part), "{text}");
            }
        }
    }

    #[test]
    fn large_numbers_still_fit() {
        let model = r#"{"name":"a","size":4000000000000,"context_length":10000000}"#;
        let many = format!("{{\"models\":[{}]}}", vec![model; 1_000].join(","));
        let version = "0.41.0-rc1";
        let mut http = Table::ollama(version, &many, &stored(1_234, 1_234));
        let (many, _) = text(&Ollama, &mut http, 65_535, true);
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
        assert_narrow(&many);
        for failure in [
            Failure::NoConnection,
            Failure::Timeout,
            Failure::NoAnswer,
            Failure::ServerError,
            Failure::BadReply,
        ] {
            for path in ["/", PS, TAGS] {
                let mut http = Table::ollama(version, NONE, NONE).failing(path, failure);
                assert_narrow(&text(&Ollama, &mut http, 65_535, true).0);
            }
        }
    }
}
