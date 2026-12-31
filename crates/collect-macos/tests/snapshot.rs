//! A real sample of this Mac against the rules of format 2. The messages name places, never readings.
#![cfg(target_os = "macos")]

use std::thread::sleep;
use std::time::Duration;
use t3th3r_collect_macos::MacosCollector;
use t3th3r_proto::v2::{
    Collector, Fact, FormFactor, Metric, Platform, Reason, Snapshot, Source, VERSION, unix_ms,
    violations,
};

fn sample(collector: &mut MacosCollector, seq: u64) -> Snapshot {
    let collected = collector.collect();
    let clocks = collector.clocks().expect("both clocks answer");
    Snapshot {
        version: VERSION,
        agent_version: "test".into(),
        platform: MacosCollector::PLATFORM,
        run_id: "test".into(),
        seq,
        taken_at_unix_ms: unix_ms(),
        boot_ms: clocks.boot_ms,
        awake_ms: clocks.awake_ms,
        device: collected.device,
        metrics: collected.metrics,
        gpus: collected.gpus,
        programs: None,
        servers: None,
    }
}

fn has_value<T>(metric: &Option<Metric<T>>) -> bool {
    matches!(
        metric,
        Some(Metric::Measured { .. } | Metric::Estimated { .. })
    )
}

#[test]
fn real_samples_keep_the_rules_of_format_2() {
    let mut collector = MacosCollector::default();
    collector.open();
    let samples = [1, 2, 3].map(|seq| {
        if seq > 1 {
            sleep(Duration::from_secs(1));
        }
        sample(&mut collector, seq)
    });
    for snapshot in &samples {
        assert_eq!(violations(snapshot), [""; 0]);
        assert!(snapshot.platform == Platform::Macos);

        // Every Mac has these, also a virtual one.
        let metrics = &snapshot.metrics;
        for (name, metric) in [
            ("cpu_logical_cores", &metrics.cpu_logical_cores),
            ("cpu_physical_cores", &metrics.cpu_physical_cores),
            ("memory_total", &metrics.memory_total),
            ("memory_used", &metrics.memory_used),
            ("swap_used", &metrics.swap_used),
            ("uptime", &metrics.uptime),
        ] {
            assert!(has_value(metric), "{name}");
        }

        // An Intel Mac reports neither a GPU nor a count.
        let apple = cfg!(target_arch = "aarch64");
        assert_eq!(metrics.gpu_count.is_some(), apple);
        let keys: Vec<_> = snapshot.gpus.iter().map(|gpu| gpu.key.as_str()).collect();
        assert_eq!(keys, if apple { &["apple"][..] } else { &[] });
    }

    let [first, second, third] = &samples;
    // The first sample only begins the windows.
    assert!(matches!(
        first.metrics.cpu_usage,
        Some(Metric::Unavailable { ref reason, .. }) if *reason == Reason::NO_WINDOW
    ));
    let window = |snapshot: &Snapshot| match snapshot.metrics.cpu_usage {
        Some(Metric::Measured {
            window_start_unix_ms: Some(start),
            observed_at_unix_ms: end,
            ..
        }) => (start, end),
        _ => panic!("cpu_usage"),
    };
    assert_eq!(window(second).1, window(third).0);
    for (earlier, later) in [(first, second), (second, third)] {
        assert!(earlier.device == later.device);
        assert!(earlier.awake_ms < later.awake_ms && earlier.boot_ms < later.boot_ms);
    }
}

/// The tool that comes with macOS reads the same registry. A virtual Mac lists no core count.
#[test]
#[cfg(target_arch = "aarch64")]
fn gpu_cores_are_those_of_the_registry() {
    let listed = std::process::Command::new("/usr/sbin/ioreg")
        .args(["-r", "-d", "1", "-c", "IOAccelerator"])
        .output()
        .unwrap();
    let listed = String::from_utf8_lossy(&listed.stdout);
    let cores: Option<u64> = listed
        .split_once("\"gpu-core-count\" = ")
        .map(|(_, rest)| rest.lines().next().unwrap().trim().parse().unwrap())
        .filter(|&cores| cores > 0);
    let gpu = MacosCollector::default().collect().gpus.remove(0);
    let read = match gpu.metrics.cores {
        Some(Metric::Measured { value, .. }) => Some(value),
        _ => None,
    };
    assert!(read == cores, "cores");
}

#[test]
fn device_facts_come_from_their_own_sources() {
    let device = MacosCollector::default().collect().device;
    for (name, fact) in [
        ("os_version", &device.os_version),
        ("model", &device.model),
        ("cpu_name", &device.cpu_name),
    ] {
        let Some(Fact { value, source }) = fact else {
            panic!("{name} is unknown");
        };
        assert!(!value.is_empty() && value.trim() == value, "{name}");
        assert_eq!(*source, Source::MACOS_SYSCTL, "{name}");
    }
    // Each name has its own shape, so a mix-up shows without naming the machine.
    let [model, cpu] = [&device.model, &device.cpu_name].map(|fact| &fact.as_ref().unwrap().value);
    assert!(model.contains(',') && !model.contains(' '), "model");
    if cfg!(target_arch = "aarch64") {
        assert!(cpu.starts_with("Apple "), "cpu_name");
    }
    let form = device.form_factor.unwrap();
    assert!([FormFactor::LAPTOP, FormFactor::DESKTOP].contains(&form.value));
    assert_eq!(form.source, Source::MACOS_IOREGISTRY);
}
