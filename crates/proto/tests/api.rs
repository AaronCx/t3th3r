use serde_json::{Value as Json, json};
use t3th3r_proto::api::{Devices, Metric, Value};

/// An answer of the hub. Its own test makes sure that the hub gives exactly this one.
const DEVICES: &str = include_str!("../../hub/tests/fixtures/devices.json");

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

#[test]
fn a_reader_accepts_new_words() {
    let mut newer = example();
    let words: [(&str, &[&str]); 8] = [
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
