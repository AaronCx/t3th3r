//! Ollama, with invented answers in the shape of three real versions. No test asks a real server.

use serde_json::{Value, json};
use t3th3r_adapters::ollama::Ollama;
use t3th3r_adapters::{Failure, Found, InferenceAdapter, LoadedModel, NoSize, OnDisk};
use t3th3r_proto::v2::ServerKind;
use table::Table;

mod table;

const PS: &str = "/api/ps";
const TAGS: &str = "/api/tags";

macro_rules! fixture {
    ($version:literal) => {
        (
            $version,
            include_str!(concat!("fixtures/ollama/", $version, "/ps.json")),
            include_str!(concat!("fixtures/ollama/", $version, "/tags.json")),
        )
    };
}

/// A version, and its answers to `/api/ps` and `/api/tags`.
const FIXTURES: [(&str, &str, &str); 3] = [
    fixture!("0.24.0"),
    fixture!("0.40.26"),
    fixture!("0.41.0-rc1"),
];

fn of(version: &str) -> Found {
    Found {
        version: Some(version.into()),
    }
}

fn model(name: &str, memory_bytes: Result<u64, NoSize>, context: Option<u64>) -> LoadedModel {
    LoadedModel {
        name: name.into(),
        memory_bytes,
        context,
    }
}

/// What the adapter makes of an answer to `/api/ps`.
fn models(version: &str, loaded: &str) -> Result<Vec<LoadedModel>, Failure> {
    let mut http = Table::ollama(version, loaded, "");
    Ollama.models(&mut http, &of(version))
}

/// What it makes of an answer to `/api/tags`.
fn on_disk(list: &str) -> Result<OnDisk, Failure> {
    Ollama.on_disk(&mut Table::ollama("0.24.0", "", list))
}

fn expected(version: &str) -> (Vec<LoadedModel>, OnDisk) {
    let small = |memory| model("llama3.2:3b", memory, Some(4_096));
    match version {
        "0.24.0" => (
            vec![
                small(Err(NoSize::Unreliable)),
                model("qwen3:8b", Err(NoSize::Unreliable), Some(40_960)),
            ],
            OnDisk {
                models: 3,
                cloud: 1,
            },
        ),
        "0.40.26" => (
            vec![
                small(Err(NoSize::Unreliable)),
                model("gemma3:4b-mlx", Ok(4_509_715_660), Some(131_072)),
            ],
            OnDisk {
                models: 2,
                cloud: 2,
            },
        ),
        "0.41.0-rc1" => (
            vec![
                // It only speaks, so Ollama gives its context as 0.
                model("example/speech:latest", Ok(1_503_238_553), None),
                small(Ok(3_650_722_201)),
            ],
            OnDisk {
                models: 2,
                cloud: 0,
            },
        ),
        _ => unreachable!(),
    }
}

#[test]
fn each_version_gives_its_models() {
    for (version, ps, tags) in FIXTURES {
        let mut http = Table::ollama(version, ps, tags);
        assert_eq!(Ollama.discover(&mut http), Ok(Some(of(version))));
        let (loaded, disk) = expected(version);
        assert_eq!(Ollama.models(&mut http, &of(version)), Ok(loaded));
        assert_eq!(Ollama.on_disk(&mut http), Ok(disk));
    }
    let none = r#"{"models":[]}"#;
    assert_eq!(models("0.24.0", none), Ok(vec![]));
    let disk = OnDisk {
        models: 0,
        cloud: 0,
    };
    assert_eq!(on_disk(none), Ok(disk));
}

/// Changes every object of the answer and every entry of its list.
fn change(json: &str, with: impl Fn(&mut serde_json::Map<String, Value>)) -> String {
    let mut answer: Value = serde_json::from_str(json).unwrap();
    for entry in answer["models"].as_array_mut().unwrap() {
        with(entry.as_object_mut().unwrap());
        if let Some(details) = entry["details"].as_object_mut() {
            with(details);
        }
    }
    with(answer.as_object_mut().unwrap());
    answer.to_string()
}

#[test]
fn a_field_that_is_not_used_can_be_new_or_missing_and_is_never_shown() {
    let used = [
        "models",
        "name",
        "size",
        "context_length",
        "details",
        "format",
        "remote_model",
        "remote_host",
    ];
    for (version, ps, tags) in FIXTURES {
        let without = |json| {
            change(json, |object| {
                object.retain(|name, _| used.contains(&&**name))
            })
        };
        let private = |json| {
            change(json, |object| {
                for (name, value) in object.iter_mut() {
                    if !used.contains(&&**name) {
                        *value = json!("private");
                    }
                }
                object.insert("future".into(), json!(["private", {"name": "private"}]));
            })
        };
        let (loaded, disk) = expected(version);
        for changed in [without(ps), private(ps)] {
            let models = models(version, &changed).unwrap();
            assert!(!format!("{models:?}").contains("private"));
            assert_eq!(models, loaded);
        }
        for changed in [without(tags), private(tags)] {
            assert_eq!(on_disk(&changed).unwrap(), disk);
        }
    }
}

