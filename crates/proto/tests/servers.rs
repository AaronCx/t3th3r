//! The model servers in a snapshot. All names here are invented.

use serde_json::value::RawValue;
use serde_json::{Value, json};
use t3th3r_proto::v2::{
    DeviceFacts, Gpu, Ingest, LoadedModel, MAX_MODELS, MAX_SERVERS, MAX_WHOLE, Metrics, Platform,
    ReadError, Reason, Server, ServerKind, ServerState, Servers, Snapshot, clean_model, schema,
};

/// A snapshot with a list, and one that says why it has none.
const EXAMPLES: &str = include_str!("fixtures/servers-v2.json");
/// Six buckets of one run.
const INGEST: &str = include_str!("fixtures/ingest-v2.json");

/// The two snapshots as they are in the file.
fn examples() -> Vec<&'static str> {
    let examples: Vec<&RawValue> = serde_json::from_str(EXAMPLES).unwrap();
    examples.into_iter().map(RawValue::get).collect()
}

fn read(json: &str) -> Snapshot {
    Snapshot::read(json.as_bytes()).unwrap()
}

/// The request of an agent with this text as its field `servers`.
fn request(servers: &str) -> String {
    let (head, buckets) = INGEST.split_once("\"gpus\": []").unwrap();
    format!("{head}\"gpus\": [], \"servers\": {servers}{buckets}")
}

/// What the reader kept of this text, as JSON. The rest of the request must be complete each time.
fn kept(servers: &str) -> Value {
    let (ingest, broken) = Ingest::read(request(servers).as_bytes()).unwrap();
    let mut ingest = json!(ingest);
    let live = ingest["live"].as_object_mut().unwrap();
    let kept = live.remove("servers").unwrap_or_default();
    let whole: Value = serde_json::from_str(INGEST).unwrap();
    assert!(ingest == whole && broken == 0, "{servers}");
    kept
}

fn measured(list: &Value) -> Value {
    json!({"status": "measured", "list": list})
}

/// The servers that the reader kept of these.
fn kept_list(list: &Value) -> Value {
    let mut servers = kept(&measured(list).to_string());
    assert_eq!(servers["status"], "measured", "{list}");
    servers["list"].take()
}

fn model(name: &str) -> Value {
    json!({"name": name, "memory_bytes": 1024, "context": 4096})
}

fn server(port: u16, models: &Value) -> Value {
    json!({"kind": "ollama", "port": port, "state": "up", "version": "0.41.0", "on_disk": 3,
        "observed_at_unix_ms": 1_700_050_270_000_u64, "models": models})
}

/// So many models with numbers as their names.
fn models(count: usize) -> Value {
    (0..count)
        .map(|number| model(&number.to_string()))
        .collect()
}

fn with(mut value: Value, field: &str, other: Value) -> Value {
    value[field] = other;
    value
}

fn without(mut value: Value, field: &str) -> Value {
    value.as_object_mut().unwrap().remove(field).unwrap();
    value
}

#[test]
fn frozen_servers_read_and_write_the_same_text() {
    let snapshots: Vec<_> = examples().into_iter().map(read).collect();
    let written = serde_json::to_string_pretty(&snapshots).unwrap();
    // Compare by line, because Git can check the file out with other line ends.
    assert!(written.lines().eq(EXAMPLES.lines()), "{written}");
    let Some(Servers::Measured { list }) = &snapshots[0].servers else {
        panic!("the first example has a list");
    };
    // A server that has said only who it is.
    let quiet = |port, state| Server {
        kind: ServerKind::OLLAMA,
        port,
        state,
        is_added: false,
        version: None,
        on_disk: None,
        observed_at_unix_ms: None,
        models: Vec::new(),
    };
    let expected = [
        Server {
            version: Some("0.41.0".into()),
            on_disk: Some(7),
            observed_at_unix_ms: Some(1_699_999_996_000),
            models: vec![
                LoadedModel {
                    name: "example-chat:8b".into(),
                    memory_bytes: Some(6_549_825_126),
                    context: Some(40_960),
                },
                LoadedModel {
                    name: "example-small:3b".into(),
                    memory_bytes: None,
                    context: Some(4_096),
                },
                LoadedModel {
                    name: "Beispiel für \"Töne\"".into(),
                    memory_bytes: None,
                    context: None,
                },
            ],
            ..quiet(11_434, ServerState::UP)
        },
        Server {
            is_added: true,
            version: Some("0.41.0".into()),
            ..quiet(11_500, ServerState::LOADING)
        },
        Server {
            on_disk: Some(0),
            observed_at_unix_ms: Some(1_699_999_000_000),
            ..quiet(65_535, ServerState::BAD_ANSWER)
        },
        Server {
            kind: ServerKind::UNKNOWN,
            is_added: true,
            ..quiet(8_080, ServerState::NO_ANSWER)
        },
    ];
    assert_eq!(list[..], expected);
    let off = Servers::Unavailable {
        reason: Reason::SWITCHED_OFF,
    };
    assert_eq!(snapshots[1].servers, Some(off));
    assert_eq!(json!(Reason::NOT_YET), "not_yet");
}

