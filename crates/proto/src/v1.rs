use serde::Serialize;
use serde_json::{Value, json};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);

pub trait Collector {
    fn collect(&self) -> Snapshot;
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Macos,
    Windows,
    Linux,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Percent,
    Count,
    Bytes,
    Seconds,
    Watts,
    Celsius,
    Rpm,
    Level,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    MachCpu,
    MachVm,
    MacosSysctl,
    MacosProcessInfo,
    MacosIoreport,
    MacosSmc,
    WindowsPdh,
    WindowsD3dkmt,
    WindowsNvml,
    WindowsMemory,
    WindowsPageFile,
    WindowsSystemInfo,
    WindowsTickCount,
}

#[derive(Clone, Copy, Debug)]
pub struct SampleWindow {
    start_ms: u64,
    end_ms: u64,
}

impl SampleWindow {
    pub fn new(start_ms: u64, end_ms: u64, elapsed: Duration) -> Option<Self> {
        let wall_ms = end_ms.checked_sub(start_ms)?;
        // Suppress a rate when a clock change makes its wall timestamps
        // unsuitable for matching a reference observation.
        (start_ms > 0 && wall_ms > 0 && elapsed.as_millis().abs_diff(wall_ms.into()) <= 100)
            .then_some(Self { start_ms, end_ms })
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnavailableReason {
    SystemDefault,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Metric<T> {
    Measured {
        value: T,
        unit: Unit,
        source: Source,
        observed_at_unix_ms: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        window_start_unix_ms: Option<u64>,
    },
    Estimated {
        value: T,
        unit: Unit,
        source: Source,
        observed_at_unix_ms: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        window_start_unix_ms: Option<u64>,
    },
    Unavailable {
        unit: Unit,
        source: Source,
        attempted_at_unix_ms: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<UnavailableReason>,
    },
    Unsupported {
        unit: Unit,
        source: (),
    },
}

impl<T> Metric<T> {
    pub fn measured(value: T, unit: Unit, source: Source, observed_at_unix_ms: u64) -> Self {
        Self::Measured {
            value,
            unit,
            source,
            observed_at_unix_ms,
            window_start_unix_ms: None,
        }
    }

    pub fn measured_over(value: T, unit: Unit, source: Source, window: SampleWindow) -> Self {
        Self::Measured {
            value,
            unit,
            source,
            observed_at_unix_ms: window.end_ms,
            window_start_unix_ms: Some(window.start_ms),
        }
    }

    pub fn estimated(value: T, unit: Unit, source: Source, observed_at_unix_ms: u64) -> Self {
        Self::Estimated {
            value,
            unit,
            source,
            observed_at_unix_ms,
            window_start_unix_ms: None,
        }
    }

    pub fn estimated_over(value: T, unit: Unit, source: Source, window: SampleWindow) -> Self {
        Self::Estimated {
            value,
            unit,
            source,
            observed_at_unix_ms: window.end_ms,
            window_start_unix_ms: Some(window.start_ms),
        }
    }

    pub fn unavailable(unit: Unit, source: Source, attempted_at_unix_ms: u64) -> Self {
        Self::Unavailable {
            unit,
            source,
            attempted_at_unix_ms,
            reason: None,
        }
    }

    pub fn unsupported(unit: Unit) -> Self {
        Self::Unsupported { unit, source: () }
    }
}

enum Observation {
    Measured,
    PositiveInteger,
    Positive,
    Pressure,
    ConfiguredWiredLimit,
    Estimated,
    EstimatedRate,
    Rate,
}

macro_rules! metric_slots {
    ($($field:ident: $ty:ty => $unit:ident $(, $platform:ident($source:ident, $observation:ident))*);+ $(;)?) => {
        #[derive(Debug, Serialize)]
        pub struct Metrics {
            $(pub $field: Metric<$ty>),+
        }

        impl Default for Metrics {
            fn default() -> Self {
                Self {
                    $($field: Metric::unsupported(Unit::$unit)),+
                }
            }
        }

        fn metrics_schema(platform: Platform) -> Value {
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": [$(stringify!($field)),+],
                "properties": {
                    $(stringify!($field): metric_schema(Unit::$unit, platform, &[
                        $((Platform::$platform, Source::$source, Observation::$observation)),*
                    ])),+
                },
            })
        }
    };
}

metric_slots! {
    cpu_usage: f64 => Percent, Macos(MachCpu, Rate), Windows(WindowsPdh, Rate);
    cpu_logical_cores: u64 => Count, Macos(MacosSysctl, PositiveInteger), Windows(WindowsSystemInfo, PositiveInteger);
    memory_total: u64 => Bytes, Macos(MacosSysctl, PositiveInteger), Windows(WindowsMemory, PositiveInteger);
    memory_used: u64 => Bytes, Macos(MachVm, Estimated), Windows(WindowsMemory, Measured);
    memory_pressure: u64 => Level, Macos(MacosSysctl, Pressure);
    swap_used: u64 => Bytes, Macos(MacosSysctl, Measured), Windows(WindowsPageFile, Measured);
    uptime: u64 => Seconds, Macos(MacosProcessInfo, Measured), Windows(WindowsTickCount, Measured);
    gpu_usage: f64 => Percent, Macos(MacosIoreport, Rate), Windows(WindowsPdh, Rate);
    gpu_memory_used: u64 => Bytes, Windows(WindowsPdh, Measured);
    gpu_memory_total: u64 => Bytes, Windows(WindowsD3dkmt, Measured);
    gpu_wired_limit: u64 => Bytes, Macos(MacosSysctl, ConfiguredWiredLimit);
    cpu_power: f64 => Watts, Macos(MacosIoreport, EstimatedRate), Windows(WindowsPdh, EstimatedRate);
    gpu_power: f64 => Watts, Macos(MacosIoreport, EstimatedRate), Windows(WindowsNvml, Measured);
    ane_power: f64 => Watts, Macos(MacosIoreport, EstimatedRate);
    package_power: f64 => Watts, Macos(MacosIoreport, EstimatedRate), Windows(WindowsPdh, EstimatedRate);
    system_power: f64 => Watts, Macos(MacosSmc, Positive);
    temperature: f64 => Celsius, Macos(MacosSmc, Measured), Windows(WindowsD3dkmt, Measured);
    thermal_state: u64 => Level, Macos(MacosProcessInfo, Measured);
    fan_speed: u64 => Rpm, Macos(MacosSmc, Measured), Windows(WindowsD3dkmt, Measured);
}

#[derive(Debug, Serialize)]
pub struct Snapshot {
    version: u8,
    platform: Platform,
    agent_version: &'static str,
    pub metrics: Metrics,
}

impl Snapshot {
    pub fn new(platform: Platform) -> Self {
        Self {
            version: 1,
            platform,
            agent_version: env!("CARGO_PKG_VERSION"),
            metrics: Metrics::default(),
        }
    }
}

pub fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn metric_schema(
    unit: Unit,
    platform: Platform,
    supported: &[(Platform, Source, Observation)],
) -> Value {
    let unsupported = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["status", "unit", "source"],
        "properties": {
            "status": {"const": "unsupported"},
            "unit": {"const": unit},
            "source": {"type": "null"}
        }
    });
    let Some((_, source, observation)) = supported.iter().find(|(owner, _, _)| *owner == platform)
    else {
        return json!({"oneOf": [unsupported]});
    };

    let value = match unit {
        Unit::Percent => json!({"type": "number", "minimum": 0, "maximum": 100}),
        Unit::Watts if matches!(observation, Observation::Positive) => {
            json!({"type": "number", "exclusiveMinimum": 0})
        }
        Unit::Watts => json!({"type": "number", "minimum": 0}),
        Unit::Celsius => json!({"type": "number", "minimum": 0.1, "maximum": 200}),
        Unit::Rpm => json!({"type": "integer", "minimum": 0, "maximum": u16::MAX}),
        Unit::Level if matches!(observation, Observation::Pressure) => {
            json!({"type": "integer", "minimum": 0, "maximum": 2})
        }
        Unit::Level => json!({"type": "integer", "minimum": 0, "maximum": 3}),
        Unit::Bytes if matches!(observation, Observation::ConfiguredWiredLimit) => {
            const MIB: u64 = 1 << 20;
            json!({"type": "integer", "minimum": MIB, "multipleOf": MIB,
                   "maximum": (i32::MAX as u64) * MIB})
        }
        _ if matches!(observation, Observation::PositiveInteger) => {
            json!({"type": "integer", "minimum": 1})
        }
        _ => json!({"type": "integer", "minimum": 0}),
    };
    let timestamp = json!({"type": "integer", "minimum": 1});
    let status = match observation {
        Observation::Measured
        | Observation::PositiveInteger
        | Observation::Positive
        | Observation::Pressure
        | Observation::ConfiguredWiredLimit
        | Observation::Rate => "measured",
        Observation::Estimated | Observation::EstimatedRate => "estimated",
    };
    let mut reading = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["status", "value", "unit", "source", "observed_at_unix_ms"],
        "properties": {
            "status": {"const": status},
            "value": value,
            "unit": {"const": unit},
            "source": {"const": source},
            "observed_at_unix_ms": timestamp
        }
    });
    if matches!(observation, Observation::Rate | Observation::EstimatedRate) {
        reading["required"]
            .as_array_mut()
            .unwrap()
            .push(json!("window_start_unix_ms"));
        reading["properties"]["window_start_unix_ms"] = timestamp.clone();
    }
    let mut unavailable = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["status", "unit", "source", "attempted_at_unix_ms"],
        "properties": {
            "status": {"const": "unavailable"},
            "unit": {"const": unit},
            "source": {"const": source},
            "attempted_at_unix_ms": timestamp
        }
    });
    if matches!(observation, Observation::ConfiguredWiredLimit) {
        unavailable["properties"]["reason"] = json!({"const": UnavailableReason::SystemDefault});
    }
    json!({"oneOf": [unsupported, reading, unavailable]})
}

