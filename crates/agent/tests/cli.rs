use serde_json::{Value, json};
use std::process::{Command, Output};
use t3th3r_proto::v2::{Snapshot, schema, unix_ms, violations};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_t3th3r"))
        .args(args)
        .output()
        .unwrap_or_else(|_| panic!("could not run agent"))
}

fn lines(args: &[&str], expected_count: usize) -> Vec<Vec<u8>> {
    let output = run(args);
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let lines = output
        .stdout
        .strip_suffix(b"\n")
        .expect("JSON output must end with a newline")
        .split(|&byte| byte == b'\n');
    assert_eq!(lines.clone().count(), expected_count);
    lines.map(<[u8]>::to_vec).collect()
}

/// Runs the agent and checks every snapshot that it prints. The messages name places, never
/// readings.
fn snapshots(args: &[&str], expected_count: usize) -> Vec<Snapshot> {
    let before = unix_ms();
    let lines = lines(args, expected_count);
    let after = unix_ms();
    let snapshots: Vec<Snapshot> = lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let snapshot = Snapshot::read(line)
                .unwrap_or_else(|error| panic!("output line {}: {error}", index + 1));
            // The reader ignores fields that it does not know. Writing again shows them.
            let printed: Value = serde_json::from_slice(line).unwrap();
            assert!(json!(snapshot) == printed, "unknown field");
            assert_snapshot(&snapshot);
            assert!((before..=after).contains(&snapshot.taken_at_unix_ms));
            snapshot
        })
        .collect();
    for (seq, snapshot) in (1..).zip(&snapshots) {
        assert_eq!(snapshot.seq, seq);
        assert!(snapshot.run_id == snapshots[0].run_id, "one ID for a run");
        assert!(snapshot.device == snapshots[0].device, "device facts");
    }
    for pair in snapshots.windows(2) {
        assert!(pair[1].boot_ms > pair[0].boot_ms, "boot_ms");
        assert!(pair[1].awake_ms > pair[0].awake_ms, "awake_ms");
        assert!(pair[1].taken_at_unix_ms > pair[0].taken_at_unix_ms);
    }
    snapshots
}

/// The readings that every machine of this kind lists, with a value or with a reason, and those
/// that depend on the model. First for the machine, then for each GPU.
type Listed = [(&'static [&'static str], &'static [&'static str]); 2];

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const LISTED: Listed = [
    (
        &[
            "cpu_usage",
            "cpu_logical_cores",
            "cpu_physical_cores",
            "memory_total",
            "memory_used",
            "uptime",
            "gpu_count",
            "memory_pressure",
            "swap_used",
            "gpu_wired_limit",
            "thermal_state",
            "system_power",
        ],
        &[
            "cpu_power",
            "ane_power",
            "chip_power",
            "die_temperature",
            "system_fan_speed",
        ],
    ),
    (&["cores", "active_residency", "core_power"], &[]),
];
#[cfg(all(target_os = "macos", not(target_arch = "aarch64")))]
const LISTED: Listed = [
    (
        &[
            "cpu_usage",
            "cpu_logical_cores",
            "cpu_physical_cores",
            "memory_total",
            "memory_used",
            "uptime",
            "memory_pressure",
            "swap_used",
            "thermal_state",
        ],
        &[],
    ),
    (&[], &[]),
];
#[cfg(target_os = "windows")]
const LISTED: Listed = [
    (
        &[
            "cpu_usage",
            "cpu_logical_cores",
            "cpu_physical_cores",
            "cpu_power",
            "memory_total",
            "memory_used",
            "uptime",
            "gpu_count",
            "processor_power",
            "page_file_used",
        ],
        &[],
    ),
    (
        &[
            "busiest_engine_usage",
            "vram_used",
            "vram_total",
            "temperature",
            "fan_speed",
        ],
        &["board_power"],
    ),
];
#[cfg(target_os = "linux")]
const LISTED: Listed = [(&[], &[]), (&[], &[])];

fn assert_listed(metrics: &Value, (every, some): (&[&str], &[&str])) {
    let metrics = metrics.as_object().unwrap();
    for name in every {
        assert!(metrics.contains_key(*name), "{name} is missing");
    }
    for name in metrics.keys().map(String::as_str) {
        assert!(every.contains(&name) || some.contains(&name), "{name}");
    }
}

