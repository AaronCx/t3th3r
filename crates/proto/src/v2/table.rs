//! The metrics of format 2, and the check of a snapshot against them.

use super::{MAX_GPUS, Metric, Number, Platform, Reason, Snapshot, Source, Status, Unit, VERSION};
use crate::api::Value;
use serde::{Deserialize, Serialize};
use std::ops::RangeBounds;
use utoipa::ToSchema;

/// The largest whole number that a browser can hold.
pub const MAX_WHOLE: u64 = (1 << 53) - 1;

/// The hub keeps no history of these, because they hardly ever change or only count the time. The
/// newest snapshot is enough.
pub const WITHOUT_HISTORY: [&str; 8] = [
    "cpu_logical_cores",
    "cpu_physical_cores",
    "memory_total",
    "uptime",
    "gpu_count",
    "gpu_wired_limit",
    "cores",
    "vram_total",
];

/// The value of one metric, without its time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading<'a> {
    pub metric: &'static str,
    pub source: &'a Source,
    pub unit: Unit,
    pub status: Status,
    pub value: f64,
}

/// One metric as the snapshot has it, also without a value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Entry<'a> {
    pub metric: &'static str,
    pub source: &'a Source,
    pub unit: Unit,
    /// When it was read, or when the collector tried to.
    pub at_unix_ms: u64,
    pub value: Result<(Status, Value), &'a Reason>,
}

fn is_time(unix_ms: &u64) -> bool {
    (1..=MAX_WHOLE).contains(unix_ms)
}

enum Kind {
    Measured,
    MeasuredOver,
    Estimated,
    EstimatedOver,
}

impl<T: PartialOrd> Metric<T> {
    fn value(&self) -> Option<&T> {
        match self {
            Self::Measured { value, .. } | Self::Estimated { value, .. } => Some(value),
            Self::Unavailable { .. } => None,
        }
    }

    fn problems(
        &self,
        name: &str,
        platform: Platform,
        expected_unit: Unit,
        limits: impl RangeBounds<T>,
        collectors: &[(Platform, Source, Kind)],
    ) -> Vec<&'static str> {
        let Some((_, expected_source, kind)) =
            collectors.iter().find(|(owner, ..)| *owner == platform)
        else {
            return vec!["no collector on this platform"];
        };
        let (Self::Measured { unit, source, .. }
        | Self::Estimated { unit, source, .. }
        | Self::Unavailable { unit, source, .. }) = self;
        let mut problems = Vec::new();
        if *unit != expected_unit {
            problems.push("wrong unit");
        }
        if source != expected_source {
            problems.push("wrong source");
        }
        if let Self::Unavailable {
            attempted_at_unix_ms,
            reason,
            ..
        } = self
        {
            if !is_time(attempted_at_unix_ms) {
                problems.push("time is out of range");
            }
            if *reason == Reason::SYSTEM_DEFAULT && name != "gpu_wired_limit" {
                problems.push("wrong reason");
            }
        }
        let (Self::Measured {
            value,
            observed_at_unix_ms: end,
            window_start_unix_ms: start,
            ..
        }
        | Self::Estimated {
            value,
            observed_at_unix_ms: end,
            window_start_unix_ms: start,
            ..
        }) = self
        else {
            return problems;
        };
        let estimated = matches!(self, Self::Estimated { .. });
        if estimated != matches!(kind, Kind::Estimated | Kind::EstimatedOver) {
            problems.push("wrong status");
        }
        let rate = matches!(kind, Kind::MeasuredOver | Kind::EstimatedOver);
        match start {
            None if rate => problems.push("window start is missing"),
            Some(_) if !rate => problems.push("window start on a point reading"),
            Some(start) if start >= end => {
                problems.push("window does not start before its end");
            }
            _ => {}
        }
        if !is_time(end) || start.is_some_and(|start| !is_time(&start)) {
            problems.push("time is out of range");
        }
        if !limits.contains(value) {
            problems.push("value is out of range");
        }
        problems
    }
}