fn platform_schema(platform: Platform) -> Value {
    let mut metrics = metrics_schema(platform);
    let gpu = &mut metrics["properties"]["gpu_usage"];
    match platform {
        Platform::Macos => {
            gpu["title"] = json!("GPU non-OFF residency");
            gpu["description"] = json!(
                "Percentage of the measured window spent in non-OFF Apple GPU performance states. This does not measure engine utilization or compute saturation. It cannot establish spare capacity or justify workload placement."
            );
            let power = &mut metrics["properties"]["gpu_power"];
            power["title"] = json!("Estimated average GPU power");
            power["description"] = json!(
                "Watts estimated from the Apple Energy Model GPU Energy counter over its publication interval. Window timestamps mark the two reads. This excludes other component estimates and cannot establish package or wall power."
            );
            for (slot, title, description) in [
                (
                    "cpu_power",
                    "Estimated CPU power",
                    "Average watts of all CPU cores over the measured window, from an energy counter of the Apple performance controller. It is part of package_power.",
                ),
                (
                    "ane_power",
                    "Estimated Neural Engine power",
                    "Average watts of the Apple Neural Engine over the same window and from the same controller as cpu_power. Zero means that its counter did not move while the others did. It is part of package_power.",
                ),
                (
                    "package_power",
                    "Estimated chip power",
                    "Average watts of the whole Apple chip with its memory, over the same window and from the same controller as cpu_power. Do not add cpu_power, gpu_power or ane_power. It leaves out the rest of the Mac, which system_power includes.",
                ),
            ] {
                metrics["properties"][slot]["title"] = json!(title);
                metrics["properties"][slot]["description"] = json!(description);
            }
            let system = &mut metrics["properties"]["system_power"];
            system["title"] = json!("Power drawn by the whole Mac");
            system["description"] = json!(
                "Watts that the whole Mac takes in on the low-voltage side, from the total system power key of the Apple Silicon SMC. On battery this is the drain. Charging the battery is left out. The power taken from the wall is higher by the loss in its power supply or charger. An external display with its own supply is not included. This is not package power."
            );
            let heat = &mut metrics["properties"]["temperature"];
            heat["title"] = json!("Hottest CPU or GPU die sensor");
            heat["description"] = json!(
                "Highest Apple Silicon SMC reading in degrees Celsius across the CPU and GPU die sensors that the agent knows for this chip, without the fixed margin that the controller adds in other keys. A short peak can be higher. Blocks that are switched off are left out. This does not cover other parts of the Mac."
            );
            let fan = &mut metrics["properties"]["fan_speed"];
            fan["title"] = json!("Highest reported system fan speed");
            fan["description"] = json!(
                "Highest Apple Silicon SMC reading across all reported system fans, rounded to whole RPM at the end of the pass. Zero requires a complete reading from a nonempty set. This cannot establish physical blade motion or GPU fan speed."
            );
        }
        Platform::Windows => {
            gpu["title"] = json!("Busiest GPU engine utilization");
            gpu["description"] = json!(
                "Highest utilization percentage of any physical GPU engine over the measured window. The busiest engine may serve graphics, video or other work. A single window can read low, because Windows books work when it ends. Do not compare with macOS non-OFF residency. This cannot establish compute saturation or justify workload placement."
            );
            let power = &mut metrics["properties"]["gpu_power"];
            power["title"] = json!("NVIDIA GPU power");
            power["description"] = json!(
                "Watts reported by the NVIDIA driver, added over every NVIDIA GPU that the driver reports. On recent cards the driver reports an average of about one second. GPUs of other vendors are not included. Do not compare with the macOS estimate."
            );
            let fan = &mut metrics["properties"]["fan_speed"];
            fan["title"] = json!("Highest main GPU fan speed");
            fan["description"] = json!(
                "Highest main fan speed in RPM across the eligible physical GPUs whose driver reports a fan, at the end of the WDDM query pass. Zero means that none of these main fans reports any speed. This excludes system fans."
            );
            let package = &mut metrics["properties"]["package_power"];
            package["title"] = json!("Estimated processor package power");
            package["description"] = json!(
                "Average watts over the measured window from the energy counters of the processor, added over all processors. This is the whole chip, so it contains the cores and usually integrated graphics. Do not add cpu_power. It excludes graphics cards and cannot establish wall power."
            );
            let cores = &mut metrics["properties"]["cpu_power"];
            cores["title"] = json!("Estimated processor core power");
            cores["description"] = json!(
                "Average watts of the processor cores alone, over the same window and from the same counters as package_power. It is part of package_power."
            );
            let swap = &mut metrics["properties"]["swap_used"];
            swap["title"] = json!("Page file use");
            swap["description"] = json!(
                "Bytes in use in all page files together. This is not the committed memory that Task Manager shows."
            );
        }
        Platform::Linux => {}
    }
    json!({
        "type": "object",
        "properties": {
            "platform": {"const": platform},
            "metrics": metrics
        }
    })
}