#[test]
fn a_newer_list_loses_only_what_nobody_knows() {
    fn add_unknown(value: &mut Value) {
        match value {
            Value::Object(fields) => {
                fields.values_mut().for_each(add_unknown);
                fields.insert("future_field".into(), json!({"nested": [1, null]}));
            }
            Value::Array(items) => items.iter_mut().for_each(add_unknown),
            _ => {}
        }
    }
    for text in examples() {
        let mut newer: Value = serde_json::from_str(text).unwrap();
        add_unknown(&mut newer);
        assert!(read(&newer.to_string()) == read(text));
    }
    // The words of a later agent stay, and so do the models of such a server.
    let longest = "a_z0_9".repeat(6)[..32].to_string();
    for word in ["unknown", "asleep", "x", "7", &longest] {
        for field in ["kind", "state"] {
            let list = json!([with(server(1, &json!([model("a")])), field, json!(word))]);
            assert_eq!(kept_list(&list), list, "{field}");
        }
    }
    let off = json!({"status": "unavailable", "reason": "future_reason"});
    assert_eq!(kept(&off.to_string()), off);
}

/// A hub or a script from before the model servers, with the fields that it knew.
#[test]
fn an_older_reader_sees_the_rest_unchanged() {
    #[derive(serde::Deserialize, serde::Serialize)]
    struct Older {
        version: u32,
        agent_version: String,
        platform: Platform,
        run_id: String,
        seq: u64,
        taken_at_unix_ms: u64,
        boot_ms: u64,
        awake_ms: u64,
        device: DeviceFacts,
        metrics: Metrics,
        gpus: Vec<Gpu>,
        programs: Value,
    }
    for text in examples() {
        let mut newer: Value = serde_json::from_str(text).unwrap();
        newer["programs"] = json!({"status": "unavailable", "source": "macos_libproc",
            "attempted_at_unix_ms": 1, "reason": "no_window"});
        let older: Older = serde_json::from_value(newer.clone()).unwrap();
        let rest = without(newer, "servers");
        assert_eq!(json!(older), rest);
        // This is a snapshot from before the field, and it stays one.
        let snapshot = read(&rest.to_string());
        assert_eq!(snapshot.servers, None);
        assert_eq!(json!(snapshot), rest);
    }
}

