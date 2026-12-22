//! Snapshot format 2. Within this format, only add: never rename, retype, remove or change a meaning.
//!
//! A collector can only use the known sources, reasons and form factors, not a text of its own:
//!
//! ```compile_fail
//! t3th3r_proto::v2::Source("future".into());
//! ```

use serde::de::{Error, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use std::borrow::Cow;
use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use utoipa::{PartialSchema, ToSchema};

mod table;

pub use table::{GpuMetrics, Metrics, violations};

pub const VERSION: u32 = 2;

/// A collector that finds more reports only these and gives `gpu_count` as `incomplete`.
pub const MAX_GPUS: usize = 64;

/// The time between the two reads of a rate.
pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);

/// One sample of one machine. Readers ignore fields that they do not know. Whole numbers end at
/// 2^53 - 1, because a browser cannot hold more.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Snapshot {
    /// Always 2. Check it before anything else.
    pub version: u32,
    pub agent_version: String,
    pub platform: Platform,
    /// Random text, new at every start of the agent.
    pub run_id: String,
    /// Counts the samples of one run: 1, 2, 3 and so on. A hole is a lost sample.
    pub seq: u64,
    pub taken_at_unix_ms: u64,
    /// Time since the last start of the machine, sleep included.
    pub boot_ms: u64,
    /// The same without sleep. Measure a gap with these two, never with the wall clock.
    pub awake_ms: u64,
    pub device: DeviceFacts,
    pub metrics: Metrics,
    #[serde(deserialize_with = "read_gpus")]
    pub gpus: Vec<Gpu>,
}

/// Stops at the first GPU above the limit, so that a snapshot cannot fill the memory of a reader.
fn read_gpus<'de, D: Deserializer<'de>>(json: D) -> Result<Vec<Gpu>, D::Error> {
    struct List;
    impl<'de> Visitor<'de> for List {
        type Value = Vec<Gpu>;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "at most {MAX_GPUS} GPUs")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut list: A) -> Result<Vec<Gpu>, A::Error> {
            let mut gpus = Vec::new();
            while let Some(gpu) = list.next_element()? {
                if gpus.len() == MAX_GPUS {
                    return Err(A::Error::invalid_length(MAX_GPUS + 1, &self));
                }
                gpus.push(gpu);
            }
            Ok(gpus)
        }
    }
    json.deserialize_seq(List)
}

/// What the machine is. A fact is null when it is unknown.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct DeviceFacts {
    #[schema(required = true)]
    pub os_version: Option<Fact<String>>,
    #[schema(required = true)]
    pub model: Option<Fact<String>>,
    #[schema(required = true)]
    pub cpu_name: Option<Fact<String>>,
    #[schema(required = true)]
    pub form_factor: Option<Fact<FormFactor>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Fact<T> {
    pub value: T,
    pub source: Source,
}

/// One physical graphics processor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Gpu {
    /// `apple`, or the PCI address on Windows, because adapter IDs change at every restart.
    pub key: String,
    #[schema(required = true)]
    pub name: Option<Fact<String>>,
    pub metrics: GpuMetrics,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Macos,
    Windows,
    Linux,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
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

