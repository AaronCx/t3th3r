use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::time::Duration;
use t3th3r_proto::v2::{
    Clocks, FormFactor, GpuMetrics, MAX_GPUS, MAX_SNAPSHOT_BYTES, Metric, Metrics, Moment,
    ReadError, Reason, SampleWindow, Snapshot, Source, Unit, schema, violations,
};

const MACOS: &str = include_str!("fixtures/snapshot-v2-macos.json");
const WINDOWS: &str = include_str!("fixtures/snapshot-v2-windows.json");

/// The largest whole number that a browser can hold.
const MAX_WHOLE: u64 = 9_007_199_254_740_991;

fn read(snapshot: &Value) -> Result<Snapshot, ReadError> {
    Snapshot::read(snapshot.to_string().as_bytes())
}

fn fixture(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn frozen_examples_read_and_write_the_same_text() {
    for text in [MACOS, WINDOWS] {
        let snapshot = Snapshot::read(text.as_bytes()).unwrap();
        let written = serde_json::to_string_pretty(&snapshot).unwrap();
        // Compare by line, because Git can check the file out with other line ends.
        assert_eq!(
            written.lines().collect::<Vec<_>>(),
            text.lines().collect::<Vec<_>>()
        );
    }
}

#[test]
fn floats_survive_write_read_write() {
    let mut snapshot = Snapshot::read(MACOS.as_bytes()).unwrap();
    for n in 1..1_000 {
        let watts = f64::from(n) / 997.0;
        let metric = Metric::measured(watts, Unit::Watts, Source::MACOS_SMC, 1);
        snapshot.metrics.system_power = Some(metric);
        let first = serde_json::to_string(&snapshot).unwrap();
        let again = Snapshot::read(first.as_bytes()).unwrap();
        assert_eq!(serde_json::to_string(&again).unwrap(), first);
    }
}

#[test]
fn unknown_open_texts_are_kept() {
    let mut snapshot = fixture(MACOS);
    snapshot["device"]["form_factor"]["value"] = json!("future_form");
    snapshot["device"]["model"]["source"] = json!("future_facts");
    snapshot["metrics"]["cpu_usage"]["source"] = json!("future_cpu");
    snapshot["metrics"]["gpu_wired_limit"]["reason"] = json!("future_reason");
    let known = read(&fixture(MACOS)).unwrap();
    let snapshot = read(&snapshot).unwrap();
    assert_ne!(snapshot, known);
    let first = serde_json::to_string(&snapshot).unwrap();
    for text in ["future_form", "future_facts", "future_cpu", "future_reason"] {
        assert!(first.contains(&format!("\"{text}\"")), "{text}");
    }
    let again = Snapshot::read(first.as_bytes()).unwrap();
    assert_eq!(serde_json::to_string(&again).unwrap(), first);
}

#[test]
fn unknown_fields_are_ignored_everywhere() {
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
    for text in [MACOS, WINDOWS] {
        let mut newer = fixture(text);
        add_unknown(&mut newer);
        let known = Snapshot::read(text.as_bytes()).unwrap();
        assert_eq!(read(&newer).unwrap(), known);
    }
}

#[test]
fn closed_sets_reject_a_new_value() {
    for (path, value) in [
        ("/platform", "future"),
        ("/metrics/cpu_usage/unit", "future"),
        ("/metrics/cpu_usage/status", "future"),
        ("/metrics/cpu_usage/status", "unsupported"),
        ("/metrics/gpu_wired_limit/unit", "future"),
        ("/gpus/0/metrics/cores/status", "future"),
    ] {
        let mut snapshot = fixture(MACOS);
        *snapshot.pointer_mut(path).unwrap() = json!(value);
        assert_eq!(read(&snapshot), Err(ReadError::Invalid), "{path}");
    }
}

#[test]
fn every_top_level_field_is_required() {
    let snapshot = fixture(MACOS);
    let fields: BTreeSet<_> = snapshot.as_object().unwrap().keys().collect();
    for field in &fields {
        let mut snapshot = snapshot.clone();
        snapshot.as_object_mut().unwrap().remove(*field);
        assert_eq!(read(&snapshot), Err(ReadError::Invalid), "{field}");
    }
    let schema = schema();
    let required = schema["required"].as_array().unwrap().iter();
    let required: BTreeSet<_> = required.map(|field| field.as_str().unwrap()).collect();
    assert_eq!(required, fields.into_iter().map(String::as_str).collect());
}

#[test]
fn a_snapshot_has_at_most_64_gpus() {
    let with_gpus = |count: u64| {
        let gpu = |n: u64| json!({"key": n.to_string(), "name": null, "metrics": {}});
        let mut snapshot = fixture(MACOS);
        snapshot["metrics"] = json!({});
        snapshot["gpus"] = (0..count).map(gpu).collect();
        snapshot
    };
    assert_eq!(MAX_GPUS, 64);
    let mut snapshot = read(&with_gpus(64)).unwrap();
    assert_eq!(violations(&snapshot), [""; 0]);
    assert_eq!(read(&with_gpus(65)).err(), Some(ReadError::Invalid));

    // Without the rest of the list the reader still finds the limit first, so it never stores more.
    let text = with_gpus(65).to_string();
    let cut = &text[..text.find(']').unwrap()];
    let error = serde_json::from_str::<Snapshot>(cut).unwrap_err();
    assert!(error.is_data(), "{error}");

    let mut extra = snapshot.gpus[0].clone();
    extra.key = "extra".into();
    snapshot.gpus.push(extra);
    assert_eq!(violations(&snapshot), ["gpus: more than 64"]);
    assert_eq!(schema()["properties"]["gpus"]["maxItems"], 64);
}

#[test]
fn a_snapshot_has_at_most_256_kb() {
    let reading = json!({"status": "estimated", "value": MAX_WHOLE, "unit": "percent",
        "source": "a_long_name_of_a_source_with_40_letters_", "observed_at_unix_ms": MAX_WHOLE,
        "window_start_unix_ms": MAX_WHOLE});
    let all = |names: &[&str]| -> Value {
        let fields = names.iter().map(|name| (name.to_string(), reading.clone()));
        Value::Object(fields.collect())
    };
    let mut largest = fixture(WINDOWS);
    largest["metrics"] = all(Metrics::NAMES);
    let gpu =
        |n| json!({"key": format!("{n:040}"), "name": null, "metrics": all(GpuMetrics::NAMES)});
    largest["gpus"] = (0..MAX_GPUS).map(gpu).collect();
    let mut text = largest.to_string();
    // Half of it is free for later fields.
    assert_eq!(MAX_SNAPSHOT_BYTES, 256 * 1024);
    assert!(text.len() < MAX_SNAPSHOT_BYTES / 2, "{}", text.len());
    text += &" ".repeat(MAX_SNAPSHOT_BYTES - text.len());
    let snapshot = Snapshot::read(text.as_bytes()).unwrap();
    assert_eq!(snapshot.gpus.len(), MAX_GPUS);
    text += " ";
    assert!(Snapshot::read(text.as_bytes()) == Err(ReadError::Invalid));

    // The version still comes first.
    text = text.replace("\"version\":2", "\"version\":3");
    let error = Snapshot::read(text.as_bytes()).unwrap_err();
    assert_eq!(error, ReadError::UnsupportedVersion(3));
}

#[test]
fn an_unavailable_metric_needs_a_reason() {
    let mut snapshot = fixture(MACOS);
    let metric = snapshot["metrics"]["gpu_wired_limit"].as_object_mut();
    metric.unwrap().remove("reason").unwrap();
    assert_eq!(read(&snapshot), Err(ReadError::Invalid));
}

#[test]
fn the_version_is_checked_first() {
    for (text, error) in [
        (
            r#"{"rest": [1], "version": 3}"#,
            ReadError::UnsupportedVersion(3),
        ),
        (
            r#"{"version": 1, "metrics": 7}"#,
            ReadError::UnsupportedVersion(1),
        ),
        (r#"{"version": 3"#, ReadError::Invalid),
        (r#"{"version": 2, "metrics": 7}"#, ReadError::Invalid),
        (r#"{"version": "2"}"#, ReadError::Invalid),
        (r#"{"metrics": {}}"#, ReadError::Invalid),
        ("", ReadError::Invalid),
    ] {
        assert_eq!(Snapshot::read(text.as_bytes()), Err(error), "{text}");
    }
}

#[test]
fn error_text_does_not_repeat_the_input() {
    for path in ["/platform", "/metrics/uptime/value", "/run_id"] {
        let mut snapshot = fixture(MACOS);
        *snapshot.pointer_mut(path).unwrap() = json!({"private": "private"});
        let error = read(&snapshot).unwrap_err();
        assert!(!format!("{error} {error:?}").contains("private"), "{path}");
    }
    assert_eq!(
        ReadError::UnsupportedVersion(3).to_string(),
        "snapshot format 3 is not supported, only format 2"
    );
}

/// From 1,000 to 2,005 ms of wall time.
fn window() -> SampleWindow {
    let moment = |unix_ms| Moment {
        unix_ms,
        clocks: Clocks {
            boot_ms: 70_000 + unix_ms,
            awake_ms: 50_000 + unix_ms,
        },
    };
    SampleWindow::between(moment(1_000), moment(2_005)).unwrap()
}

#[test]
fn metrics_carry_only_the_fields_of_their_status() {
    let window = window();
    let source = Source::MACH_VM;
    for (metric, expected) in [
        (
            Metric::measured(0, Unit::Bytes, source.clone(), 101),
            json!({"status": "measured", "value": 0, "unit": "bytes", "source": "mach_vm",
                "observed_at_unix_ms": 101}),
        ),
        (
            Metric::measured_over(1, Unit::Bytes, source.clone(), window),
            json!({"status": "measured", "value": 1, "unit": "bytes", "source": "mach_vm",
                "observed_at_unix_ms": 2005, "window_start_unix_ms": 1000}),
        ),
        (
            Metric::estimated(2, Unit::Bytes, source.clone(), 102),
            json!({"status": "estimated", "value": 2, "unit": "bytes", "source": "mach_vm",
                "observed_at_unix_ms": 102}),
        ),
        (
            Metric::estimated_over(3, Unit::Bytes, source.clone(), window),
            json!({"status": "estimated", "value": 3, "unit": "bytes", "source": "mach_vm",
                "observed_at_unix_ms": 2005, "window_start_unix_ms": 1000}),
        ),
        (
            Metric::unavailable(Unit::Bytes, source.clone(), 103, Reason::READ_FAILED),
            json!({"status": "unavailable", "unit": "bytes", "source": "mach_vm",
                "attempted_at_unix_ms": 103, "reason": "read_failed"}),
        ),
    ] {
        assert_eq!(json!(metric), expected);
    }
}

#[test]
fn a_reading_that_is_not_a_number_becomes_unavailable() {
    let window = window();
    let (unit, source) = (Unit::Watts, Source::MACOS_SMC);
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for (metric, at) in [
            (Metric::measured(bad, unit, source.clone(), 101), 101),
            (Metric::estimated(bad, unit, source.clone(), 102), 102),
            (
                Metric::measured_over(bad, unit, source.clone(), window),
                2_005,
            ),
            (
                Metric::estimated_over(bad, unit, source.clone(), window),
                2_005,
            ),
        ] {
            assert_eq!(
                metric,
                Metric::unavailable(unit, source.clone(), at, Reason::OUT_OF_RANGE),
                "{bad}"
            );
        }
    }
}

#[test]
fn known_open_texts_keep_their_text() {
    assert_eq!(json!(FormFactor::LAPTOP), "laptop");
    assert_eq!(json!(FormFactor::DESKTOP), "desktop");
    for (reason, text) in [
        (Reason::NO_WINDOW, "no_window"),
        (Reason::NOT_PRESENT, "not_present"),
        (Reason::NO_DRIVER, "no_driver"),
        (Reason::ACCESS_DENIED, "access_denied"),
        (Reason::INCOMPLETE, "incomplete"),
        (Reason::OUT_OF_RANGE, "out_of_range"),
        (Reason::READ_FAILED, "read_failed"),
        (Reason::SYSTEM_DEFAULT, "system_default"),
        (Reason::SWITCHED_OFF, "switched_off"),
    ] {
        assert_eq!(json!(reason), text);
    }
    // Only device facts use these two, so the table below does not name them.
    assert_eq!(json!(Source::WINDOWS_REGISTRY), "windows_registry");
    assert_eq!(json!(Source::WINDOWS_POWER), "windows_power");
}

#[test]
fn the_awake_clock_is_read_first_and_both_must_answer() {
    let order = RefCell::new(Vec::new());
    let clock = |name, time| {
        let order = &order;
        move || {
            order.borrow_mut().push(name);
            time
        }
    };
    let (short, long) = (
        Some(Duration::from_micros(1_999)),
        Some(Duration::from_secs(5)),
    );
    let clocks = Clocks::read(clock("awake", short), clock("boot", long)).unwrap();
    assert_eq!((clocks.awake_ms, clocks.boot_ms), (1, 5_000));
    assert_eq!(order.take(), ["awake", "boot"]);
    for (awake, boot) in [(None, long), (short, None), (None, None)] {
        assert_eq!(
            Clocks::read(clock("awake", awake), clock("boot", boot)),
            None
        );
    }
}

// Written out again on purpose, so that a change to the table in the code needs a second look.
const TABLE: &str = "
    macos    /metrics         cpu_usage             percent  mach_cpu             measured   window
    macos    /metrics         cpu_logical_cores     count    macos_sysctl         measured
    macos    /metrics         cpu_physical_cores    count    macos_sysctl         measured
    macos    /metrics         cpu_power             watts    macos_ioreport       estimated  window
    macos    /metrics         memory_total          bytes    macos_sysctl         measured
    macos    /metrics         memory_used           bytes    mach_vm              estimated
    macos    /metrics         uptime                seconds  macos_process_info   measured
    macos    /metrics         gpu_count             count    macos_ioregistry     measured
    macos    /metrics         memory_pressure       level    macos_sysctl         measured
    macos    /metrics         swap_used             bytes    macos_sysctl         measured
    macos    /metrics         gpu_wired_limit       bytes    macos_sysctl         measured
    macos    /metrics         thermal_state         level    macos_process_info   measured
    macos    /metrics         system_fan_speed      rpm      macos_smc            measured
    macos    /metrics         system_power          watts    macos_smc            measured
    macos    /metrics         ane_power             watts    macos_ioreport       estimated  window
    macos    /metrics         chip_power            watts    macos_ioreport       estimated  window
    macos    /metrics         die_temperature       celsius  macos_smc            measured
    macos    /gpus/0/metrics  cores                 count    macos_ioregistry     measured
    macos    /gpus/0/metrics  active_residency      percent  macos_ioreport       measured   window
    macos    /gpus/0/metrics  core_power            watts    macos_ioreport       estimated  window
    windows  /metrics         cpu_usage             percent  windows_pdh          measured   window
    windows  /metrics         cpu_logical_cores     count    windows_system_info  measured
    windows  /metrics         cpu_physical_cores    count    windows_system_info  measured
    windows  /metrics         cpu_power             watts    windows_pdh          estimated  window
    windows  /metrics         memory_total          bytes    windows_memory       measured
    windows  /metrics         memory_used           bytes    windows_memory       measured
    windows  /metrics         uptime                seconds  windows_tick_count   measured
    windows  /metrics         gpu_count             count    windows_d3dkmt       measured
    windows  /metrics         processor_power       watts    windows_pdh          estimated  window
    windows  /metrics         page_file_used        bytes    windows_page_file    measured
    windows  /gpus/0/metrics  busiest_engine_usage  percent  windows_pdh          measured   window
    windows  /gpus/0/metrics  vram_used             bytes    windows_pdh          measured
    windows  /gpus/0/metrics  vram_total            bytes    windows_d3dkmt       measured
    windows  /gpus/0/metrics  temperature           celsius  windows_d3dkmt       measured
    windows  /gpus/0/metrics  fan_speed             rpm      windows_d3dkmt       measured
    windows  /gpus/0/metrics  board_power           watts    windows_nvml         measured
";

struct Row {
    platform: &'static str,
    place: &'static str,
    name: &'static str,
    unit: &'static str,
    source: &'static str,
    status: &'static str,
    window: bool,
}

fn table() -> Vec<Row> {
    let lines = TABLE.lines().filter(|line| !line.is_empty());
    let rows = lines.map(|line| {
        let cells: Vec<_> = line.split_whitespace().collect();
        Row {
            platform: cells[0],
            place: cells[1],
            name: cells[2],
            unit: cells[3],
            source: cells[4],
            status: cells[5],
            window: cells.get(6).is_some(),
        }
    });
    rows.collect()
}

impl Row {
    fn is_float(&self) -> bool {
        matches!(self.unit, "percent" | "watts" | "celsius")
    }

    fn reading(&self, value: Value) -> Value {
        let mut metric = json!({"status": self.status, "value": value, "unit": self.unit,
            "source": self.source, "observed_at_unix_ms": 2000});
        if self.window {
            metric["window_start_unix_ms"] = json!(1000);
        }
        metric
    }

    /// A snapshot with only this metric.
    fn snapshot(&self, platform: &str, metric: &Value) -> Result<Snapshot, ReadError> {
        let mut snapshot = fixture(MACOS);
        snapshot["platform"] = json!(platform);
        snapshot["metrics"] = json!({});
        snapshot["gpus"] = json!([{"key": "one", "name": null, "metrics": {}}]);
        snapshot.pointer_mut(self.place).unwrap()[self.name] = metric.clone();
        read(&snapshot)
    }

    fn check(&self, platform: &str, metric: &Value) -> Vec<String> {
        violations(&self.snapshot(platform, metric).unwrap())
    }
}

#[test]
fn frozen_examples_have_no_violations() {
    for text in [MACOS, WINDOWS] {
        let snapshot = Snapshot::read(text.as_bytes()).unwrap();
        assert_eq!(violations(&snapshot), [""; 0]);
    }
}

#[test]
fn every_row_is_accepted_only_as_the_table_has_it() {
    for row in table() {
        let label = format!("{} {}", row.platform, row.name);
        let good = row.reading(match row.unit {
            _ if row.is_float() => json!(45.5),
            "bytes" => json!(1 << 20),
            _ => json!(1),
        });
        if !row.is_float() {
            let fraction = row.snapshot(row.platform, &row.reading(json!(1.5)));
            assert_eq!(fraction, Err(ReadError::Invalid), "{label}");
        }
        let missing = json!({"status": "unavailable", "unit": row.unit, "source": row.source,
            "attempted_at_unix_ms": 2000, "reason": "read_failed"});
        for metric in [&good, &missing] {
            assert_eq!(row.check(row.platform, metric), [""; 0], "{label}");
            for other in ["macos", "windows", "linux"] {
                if other != row.platform {
                    assert_ne!(row.check(other, metric), [""; 0], "{label} on {other}");
                }
            }
        }

        let place = match row.place {
            "/metrics" => "metrics",
            _ => "gpus[0].metrics",
        };
        let rejects = |metric: &Value, field: &str, value: Value, problem: &str| {
            let mut metric = metric.clone();
            metric[field] = value;
            let expected = format!("{place}.{}: {problem}", row.name);
            assert_eq!(row.check(row.platform, &metric), [expected], "{label}");
        };
        let unit = if row.unit == "bytes" {
            "count"
        } else {
            "bytes"
        };
        for metric in [&good, &missing] {
            rejects(metric, "unit", json!(unit), "wrong unit");
            rejects(metric, "source", json!("future"), "wrong source");
        }
        let status = match row.status {
            "measured" => "estimated",
            _ => "measured",
        };
        rejects(&good, "status", json!(status), "wrong status");
        if row.name != "gpu_wired_limit" {
            rejects(&missing, "reason", json!("system_default"), "wrong reason");
        }

        let named = |metric: &Value| {
            let Snapshot { metrics, gpus, .. } = row.snapshot(row.platform, metric).unwrap();
            let found = [metrics.missing(), gpus[0].metrics.missing()].concat();
            json!(found)
        };
        assert_eq!(named(&good), json!([]), "{label}");
        assert_eq!(named(&missing), json!([[row.name, "read_failed"]]));
        let mut default = missing.clone();
        default["reason"] = json!("system_default");
        assert_eq!(named(&default), json!([]), "{label}");
        let time = "time is out of range";
        rejects(&good, "observed_at_unix_ms", json!(MAX_WHOLE + 1), time);
        for ms in [0, MAX_WHOLE + 1] {
            rejects(&missing, "attempted_at_unix_ms", json!(ms), time);
        }
        let start = "window_start_unix_ms";
        if row.window {
            rejects(&good, start, json!(0), time);
            rejects(&good, start, Value::Null, "window start is missing");
            for late in [2000, 2001] {
                rejects(
                    &good,
                    start,
                    json!(late),
                    "window does not start before its end",
                );
            }
        } else {
            rejects(&good, "observed_at_unix_ms", json!(0), time);
            rejects(&good, start, json!(1000), "window start on a point reading");
        }
    }
}

#[test]
fn values_are_accepted_up_to_their_limits() {
    const MIB: u64 = 1 << 20;
    const MAX_WIRED: u64 = i32::MAX as u64 * MIB;
    let whole = json!([0, MAX_WHOLE]);
    let watts = (json!([0.0, f64::MAX]), json!([-0.1]));
    let percent = (json!([0.0, 100.0]), json!([-0.1, 100.1]));
    let celsius = (json!([0.1, 200.0]), json!([0.0, 0.09, 200.1]));
    let rpm = (json!([0, 65535]), json!([65536]));
    for row in table() {
        let (accepted, rejected) = match (row.unit, row.name) {
            ("percent", _) => percent.clone(),
            ("watts", "system_power") => (json!([0.01, f64::MAX]), json!([-0.1, 0.0])),
            ("watts", _) => watts.clone(),
            ("celsius", _) => celsius.clone(),
            ("rpm", _) => rpm.clone(),
            ("level", "memory_pressure") => (json!([0, 2]), json!([3])),
            ("level", _) => (json!([0, 3]), json!([4])),
            // The number of GPUs has its own test.
            (_, "gpu_count") => continue,
            ("count", _) | (_, "memory_total") => {
                (json!([1, MAX_WHOLE]), json!([0, MAX_WHOLE + 1]))
            }
            (_, "gpu_wired_limit") => (
                json!([MIB, MAX_WIRED]),
                json!([0, MIB + 1, MAX_WIRED + MIB]),
            ),
            _ => (whole.clone(), json!([MAX_WHOLE + 1])),
        };
        for value in accepted.as_array().unwrap() {
            let found = row.check(row.platform, &row.reading(value.clone()));
            assert_eq!(found, [""; 0], "{} {value}", row.name);
        }
        for value in rejected.as_array().unwrap() {
            let found = row.check(row.platform, &row.reading(value.clone()));
            assert_eq!(found.len(), 1, "{} {value}", row.name);
            assert!(found[0].ends_with(": value is out of range"), "{found:?}");
        }
    }
}

#[test]
fn values_that_json_cannot_hold_are_out_of_range() {
    type Field = fn(&mut Snapshot) -> &mut Option<Metric<f64>>;
    let fields: [(&str, Field); 12] = [
        ("cpu_usage", |s| &mut s.metrics.cpu_usage),
        ("cpu_power", |s| &mut s.metrics.cpu_power),
        ("system_power", |s| &mut s.metrics.system_power),
        ("ane_power", |s| &mut s.metrics.ane_power),
        ("chip_power", |s| &mut s.metrics.chip_power),
        ("die_temperature", |s| &mut s.metrics.die_temperature),
        ("processor_power", |s| &mut s.metrics.processor_power),
        ("active_residency", |s| {
            &mut s.gpus[0].metrics.active_residency
        }),
        ("core_power", |s| &mut s.gpus[0].metrics.core_power),
        ("busiest_engine_usage", |s| {
            &mut s.gpus[0].metrics.busiest_engine_usage
        }),
        ("temperature", |s| &mut s.gpus[0].metrics.temperature),
        ("board_power", |s| &mut s.gpus[0].metrics.board_power),
    ];
    for row in table().iter().filter(|row| row.is_float()) {
        let (_, field) = fields.iter().find(|(name, _)| *name == row.name).unwrap();
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let good = row.reading(json!(45.5));
            let mut snapshot = row.snapshot(row.platform, &good).unwrap();
            let Some(Metric::Measured { value, .. } | Metric::Estimated { value, .. }) =
                field(&mut snapshot)
            else {
                panic!("{} has no value", row.name);
            };
            *value = bad;
            let found = violations(&snapshot);
            assert_eq!(found.len(), 1, "{} {bad}", row.name);
            assert!(found[0].ends_with(": value is out of range"), "{found:?}");
        }
    }
}

#[test]
fn the_header_is_checked() {
    let range = "value is out of range";
    for (field, value, problem) in [
        ("version", json!(3), "not 2"),
        ("agent_version", json!(""), "empty"),
        ("run_id", json!(""), "empty"),
        ("seq", json!(0), range),
        ("seq", json!(MAX_WHOLE + 1), range),
        ("taken_at_unix_ms", json!(0), range),
        ("taken_at_unix_ms", json!(MAX_WHOLE + 1), range),
        ("boot_ms", json!(MAX_WHOLE + 1), range),
        ("awake_ms", json!(90000124), "above boot_ms"),
    ] {
        let mut snapshot = fixture(MACOS);
        snapshot[field] = value;
        // Without `Snapshot::read`, which refuses another version.
        let snapshot: Snapshot = serde_json::from_value(snapshot).unwrap();
        assert_eq!(violations(&snapshot), [format!("{field}: {problem}")]);
    }

    let mut snapshot = Snapshot::read(MACOS.as_bytes()).unwrap();
    for (least, ms) in [(1, 0), (MAX_WHOLE, MAX_WHOLE)] {
        (snapshot.seq, snapshot.taken_at_unix_ms) = (least, least);
        (snapshot.boot_ms, snapshot.awake_ms) = (ms, ms);
        assert_eq!(violations(&snapshot), [""; 0]);
    }
    snapshot.boot_ms = MAX_WHOLE + 1;
    snapshot.awake_ms = MAX_WHOLE + 1;
    assert_eq!(
        violations(&snapshot),
        [format!("boot_ms: {range}"), format!("awake_ms: {range}")]
    );
}

#[test]
fn gpus_are_unique_and_match_their_count() {
    let mut snapshot = fixture(WINDOWS);
    let found = |snapshot: &Value| violations(&read(snapshot).unwrap());
    snapshot["gpus"][1]["key"] = snapshot["gpus"][0]["key"].clone();
    assert_eq!(found(&snapshot), ["gpus[1].key: used twice"]);

    snapshot = fixture(WINDOWS);
    snapshot["gpus"][1]["metrics"]["vram_used"]["unit"] = json!("count");
    let third = snapshot["gpus"][0].clone();
    snapshot["gpus"].as_array_mut().unwrap().push(third);
    snapshot["metrics"]["gpu_count"]["value"] = json!(3);
    assert_eq!(
        found(&snapshot),
        [
            "gpus[1].metrics.vram_used: wrong unit",
            "gpus[2].key: used twice"
        ]
    );

    snapshot = fixture(WINDOWS);
    snapshot["metrics"]["gpu_count"]["value"] = json!(1);
    assert_eq!(
        found(&snapshot),
        ["metrics.gpu_count: not the number of GPUs"]
    );
    snapshot["metrics"]["gpu_count"]["value"] = json!(2);
    snapshot["gpus"] = json!([]);
    assert_eq!(
        found(&snapshot),
        ["metrics.gpu_count: not the number of GPUs"]
    );
    snapshot["metrics"]["gpu_count"]["value"] = json!(0);
    assert_eq!(found(&snapshot), [""; 0]);
    snapshot["metrics"]["gpu_count"]["value"] = json!(MAX_WHOLE + 1);
    assert_eq!(
        found(&snapshot),
        [
            "metrics.gpu_count: value is out of range",
            "metrics.gpu_count: not the number of GPUs"
        ]
    );

    // Without a count there is nothing to compare.
    snapshot["gpus"] = fixture(WINDOWS)["gpus"].clone();
    snapshot["metrics"]["gpu_count"] = json!({"status": "unavailable", "unit": "count",
        "source": "windows_d3dkmt", "attempted_at_unix_ms": 1, "reason": "read_failed"});
    assert_eq!(found(&snapshot), [""; 0]);
}

/// Every place in the schema, with `visit` called on each value.
fn walk(value: &Value, visit: &mut impl FnMut(&Value)) {
    visit(value);
    match value {
        Value::Object(fields) => fields.values().for_each(|field| walk(field, visit)),
        Value::Array(items) => items.iter().for_each(|item| walk(item, visit)),
        _ => {}
    }
}

#[test]
fn the_schema_stands_alone() {
    let schema = schema();
    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    assert_eq!(schema["properties"]["version"]["const"], 2);
    let mut references = 0;
    walk(&schema, &mut |value| {
        if let Some(reference) = value.get("$ref").and_then(Value::as_str) {
            references += 1;
            let target = schema.pointer(reference.strip_prefix('#').unwrap());
            assert!(target.is_some_and(Value::is_object), "{reference}");
        }
    });
    assert!(references > 0);
    let text = schema.to_string();
    assert!(!text.contains("components/schemas"));
    assert!(!text.contains("unsupported"));
    // A closed object would make every later addition a break.
    assert!(!text.contains("additionalProperties"));
}

#[test]
fn the_schema_closes_only_the_closed_sets() {
    let defs = &schema()["$defs"];
    for (name, set) in [
        ("Source", &defs["Source"]),
        ("Reason", &defs["Reason"]),
        (
            "FormFactor",
            &defs["Fact_FormFactor"]["properties"]["value"],
        ),
    ] {
        assert_eq!(set["type"], "string", "{name}");
        assert!(set.get("enum").is_none(), "{name}");
    }
    for (set, values) in [
        (&defs["Platform"], json!(["macos", "windows", "linux"])),
        (
            &defs["Unit"],
            json!([
                "percent", "count", "bytes", "seconds", "watts", "celsius", "rpm", "level"
            ]),
        ),
    ] {
        assert_eq!(set["enum"], values);
    }
}

#[test]
fn the_schema_has_the_fields_of_each_status() {
    let defs = &schema()["$defs"];
    for name in ["Metric_f64", "Metric_u64"] {
        let statuses = defs[name]["oneOf"].as_array().unwrap();
        let read: Vec<_> = statuses
            .iter()
            .map(|status| {
                let mut required: Vec<_> = status["required"].as_array().unwrap().iter().collect();
                required.sort_by_key(|field| field.as_str());
                (
                    &status["properties"]["status"]["enum"][0],
                    json!(required),
                    status["properties"].get("window_start_unix_ms").is_some(),
                )
            })
            .collect();
        let reading = json!(["observed_at_unix_ms", "source", "status", "unit", "value"]);
        let missing = json!(["attempted_at_unix_ms", "reason", "source", "status", "unit"]);
        assert_eq!(
            read,
            [
                (&json!("measured"), reading.clone(), true),
                (&json!("estimated"), reading, true),
                (&json!("unavailable"), missing, false),
            ],
            "{name}"
        );
        assert!(!defs[name].to_string().contains("null"), "{name}");
    }
    // Unknown facts are written as null, absent metrics are left out.
    let facts = json!(["os_version", "model", "cpu_name", "form_factor"]);
    assert_eq!(defs["DeviceFacts"]["required"], facts);
    assert_eq!(defs["Gpu"]["required"], json!(["key", "name", "metrics"]));
    for name in ["Metrics", "GpuMetrics"] {
        assert!(defs[name].get("required").is_none(), "{name}");
        assert!(!defs[name].to_string().contains("null"), "{name}");
    }
}

#[test]
fn the_schema_and_the_table_name_the_same_metrics() {
    let defs = &schema()["$defs"];
    for (name, place) in [("Metrics", "/metrics"), ("GpuMetrics", "/gpus/0/metrics")] {
        let properties = defs[name]["properties"].as_object().unwrap();
        let exported: BTreeSet<_> = properties.keys().map(String::as_str).collect();
        let rows: Vec<_> = table()
            .into_iter()
            .filter(|row| row.place == place)
            .collect();
        for row in &rows {
            let number = if row.is_float() { "f64" } else { "u64" };
            let expected = format!("#/$defs/Metric_{number}");
            assert_eq!(properties[row.name]["$ref"], expected, "{}", row.name);
        }
        assert_eq!(
            rows.iter().map(|row| row.name).collect::<BTreeSet<_>>(),
            exported
        );
    }
}

#[test]
fn the_schema_says_what_each_value_covers() {
    let defs = &schema()["$defs"];
    // Doc comments wrap, so compare without line ends.
    let flat = |value: &Value| value.as_str().unwrap().replace('\n', " ");
    let sum = "Never add `cpu_power`, chip or processor power and whole-machine power: \
        each contains the one before.";
    assert!(flat(&defs["Metrics"]["description"]).contains(sum));
    for (def, name, phrases) in [
        (
            "Metrics",
            "cpu_power",
            &[
                "part of `chip_power`",
                "the same energy counters and the same window as `processor_power` and is part of it",
            ][..],
        ),
        (
            "Metrics",
            "memory_total",
            &["all installed RAM", "the RAM that the system can use"],
        ),
        (
            "Metrics",
            "memory_used",
            &[
                "On a Mac this is an estimate",
                "On Windows it is measured",
                "Activity Monitor",
            ],
        ),
        ("Metrics", "uptime", &["Includes time asleep"]),
        (
            "Metrics",
            "memory_pressure",
            &["0 is normal, 1 is warning and 2 is critical"],
        ),
        (
            "Metrics",
            "thermal_state",
            &["0 is nominal, 1 is fair, 2 is serious and 3 is critical"],
        ),
        (
            "Metrics",
            "ane_power",
            &[
                "Estimated Neural Engine power",
                "Zero means that its counter did not move while the others did",
                "part of `chip_power`",
            ],
        ),
        (
            "Metrics",
            "chip_power",
            &[
                "with its memory",
                "leaves out the rest of the Mac",
                "Do not add `cpu_power`, `ane_power` or the `core_power` of the GPU",
                "Do not compare with `processor_power`",
            ],
        ),
        (
            "Metrics",
            "processor_power",
            &[
                "Do not add `cpu_power`",
                "excludes memory and graphics cards",
                "cannot establish wall power",
            ],
        ),
        (
            "Metrics",
            "system_power",
            &[
                "whole Mac",
                "On battery this is the drain. Charging the battery is left out.",
                "loss in its power supply",
            ],
        ),
        (
            "Metrics",
            "die_temperature",
            &["CPU and GPU die sensors", "without the fixed margin"],
        ),
        (
            "Metrics",
            "system_fan_speed",
            &["nonempty set", "physical blade motion", "GPU fan speed"],
        ),
        ("Metrics", "page_file_used", &["not the committed memory"]),
        (
            "Metrics",
            "gpu_wired_limit",
            &["`system_default`", "not dedicated GPU memory"],
        ),
        (
            "GpuMetrics",
            "active_residency",
            &["non-OFF", "compute saturation", "workload placement"],
        ),
        (
            "GpuMetrics",
            "busiest_engine_usage",
            &[
                "A single window can read low",
                "`active_residency`",
                "compute saturation",
                "workload placement",
            ],
        ),
        (
            "GpuMetrics",
            "core_power",
            &["Apple Energy Model", "cannot establish chip or wall power"],
        ),
        ("GpuMetrics", "vram_total", &["Excludes shared memory"]),
        (
            "GpuMetrics",
            "board_power",
            &[
                "NVIDIA driver",
                "no such reading for GPUs of other vendors",
                "Do not compare with the `core_power`",
            ],
        ),
        ("GpuMetrics", "fan_speed", &["excludes system fans"]),
    ] {
        let description = flat(&defs[def]["properties"][name]["description"]);
        for phrase in phrases {
            assert!(description.contains(phrase), "{name}: {phrase}");
        }
    }
}