#[test]
fn a_field_that_nobody_can_read_costs_only_itself() {
    let good = measured(&json!([server(1, &json!([model("a")]))]));
    assert_eq!(kept(&good.to_string()), good);
    for part in [
        "null",
        "7",
        "-1e999",
        "true",
        "\"measured\"",
        "[]",
        "{}",
        r#"["measured", []]"#,
        r#"{"status": null, "list": []}"#,
        r#"{"status": ["measured"], "list": []}"#,
        // A later agent can have a third one.
        r#"{"status": "future", "list": [], "reason": "future"}"#,
        r#"{"list": []}"#,
        r#"{"status": "measured"}"#,
        r#"{"status": "measured", "reason": "read_failed"}"#,
        r#"{"status": "measured", "list": null}"#,
        r#"{"status": "measured", "list": "a"}"#,
        r#"{"status": "measured", "list": {}}"#,
        r#"{"status": "measured", "list": [], "list": []}"#,
        r#"{"status": "unavailable"}"#,
        r#"{"status": "unavailable", "list": []}"#,
        r#"{"status": "unavailable", "reason": null}"#,
        r#"{"status": "unavailable", "reason": 7}"#,
        r#"{"status": "unavailable", "status": "unavailable", "reason": "a"}"#,
    ] {
        assert_eq!(kept(part), Value::Null, "{part}");
    }
    // A second field is no broken list. It breaks the snapshot, like every field that is there twice.
    let twice = request(&format!("{good}, \"servers\": {good}"));
    let refused = Ingest::read(twice.as_bytes()).err();
    assert_eq!(refused, Some(ReadError::Invalid));
}

#[test]
fn a_bad_server_costs_only_itself() {
    assert_eq!(MAX_SERVERS, 16);
    let all: Vec<_> = (1..=20).map(|port| server(port, &json!([]))).collect();
    assert_eq!(kept_list(&json!(all)), json!(all[..16]));
    assert_eq!(kept_list(&json!([])), json!([]));

    let one = |port| server(port, &json!([model("a")]));
    let bad = one(50);
    let too_long = "a".repeat(33);
    for bad in [
        json!(["ollama", 50, "up", null, null, null, []]),
        json!("bad"),
        json!(null),
        json!({}),
        without(bad.clone(), "kind"),
        without(bad.clone(), "port"),
        without(bad.clone(), "state"),
        without(bad.clone(), "models"),
        with(bad.clone(), "kind", json!(7)),
        with(bad.clone(), "kind", json!("")),
        with(bad.clone(), "kind", json!("Ollama")),
        with(bad.clone(), "kind", json!("a b")),
        with(bad.clone(), "kind", json!("\u{e9}")),
        with(bad.clone(), "kind", json!(too_long)),
        with(bad.clone(), "state", json!(null)),
        with(bad.clone(), "state", json!("")),
        with(bad.clone(), "state", json!("a-b")),
        with(bad.clone(), "state", json!(too_long)),
        with(bad.clone(), "port", json!(0)),
        with(bad.clone(), "port", json!(-1)),
        with(bad.clone(), "port", json!(1.5)),
        with(bad.clone(), "port", json!(65_536)),
        with(bad.clone(), "port", json!("50")),
        with(bad.clone(), "port", json!(null)),
        with(bad.clone(), "is_added", json!("true")),
        with(bad.clone(), "is_added", json!(1)),
        with(bad.clone(), "is_added", json!(null)),
        with(bad.clone(), "version", json!(41)),
        with(bad.clone(), "on_disk", json!(-1)),
        with(bad.clone(), "on_disk", json!("3")),
        with(bad.clone(), "on_disk", json!(1_u64 << 32)),
        with(bad.clone(), "observed_at_unix_ms", json!(MAX_WHOLE + 1)),
        with(bad.clone(), "observed_at_unix_ms", json!(u64::MAX)),
        with(bad.clone(), "observed_at_unix_ms", json!("1")),
        with(bad.clone(), "models", json!(null)),
        with(bad.clone(), "models", json!("a")),
        // The first one with this kind and port counts.
        with(one(30), "state", json!("loading")),
    ] {
        let list = json!([one(30), bad, one(31)]);
        assert_eq!(kept_list(&list), json!([one(30), one(31)]), "{bad}");
        // It does not take the place of a good one.
        let mut list = vec![one(30), bad];
        list.extend_from_slice(&all);
        let mut good = vec![one(30)];
        good.extend_from_slice(&all[..15]);
        assert_eq!(kept_list(&json!(list)), json!(good));
    }
    // Another kind on the same port is another server.
    let both = json!([one(30), with(one(30), "kind", json!("future"))]);
    assert_eq!(kept_list(&both), both);

    // What a server does not say can also be null, and a version can have nothing to show.
    let nulls = json!({"kind": "ollama", "port": 1, "state": "up", "version": null, "on_disk": null,
        "observed_at_unix_ms": null, "models": []});
    let least = json!({"kind": "ollama", "port": 1, "state": "up", "models": []});
    let hidden = with(least.clone(), "version", json!(" \u{200b}"));
    // Nobody added it, and then the field is absent.
    let found = with(least.clone(), "is_added", json!(false));
    for quiet in [nulls, hidden, found, least.clone()] {
        assert_eq!(kept_list(&json!([quiet])), json!([least]));
    }
    let version = |text: &str| with(least.clone(), "version", json!(text));
    let list = json!([version("0.41.0\u{1b}[2J")]);
    assert_eq!(kept_list(&list), json!([version("0.41.0[2J")]));
    let most = with(one(65_535), "observed_at_unix_ms", json!(MAX_WHOLE));
    let most = with(most, "is_added", json!(true));
    let most = json!([with(most, "on_disk", json!(u32::MAX))]);
    assert_eq!(kept_list(&most), most);
}