// Open text: a reader keeps a value that it does not know. The field is private,
// so that a collector can only use the constants.
macro_rules! open_text {
    ($(#[$doc:meta])* $name:ident { $($constant:ident = $text:literal),+ $(,)? }) => {
        $(#[$doc])*
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
        #[serde(transparent)]
        pub struct $name(Cow<'static, str>);

        impl $name {
            $(pub const $constant: Self = Self(Cow::Borrowed($text));)+
        }
    };
}

open_text! {
    /// The kind of machine: `laptop` or `desktop`. New ones can appear within format 2.
    FormFactor {
        LAPTOP = "laptop",
        DESKTOP = "desktop",
    }
}

open_text! {
    /// The system interface that a value comes from. New ones can appear within format 2.
    Source {
        MACH_CPU = "mach_cpu",
        MACH_VM = "mach_vm",
        MACOS_SYSCTL = "macos_sysctl",
        MACOS_PROCESS_INFO = "macos_process_info",
        MACOS_IOREPORT = "macos_ioreport",
        MACOS_IOREGISTRY = "macos_ioregistry",
        MACOS_SMC = "macos_smc",
        WINDOWS_PDH = "windows_pdh",
        WINDOWS_D3DKMT = "windows_d3dkmt",
        WINDOWS_NVML = "windows_nvml",
        WINDOWS_MEMORY = "windows_memory",
        WINDOWS_PAGE_FILE = "windows_page_file",
        WINDOWS_SYSTEM_INFO = "windows_system_info",
        WINDOWS_TICK_COUNT = "windows_tick_count",
        WINDOWS_REGISTRY = "windows_registry",
        WINDOWS_POWER = "windows_power",
    }
}

open_text! {
    /// Why a reading is missing: `no_window`, `not_present`, `no_driver`, `access_denied`,
    /// `incomplete`, `out_of_range`, `read_failed` or `system_default`. New ones can appear
    /// within format 2.
    Reason {
        NO_WINDOW = "no_window",
        NOT_PRESENT = "not_present",
        NO_DRIVER = "no_driver",
        ACCESS_DENIED = "access_denied",
        INCOMPLETE = "incomplete",
        OUT_OF_RANGE = "out_of_range",
        READ_FAILED = "read_failed",
        SYSTEM_DEFAULT = "system_default",
    }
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

/// One reading. `measured` and `estimated` carry a value, and a measured zero is a real reading.
/// `unavailable` means that the collector has no valid value, and says why.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Metric<T> {
    Measured {
        value: T,
        unit: Unit,
        source: Source,
        observed_at_unix_ms: u64,
        /// Only for a rate. The value covers the time from here to `observed_at_unix_ms`.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[schema(nullable = false)]
        window_start_unix_ms: Option<u64>,
    },
    Estimated {
        value: T,
        unit: Unit,
        source: Source,
        observed_at_unix_ms: u64,
        /// Only for a rate. The value covers the time from here to `observed_at_unix_ms`.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[schema(nullable = false)]
        window_start_unix_ms: Option<u64>,
    },
    Unavailable {
        unit: Unit,
        source: Source,
        attempted_at_unix_ms: u64,
        reason: Reason,
    },
}

/// The two number types of a reading.
pub trait Number {
    fn is_finite(&self) -> bool;
}

impl Number for u64 {
    fn is_finite(&self) -> bool {
        true
    }
}

impl Number for f64 {
    fn is_finite(&self) -> bool {
        f64::is_finite(*self)
    }
}

impl<T: Number> Metric<T> {
    // JSON cannot hold NaN or infinity. It would write null, and no reader accepts that.
    fn finite(self) -> Self {
        match self {
            Self::Measured {
                value,
                unit,
                source,
                observed_at_unix_ms,
                ..
            }
            | Self::Estimated {
                value,
                unit,
                source,
                observed_at_unix_ms,
                ..
            } if !value.is_finite() => {
                Self::unavailable(unit, source, observed_at_unix_ms, Reason::OUT_OF_RANGE)
            }
            metric => metric,
        }
    }

    pub fn measured(value: T, unit: Unit, source: Source, observed_at_unix_ms: u64) -> Self {
        Self::Measured {
            value,
            unit,
            source,
            observed_at_unix_ms,
            window_start_unix_ms: None,
        }
        .finite()
    }

    pub fn measured_over(value: T, unit: Unit, source: Source, window: SampleWindow) -> Self {
        Self::Measured {
            value,
            unit,
            source,
            observed_at_unix_ms: window.end_ms,
            window_start_unix_ms: Some(window.start_ms),
        }
        .finite()
    }

    pub fn estimated(value: T, unit: Unit, source: Source, observed_at_unix_ms: u64) -> Self {
        Self::Estimated {
            value,
            unit,
            source,
            observed_at_unix_ms,
            window_start_unix_ms: None,
        }
        .finite()
    }

    pub fn estimated_over(value: T, unit: Unit, source: Source, window: SampleWindow) -> Self {
        Self::Estimated {
            value,
            unit,
            source,
            observed_at_unix_ms: window.end_ms,
            window_start_unix_ms: Some(window.start_ms),
        }
        .finite()
    }
}

impl<T> Metric<T> {
    pub fn unavailable(
        unit: Unit,
        source: Source,
        attempted_at_unix_ms: u64,
        reason: Reason,
    ) -> Self {
        Self::Unavailable {
            unit,
            source,
            attempted_at_unix_ms,
            reason,
        }
    }
}

/// What a collector reads in one sample. The agent adds the rest of the snapshot. Without any
/// source it stays empty, which is a valid answer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Collected {
    pub device: DeviceFacts,
    pub metrics: Metrics,
    pub gpus: Vec<Gpu>,
}

/// Time since the last start of the machine, with and without sleep.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clocks {
    pub boot_ms: u64,
    pub awake_ms: u64,
}

impl Clocks {
    /// Reads the awake clock first, so that it can never be above the other one.
    pub fn read(
        awake: impl FnOnce() -> Option<Duration>,
        boot: impl FnOnce() -> Option<Duration>,
    ) -> Option<Self> {
        let awake_ms = awake()?.as_millis().try_into().ok()?;
        let boot_ms = boot()?.as_millis().try_into().ok()?;
        Some(Self { boot_ms, awake_ms })
    }
}

/// The part of the agent that depends on the system.
pub trait Collector {
    const PLATFORM: Platform;

    /// None means that a clock failed. Then there is no snapshot, and never a zero.
    fn clocks(&self) -> Option<Clocks>;

    /// Takes one sample, which lasts about one `SAMPLE_INTERVAL`.
    fn collect(&self) -> Collected;
}

pub fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Debug, PartialEq)]
pub enum ReadError {
    UnsupportedVersion(u32),
    // Without the cause: its text can repeat the input.
    Invalid,
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::UnsupportedVersion(version) => write!(
                f,
                "snapshot format {version} is not supported, only format {VERSION}"
            ),
            Self::Invalid => write!(f, "not a valid snapshot"),
        }
    }
}

impl std::error::Error for ReadError {}

impl Snapshot {
    pub fn read(json: &[u8]) -> Result<Self, ReadError> {
        #[derive(Deserialize)]
        struct Header {
            version: u32,
        }
        // Another version can have any other shape, so look at nothing else first.
        let header: Header = serde_json::from_slice(json).map_err(|_| ReadError::Invalid)?;
        if header.version != VERSION {
            return Err(ReadError::UnsupportedVersion(header.version));
        }
        serde_json::from_slice(json).map_err(|_| ReadError::Invalid)
    }
}

pub fn schema() -> Value {
    let mut types = Vec::new();
    Snapshot::schemas(&mut types);
    let mut schema = json!(Snapshot::schema());
    schema["$schema"] = json!("https://json-schema.org/draft/2020-12/schema");
    schema["title"] = json!("T3TH3R snapshot format 2");
    schema["properties"]["version"]["const"] = json!(VERSION);
    schema["properties"]["gpus"]["maxItems"] = json!(MAX_GPUS);
    schema["$defs"] = types
        .into_iter()
        .map(|(name, schema)| (name, json!(schema)))
        .collect();
    // utoipa writes references for an OpenAPI file. This schema stands alone.
    let text = schema
        .to_string()
        .replace("#/components/schemas/", "#/$defs/");
    serde_json::from_str(&text).expect("the text above is JSON")
}
