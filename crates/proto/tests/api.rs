use serde_json::{Value as Json, json};
use t3th3r_proto::api::{Device, Devices, History, Machines, Metric, Totals, Value};

/// An answer of the hub. Its own test makes sure that the hub gives exactly this one.
const DEVICES: &str = include_str!("../../hub/tests/fixtures/devices.json");

const HISTORY: &str = include_str!("../../hub/tests/fixtures/history.json");

fn example() -> Json {
    serde_json::from_str(DEVICES).unwrap()
}

fn read(answer: &Json) -> Devices {
    serde_json::from_str(&answer.to_string()).unwrap()
}

#[test]
fn the_frozen_answer_reads_and_writes_the_same_values() {
    assert_eq!(json!(read(&example())), example());
}

#[test]
fn a_reader_accepts_new_fields_and_new_metrics() {
    let future = json!({"status": "future", "unit": "future", "source": "future"});
    fn add(value: &mut Json, future: &Json) {
        match value {
            Json::Object(fields) => {
                for (name, field) in fields.iter_mut() {
                    // Its names are those of the metrics, so a new one has the known shape.
                    if name == "metrics" {
                        field["future_metric"] = future.clone();
                        let metrics = field.as_object_mut().unwrap();
                        metrics.values_mut().for_each(|one| add(one, future));
                    } else {
                        add(field, future);
                    }
                }
                fields.insert("future_field".into(), json!({"nested": [1, null]}));
            }
            Json::Array(items) => items.iter_mut().for_each(|item| add(item, future)),
            _ => {}
        }
    }
    let mut newer = example();
    add(&mut newer, &future);
    let mut expected = example();
    for device in expected["devices"].as_array_mut().unwrap() {
        device["metrics"]["future_metric"] = future.clone();
        for gpu in device["gpus"].as_array_mut().unwrap() {
            gpu["metrics"]["future_metric"] = future.clone();
        }
    }
    assert_eq!(json!(read(&newer)), expected);
}

/// A hub from before the alerts does not have this field.
#[test]
fn an_answer_without_alerts_can_be_read() {
    let mut older = example();
    older.as_object_mut().unwrap().remove("alerts").unwrap();
    assert_eq!(read(&older).alerts, []);
    assert_eq!(read(&older).devices, read(&example()).devices);
}

/// A hub from before the list of programs does not have this field.
#[test]
fn an_answer_without_programs_can_be_read() {
    let mut older = example();
    for device in older["devices"].as_array_mut().unwrap() {
        let device = device.as_object_mut().unwrap();
        device.remove("programs").unwrap();
    }
    let mut expected = read(&example());
    let mut lists = expected.devices.iter_mut().map(|one| one.programs.take());
    assert!(lists.next().unwrap().is_some());
    lists.for_each(drop);
    assert_eq!(read(&older), expected);
}

/// A hub from before the model servers does not have these fields.
#[test]
fn an_answer_without_servers_can_be_read() {
    let mut older = example();
    let without = |of: &mut Json, name| of.as_object_mut().unwrap().remove(name);
    assert!(without(&mut older["totals"], "servers").is_some());
    for device in older["devices"].as_array_mut().unwrap() {
        assert!(without(device, "servers").is_some());
    }
    let mut expected = read(&example());
    assert!(expected.totals.servers.take().is_some());
    let mut lists = expected.devices.iter_mut().map(|one| one.servers.take());
    assert!(lists.next().unwrap().is_some());
    lists.for_each(drop);
    assert_eq!(read(&older), expected);
}

/// The names must not get into a log.
#[test]
fn no_debug_text_has_the_name_of_a_program() {
    let text = format!("{0:?} {0:#?}", read(&example()));
    assert!(DEVICES.contains("model-server") && text.contains("10522669875"));
    assert!(!text.contains("model-server") && !text.contains("Example Browser"));
    // The same for the models.
    assert!(DEVICES.contains("example-chat:8b") && text.contains("6549825126"));
    assert!(!text.contains("example-"));
}