#[test]
fn a_bad_model_costs_only_itself() {
    let kept_models = |models: &Value| {
        let mut list = kept_list(&json!([server(1, models)]));
        list[0]["models"].take()
    };
    assert_eq!(MAX_MODELS, 32);
    assert_eq!(kept_models(&models(40)), models(32));

    let bad = model("bad");
    for bad in [
        json!(["bad", 1, 1]),
        json!("bad"),
        json!(null),
        json!({}),
        without(bad.clone(), "name"),
        with(bad.clone(), "name", json!(null)),
        with(bad.clone(), "name", json!(7)),
        with(bad.clone(), "name", json!("")),
        with(bad.clone(), "name", json!(" \u{200b}\n ")),
        with(bad.clone(), "memory_bytes", json!("1024")),
        with(bad.clone(), "memory_bytes", json!(-1)),
        with(bad.clone(), "memory_bytes", json!(0.5)),
        with(bad.clone(), "memory_bytes", json!(MAX_WHOLE + 1)),
        with(bad.clone(), "context", json!(MAX_WHOLE + 1)),
        with(bad.clone(), "context", json!([4096])),
        // The first one with this name counts, also if the names only look the same.
        with(bad.clone(), "name", json!("first")),
        with(bad.clone(), "name", json!(" fi\u{200b}rst")),
    ] {
        let list = json!([model("first"), bad, model("last")]);
        let good = json!([model("first"), model("last")]);
        assert_eq!(kept_models(&list), good, "{bad}");
        // It does not take the place of a good one.
        let numbers = models(40);
        let mut list = vec![model("first"), bad];
        list.extend_from_slice(numbers.as_array().unwrap());
        let mut good = vec![model("first")];
        good.extend_from_slice(&numbers.as_array().unwrap()[..31]);
        assert_eq!(kept_models(&json!(list)), json!(good));
    }
    let quiet = json!([{"name": "a", "memory_bytes": null, "context": null}]);
    assert_eq!(kept_models(&quiet), json!([{"name": "a"}]));
    let most = json!([{"name": "é".repeat(64), "memory_bytes": MAX_WHOLE, "context": MAX_WHOLE}]);
    assert_eq!(kept_models(&most), most);

    // The limit is for all servers together. A server without room for its models stays.
    let list = json!([
        server(1, &models(20)),
        server(2, &models(13)),
        server(3, &models(1)),
    ]);
    let good = json!([
        server(1, &models(20)),
        server(2, &models(12)),
        server(3, &json!([])),
    ]);
    assert_eq!(kept_list(&list), good);
}