/// What the rules of the format leave open.
fn assert_snapshot(snapshot: &Snapshot) {
    assert_eq!(violations(snapshot), [""; 0]);
    assert!(json!(snapshot.platform) == std::env::consts::OS);
    assert!(snapshot.agent_version == env!("CARGO_PKG_VERSION"));
    let id = &snapshot.run_id;
    assert!(id.len() == 32 && id.bytes().all(|digit| b"0123456789abcdef".contains(&digit)));
    assert!(snapshot.awake_ms > 0);

    let json = json!(snapshot);
    let gpus = json["gpus"].as_array().unwrap();
    assert_listed(&json["metrics"], LISTED[0]);
    for gpu in gpus {
        assert_listed(&gpu["metrics"], LISTED[1]);
    }
    let all = gpus.iter().map(|gpu| &gpu["metrics"]);
    for (name, metric) in all
        .chain([&json["metrics"]])
        .flat_map(|metrics| metrics.as_object().unwrap())
    {
        let at = [
            &metric["observed_at_unix_ms"],
            &metric["attempted_at_unix_ms"],
        ];
        let at = at.into_iter().find_map(Value::as_u64).unwrap();
        assert!(at <= snapshot.taken_at_unix_ms, "{name} is newer");
        if name.ends_with("temperature")
            && let Some(degrees) = metric["value"].as_f64()
        {
            assert!((degrees * 10.0).fract() == 0.0, "{name} in tenths");
        }
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    for name in ["cpu_logical_cores", "memory_total", "uptime"] {
        assert!(json["metrics"][name]["status"] == "measured", "{name}");
    }
    // These three come from one read, so they succeed or fail together.
    #[cfg(target_os = "macos")]
    for name in ["ane_power", "chip_power"] {
        assert!(json["metrics"][name]["status"] == json["metrics"]["cpu_power"]["status"]);
    }
    #[cfg(target_os = "windows")]
    {
        // A running processor always uses energy.
        for name in ["cpu_power", "processor_power"] {
            let watts = json["metrics"][name]["value"].as_f64();
            assert!(watts.is_none_or(|watts| watts > 0.0), "{name}");
        }
        for gpu in gpus {
            let bytes = |name: &str| gpu["metrics"][name]["value"].as_u64();
            if let (Some(used), Some(total)) = (bytes("vram_used"), bytes("vram_total")) {
                assert!(used <= total, "inconsistent dedicated GPU memory");
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        assert!(gpus.is_empty());
        assert!(snapshot.device == Default::default());
    }
}

#[test]
fn once_outputs_one_snapshot_in_either_order() {
    let runs = [["agent", "--once", "--json"], ["agent", "--json", "--once"]]
        .map(|args| snapshots(&args, 1).remove(0));
    assert!(runs[0].run_id != runs[1].run_id, "a new ID for every run");
}

#[test]
fn schema_prints_the_schema_of_this_format() {
    let printed: Value = serde_json::from_slice(&lines(&["schema"], 1)[0]).unwrap();
    assert!(printed == schema());
}

fn pdh_time_in_bounds(name: &str, metric: &Value, before: u64, after: u64) -> bool {
    let Some(end) = metric["observed_at_unix_ms"].as_u64() else {
        return false;
    };
    if !(before..=after).contains(&end) {
        return false;
    }
    if name == "vram_used" {
        return metric.get("window_start_unix_ms").is_none();
    }
    // Match the rate window accepted by the M1 accuracy checker.
    metric["window_start_unix_ms"]
        .as_u64()
        .is_some_and(|start| {
            before <= start && start < end && (750..=1_500).contains(&(end - start))
        })
}

#[test]
fn pdh_bounds_reject_shifted_times() {
    // Exercise the live test's check even on a UTC host. A plausible
    // duration alone cannot detect a constant shift of both endpoints.
    let before = 1_700_000_000_000_u64;
    let after = before + 1_200;
    let start = before + 40;
    let end = start + 1_000;
    let shifted = |ms: u64, minutes: i64| ms.checked_add_signed(minutes * 60_000).unwrap();
    for (from, to) in [(0, 0), (-300, -300), (345, 345), (-300, -240), (-240, -300)] {
        let rate = serde_json::json!({
            "window_start_unix_ms": shifted(start, from),
            "observed_at_unix_ms": shifted(end, to),
        });
        let point = serde_json::json!({"observed_at_unix_ms": shifted(end + 20, to)});
        for name in ["cpu_usage", "busiest_engine_usage"] {
            assert_eq!(
                pdh_time_in_bounds(name, &rate, before, after),
                from == 0 && to == 0
            );
        }
        assert_eq!(
            pdh_time_in_bounds("vram_used", &point, before, after),
            to == 0
        );
    }
    // Each endpoint must be inside the process, even for a valid duration.
    for (first, last) in [(before - 1, end), (start, after + 1)] {
        let outside = serde_json::json!({
            "window_start_unix_ms": first,
            "observed_at_unix_ms": last,
        });
        assert!(!pdh_time_in_bounds("cpu_usage", &outside, before, after));
    }
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "requires a Windows runner with a working CPU PDH counter"]
fn windows_pdh_timestamps_match_process_bounds() {
    let before = unix_ms();
    let line = lines(&["agent", "--once", "--json"], 1).remove(0);
    let after = unix_ms();
    assert!(before > 0 && before <= after, "invalid process time bounds");
    let snapshot: Value = serde_json::from_slice(&line)
        .unwrap_or_else(|_| panic!("agent must emit one JSON snapshot"));
    let usage = &snapshot["metrics"]["cpu_usage"];
    assert!(usage["status"] == "measured", "cpu_usage must be measured");

    let mut readings = vec![("cpu_usage", usage)];
    for gpu in snapshot["gpus"].as_array().unwrap() {
        for name in ["busiest_engine_usage", "vram_used"] {
            readings.push((name, &gpu["metrics"][name]));
        }
    }
    for (name, metric) in readings {
        assert!(
            metric["source"] == "windows_pdh",
            "unexpected {name} source"
        );
        if metric["status"] == "unavailable" {
            assert!(
                metric["attempted_at_unix_ms"]
                    .as_u64()
                    .is_some_and(|at| (before..=after).contains(&at)),
                "invalid {name} attempt time"
            );
            continue;
        }
        assert!(metric["status"] == "measured", "unexpected {name} status");
        assert!(
            pdh_time_in_bounds(name, metric, before, after),
            "invalid {name} collection time or duration"
        );
    }
}

#[test]
fn count_outputs_three_snapshots_whose_windows_touch() {
    let every_sample_has_a_rate = || {
        let snapshots = snapshots(&["agent", "--count", "3", "--json"], 3);
        let snapshots: Vec<_> = snapshots.iter().map(|snapshot| json!(snapshot)).collect();
        for place in [
            "/metrics/cpu_usage",
            "/metrics/cpu_power",
            "/gpus/0/metrics/active_residency",
            "/gpus/0/metrics/core_power",
            "/gpus/0/metrics/busiest_engine_usage",
        ] {
            let time = |snapshot: &Value, field| {
                let metric = snapshot.pointer(place)?;
                metric[field].as_u64()
            };
            for pair in snapshots.windows(2) {
                if let (Some(end), Some(start)) = (
                    time(&pair[0], "observed_at_unix_ms"),
                    time(&pair[1], "window_start_unix_ms"),
                ) {
                    assert!(start == end, "{place} windows do not touch");
                }
            }
        }
        snapshots
            .iter()
            .all(|snapshot| snapshot["metrics"]["cpu_usage"]["status"] == "measured")
    };
    // One late read on a busy machine costs a rate, so it gets a second try.
    let complete = every_sample_has_a_rate() || every_sample_has_a_rate();
    assert!(
        complete || cfg!(target_os = "linux"),
        "cpu_usage is missing"
    );
}

#[test]
fn count_accepts_json_before_the_count_flag() {
    snapshots(&["agent", "--json", "--count", "1"], 1);
}

#[test]
fn rejected_arguments_emit_only_usage() {
    let help = run(&["--help"]);
    assert!(help.status.success());
    assert!(help.stderr.is_empty());
    assert!(help.stdout.starts_with(b"Usage: t3th3r agent"));
    let usage = std::str::from_utf8(&help.stdout).unwrap();
    assert!(!usage.contains("synthetic-sensitive-input"));

    let invalid: &[&[&str]] = &[
        &["agent", "--count", "0", "--json"],
        &["agent", "--json", "--count"],
        &["agent", "--count", "1.5", "--json"],
        &["agent", "--count", "synthetic-sensitive-input", "--json"],
        &["agent", "--synthetic-sensitive-input", "--json"],
        &["agent", "--count", "1", "--count", "1", "--json"],
        &["agent", "--count", "1", "--json", "--json"],
        &["agent", "--count", "1", "--once", "--json"],
        &["agent", "--once", "--count", "1", "--json"],
        &["agent", "--count", "1", "--json", "--on-mark"],
        &["agent", "--on-mark", "--json"],
        &["agent", "--once", "--json", "--on-mark", "--on-mark"],
        #[cfg(not(windows))]
        &["agent", "--once", "--json", "--on-mark"],
    ];
    for (index, args) in invalid.iter().enumerate() {
        let output = run(args);
        assert_eq!(output.status.code(), Some(2), "argument case {index}");
        assert!(output.stdout.is_empty(), "argument case {index}");
        assert!(output.stderr == help.stdout, "argument case {index}");
    }
}

#[test]
fn hub_starts_no_services() {
    let output = run(&["hub"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr).trim(),
        "Hub mode is planned for M2."
    );
}
