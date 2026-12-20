use serde_json::Value;
use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_t3th3r"))
        .args(args)
        .output()
        .unwrap()
}

fn json_output(args: &[&str]) -> Value {
    let output = run(args);
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert_eq!(
        output.stdout.iter().filter(|&&byte| byte == b'\n').count(),
        1
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn once_outputs_one_snapshot_with_closed_fields_and_honest_status() {
    let snapshot = json_output(&["agent", "--once", "--json"]);
    let metrics = snapshot["metrics"].as_object().unwrap();
    let schema = json_output(&["schema"]);
    let platform_schema = schema["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .find(|branch| branch["properties"]["platform"]["const"] == snapshot["platform"])
        .unwrap();
    let schema_metrics = &platform_schema["properties"]["metrics"]["properties"];
    assert_eq!(snapshot.as_object().unwrap().len(), 4);
    assert_eq!(snapshot["version"], 1);
    assert_eq!(snapshot["platform"], std::env::consts::OS);
    assert_eq!(snapshot["agent_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(metrics.len(), schema_metrics.as_object().unwrap().len());

    for (name, metric) in metrics {
        let status = metric["status"].as_str().unwrap();
        let branch = schema_metrics[name]["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .find(|branch| branch["properties"]["status"]["const"] == status)
            .unwrap_or_else(|| panic!("unexpected status {status} in {name}"));
        match status {
            "measured" | "estimated" => {
                assert!(metric["value"].is_number());
                let end = metric["observed_at_unix_ms"].as_u64().unwrap();
                assert!(end > 0);
                if matches!(name.as_str(), "cpu_usage" | "gpu_usage") {
                    let start = metric["window_start_unix_ms"].as_u64().unwrap();
                    assert!(start > 0 && end > start);
                    assert_eq!(metric["status"], "measured");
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
        assert_eq!(metric.as_object().unwrap().len(), required.len());
        assert!(
            required
                .iter()
                .all(|key| metric.get(key.as_str().unwrap()).is_some())
        );
        assert_eq!(metric["unit"], branch["properties"]["unit"]["const"]);
        if status != "unsupported" {
            assert_eq!(metric["source"], branch["properties"]["source"]["const"]);
        }
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        for name in ["cpu_logical_cores", "memory_total", "uptime"] {
            assert_eq!(metrics[name]["status"], "measured", "{name}");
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
            ("swap_used", "macos_sysctl", "measured"),
            ("thermal_state", "macos_process_info", "measured"),
            ("uptime", "macos_process_info", "measured"),
        ] {
            assert_eq!(metrics[name]["source"], source, "{name}");
            let status = metrics[name]["status"].as_str().unwrap();
            assert!(status == available || status == "unavailable", "{name}");
        }
    }
    #[cfg(target_os = "windows")]
    for (name, source) in [
        ("cpu_usage", "windows_pdh"),
        ("gpu_usage", "windows_pdh"),
        ("gpu_memory_used", "windows_pdh"),
        ("memory_used", "windows_memory"),
    ] {
        assert_eq!(metrics[name]["source"], source, "{name}");
        assert!(matches!(
            metrics[name]["status"].as_str().unwrap(),
            "measured" | "unavailable"
        ));
    }
    #[cfg(target_os = "linux")]
    assert!(
        metrics
            .values()
            .all(|metric| metric["status"] == "unsupported")
    );
}

#[test]
fn rejected_arguments_are_never_echoed() {
    let output = run(&["agent", "--synthetic-sensitive-input", "--json"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(
        !String::from_utf8(output.stderr)
            .unwrap()
            .contains("synthetic-sensitive-input")
    );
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