/// So `--once` shows what a hub would keep.
#[test]
fn an_agent_makes_the_same_list_as_a_reader() {
    let kind = |text: &str| serde_json::from_value::<ServerKind>(json!(text)).unwrap();
    let state = |text: &str| serde_json::from_value::<ServerState>(json!(text)).unwrap();
    let model = |name: &str, memory_bytes| LoadedModel {
        name: name.into(),
        memory_bytes,
        context: Some(4_096),
    };
    let numbers = |count: u32| (0..count).map(|number| model(&number.to_string(), Some(1)));
    let good = |port, models: Vec<LoadedModel>| Server {
        kind: ServerKind::OLLAMA,
        port,
        state: ServerState::UP,
        is_added: port == 3,
        version: Some("0.41.0".into()),
        on_disk: Some(3),
        observed_at_unix_ms: Some(1),
        models,
    };
    let broken = vec![
        good(0, vec![]),
        Server {
            kind: kind("Ollama"),
            ..good(1, vec![])
        },
        Server {
            state: state(""),
            ..good(1, vec![])
        },
        Server {
            observed_at_unix_ms: Some(MAX_WHOLE + 1),
            ..good(1, vec![])
        },
        Server {
            version: Some(" 0.41\u{202e}\n".into()),
            ..good(1, vec![])
        },
        Server {
            version: Some("\u{200b}".into()),
            state: state("future"),
            ..good(2, vec![])
        },
        good(1, vec![model("not the first", None)]),
        good(
            3,
            vec![
                model(" a\u{200b}b ", None),
                model("ab", Some(1)),
                model("", Some(1)),
                model("c", Some(MAX_WHOLE + 1)),
                model(&"é".repeat(65), Some(0)),
            ],
        ),
    ];
    let many_servers = (1..=17).map(|port| good(port, vec![])).collect();
    let many_models = vec![
        good(1, numbers(20).collect()),
        good(2, numbers(20).collect()),
        good(3, numbers(1).collect()),
    ];
    for (servers, count) in [
        (vec![], 0),
        (broken, 3),
        (many_servers, MAX_SERVERS),
        (many_models, 3),
    ] {
        let of_reader = kept(&measured(&json!(servers)).to_string());
        assert_eq!(of_reader["list"].as_array().unwrap().len(), count);
        assert_eq!(json!(Servers::of(servers)), of_reader);
    }
}

#[test]
fn a_name_ends_after_128_bytes_at_a_whole_letter() {
    let a = |count| "a".repeat(count);
    assert_eq!(clean_model(&a(128)), Some(a(128)));
    assert_eq!(clean_model(&a(129)), Some(a(125) + "…"));
    // Each has two bytes.
    assert_eq!(clean_model(&"ü".repeat(64)), Some("ü".repeat(64)));
    let short = "ü".repeat(62) + "…";
    assert_eq!(clean_model(&"ü".repeat(65)), Some(short.clone()));
    // Whoever cleans it again changes nothing.
    assert_eq!(clean_model(&short), Some(short.clone()));

    // Nothing that nobody can see counts.
    let hidden = format!(" \u{200b} {}\u{202e}{}\n ", a(64), a(64));
    assert_eq!(clean_model(&hidden), Some(a(128)));
    assert_eq!(clean_model("hf.co/a/b:c d"), Some("hf.co/a/b:c d".into()));
    for nothing in ["", " ", "\u{200b}", " \u{200b}\n "] {
        assert_eq!(clean_model(nothing), None, "{nothing:?}");
    }
}

#[test]
fn no_debug_text_has_the_name_of_a_model() {
    let text = examples()[0];
    let snapshot = read(text);
    let list = json!(snapshot.servers).to_string();
    let ingest = Ingest::read(request(&list).as_bytes()).unwrap();
    assert!(ingest.0.live.servers == snapshot.servers);
    for debug in [
        format!("{snapshot:?} {snapshot:#?}"),
        format!("{ingest:?} {:?}", snapshot.servers),
    ] {
        for word in ["example-chat", "example-small", "Beispiel"] {
            assert!(text.contains(word) && !debug.contains(word), "{word}");
        }
        assert!(debug.contains("6549825126"));
    }
}

#[test]
fn the_schema_knows_the_servers() {
    let schema = schema();
    let servers = &schema["properties"]["servers"];
    assert_eq!(servers["$ref"], "#/$defs/Servers", "{servers}");
    let required = schema["required"].as_array().unwrap();
    assert!(!required.contains(&json!("servers")));
}