impl<T: Number> Metric<T> {
    fn reading(&self, metric: &'static str) -> Option<Reading<'_>> {
        let (status, value, unit, source) = match self {
            Self::Measured {
                value,
                unit,
                source,
                ..
            } => (Status::Measured, value, unit, source),
            Self::Estimated {
                value,
                unit,
                source,
                ..
            } => (Status::Estimated, value, unit, source),
            Self::Unavailable { .. } => return None,
        };
        Some(Reading {
            metric,
            source,
            unit: *unit,
            status,
            value: value.as_f64(),
        })
    }

    fn entry(&self, metric: &'static str) -> Entry<'_> {
        let (Self::Measured {
            unit,
            source,
            observed_at_unix_ms: at,
            ..
        }
        | Self::Estimated {
            unit,
            source,
            observed_at_unix_ms: at,
            ..
        }
        | Self::Unavailable {
            unit,
            source,
            attempted_at_unix_ms: at,
            ..
        }) = self;
        Entry {
            metric,
            source,
            unit: *unit,
            at_unix_ms: *at,
            value: match self {
                Self::Measured { value, .. } => Ok((Status::Measured, value.value())),
                Self::Estimated { value, .. } => Ok((Status::Estimated, value.value())),
                Self::Unavailable { reason, .. } => Err(reason),
            },
        }
    }
}

macro_rules! metrics {
    ($(#[$doc:meta])* $name:ident {
        $($(#[$text:meta])* $field:ident: $ty:ident => $unit:ident, $limits:expr,
            $($platform:ident($source:ident, $kind:ident)),+;)+
    }) => {
        $(#[$doc])*
        #[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, ToSchema)]
        pub struct $name {
            $(
                $(#[$text])*
                #[serde(skip_serializing_if = "Option::is_none")]
                #[schema(nullable = false)]
                pub $field: Option<Metric<$ty>>,
            )+
        }

        impl $name {
            pub const NAMES: &'static [&'static str] = &[$(stringify!($field)),+];

            /// The readings that have a value, without the metrics in [`WITHOUT_HISTORY`].
            pub fn readings(&self) -> Vec<Reading<'_>> {
                let mut readings = Vec::new();
                $(if let Some(metric) = &self.$field {
                    readings.extend(metric.reading(stringify!($field)));
                })+
                readings.retain(|reading| !WITHOUT_HISTORY.contains(&reading.metric));
                readings
            }

            /// Everything that is there, also the readings without a value.
            pub fn entries(&self) -> Vec<Entry<'_>> {
                let mut entries = Vec::new();
                $(if let Some(metric) = &self.$field {
                    entries.push(metric.entry(stringify!($field)));
                })+
                entries
            }

            fn problems(&self, platform: Platform) -> Vec<String> {
                let mut problems = Vec::new();
                $(if let Some(metric) = &self.$field {
                    let collectors = [$((Platform::$platform, Source::$source, Kind::$kind)),+];
                    let name = stringify!($field);
                    let found = metric.problems(name, platform, Unit::$unit, $limits, &collectors);
                    problems.extend(found.iter().map(|text| format!("{name}: {text}")));
                })+
                problems
            }

            /// The readings without a value, each with the reason. `system_default` is an answer,
            /// so it does not count.
            pub fn missing(&self) -> Vec<(&'static str, &str)> {
                let mut missing = Vec::new();
                $(if let Some(Metric::Unavailable { reason, .. }) = &self.$field
                    && *reason != Reason::SYSTEM_DEFAULT
                {
                    missing.push((stringify!($field), &*reason.0));
                })+
                missing
            }
        }
    };
}

const MIB: u64 = 1 << 20;

// The one table of format 2: name, type, unit, limits, and for each platform
// the source and the kind of reading that its collector gives.
metrics! {
    /// Readings of the whole machine. An absent metric means that this machine has no collector
    /// for it. Never add `cpu_power`, chip or processor power and whole-machine power: each
    /// contains the one before.
    Metrics {
        /// CPU usage.
        ///
        /// Busy share of all logical cores over the window. Windows versions and Task Manager
        /// views can calculate it differently.
        cpu_usage: f64 => Percent, 0.0..=100.0,
            Macos(MACH_CPU, MeasuredOver), Windows(WINDOWS_PDH, MeasuredOver);
        /// Logical CPU cores.
        cpu_logical_cores: u64 => Count, 1..=MAX_WHOLE,
            Macos(MACOS_SYSCTL, Measured), Windows(WINDOWS_SYSTEM_INFO, Measured);
        /// Physical CPU cores.
        cpu_physical_cores: u64 => Count, 1..=MAX_WHOLE,
            Macos(MACOS_SYSCTL, Measured), Windows(WINDOWS_SYSTEM_INFO, Measured);
        /// Estimated power of the CPU cores.
        ///
        /// Average watts of the CPU cores alone over the window. On a Mac it comes from an energy
        /// counter of the Apple performance controller and is part of `chip_power`. On Windows it
        /// comes from the same energy counters and the same window as `processor_power` and is part
        /// of it.
        cpu_power: f64 => Watts, 0.0..=f64::MAX,
            Macos(MACOS_IOREPORT, EstimatedOver), Windows(WINDOWS_PDH, EstimatedOver);
        /// Physical memory.
        ///
        /// On a Mac this is all installed RAM. On Windows it is the RAM that the system can use,
        /// which is usually a little less than the installed RAM.
        memory_total: u64 => Bytes, 1..=MAX_WHOLE,
            Macos(MACOS_SYSCTL, Measured), Windows(WINDOWS_MEMORY, Measured);
        /// Physical memory in use.
        ///
        /// On a Mac this is an estimate, installed RAM minus free and file-backed pages, like
        /// Memory Used in Activity Monitor. It counts RAM reserved at startup and purgeable app
        /// memory. On Windows it is measured, usable RAM minus available memory.
        memory_used: u64 => Bytes, 0..=MAX_WHOLE,
            Macos(MACH_VM, Estimated), Windows(WINDOWS_MEMORY, Measured);
        /// Time since the last restart.
        ///
        /// Includes time asleep.
        uptime: u64 => Seconds, 0..=MAX_WHOLE,
            Macos(MACOS_PROCESS_INFO, Measured), Windows(WINDOWS_TICK_COUNT, Measured);
        /// Number of GPUs.
        ///
        /// Physical GPUs, each with an entry in `gpus`. Software adapters and compute-only devices
        /// do not count. Zero means that the machine has none.
        gpu_count: u64 => Count, 0..=MAX_WHOLE,
            Macos(MACOS_IOREGISTRY, Measured), Windows(WINDOWS_D3DKMT, Measured);
        /// Memory pressure on a Mac.
        ///
        /// Pressure signal of the macOS kernel: 0 is normal, 1 is warning and 2 is critical. The
        /// graph in Activity Monitor has no conversion to these levels.
        memory_pressure: u64 => Level, 0..=2, Macos(MACOS_SYSCTL, Measured);
        /// Swap space in use on a Mac.
        ///
        /// Windows reports `page_file_used` instead.
        swap_used: u64 => Bytes, 0..=MAX_WHOLE, Macos(MACOS_SYSCTL, Measured);
        /// Configured GPU wired memory limit.
        ///
        /// A setting in whole MiB. Without a setting the system default applies and the reading is
        /// `unavailable` with the reason `system_default`. The effective limit may differ from the
        /// setting. This is not dedicated GPU memory.
        gpu_wired_limit: u64 => Bytes, MIB..=i32::MAX as u64 * MIB,
            Macos(MACOS_SYSCTL, Measured);
        /// Thermal state of a Mac.
        ///
        /// 0 is nominal, 1 is fair, 2 is serious and 3 is critical.
        thermal_state: u64 => Level, 0..=3, Macos(MACOS_PROCESS_INFO, Measured);
        /// Highest reported system fan speed.
        ///
        /// Highest Apple Silicon SMC reading across all reported system fans, rounded to whole RPM
        /// at the end of the pass. Zero requires a complete reading from a nonempty set. This
        /// cannot establish physical blade motion or GPU fan speed.
        system_fan_speed: u64 => Rpm, 0..=u16::MAX as u64, Macos(MACOS_SMC, Measured);
        /// Power drawn by the whole Mac.
        ///
        /// Watts that the whole Mac takes in on the low-voltage side, from the total system power
        /// key of the Apple Silicon SMC. On battery this is the drain. Charging the battery is left
        /// out. The power taken from the wall is higher by the loss in its power supply or charger.
        /// An external display with its own supply is not included. This is not `chip_power`, but
        /// contains it.
        system_power: f64 => Watts, f64::MIN_POSITIVE..=f64::MAX, Macos(MACOS_SMC, Measured);
        /// Estimated Neural Engine power.
        ///
        /// Average watts of the Apple Neural Engine over the same window and from the same
        /// controller as `cpu_power`. Zero means that its counter did not move while the others
        /// did. It is part of `chip_power`.
        ane_power: f64 => Watts, 0.0..=f64::MAX, Macos(MACOS_IOREPORT, EstimatedOver);
        /// Estimated power of the Apple chip.
        ///
        /// Average watts of the whole Apple chip with its memory, over the same window and from the
        /// same controller as `cpu_power`. Do not add `cpu_power`, `ane_power` or the `core_power`
        /// of the GPU. It leaves out the rest of the Mac, which `system_power` includes. Do not
        /// compare with `processor_power` of a Windows PC, which has no memory in it.
        chip_power: f64 => Watts, 0.0..=f64::MAX, Macos(MACOS_IOREPORT, EstimatedOver);
        /// Hottest CPU or GPU die sensor.
        ///
        /// Highest Apple Silicon SMC reading in degrees Celsius across the CPU and GPU die sensors
        /// that the agent knows for this chip, without the fixed margin that the controller adds in
        /// other keys. A short peak can be higher. Blocks that are switched off are left out. This
        /// does not cover other parts of the Mac.
        die_temperature: f64 => Celsius, 0.1..=200.0, Macos(MACOS_SMC, Measured);
        /// Estimated processor package power.
        ///
        /// Average watts over the window from the energy counters of the processor, added over all
        /// processors. This is the whole chip, so it contains the cores and usually integrated
        /// graphics. Do not add `cpu_power`. It excludes memory and graphics cards and cannot
        /// establish wall power. Do not compare with `chip_power` of a Mac, which includes memory.
        processor_power: f64 => Watts, 0.0..=f64::MAX, Windows(WINDOWS_PDH, EstimatedOver);
        /// Page file use.
        ///
        /// Bytes in use in all page files together. This is not the committed memory that Task
        /// Manager shows.
        page_file_used: u64 => Bytes, 0..=MAX_WHOLE, Windows(WINDOWS_PAGE_FILE, Measured);
    }
}

metrics! {
    /// Readings of one GPU. An absent metric means that this machine has no collector for it.
    GpuMetrics {
        /// Cores of an Apple GPU.
        ///
        /// Apple does not document the registry value behind it.
        cores: u64 => Count, 1..=MAX_WHOLE, Macos(MACOS_IOREGISTRY, Measured);
        /// GPU non-OFF residency.
        ///
        /// Percentage of the window spent in non-OFF Apple GPU performance states. This does not
        /// measure engine utilization or compute saturation. Even light work can hold it at 100. It
        /// cannot establish spare capacity or justify workload placement.
        active_residency: f64 => Percent, 0.0..=100.0, Macos(MACOS_IOREPORT, MeasuredOver);
        /// Estimated average power of an Apple GPU.
        ///
        /// Watts estimated from the Apple Energy Model GPU Energy counter over its publication
        /// interval. The window marks the two reads. This excludes other component estimates and
        /// cannot establish chip or wall power.
        core_power: f64 => Watts, 0.0..=f64::MAX, Macos(MACOS_IOREPORT, EstimatedOver);
        /// Busiest GPU engine utilization.
        ///
        /// Highest utilization percentage of any engine of this GPU over the window. The busiest
        /// engine may serve graphics, video or other work. A single window can read low, because
        /// Windows books work when it ends. Do not compare with the `active_residency` of an Apple
        /// GPU. This cannot establish compute saturation or justify workload placement.
        busiest_engine_usage: f64 => Percent, 0.0..=100.0, Windows(WINDOWS_PDH, MeasuredOver);
        /// Dedicated GPU memory in use.
        vram_used: u64 => Bytes, 0..=MAX_WHOLE, Windows(WINDOWS_PDH, Measured);
        /// Dedicated GPU memory.
        ///
        /// Excludes shared memory. An integrated GPU can have zero.
        vram_total: u64 => Bytes, 0..=MAX_WHOLE, Windows(WINDOWS_D3DKMT, Measured);
        /// Main GPU temperature.
        ///
        /// Main sensor of this GPU in degrees Celsius, as its driver reports it.
        temperature: f64 => Celsius, 0.1..=200.0, Windows(WINDOWS_D3DKMT, Measured);
        /// Main GPU fan speed.
        ///
        /// RPM of the main fan of this GPU, as its driver reports it. Zero means that this fan
        /// reports no speed, which is normal for a cool card. This excludes system fans.
        fan_speed: u64 => Rpm, 0..=u16::MAX as u64, Windows(WINDOWS_D3DKMT, Measured);
        /// NVIDIA GPU power.
        ///
        /// Watts of this card, as the NVIDIA driver reports them. On recent cards the driver
        /// reports an average of about one second. There is no such reading for GPUs of other
        /// vendors, and `read_failed` if the vendor is unknown. Do not compare with the
        /// `core_power` of an Apple GPU, which is an estimate.
        board_power: f64 => Watts, 0.0..=f64::MAX, Windows(WINDOWS_NVML, Measured);
    }
}

/// Where a snapshot breaks the table above or a rule of its header. For our own collectors and
/// tests only: a snapshot of a newer agent can break it and still be good. The text names places,
/// never readings.
pub fn violations(snapshot: &Snapshot) -> Vec<String> {
    let Snapshot {
        platform,
        metrics,
        gpus,
        ..
    } = snapshot;
    let mut found = Vec::new();
    if snapshot.version != VERSION {
        found.push(format!("version: not {VERSION}"));
    }
    for (name, text) in [
        ("agent_version", &snapshot.agent_version),
        ("run_id", &snapshot.run_id),
    ] {
        if text.is_empty() {
            found.push(format!("{name}: empty"));
        }
    }
    for (name, value, least) in [
        ("seq", snapshot.seq, 1),
        ("taken_at_unix_ms", snapshot.taken_at_unix_ms, 1),
        ("boot_ms", snapshot.boot_ms, 0),
        ("awake_ms", snapshot.awake_ms, 0),
    ] {
        if !(least..=MAX_WHOLE).contains(&value) {
            found.push(format!("{name}: value is out of range"));
        }
    }
    if snapshot.awake_ms > snapshot.boot_ms {
        found.push("awake_ms: above boot_ms".into());
    }
    for problem in metrics.problems(*platform) {
        found.push(format!("metrics.{problem}"));
    }
    if let Some(limit) = metrics.gpu_wired_limit.as_ref().and_then(Metric::value)
        && !limit.is_multiple_of(MIB)
    {
        found.push("metrics.gpu_wired_limit: value is out of range".into());
    }
    if let Some(count) = metrics.gpu_count.as_ref().and_then(Metric::value)
        && *count != gpus.len() as u64
    {
        found.push("metrics.gpu_count: not the number of GPUs".into());
    }
    if gpus.len() > MAX_GPUS {
        found.push(format!("gpus: more than {MAX_GPUS}"));
    }
    for (index, gpu) in gpus.iter().enumerate() {
        if gpus[..index].iter().any(|other| other.key == gpu.key) {
            found.push(format!("gpus[{index}].key: used twice"));
        }
        for problem in gpu.metrics.problems(*platform) {
            found.push(format!("gpus[{index}].metrics.{problem}"));
        }
    }
    found
}
