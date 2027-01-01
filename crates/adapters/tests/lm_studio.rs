//! LM Studio, with invented answers in the shape of its documentation: `1_developer/2_rest/list.md` in
//! `lmstudio-ai/docs`, commit e35e35a8d215 for 0.4.0 and 8c7159be3ffe for 0.4.32. No test asks a real server.

use serde_json::{Value, json};
use t3th3r_adapters::lm_studio::LmStudio;
use t3th3r_adapters::{Failure, Found, InferenceAdapter, LoadedModel, NoSize, OnDisk};
use t3th3r_proto::v2::ServerKind;
use table::Table;

mod table;

const LIST: &str = "/api/v1/models";
const FIRST: &str = include_str!("fixtures/lm_studio/0.4.0/models.json");
const NEWEST: &str = include_str!("fixtures/lm_studio/0.4.32/models.json");
/// It says no version.
const FOUND: Found = Found { version: None };

fn model(name: &str, context: Option<u64>) -> LoadedModel {
    LoadedModel {
        name: name.into(),
        memory_bytes: Err(NoSize::NotReported),
        context,
    }
}

fn discover(list: &str) -> Result<Option<Found>, Failure> {
    LmStudio.discover(&mut Table::lm_studio(list))
}

fn models(list: &str) -> Result<Vec<LoadedModel>, Failure> {
    LmStudio.models(&mut Table::lm_studio(list), &FOUND)
}

fn on_disk(list: &str) -> Result<OnDisk, Failure> {
    LmStudio.on_disk(&mut Table::lm_studio(list))
}

fn disk(models: usize) -> Result<OnDisk, Failure> {
    Ok(OnDisk { models, cloud: 0 })
}

/// Both fixtures with their loaded models and the number of those on the disk.
fn versions() -> [(&'static str, Vec<LoadedModel>, usize); 2] {
    [
        (FIRST, vec![model("example-small-3b", Some(4_096))], 2),
        (
            NEWEST,
            vec![
                model("example/example-chat-8b", Some(16_384)),
                model("example/example-chat-8b:2", Some(4_096)),
                model("desk-helper", Some(32_768)),
                model("text-embedding-example-v1", Some(2_048)),
            ],
            5,
        ),
    ]
}

/// One loaded instance with this JSON.
fn loaded(instance: &str) -> String {
    format!(r#"{{"models":[{{"key":"a","loaded_instances":[{instance}]}}]}}"#)
}

#[test]
fn each_version_gives_its_loaded_models_and_counts_those_on_the_disk() {
    for (list, loaded, count) in versions() {
        assert_eq!(discover(list), Ok(Some(FOUND)));
        assert_eq!(models(list), Ok(loaded));
        assert_eq!(on_disk(list), disk(count));
    }
    let none = r#"{ "models": [ { "key": "a", "loaded_instances": [ ] } ] }"#;
    assert_eq!(discover(none), Ok(Some(FOUND)));
    assert_eq!(models(none), Ok(vec![]));
    assert_eq!(on_disk(none), disk(1));
}

/// `size_bytes` is the size on the disk.
#[test]
fn no_model_has_a_memory() {
    for size in ["1", "5555555555", "0", "null", "\"12\""] {
        let list = format!(
            r#"{{"models":[{{"key":"a","size_bytes":{size},"loaded_instances":[
                {{"id":"a","size_bytes":{size},"config":{{"size_bytes":{size}}}}}
            ]}}]}}"#
        );
        assert_eq!(models(&list), Ok(vec![model("a", None)]), "{size}");
    }
}

/// Changes every object of the answer that the adapter reads.
fn change(json: &str, with: impl Fn(&mut serde_json::Map<String, Value>)) -> String {
    let mut answer: Value = serde_json::from_str(json).unwrap();
    for entry in answer["models"].as_array_mut().unwrap() {
        for instance in entry["loaded_instances"].as_array_mut().unwrap() {
            with(instance["config"].as_object_mut().unwrap());
            with(instance.as_object_mut().unwrap());
        }
        with(entry.as_object_mut().unwrap());
    }
    with(answer.as_object_mut().unwrap());
    answer.to_string()
}

#[test]
fn a_field_that_is_not_used_can_be_new_or_missing_and_is_never_shown() {
    let used = [
        "models",
        "key",
        "loaded_instances",
        "id",
        "config",
        "context_length",
    ];
    for (list, loaded, count) in versions() {
        let without = change(list, |object| {
            object.retain(|name, _| used.contains(&&**name))
        });
        let private = change(list, |object| {
            for (name, value) in object.iter_mut() {
                if !used.contains(&&**name) {
                    *value = json!("private");
                }
            }
            object.insert("future".into(), json!(["private", {"id": "private"}]));
        });
        for changed in [without, private] {
            assert_eq!(discover(&changed), Ok(Some(FOUND)));
            // The names are compared too.
            assert_eq!(models(&changed).as_ref(), Ok(&loaded));
            assert_eq!(on_disk(&changed), disk(count));
        }
    }
}