pub fn schema() -> Value {
    let platforms = [Platform::Macos, Platform::Windows, Platform::Linux];
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "T3TH3R snapshot v1",
        "type": "object",
        "additionalProperties": false,
        "required": ["version", "platform", "agent_version", "metrics"],
        "properties": {
            "version": {"const": 1},
            "platform": {"enum": platforms},
            "agent_version": {"type": "string", "minLength": 1},
            "metrics": {"type": "object"}
        },
        "oneOf": platforms.map(platform_schema)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exported_schema_distinguishes_gpu_measurements_and_placement_limits() {
        let exported = schema();
        let gpu = |platform: &str| {
            let branch = exported["oneOf"]
                .as_array()
                .unwrap()
                .iter()
                .find(|b| b["properties"]["platform"]["const"] == platform)
                .unwrap();
            &branch["properties"]["metrics"]["properties"]["gpu_usage"]
        };
        let mac = gpu("macos");
        let windows = gpu("windows");
        assert_eq!(mac["title"], "GPU non-OFF residency");
        assert_eq!(windows["title"], "Busiest GPU engine utilization");
        for description in [mac, windows].map(|g| g["description"].as_str().unwrap()) {
            assert!(description.contains("non-OFF"));
            assert!(description.contains("compute saturation"));
            assert!(description.contains("workload placement"));
        }
    }

    #[test]
    fn fan_schema_keeps_system_and_gpu_sensors_separate() {
        let mac = platform_schema(Platform::Macos);
        let windows = platform_schema(Platform::Windows);
        let system_fans = &mac["properties"]["metrics"]["properties"]["fan_speed"];
        let gpu_fans = &windows["properties"]["metrics"]["properties"]["fan_speed"];
        assert_eq!(system_fans["title"], "Highest reported system fan speed");
        assert_eq!(gpu_fans["title"], "Highest main GPU fan speed");
        for (slot, phrase) in [
            (system_fans, "nonempty set"),
            (gpu_fans, "none of these main fans reports any speed"),
        ] {
            assert!(slot["description"].as_str().unwrap().contains(phrase));
            let value = &slot["oneOf"][1]["properties"]["value"];
            assert_eq!(value["minimum"], 0);
            assert_eq!(value["maximum"], 65_535);
        }
    }

    #[test]
    fn gpu_power_schema_names_its_scope_on_each_platform() {
        for (platform, title, scope, status) in [
            (
                Platform::Macos,
                "Estimated average GPU power",
                "Apple Energy Model",
                "estimated",
            ),
            (
                Platform::Windows,
                "NVIDIA GPU power",
                "every NVIDIA GPU",
                "measured",
            ),
        ] {
            let schema = platform_schema(platform);
            let power = &schema["properties"]["metrics"]["properties"]["gpu_power"];
            assert_eq!(power["title"], title);
            assert!(power["description"].as_str().unwrap().contains(scope));
            assert_eq!(power["oneOf"][1]["properties"]["status"]["const"], status);
        }
    }

    #[test]
    fn windows_processor_schema_names_the_scope_of_each_value() {
        let schema = platform_schema(Platform::Windows);
        let metrics = &schema["properties"]["metrics"]["properties"];
        for (slot, title, scope) in [
            (
                "package_power",
                "Estimated processor package power",
                "Do not add cpu_power",
            ),
            (
                "cpu_power",
                "Estimated processor core power",
                "part of package_power",
            ),
            ("swap_used", "Page file use", "not the committed memory"),
        ] {
            assert_eq!(metrics[slot]["title"], title);
            let description = metrics[slot]["description"].as_str().unwrap();
            assert!(description.contains(scope), "{slot}");
        }
    }

    #[test]
    fn mac_heat_and_power_say_what_they_cover() {
        let mac = platform_schema(Platform::Macos);
        let slots = &mac["properties"]["metrics"]["properties"];
        for (slot, phrases) in [
            (
                "temperature",
                ["CPU and GPU die sensors", "without the fixed margin"],
            ),
            ("system_power", ["whole Mac", "loss in its power supply"]),
        ] {
            let reading = &slots[slot]["oneOf"][1]["properties"];
            assert_eq!(reading["status"]["const"], "measured");
            assert_eq!(reading["source"]["const"], "macos_smc");
            for phrase in phrases {
                let description = slots[slot]["description"].as_str().unwrap();
                assert!(description.contains(phrase), "{slot}: {phrase}");
            }
        }
        // A running Mac draws power, so zero can only mean a failed read.
        let watts = &slots["system_power"]["oneOf"][1]["properties"]["value"];
        assert_eq!(watts["exclusiveMinimum"], 0);
    }

    #[test]
    fn mac_chip_power_names_the_scope_of_each_value() {
        let mac = platform_schema(Platform::Macos);
        let slots = &mac["properties"]["metrics"]["properties"];
        for (slot, title, scope) in [
            ("cpu_power", "Estimated CPU power", "part of package_power"),
            (
                "ane_power",
                "Estimated Neural Engine power",
                "part of package_power",
            ),
            (
                "package_power",
                "Estimated chip power",
                "Do not add cpu_power, gpu_power or ane_power",
            ),
        ] {
            assert_eq!(slots[slot]["title"], title);
            let description = slots[slot]["description"].as_str().unwrap();
            assert!(description.contains(scope), "{slot}");
            let reading = &slots[slot]["oneOf"][1]["properties"];
            assert_eq!(reading["status"]["const"], "estimated");
            assert_eq!(reading["source"]["const"], "macos_ioreport");
        }
    }

    #[test]
    fn schema_and_default_slots_match() {
        for platform in [Platform::Macos, Platform::Windows, Platform::Linux] {
            let snapshot = serde_json::to_value(Snapshot::new(platform)).unwrap();
            let metrics = snapshot["metrics"].as_object().unwrap();
            let schema = metrics_schema(platform);
            let properties = schema["properties"].as_object().unwrap();
            assert_eq!(metrics.len(), properties.len());
            for (slot, metric) in metrics {
                assert_eq!(metric["status"], "unsupported");
                assert_eq!(metric.as_object().unwrap().len(), 3);
                assert!(metric["source"].is_null());
                assert_eq!(
                    metric["unit"],
                    properties[slot]["oneOf"][0]["properties"]["unit"]["const"]
                );
            }
        }
    }

    #[test]
    fn metric_statuses_carry_only_applicable_fields() {
        let measured = json!(Metric::measured(0, Unit::Bytes, Source::MachVm, 101));
        let estimated = json!(Metric::estimated(10, Unit::Bytes, Source::MachVm, 102));
        let unavailable = json!(Metric::<u64>::unavailable(Unit::Bytes, Source::MachVm, 103));
        assert_eq!(
            measured,
            json!({"status": "measured", "value": 0, "unit": "bytes", "source": "mach_vm", "observed_at_unix_ms": 101})
        );
        assert_eq!(estimated["status"], "estimated");
        assert_eq!(estimated["observed_at_unix_ms"], 102);
        assert!(estimated.get("window_start_unix_ms").is_none());
        let window = SampleWindow::new(1000, 2000, SAMPLE_INTERVAL).unwrap();
        assert_eq!(
            json!(Metric::estimated_over(
                0.0,
                Unit::Watts,
                Source::MacosIoreport,
                window
            )),
            json!({"status":"estimated", "value":0.0, "source":"macos_ioreport", "unit":"watts",
                "window_start_unix_ms":1000, "observed_at_unix_ms":2000})
        );
        assert_eq!(
            unavailable,
            json!({"status": "unavailable", "unit": "bytes", "source": "mach_vm", "attempted_at_unix_ms": 103})
        );
    }

    #[test]
    fn rate_window_tracks_start_and_end_and_rejects_clock_discontinuities() {
        let window = SampleWindow::new(1_000, 2_005, SAMPLE_INTERVAL).unwrap();
        let metric = json!(Metric::measured_over(
            42.0,
            Unit::Percent,
            Source::MachCpu,
            window
        ));
        assert_eq!(metric["window_start_unix_ms"], 1_000);
        assert_eq!(metric["observed_at_unix_ms"], 2_005);
        assert!(SampleWindow::new(2_000, 1_000, SAMPLE_INTERVAL).is_none());
        assert!(SampleWindow::new(1_000, 1_000, SAMPLE_INTERVAL).is_none());
        assert!(SampleWindow::new(0, 1_000, SAMPLE_INTERVAL).is_none());
        assert!(SampleWindow::new(1_000, 2_101, SAMPLE_INTERVAL).is_none());
    }
}
