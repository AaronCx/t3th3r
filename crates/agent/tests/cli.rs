use serde_json::Value;
use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_t3th3r"))
        .args(args)
        .output()
        .unwrap_or_else(|_| panic!("could not run agent"))
}

fn json_output(args: &[&str]) -> Value {
    json_lines(args, 1).pop().unwrap()
}

fn json_lines(args: &[&str], expected_count: usize) -> Vec<Value> {
    let output = run(args);
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let lines = output
        .stdout
        .strip_suffix(b"\n")
        .expect("JSON output must end with a newline")
        .split(|&byte| byte == b'\n');
    assert_eq!(lines.clone().count(), expected_count);
    lines
        .enumerate()
        .map(|(index, line)| {
            serde_json::from_slice(line)
                .unwrap_or_else(|_| panic!("invalid JSON on output line {}", index + 1))
        })
        .collect()
}

fn assert_snapshot(snapshot: &Value, schema: &Value) {
    let metrics = snapshot["metrics"].as_object().unwrap();
    let platform_schema = schema["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .find(|branch| branch["properties"]["platform"]["const"] == snapshot["platform"])
        .unwrap();
    let schema_metrics = platform_schema["properties"]["metrics"]["properties"]
        .as_object()
        .unwrap();
    assert_eq!(snapshot.as_object().unwrap().len(), 4);
    assert!(snapshot["version"] == 1);
    assert!(snapshot["platform"] == std::env::consts::OS);
    assert!(snapshot["agent_version"] == env!("CARGO_PKG_VERSION"));
    assert_eq!(metrics.len(), schema_metrics.len());

    for (name, metric_schema) in schema_metrics {
        let metric = &metrics[name];
        let status = metric["status"].as_str().unwrap();
        let branch = metric_schema["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .find(|branch| branch["properties"]["status"]["const"] == status)
            .unwrap_or_else(|| panic!("unexpected status in {name}"));
        match status {
            "measured" | "estimated" => {
                assert!(metric["value"].is_number());
                let end = metric["observed_at_unix_ms"].as_u64().unwrap();
                assert!(end > 0);
                if matches!(name.as_str(), "cpu_usage" | "gpu_usage") {
                    let start = metric["window_start_unix_ms"].as_u64().unwrap();
                    assert!(start > 0 && end > start);
                    assert!(status == "measured");
                }
            }
            "unavailable" => {
                assert!(metric["attempted_at_unix_ms"].as_u64().unwrap() > 0);
            }
            "unsupported" => {
                assert!(metric["source"].is_null());
            }
            _ => panic!("unrecognized status in {name}"),
        }
        let required = branch["required"].as_array().unwrap();
        let has_reason = metric.get("reason").is_some();
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        assert!(!has_reason);
        if has_reason {
            assert!(name == "gpu_wired_limit" && status == "unavailable");
            assert!(metric["reason"] == "system_default");
            assert!(metric["reason"] == branch["properties"]["reason"]["const"]);
        }
        assert_eq!(
            metric.as_object().unwrap().len(),
            required.len() + usize::from(has_reason)
        );
        assert!(
            required
                .iter()
                .all(|key| metric.get(key.as_str().unwrap()).is_some())
        );
        assert!(metric["unit"] == branch["properties"]["unit"]["const"]);
        if status != "unsupported" {
            assert!(metric["source"] == branch["properties"]["source"]["const"]);
        }
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        for name in ["cpu_logical_cores", "memory_total", "uptime"] {
            assert!(metrics[name]["status"] == "measured", "{name}");
        }
        assert!(matches!(
            metrics["cpu_usage"]["status"].as_str().unwrap(),
            "measured" | "unavailable"
        ));
        if let Some(usage) = metrics["cpu_usage"]["value"].as_f64() {
            assert!((0.0..=100.0).contains(&usage));
        }
    }
    #[cfg(target_os = "macos")]
    {
        for (name, source, available) in [
            ("cpu_usage", "mach_cpu", "measured"),
            ("memory_used", "mach_vm", "estimated"),
            ("memory_pressure", "macos_sysctl", "measured"),
            ("swap_used", "macos_sysctl", "measured"),
            ("thermal_state", "macos_process_info", "measured"),
            ("uptime", "macos_process_info", "measured"),
        ] {
            assert!(metrics[name]["source"] == source, "{name}");
            let status = metrics[name]["status"].as_str().unwrap();
            assert!(status == available || status == "unavailable", "{name}");
        }
        if let Some(value) = metrics["memory_pressure"].get("value") {
            assert!(value.as_u64().is_some_and(|level| level <= 2));
        }
    }
    #[cfg(not(target_os = "macos"))]
    assert!(metrics["memory_pressure"]["status"] == "unsupported");
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        let fan = &metrics["fan_speed"];
        assert!(fan["source"] == "macos_smc" && fan["unit"] == "rpm");
        assert!(fan.get("window_start_unix_ms").is_none());
        if fan["status"] == "measured" {
            assert!(fan["value"].as_u64().unwrap() <= u64::from(u16::MAX));
        } else {
            assert!(fan["status"] == "unavailable");
        }
        let heat = &metrics["temperature"];
        assert!(heat["source"] == "macos_smc" && heat["unit"] == "celsius");
        assert!(heat.get("window_start_unix_ms").is_none());
        assert!(heat["status"] == "measured" || heat["status"] == "unavailable");
        let system = &metrics["system_power"];
        assert!(system["source"] == "macos_smc" && system["unit"] == "watts");
        assert!(system.get("window_start_unix_ms").is_none());
        if system["status"] == "measured" {
            assert!(system["value"].as_f64().is_some_and(|x| x > 0.0));
        } else {
            assert!(system["status"] == "unavailable");
        }
        for name in ["gpu_power", "cpu_power", "ane_power", "package_power"] {
            let power = &metrics[name];
            assert!(power["source"] == "macos_ioreport" && power["unit"] == "watts");
            if power["status"] == "estimated" {
                assert!(
                    power["value"]
                        .as_f64()
                        .is_some_and(|x| x.is_finite() && x >= 0.0)
                );
                let start = power["window_start_unix_ms"].as_u64().unwrap();
                assert!(start > 0 && start < power["observed_at_unix_ms"].as_u64().unwrap());
            } else {
                assert!(power["status"] == "unavailable", "{name}");
            }
        }
        // These three come from one read, so they succeed or fail together.
        for name in ["ane_power", "package_power"] {
            assert!(metrics[name]["status"] == metrics["cpu_power"]["status"]);
        }
        let gpu = &metrics["gpu_usage"];
        assert!(gpu["source"] == "macos_ioreport" && gpu["unit"] == "percent");
        if gpu["status"] == "measured" {
            assert!(
                gpu["value"]
                    .as_f64()
                    .is_some_and(|x| (0.0..=100.0).contains(&x))
            );
        } else {
            assert!(gpu["status"] == "unavailable");
        }
        let wired = &metrics["gpu_wired_limit"];
        assert!(wired["source"] == "macos_sysctl" && wired["unit"] == "bytes");
        if wired["status"] == "measured" {
            let bytes = wired["value"].as_u64().unwrap();
            assert!(bytes > 0 && bytes.is_multiple_of(1 << 20) && (bytes >> 20) <= i32::MAX as u64);
        } else {
            assert!(wired["status"] == "unavailable");
        }
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    assert!(metrics["gpu_wired_limit"]["status"] == "unsupported");
    #[cfg(not(any(
        target_os = "windows",
        all(target_os = "macos", target_arch = "aarch64")
    )))]
    assert!(metrics["gpu_power"]["status"] == "unsupported");
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    for name in ["ane_power", "system_power"] {
        assert!(metrics[name]["status"] == "unsupported", "{name}");
    }
    #[cfg(not(any(
        target_os = "windows",
        all(target_os = "macos", target_arch = "aarch64")
    )))]
    assert!(metrics["gpu_usage"]["status"] == "unsupported");
    #[cfg(target_os = "windows")]
    for (name, source) in [
        ("cpu_usage", "windows_pdh"),
        ("gpu_usage", "windows_pdh"),
        ("gpu_memory_used", "windows_pdh"),
        ("gpu_memory_total", "windows_d3dkmt"),
        ("temperature", "windows_d3dkmt"),
        ("fan_speed", "windows_d3dkmt"),
        ("gpu_power", "windows_nvml"),
        ("memory_used", "windows_memory"),
        ("swap_used", "windows_page_file"),
    ] {
        assert!(metrics[name]["source"] == source, "{name}");
        assert!(matches!(
            metrics[name]["status"].as_str().unwrap(),
            "measured" | "unavailable"
        ));
    }
    #[cfg(target_os = "windows")]
    for name in ["cpu_power", "package_power"] {
        let power = &metrics[name];
        assert!(power["source"] == "windows_pdh" && power["unit"] == "watts");
        if power["status"] == "estimated" {
            assert!(
                power["value"]
                    .as_f64()
                    .is_some_and(|x| x.is_finite() && x > 0.0)
            );
            let start = power["window_start_unix_ms"].as_u64().unwrap();
            assert!(start > 0 && start < power["observed_at_unix_ms"].as_u64().unwrap());
        } else {
            assert!(power["status"] == "unavailable", "{name}");
        }
    }
    #[cfg(not(any(
        target_os = "windows",
        all(target_os = "macos", target_arch = "aarch64")
    )))]
    for name in ["cpu_power", "package_power"] {
        assert!(metrics[name]["status"] == "unsupported", "{name}");
    }
    if let Some(value) = metrics["temperature"].get("value") {
        let degrees = value.as_f64().unwrap();
        assert!((0.1..=200.0).contains(&degrees));
        assert!((degrees * 10.0).fract() == 0.0);
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(value) = metrics["gpu_power"].get("value") {
            assert!(value.as_f64().is_some_and(|x| x.is_finite() && x >= 0.0));
        }
        if let Some(value) = metrics["fan_speed"].get("value") {
            assert!(value.as_u64().unwrap() <= u64::from(u16::MAX));
        }
    }
    #[cfg(not(any(
        target_os = "windows",
        all(target_os = "macos", target_arch = "aarch64")
    )))]
    assert!(metrics["temperature"]["status"] == "unsupported");
    #[cfg(not(any(
        target_os = "windows",
        all(target_os = "macos", target_arch = "aarch64")
    )))]
    assert!(metrics["fan_speed"]["status"] == "unsupported");
    #[cfg(target_os = "windows")]
    if let (Some(used), Some(total)) = (
        metrics["gpu_memory_used"]["value"].as_u64(),
        metrics["gpu_memory_total"]["value"].as_u64(),
    ) {
        assert!(used <= total, "inconsistent dedicated GPU memory");
    }
    #[cfg(not(target_os = "windows"))]
    assert!(metrics["gpu_memory_total"]["status"] == "unsupported");
    #[cfg(target_os = "linux")]
    assert!(
        metrics
            .values()
            .all(|metric| metric["status"] == "unsupported")
    );
}