#[test]
fn a_size_counts_only_from_a_version_that_measures_it() {
    let memory = |version: &str, details: Value| {
        let list = json!({"models": [{"name": "a", "size": 12, "details": details}]});
        models(version, &list.to_string())
            .unwrap()
            .remove(0)
            .memory_bytes
    };
    let size = |is_measured: bool| is_measured.then_some(12).ok_or(NoSize::Unreliable);
    // Whether a size counts, first for GGUF and then for MLX.
    for (version, gguf, mlx) in [
        ("0.13.5", false, false),
        ("0.14.0", false, false),
        ("0.24.0", false, false),
        ("0.30.0", false, false),
        ("0.32.4", false, false),
        ("0.33.0", false, true),
        ("0.40.26", false, true),
        ("0.40.27", false, true),
        ("0.41.0-rc1", true, true),
        ("0.41.0", true, true),
        ("0.100.0", true, true),
        ("1.0.0", true, true),
        ("2.3", true, true),
        // Nobody knows what these measure.
        ("0.0.0", false, false),
        ("0.41-rc1", false, false),
        ("0", false, false),
        ("", false, false),
        ("new", false, false),
        ("-1.50.0", false, false),
        ("0.99999999999.0", false, false),
    ] {
        for details in [json!({"format": "gguf"}), json!({}), json!(null)] {
            assert_eq!(memory(version, details), size(gguf), "{version}");
        }
        let details = json!({"format": "safetensors"});
        assert_eq!(memory(version, details), size(mlx), "{version}");
    }

    let without = |size: &str| models("0.41.0", &format!(r#"{{"models":[{{"name":"a"{size}}}]}}"#));
    for size in ["", r#","size":0"#, r#","size":-1"#, r#","size":"12""#] {
        let expected = model("a", Err(NoSize::NotReported), None);
        assert_eq!(without(size), Ok(vec![expected]), "{size}");
    }
}

#[test]
fn only_the_file_name_of_a_path_and_no_hidden_letter_gets_out() {
    let list = r#"{"models":[
        {"name":"/home/example/private/a.gguf"},
        {"name":"a\u001b[2J\u202eb"}
    ]}"#;
    let models = models("0.24.0", list).unwrap();
    let names: Vec<_> = models.iter().map(|model| &model.name[..]).collect();
    assert_eq!(names, ["a.gguf", "a[2Jb"]);

    let mut http = Table::ollama(r"0.24.0\u001b[2J", "", "");
    assert_eq!(Ollama.discover(&mut http), Ok(Some(of("0.24.0[2J"))));
}

#[test]
fn a_model_in_the_cloud_can_have_only_one_of_the_two_signs() {
    let list = r#"{"models":[{"name":"a","remote_model":"b"},{"name":"a","remote_host":"b"}]}"#;
    let disk = OnDisk {
        models: 0,
        cloud: 2,
    };
    assert_eq!(on_disk(list), Ok(disk));
}