#[test]
fn a_context_that_cannot_be_true_is_absent() {
    for config in [
        r#"{"context_length":0}"#,
        r#"{"context_length":-1}"#,
        r#"{"context_length":"4096"}"#,
        r#"{"context_length":null}"#,
        r#"{"context_length":[4096]}"#,
        r#"{"max_context_length":4096}"#,
        "{}",
        "null",
    ] {
        let list = loaded(&format!(r#"{{"id":"a","config":{config}}}"#));
        assert_eq!(models(&list), Ok(vec![model("a", None)]), "{config}");
    }
    assert_eq!(
        models(&loaded(r#"{"id":"a","context_length":1}"#)),
        Ok(vec![model("a", None)])
    );
}

#[test]
fn another_program_is_not_taken_for_lm_studio() {
    for status in [201, 204, 302, 401, 403, 404, 499, 600] {
        let mut other = Table::lm_studio(NEWEST).with(LIST, status, NEWEST);
        assert_eq!(LmStudio.discover(&mut other), Ok(None), "{status}");
    }
    // An LM Studio before 0.4.0, and one that asks for a key.
    let unknown = r#"{"error":"Unexpected endpoint or method. (GET /api/v1/models)"}"#;
    let key =
        r#"{"error":{"type":"invalid_request","code":"invalid_api_key","message":"private"}}"#;
    for (status, body) in [(200, unknown), (404, unknown), (401, key)] {
        let mut other = Table::lm_studio("").with(LIST, status, body);
        assert_eq!(LmStudio.discover(&mut other), Ok(None), "{body}");
    }
    for body in [
        "",
        "[]",
        "{}",
        "null",
        "<!doctype html><title>Example</title>",
        r#"{"data":[{"id":"a","object":"model"}]}"#,
        r#"{"models":null}"#,
        r#"{"models":"[]"}"#,
        r#"{"models":{"key":"a","loaded_instances":[]}}"#,
        // Any program could have an empty list.
        r#"{"models":[]}"#,
        include_str!("fixtures/ollama/0.40.26/ps.json"),
        include_str!("fixtures/ollama/0.40.26/tags.json"),
        r#"{"models":[{"key":"a"}]}"#,
        r#"{"models":[{"loaded_instances":[]}]}"#,
        r#"{"models":[{"key":null,"loaded_instances":[]}]}"#,
        r#"{"models":[{"key":1,"loaded_instances":[]}]}"#,
        r#"{"models":[{"key":"a","loaded_instances":0}]}"#,
        r#"{"models":[{"key":"a","loaded_instances":null}]}"#,
        r#"{"models":[{"key":"a","loaded_instances":"[]"}]}"#,
        r#"{"models":[{"key":"a","loaded_instances":{"id":"a"}}]}"#,
        r#"{"models":[["a",[]]]}"#,
        // The first entry decides.
        r#"{"models":[{"name":"a"},{"key":"a","loaded_instances":[]}]}"#,
        r#"{"models":[{"key":"a","loaded_instances":0},{"key":"b","loaded_instances":[]}]}"#,
        r#"{"models":[{"key":"a","loaded_instances":[]}]"#,
    ] {
        assert_eq!(discover(body), Ok(None), "{body}");
    }
}

/// Otherwise it would disappear with the first entry of a new kind, and nobody would know why.
#[test]
fn an_lm_studio_with_an_entry_that_nobody_can_read_is_still_one() {
    for entry in [
        "{}",
        r#"{"key":"b"}"#,
        r#"{"key":"b","loaded_instances":0}"#,
        r#"{"key":"b","loaded_instances":[{}]}"#,
    ] {
        let list = format!(r#"{{"models":[{{"key":"a","loaded_instances":[]}},{entry}]}}"#);
        assert_eq!(discover(&list), Ok(Some(FOUND)), "{entry}");
        assert_eq!(models(&list), Err(Failure::BadReply), "{entry}");
    }
}

#[test]
fn a_failure_stays_one_and_does_not_mean_another_program() {
    let check = |mut http: Table, failure| {
        assert_eq!(LmStudio.discover(&mut http), Err(failure));
        assert_eq!(LmStudio.models(&mut http, &FOUND), Err(failure));
        assert_eq!(LmStudio.on_disk(&mut http), Err(failure));
    };
    for failure in [Failure::NoConnection, Failure::Timeout, Failure::NoAnswer] {
        check(Table::lm_studio(NEWEST).failing(LIST, failure), failure);
    }
    for status in [500, 503, 599] {
        let http = Table::lm_studio(NEWEST).with(LIST, status, NEWEST);
        check(http, Failure::ServerError);
    }
}

#[test]
fn a_list_that_cannot_be_read_is_never_an_empty_one() {
    for body in [
        "",
        "[]",
        "{}",
        "null",
        r#"{"error":"open /home/example/private: no such file"}"#,
        r#"{"models":null}"#,
        r#"{"models":"private"}"#,
        r#"{"models":{}}"#,
        r#"{"models":[null]}"#,
        r#"{"models":[{}]}"#,
        r#"{"models":[["a",[]]]}"#,
        r#"{"models":[{"loaded_instances":[]}]}"#,
        r#"{"models":[{"key":"a"}]}"#,
        r#"{"models":[{"key":"a","loaded_instances":[]},{}]}"#,
        r#"{"models":[{},{"key":"a","loaded_instances":[]}]}"#,
        r#"{"models":[{"key":"a","loaded_instances":[]}]"#,
    ] {
        assert_eq!(models(body), Err(Failure::BadReply), "{body}");
        assert_eq!(on_disk(body), Err(Failure::BadReply), "{body}");
    }
    for instances in [
        "null",
        "0",
        "{}",
        r#""private""#,
        "[null]",
        r#"["a"]"#,
        "[{}]",
        r#"[["a",null]]"#,
        r#"[{"id":null}]"#,
        r#"[{"id":""}]"#,
        r#"[{"id":"\u200b"}]"#,
        r#"[{"id":"a","config":1}]"#,
        r#"[{"id":"a","config":"private"}]"#,
        // One good instance does not help.
        r#"[{"id":"a"},{}]"#,
        r#"[{},{"id":"a"}]"#,
    ] {
        let good = r#"{"key":"b","loaded_instances":[{"id":"b"}]}"#;
        let bad = format!(r#"{{"key":"a","loaded_instances":{instances}}}"#);
        for list in [[good, &bad].join(","), [&bad, good].join(",")] {
            let list = format!(r#"{{"models":[{list}]}}"#);
            assert_eq!(models(&list), Err(Failure::BadReply), "{instances}");
        }
    }
    for status in [201, 302, 401, 404] {
        let mut http = Table::lm_studio("").with(LIST, status, NEWEST);
        let bad = Failure::BadReply;
        assert_eq!(LmStudio.models(&mut http, &FOUND), Err(bad), "{status}");
        assert_eq!(LmStudio.on_disk(&mut http), Err(bad), "{status}");
    }
    for key in ["", r"\u200b"] {
        let list = format!(r#"{{"models":[{{"key":"{key}","loaded_instances":[]}}]}}"#);
        assert_eq!(on_disk(&list), Err(Failure::BadReply), "{key}");
    }
}

#[test]
fn more_than_a_thousand_loaded_models_are_a_wrong_answer() {
    // So many models with so many instances each.
    let list = |models: usize, instances: usize| {
        let instances = vec![r#"{"id":"a"}"#; instances].join(",");
        let model = format!(r#"{{"key":"a","loaded_instances":[{instances}]}}"#);
        format!(r#"{{"models":[{}]}}"#, vec![model; models].join(","))
    };
    for (count, instances) in [(1, 1_000), (1_000, 1), (8, 125)] {
        let models = models(&list(count, instances)).unwrap();
        assert_eq!(models.len(), 1_000);
    }
    for (count, instances) in [(1, 1_001), (1_001, 1), (7, 143)] {
        let models = models(&list(count, instances));
        assert_eq!(models, Err(Failure::BadReply), "{count}");
    }
    // The disk can have more. Only their number is kept.
    assert_eq!(on_disk(&list(1_001, 0)), disk(1_001));
}

#[test]
fn only_the_file_name_of_a_path_and_no_hidden_letter_gets_out() {
    let list = r#"{"models":[{"key":"/home/example/private/a.gguf","loaded_instances":[
        {"id":"/home/example/private/a.gguf"},
        {"id":"C:\\Users\\example\\private\\b.gguf"},
        {"id":"example/private/c.gguf:2"},
        {"id":"a\u001b[2J\u202eb"}
    ]}]}"#;
    let models = models(list).unwrap();
    let names: Vec<_> = models.iter().map(|model| &model.name[..]).collect();
    assert_eq!(names, ["a.gguf", "b.gguf", "c.gguf:2", "a[2Jb"]);
}

#[test]
fn lm_studio_is_asked_only_what_the_owner_of_this_project_has_allowed() {
    let allowed = LmStudio.allowed().iter().map(|one| (one.path, one.most));
    assert_eq!(allowed.collect::<Vec<_>>(), [(LIST, 1 << 20)]);
    assert_eq!(LmStudio.ports(), [1234]);
    assert_eq!(LmStudio.in_home(), [".lmstudio", ".lmstudio-home-pointer"]);
    assert_eq!(LmStudio.kind(), ServerKind::LM_STUDIO);
    assert_eq!(LmStudio.name(), "LM Studio");

    let mut http = Table::lm_studio(NEWEST);
    let found = LmStudio.discover(&mut http).unwrap().unwrap();
    LmStudio.models(&mut http, &found).unwrap();
    LmStudio.on_disk(&mut http).unwrap();
    assert_eq!(http.asked, [LIST; 3]);

    // Nobody asks another program anything more.
    let mut other = Table::ollama("0.40.26", "", "");
    assert_eq!(LmStudio.discover(&mut other), Ok(None));
    assert_eq!(other.asked, [LIST]);
}
