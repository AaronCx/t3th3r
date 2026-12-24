use serde_json::{Value, json};
use t3th3r_proto::v2::{
    Entry, GpuMetrics, Ingest, MAX_WHOLE, Metrics, PairRequest, Paired, Platform, Problem,
    ReadError, Reading, Snapshot, Status, Stored, Unit, WITHOUT_HISTORY,
};

/// The example of the bucket rules: a start, a pause of 30 seconds and a sleep of 10 minutes.
const EXAMPLE: &str = include_str!("fixtures/ingest-v2.json");

fn example() -> Value {
    serde_json::from_str(EXAMPLE).unwrap()
}

fn read(ingest: &Value) -> Result<(Ingest, u64), ReadError> {
    Ingest::read(ingest.to_string().as_bytes())
}

/// What the reader kept, as JSON.
fn kept(ingest: &Value) -> (Value, u64) {
    let (ingest, rejected) = read(ingest).unwrap();
    (json!(ingest), rejected)
}

#[test]
fn the_frozen_example_reads_and_writes_the_same_values() {
    assert_eq!(kept(&example()), (example(), 0));
}

#[test]
fn the_version_is_checked_first() {
    for (text, error) in [
        (
            r#"{"live": {"version": 3, "run_id": 7}, "buckets": "other"}"#,
            ReadError::UnsupportedVersion(3),
        ),
        (
            r#"{"live": {"version": 1}}"#,
            ReadError::UnsupportedVersion(1),
        ),
        (r#"{"live": {"version": 3}"#, ReadError::Invalid),
        (r#"{"live": {"version": 2}}"#, ReadError::Invalid),
        (r#"{"version": 2}"#, ReadError::Invalid),
        ("", ReadError::Invalid),
    ] {
        assert_eq!(Ingest::read(text.as_bytes()).err(), Some(error), "{text}");
    }
    for field in ["sent_at_unix_ms", "sent_boot_ms", "live", "buckets"] {
        let mut ingest = example();
        ingest.as_object_mut().unwrap().remove(field).unwrap();
        assert_eq!(read(&ingest).err(), Some(ReadError::Invalid), "{field}");
    }
}

/// A hub from before this field ignores it, see `future_field` below.
#[test]
fn a_pause_is_only_in_the_message_while_there_is_one() {
    assert!(!read(&example()).unwrap().0.paused);
    let mut paused = example();
    paused["paused"] = json!(true);
    assert!(read(&paused).unwrap().0.paused);
    assert_eq!(kept(&paused), (paused.clone(), 0));
    paused["paused"] = json!(false);
    assert_eq!(kept(&paused), (example(), 0));
    for wrong in [json!(1), json!("true"), json!(null), json!([true])] {
        paused["paused"] = wrong;
        assert_eq!(read(&paused).err(), Some(ReadError::Invalid));
    }
}

#[test]
fn a_newer_agent_loses_only_what_nobody_knows() {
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
    let mut newer = example();
    add_unknown(&mut newer);
    assert_eq!(kept(&newer), (example(), 0));

    // A unit is a closed set, so nobody can read this series. The other texts are open.
    newer["buckets"][1]["series"][0]["unit"] = json!("future_unit");
    newer["buckets"][1]["series"][1]["source"] = json!("future_source");
    newer["buckets"][1]["series"][2]["metric"] = json!("future_metric");
    let mut known = example();
    let series = known["buckets"][1]["series"].as_array_mut().unwrap();
    series.remove(0);
    series[0]["source"] = json!("future_source");
    series[1]["metric"] = json!("future_metric");
    assert_eq!(kept(&newer), (known, 0));
}

#[test]
fn a_series_that_nobody_can_read_does_not_take_its_bucket_along() {
    let mut text = example();
    text["buckets"].as_array_mut().unwrap().truncate(1);
    let mut known = text.clone();
    known["buckets"][0]["series"]
        .as_array_mut()
        .unwrap()
        .remove(1);
    let good = text["buckets"][0]["series"][1].to_string();
    let text = text.to_string();
    // What serde_json writes for a value that is not finite, a number that no f64 can hold, a new
    // status, a missing field and something else.
    for broken in [
        good.replace("4200000000.0", "null"),
        good.replace("4200000000.0", "1e999"),
        good.replace("estimated", "future"),
        good.replace("\"n\":", "\"m\":"),
        "7".into(),
    ] {
        assert_ne!(broken, good);
        let text = text.replace(&good, &broken);
        let (ingest, rejected) = Ingest::read(text.as_bytes()).unwrap();
        assert_eq!((json!(ingest), rejected), (known.clone(), 0), "{broken}");
    }
}

#[test]
fn a_broken_bucket_does_not_take_the_others_along() {
    let mut three = example();
    three["buckets"].as_array_mut().unwrap().truncate(3);
    let mut others = three.clone();
    others["buckets"].as_array_mut().unwrap().remove(1);
    for (field, value) in [
        ("n", json!(-1)),
        ("first_seq", json!("4")),
        ("last_boot_ms", json!(1e30)),
        ("paused_ms", Value::Null),
        ("series", json!({})),
    ] {
        let mut ingest = three.clone();
        ingest["buckets"][1][field] = value;
        assert_eq!(kept(&ingest), (others.clone(), 1), "{field}");
        let bucket = ingest["buckets"][1].as_object_mut().unwrap();
        bucket.remove(field).unwrap();
        assert_eq!(kept(&ingest), (others.clone(), 1), "without {field}");
    }
    three["buckets"][1] = json!(7);
    assert_eq!(kept(&three), (others, 1));
}

#[test]
fn error_text_does_not_repeat_the_input() {
    let mut ingest = example();
    ingest["sent_boot_ms"] = json!("private");
    let error = read(&ingest).unwrap_err();
    assert!(!format!("{error} {error:?}").contains("private"));
}

#[test]
fn readings_are_the_values_that_have_a_history() {
    let snapshot = include_str!("fixtures/snapshot-v2-windows.json");
    let mut snapshot = Snapshot::read(snapshot.as_bytes()).unwrap();
    let texts = |readings: Vec<Reading>| -> Vec<String> {
        let text = |one: Reading| {
            let (metric, status, value) = (one.metric, one.status, one.value);
            format!("{metric} {} {} {status} {value}", one.source, one.unit)
        };
        readings.into_iter().map(text).collect()
    };
    // `cpu_power` is unavailable in this example. A zero is a reading.
    let expected = [
        "cpu_usage windows_pdh percent measured 33.3",
        "memory_used windows_memory bytes measured 17179869184",
        "processor_power windows_pdh watts estimated 65.4321",
        "page_file_used windows_page_file bytes measured 0",
    ];
    assert_eq!(texts(snapshot.metrics.readings()), expected);
    snapshot.metrics.cpu_usage = None;
    assert_eq!(texts(snapshot.metrics.readings()), expected[1..]);
    assert_eq!(
        texts(snapshot.gpus[1].metrics.readings()),
        [
            "busiest_engine_usage windows_pdh percent measured 0",
            "vram_used windows_pdh bytes measured 0",
        ]
    );
}

#[test]
fn entries_are_all_readings_with_their_times_and_reasons() {
    let snapshot = include_str!("fixtures/snapshot-v2-windows.json");
    let json: Value = serde_json::from_str(snapshot).unwrap();
    let snapshot = Snapshot::read(snapshot.as_bytes()).unwrap();
    let check = |entries: Vec<Entry>, metrics: &Value| {
        assert_eq!(entries.len(), metrics.as_object().unwrap().len());
        for one in entries {
            let mut expected = metrics[one.metric].clone();
            expected
                .as_object_mut()
                .unwrap()
                .remove("window_start_unix_ms");
            let mut found = json!({"source": one.source, "unit": one.unit});
            match one.value {
                Ok((status, value)) => {
                    found["status"] = json!(status);
                    found["value"] = json!(value);
                    found["observed_at_unix_ms"] = json!(one.at_unix_ms);
                }
                Err(reason) => {
                    found["status"] = json!("unavailable");
                    found["reason"] = json!(reason);
                    found["attempted_at_unix_ms"] = json!(one.at_unix_ms);
                }
            }
            assert_eq!(found, expected, "{}", one.metric);
        }
    };
    check(snapshot.metrics.entries(), &json["metrics"]);
    for (index, gpu) in snapshot.gpus.iter().enumerate() {
        check(gpu.metrics.entries(), &json["gpus"][index]["metrics"]);
    }
}

#[test]
fn metrics_without_a_history_are_in_the_table() {
    for name in WITHOUT_HISTORY {
        let tables = [Metrics::NAMES, GpuMetrics::NAMES];
        let count = tables.iter().filter(|names| names.contains(&name)).count();
        assert_eq!(count, 1, "{name}");
    }
    assert_eq!((Metrics::NAMES.len(), GpuMetrics::NAMES.len()), (19, 9));
}

#[test]
fn closed_texts_are_the_same_as_in_json() {
    assert_eq!(json!(Unit::Celsius), Unit::Celsius.to_string());
    assert_eq!(json!(Status::Estimated), Status::Estimated.to_string());
    assert_eq!(json!(Platform::Macos), Platform::Macos.to_string());
    assert_eq!(MAX_WHOLE, 9_007_199_254_740_991);
}

#[test]
fn the_other_messages_keep_their_shape() {
    let pair = json!({"code": "BCDFGHJK", "node_id": "0123", "name": "Example"});
    let request: PairRequest = serde_json::from_value(pair.clone()).unwrap();
    assert_eq!(json!(request), pair);
    let paired = json!({"token": "example", "name": "Example (2)"});
    let answer: Paired = serde_json::from_value(paired.clone()).unwrap();
    assert_eq!(json!(answer), paired);
    assert_eq!(json!(Stored { rejected: 2 }), json!({"rejected": 2}));
    let problem = Problem {
        error: "wrong_code".into(),
    };
    assert_eq!(json!(problem), json!({"error": "wrong_code"}));
}
