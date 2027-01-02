//! Snapshot format 2. Within this format, only add: never rename, retype, remove or change a meaning.
//!
//! A collector can only use the known sources, reasons and form factors, not a text of its own:
//!
//! ```compile_fail
//! t3th3r_proto::v2::Source("future".into());
//! ```

use crate::api;
use serde::de::{Error, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};
use utoipa::{PartialSchema, ToSchema};

mod ingest;
mod programs;
mod sampling;
mod servers;
mod table;
mod usage;

pub use ingest::{Agg, Bucket, Ingest, PairRequest, Paired, Problem, Status, Stored};
pub use programs::{
    MAX_PROGRAMS, Pass, Process, ProgramList, Programs, checked, clean_name, is_hidden,
};
pub use sampling::{Clocks, Collected, Collector, Held, Moment, Previous, SampleWindow};
pub use servers::{LoadedModel, MAX_MODELS, MAX_SERVERS, Server, Servers, clean_model};
pub use table::{Entry, GpuMetrics, MAX_WHOLE, Metrics, Reading, WITHOUT_HISTORY, violations};
pub use usage::{UsageDay, UsageProblem, UsageReport, UsageSource, UsageStored};

pub const VERSION: u32 = 2;

/// A collector that finds more reports only these and gives `gpu_count` as `incomplete`.
pub const MAX_GPUS: usize = 64;

/// The largest one so far needs less than half of this. A list in an unknown field can take up to
/// about 70 times its own size while a reader looks at it, so no reader takes more. A bucket has the
/// same limit.
pub const MAX_SNAPSHOT_BYTES: usize = 256 * 1024;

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
    /// The programs that use the most. The field is absent if this agent does not list programs.
    #[serde(
        default,
        deserialize_with = "programs::read",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    pub programs: Option<Programs>,
    /// The model servers on this machine. The field is absent if the agent did not look for them.
    #[serde(
        default,
        deserialize_with = "servers::read",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(nullable = false)]
    pub servers: Option<Servers>,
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

/// The same text as in JSON.
impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.serialize(f)
    }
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

/// The same text as in JSON.
impl fmt::Display for Unit {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.serialize(f)
    }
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

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str(&self.0)
            }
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
        MACOS_LIBPROC = "macos_libproc",
        WINDOWS_PDH = "windows_pdh",
        WINDOWS_D3DKMT = "windows_d3dkmt",
        WINDOWS_NVML = "windows_nvml",
        WINDOWS_MEMORY = "windows_memory",
        WINDOWS_PAGE_FILE = "windows_page_file",
        WINDOWS_SYSTEM_INFO = "windows_system_info",
        WINDOWS_TICK_COUNT = "windows_tick_count",
        WINDOWS_REGISTRY = "windows_registry",
        WINDOWS_POWER = "windows_power",
        WINDOWS_PROCESS_LIST = "windows_process_list",
    }
}

open_text! {
    /// Why a reading is missing: `no_window`, `not_present`, `no_driver`, `access_denied`,
    /// `incomplete`, `out_of_range`, `read_failed`, `system_default`, `switched_off` or `not_yet`.
    /// New ones can appear within format 2.
    Reason {
        NO_WINDOW = "no_window",
        NOT_PRESENT = "not_present",
        NO_DRIVER = "no_driver",
        ACCESS_DENIED = "access_denied",
        INCOMPLETE = "incomplete",
        OUT_OF_RANGE = "out_of_range",
        READ_FAILED = "read_failed",
        SYSTEM_DEFAULT = "system_default",
        SWITCHED_OFF = "switched_off",
        NOT_YET = "not_yet",
    }
}

open_text! {
    /// Whose programs can be in a list: those of the `account` that runs the agent, or all of the
    /// `machine`. New ones can appear within format 2.
    Scope {
        ACCOUNT = "account",
        MACHINE = "machine",
    }
}

open_text! {
    /// The kind of a model server: `ollama`, `lm_studio`, or `unknown` for a port that somebody added and on
    /// which no server has said who it is. New ones can appear within format 2. Each has 1 to 32 characters from
    /// `a-z`, `0-9` and `_`.
    ServerKind {
        UNKNOWN = "unknown",
        OLLAMA = "ollama",
        LM_STUDIO = "lm_studio",
    }
}