#[test]
fn another_program_is_not_taken_for_ollama() {
    let ollama = || Table::ollama("0.24.0", "", "");
    let mut others = Vec::new();
    for path in ["/", "/api/version"] {
        let good = match path {
            "/" => "Ollama is running",
            _ => r#"{"version":"0.24.0"}"#,
        };
        for status in [201, 204, 302, 401, 403, 404, 499, 600] {
            others.push(ollama().with(path, status, good));
        }
        others.push(ollama().failing(path, Failure::BadReply));
    }
    for body in [
        "",
        "Ollama is running\n",
        "ollama is running",
        "KoboldCpp is running",
        "{}",
    ] {
        others.push(ollama().with("/", 200, body));
    }
    for body in [
        "",
        "0.24.0",
        "{}",
        "[\"0.24.0\"]",
        r#"{"version":null}"#,
        r#"{"version":21}"#,
        r#"{"version":""}"#,
        r#"{"version":"\u200b"}"#,
        r#"{"error":"private"}"#,
    ] {
        others.push(ollama().with("/api/version", 200, body));
    }
    for mut other in others {
        assert_eq!(Ollama.discover(&mut other), Ok(None), "{:?}", other.asked);
    }

    // Then nobody knows what it is.
    for failure in [Failure::NoConnection, Failure::Timeout, Failure::NoAnswer] {
        for path in ["/", "/api/version"] {
            let found = Ollama.discover(&mut ollama().failing(path, failure));
            assert_eq!(found, Err(failure));
        }
    }
    // An Ollama can also have a problem of its own.
    for status in [500, 503, 599] {
        for path in ["/", "/api/version"] {
            let found = Ollama.discover(&mut ollama().with(path, status, "Ollama is running"));
            assert_eq!(found, Err(Failure::ServerError), "{status}");
        }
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
        r#"{"models":{"name":"a"}}"#,
        r#"{"models":[null]}"#,
        r#"{"models":["a"]}"#,
        r#"{"models":[{}]}"#,
        r#"{"models":[{"model":"a"}]}"#,
        r#"{"models":[{"name":null}]}"#,
        r#"{"models":[{"name":""}]}"#,
        r#"{"models":[{"name":"\u200b"}]}"#,
        // Without the names of their fields.
        r#"{"models":[["a",12,4096,null]]}"#,
        r#"[[{"name":"a"}]]"#,
        // One good entry does not help.
        r#"{"models":[{"name":"a"},{}]}"#,
        r#"{"models":[{},{"name":"a"}]}"#,
        r#"{"models":[{"name":"a"}]"#,
    ] {
        assert_eq!(models("0.24.0", body), Err(Failure::BadReply), "{body}");
        assert_eq!(on_disk(body), Err(Failure::BadReply), "{body}");
    }
    let good = r#"{"models":[{"name":"a"}]}"#;
    for (status, failure) in [
        (201, Failure::BadReply),
        (302, Failure::BadReply),
        (401, Failure::BadReply),
        (404, Failure::BadReply),
        (500, Failure::ServerError),
        (503, Failure::ServerError),
    ] {
        let mut http = Table::ollama("", "", "")
            .with(PS, status, good)
            .with(TAGS, status, good);
        assert_eq!(Ollama.models(&mut http, &of("0.24.0")), Err(failure));
        assert_eq!(Ollama.on_disk(&mut http), Err(failure));
    }
    for failure in [Failure::Timeout, Failure::NoAnswer, Failure::NoConnection] {
        let mut http = Table::ollama("", "", "")
            .failing(PS, failure)
            .failing(TAGS, failure);
        assert_eq!(Ollama.models(&mut http, &of("0.24.0")), Err(failure));
        assert_eq!(Ollama.on_disk(&mut http), Err(failure));
    }
}

#[test]
fn more_than_a_thousand_loaded_models_are_a_wrong_answer() {
    let list = |count| {
        let entries = vec![r#"{"name":"a"}"#; count].join(",");
        format!("{{\"models\":[{entries}]}}")
    };
    assert_eq!(models("0.24.0", &list(1_000)).unwrap().len(), 1_000);
    assert_eq!(models("0.24.0", &list(1_001)), Err(Failure::BadReply));
    // The disk can have more. Only their number is kept.
    assert_eq!(on_disk(&list(1_001)).unwrap().models, 1_001);
}

#[test]
fn ollama_is_asked_only_what_the_owner_of_this_project_has_allowed() {
    let allowed = Ollama.allowed().iter().map(|one| (one.path, one.most));
    let expected = [
        ("/", 4_096),
        ("/api/version", 4_096),
        (PS, 1 << 20),
        (TAGS, 1 << 20),
    ];
    assert_eq!(allowed.collect::<Vec<_>>(), expected);
    assert_eq!(Ollama.ports(), [11434]);
    assert_eq!(Ollama.in_home(), [""; 0]);
    assert_eq!(Ollama.kind(), ServerKind::OLLAMA);

    let (version, ps, tags) = FIXTURES[0];
    let mut http = Table::ollama(version, ps, tags);
    let found = Ollama.discover(&mut http).unwrap().unwrap();
    Ollama.models(&mut http, &found).unwrap();
    Ollama.on_disk(&mut http).unwrap();
    assert_eq!(http.asked, expected.map(|(path, _)| path));

    // Nobody asks another program anything more.
    for (path, asked) in [("/", &["/"][..]), ("/api/version", &["/", "/api/version"])] {
        let mut other = Table::ollama(version, ps, tags).with(path, 404, "");
        assert_eq!(Ollama.discover(&mut other), Ok(None));
        assert_eq!(other.asked, asked);
    }
    let mut other = Table::lm_studio("");
    assert_eq!(Ollama.discover(&mut other), Ok(None));
    assert_eq!(other.asked, ["/"]);
}