#[test]
fn once_outputs_one_snapshot_in_either_order() {
    let schema = json_output(&["schema"]);
    for args in [["agent", "--once", "--json"], ["agent", "--json", "--once"]] {
        assert_snapshot(&json_output(&args), &schema);
    }
}

fn pdh_time_in_bounds(name: &str, metric: &Value, before: u64, after: u64) -> bool {
    let Some(end) = metric["observed_at_unix_ms"].as_u64() else {
        return false;
    };
    if !(before..=after).contains(&end) {
        return false;
    }
    if name == "gpu_memory_used" {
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
        for name in ["cpu_usage", "gpu_usage"] {
            assert_eq!(
                pdh_time_in_bounds(name, &rate, before, after),
                from == 0 && to == 0
            );
        }
        assert_eq!(
            pdh_time_in_bounds("gpu_memory_used", &point, before, after),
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
    use std::time::{SystemTime, UNIX_EPOCH};

    let unix_ms = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
            .expect("system clock must return Unix milliseconds")
    };
    let before = unix_ms();
    let output = run(&["agent", "--once", "--json"]);
    let after = unix_ms();
    assert!(before > 0 && before <= after, "invalid process time bounds");
    assert!(output.status.success(), "agent failed");
    assert!(output.stderr.is_empty(), "agent emitted standard error");
    let snapshot: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("agent must emit one JSON snapshot"));
    let metrics = &snapshot["metrics"];
    assert!(
        metrics["cpu_usage"]["status"] == "measured",
        "cpu_usage must be measured"
    );

    for name in ["cpu_usage", "gpu_usage", "gpu_memory_used"] {
        let metric = &metrics[name];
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
fn count_outputs_two_complete_snapshots_with_independent_rate_windows() {
    let schema = json_output(&["schema"]);
    let snapshots = json_lines(&["agent", "--count", "2", "--json"], 2);
    for snapshot in &snapshots {
        assert_snapshot(snapshot, &schema);
    }

    for (name, status) in [
        ("cpu_usage", "measured"),
        ("gpu_usage", "measured"),
        ("gpu_power", "estimated"),
    ] {
        let first = &snapshots[0]["metrics"][name];
        let second = &snapshots[1]["metrics"][name];
        if first["status"] == status && second["status"] == status {
            let first_end = first["observed_at_unix_ms"].as_u64().unwrap();
            let second_start = second["window_start_unix_ms"].as_u64().unwrap();
            assert!(first_end <= second_start, "overlapping {name} windows");
        }
    }
}

#[test]
fn count_accepts_json_before_the_count_flag() {
    let schema = json_output(&["schema"]);
    let snapshot = json_output(&["agent", "--json", "--count", "1"]);
    assert_snapshot(&snapshot, &schema);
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
