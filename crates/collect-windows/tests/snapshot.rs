//! A real sample of this PC against the rules of format 2. The messages name places, never readings.
#![cfg(windows)]

use std::time::Duration;
use t3th3r_collect_windows::WindowsCollector;
use t3th3r_proto::v2::{
    Collector, Fact, FormFactor, Metric, Platform, Snapshot, Source, VERSION, unix_ms, violations,
};

fn sample(collector: &mut WindowsCollector, seq: u64) -> Snapshot {
    let collected = collector.collect();
    let clocks = collector.clocks().expect("both clocks answer");
    Snapshot {
        version: VERSION,
        agent_version: "test".into(),
        platform: WindowsCollector::PLATFORM,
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

fn measured(metric: &Option<Metric<u64>>) -> Option<u64> {
    match metric {
        Some(Metric::Measured { value, .. }) => Some(*value),
        _ => None,
    }
}

#[test]
fn real_samples_keep_the_rules_of_format_2() {
    let mut collector = WindowsCollector::default();
    let samples = [1, 2].map(|seq| {
        std::thread::sleep(Duration::from_secs(seq - 1));
        sample(&mut collector, seq)
    });
    for snapshot in &samples {
        assert_eq!(violations(snapshot), [""; 0]);
        assert!(snapshot.platform == Platform::Windows);

        // Every PC has these, also a virtual one.
        let metrics = &snapshot.metrics;
        for (name, metric) in [
            ("cpu_logical_cores", &metrics.cpu_logical_cores),
            ("cpu_physical_cores", &metrics.cpu_physical_cores),
            ("memory_total", &metrics.memory_total),
            ("memory_used", &metrics.memory_used),
            ("page_file_used", &metrics.page_file_used),
            ("uptime", &metrics.uptime),
            ("gpu_count", &metrics.gpu_count),
        ] {
            assert!(measured(metric).is_some(), "{name}");
        }
        let physical = measured(&metrics.cpu_physical_cores);
        assert!(physical <= measured(&metrics.cpu_logical_cores), "cores");

        // These always have an entry, with a value or with a reason.
        assert!(metrics.cpu_usage.is_some(), "cpu_usage");
        assert!(metrics.cpu_power.is_some(), "cpu_power");
        assert!(metrics.processor_power.is_some(), "processor_power");
        for gpu in &snapshot.gpus {
            assert!(gpu.key.starts_with("0000:"), "key");
            assert!(gpu.metrics.busiest_engine_usage.is_some(), "usage");
            assert!(gpu.metrics.vram_used.is_some(), "vram_used");
            assert!(gpu.metrics.vram_total.is_some(), "vram_total");
            assert!(gpu.metrics.temperature.is_some(), "temperature");
            assert!(gpu.metrics.fan_speed.is_some(), "fan_speed");
        }
    }

    let [first, second] = &samples;
    assert!(second.device == first.device);
    assert!(second.awake_ms > first.awake_ms && second.boot_ms > first.boot_ms);
    let keys = |snapshot: &Snapshot| -> Vec<String> {
        snapshot.gpus.iter().map(|gpu| gpu.key.clone()).collect()
    };
    assert!(keys(first) == keys(second), "keys");
}

#[test]
fn device_facts_come_from_their_own_sources() {
    let device = WindowsCollector::default().collect().device;
    for (name, fact, expected) in [
        (
            "os_version",
            &device.os_version,
            Source::WINDOWS_SYSTEM_INFO,
        ),
        ("model", &device.model, Source::WINDOWS_REGISTRY),
        ("cpu_name", &device.cpu_name, Source::WINDOWS_REGISTRY),
    ] {
        let Some(Fact { value, source }) = fact else {
            panic!("{name} is unknown");
        };
        assert!(!value.is_empty() && value.trim() == value, "{name}");
        assert_eq!(*source, expected, "{name}");
    }
    // Every supported Windows is 10.0, and only the build tells them apart.
    let version = device.os_version.unwrap().value;
    let numbers: Vec<u32> = version
        .split('.')
        .map(|part| part.parse().unwrap())
        .collect();
    assert!(numbers.len() == 3 && numbers[0] >= 10 && numbers[2] >= 10_240);
    // A virtual machine may not say what it is. A known form has these limits.
    if let Some(form) = device.form_factor {
        assert!([FormFactor::LAPTOP, FormFactor::DESKTOP].contains(&form.value));
        assert_eq!(form.source, Source::WINDOWS_POWER);
    }
}