open_text! {
    /// How a model server answers:
    ///
    /// - `up`: the last question for the loaded models got its answer.
    /// - `loading`: that answer does not come, but the server still says who it is. Most likely it is loading
    ///   a model, or busy with one.
    /// - `no_answer`: no connection, no answer in time, or an answer that broke off.
    /// - `bad_answer`: it answers, but with an error, or in a way that this agent cannot read.
    ///
    /// New ones can appear within format 2, with the same characters as a kind. A reader that does not know one
    /// takes it as "the server is there, and nobody knows more". The models of that server still count.
    ServerState {
        UP = "up",
        LOADING = "loading",
        NO_ANSWER = "no_answer",
        BAD_ANSWER = "bad_answer",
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
    fn as_f64(&self) -> f64;
    fn value(&self) -> api::Value;
}

impl Number for u64 {
    fn is_finite(&self) -> bool {
        true
    }

    /// Exact up to 2^53, and no whole number of this format is larger.
    fn as_f64(&self) -> f64 {
        *self as f64
    }

    fn value(&self) -> api::Value {
        api::Value::Whole(*self)
    }
}

impl Number for f64 {
    fn is_finite(&self) -> bool {
        f64::is_finite(*self)
    }

    fn as_f64(&self) -> f64 {
        *self
    }

    fn value(&self) -> api::Value {
        api::Value::Real(*self)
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

// Two habits of serde could fill the memory of a reader. It also takes an object without its names,
// as a list of values, so a short message can hold very many good items. And its error repeats a
// text that stands in the wrong place, up to six times as long. So a snapshot, an ingest and the
// answers of model servers are only read with these functions.

/// Reads an object only with the names of its fields. The object can be long, so a field for a
/// number needs `read_number`.
pub fn read_object<'a, T: Deserialize<'a>>(json: &'a [u8]) -> Result<T, ReadError> {
    if !json.trim_ascii_start().starts_with(b"{") {
        return Err(ReadError::Invalid);
    }
    serde_json::from_slice(json).map_err(|_| ReadError::Invalid)
}

/// The same with a limit, so that no error can get long.
pub fn read_short_object<'a, T: Deserialize<'a>>(json: &'a [u8]) -> Result<T, ReadError> {
    if json.len() > MAX_SNAPSHOT_BYTES {
        return Err(ReadError::Invalid);
    }
    read_object(json)
}

fn read_number<'de, D: Deserializer<'de>, T: Deserialize<'de>>(json: D) -> Result<T, D::Error> {
    // No u64 has more digits.
    read_short(json, 20)
}

fn read_short<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    json: D,
    limit: usize,
) -> Result<T, D::Error> {
    let value = <&RawValue>::deserialize(json)?.get();
    if value.len() > limit {
        return Err(D::Error::custom("too long"));
    }
    serde_json::from_str(value).map_err(D::Error::custom)
}

/// The field `status` of an object, as it stands in the JSON. An enum with a tag would keep all other fields in
/// memory first.
fn read_status(json: &[u8]) -> Option<&str> {
    #[derive(Deserialize)]
    struct Header<'a> {
        #[serde(borrow)]
        status: &'a RawValue,
    }
    let header: Header = read_short_object(json).ok()?;
    Some(header.status.get())
}

/// Gives each item of a list to `take`, and keeps none. So a list with a million of them cannot fill the
/// memory of the reader.
pub fn read_items<'de, D: Deserializer<'de>>(
    json: D,
    take: impl FnMut(&'de [u8]),
) -> Result<(), D::Error> {
    struct Items<F>(F);
    impl<'de, F: FnMut(&'de [u8])> Visitor<'de> for Items<F> {
        type Value = ();

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a list")
        }

        /// Without this the error would repeat the text.
        fn visit_str<E: Error>(self, _: &str) -> Result<(), E> {
            Err(E::custom("a text instead of a list"))
        }

        fn visit_seq<A: SeqAccess<'de>>(mut self, mut list: A) -> Result<(), A::Error> {
            while let Some(item) = list.next_element::<&RawValue>()? {
                self.0(item.get().as_bytes());
            }
            Ok(())
        }
    }
    // Not `deserialize_seq`, which never calls `visit_str`.
    json.deserialize_any(Items(take))
}

impl Snapshot {
    pub fn read(json: &[u8]) -> Result<Self, ReadError> {
        #[derive(Deserialize)]
        struct Header {
            #[serde(deserialize_with = "read_number")]
            version: u32,
        }
        // Another version can have any other shape, so look at nothing else first.
        let header: Header = read_object(json)?;
        if header.version != VERSION {
            return Err(ReadError::UnsupportedVersion(header.version));
        }
        read_short_object(json)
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