/// A program from before the alerts, with the fields that it knew. It meets a word for the state that no hub
/// has sent before.
#[test]
fn a_reader_from_before_the_alerts_understands_the_answer() {
    #[derive(serde::Deserialize)]
    struct Older {
        now_ms: u64,
        hub_version: String,
        machines: Machines,
        totals: Totals,
        devices: Vec<Device>,
    }
    let older: Older = serde_json::from_str(DEVICES).unwrap();
    let newer = read(&example());
    assert_eq!(
        (older.now_ms, older.hub_version),
        (newer.now_ms, newer.hub_version)
    );
    assert_eq!(
        (older.machines, older.totals),
        (newer.machines, newer.totals)
    );
    assert_eq!(older.devices, newer.devices);
    assert_eq!(older.devices[3].state, "paused");
}

#[test]
fn a_reader_accepts_new_words() {
    let mut newer = example();
    // Each machine with servers has a list.
    newer["devices"][1]["servers"]["reason"] = json!("switched_off");
    let words: [(&str, &[&str]); 17] = [
        ("/alerts/0", &["kind"]),
        ("/totals/power", &["status", "unit"]),
        ("/totals/power/sources", &["0"]),
        ("/devices/0", &["state", "platform"]),
        ("/devices/0/facts/form_factor", &["value", "source"]),
        (
            "/devices/0/metrics/cpu_usage",
            &["status", "unit", "source"],
        ),
        ("/devices/0/metrics/gpu_wired_limit", &["reason"]),
        ("/devices/0/power", &["scope"]),
        ("/devices/1/problems", &["0"]),
        ("/devices/0/programs", &["status", "source", "scope"]),
        ("/devices/1/programs", &["reason"]),
        ("/devices/0/servers", &["status"]),
        ("/devices/1/servers", &["reason"]),
        ("/devices/0/servers/list/0", &["kind", "state"]),
        ("/devices/0/servers/sum", &["work"]),
        ("/devices/0/servers/sum/silent_kinds", &["0"]),
        ("/totals/servers/sum", &["work"]),
    ];
    for (place, fields) in words {
        for field in fields {
            let word = newer.pointer_mut(&format!("{place}/{field}")).unwrap();
            assert!(word.is_string(), "{place}/{field}");
            *word = json!("future");
        }
    }
    assert_eq!(json!(read(&newer)), newer);
}

#[test]
fn whole_numbers_stay_whole() {
    let metric = |value: &str| -> Metric {
        let text =
            format!(r#"{{"status": "measured", "value": {value}, "unit": "x", "source": "y"}}"#);
        serde_json::from_str(&text).unwrap()
    };
    for (text, value) in [
        ("0", Value::Whole(0)),
        ("9007199254740991", Value::Whole(9_007_199_254_740_991)),
        ("0.0", Value::Real(0.0)),
        ("65.43", Value::Real(65.43)),
        ("-1.5", Value::Real(-1.5)),
        ("1e300", Value::Real(1e300)),
    ] {
        let read = metric(text);
        assert_eq!(read.value, Some(value), "{text}");
        assert_eq!(metric(&json!(value).to_string()), read, "{text}");
    }
}

#[test]
fn a_reader_of_the_history_accepts_new_fields_and_new_words() {
    let read = |answer: &Json| serde_json::from_str::<History>(&answer.to_string());
    let example: Json = serde_json::from_str(HISTORY).unwrap();
    assert_eq!(json!(read(&example).unwrap()), example);
    let mut newer = example.clone();
    let places: [(&str, &[&str]); 4] = [
        ("/series/1", &["metric", "unit", "status", "scope"]),
        ("/series/0/sources", &["0"]),
        ("/breaks/0", &["kind"]),
        ("", &[]),
    ];
    for (place, words) in places {
        for word in words {
            *newer.pointer_mut(&format!("{place}/{word}")).unwrap() = json!("future");
        }
    }
    let expected = newer.clone();
    for place in ["", "/series/0", "/breaks/0"] {
        newer.pointer_mut(place).unwrap()["future_field"] = json!({"nested": [1, null]});
    }
    assert_eq!(json!(read(&newer).unwrap()), expected);
    // A point has two or four numbers.
    for bad in [
        json!([1]),
        json!([1, 2, 3]),
        json!([1, 2, 3, 4, 5]),
        json!([1, null]),
    ] {
        let mut wrong = example.clone();
        wrong["series"][0]["pieces"][0][0] = bad;
        assert!(read(&wrong).is_err());
    }
}
