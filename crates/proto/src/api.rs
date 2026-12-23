//! What the hub answers to a program that asks for its machines.
//!
//! New fields and new words can come at any time. So a reader ignores a field that it does not know,
//! and accepts a word that it does not know. `null` means that there is no answer right now. A field
//! that is not there means that this hub does not know the question.

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeMap;
use utoipa::ToSchema;

/// A text with known words, to which new ones can come. The fields below write it out, because utoipa
/// cannot look behind another name.
pub type Word = Cow<'static, str>;

/// All machines that are paired, and what they have together.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Devices {
    /// The clock of the hub.
    pub now_ms: u64,
    pub hub_version: String,
    pub machines: Machines,
    pub totals: Totals,
    /// In the order in which they were paired.
    pub devices: Vec<Device>,
}

/// One machine of `Devices`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct OneDevice {
    /// The clock of the hub.
    pub now_ms: u64,
    pub device: Device,
}

/// How many machines are in each state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Machines {
    pub online: u64,
    pub stale: u64,
    pub offline: u64,
    pub paused: u64,
}

/// Sums over the machines that are online. Without such a machine a sum is null, and never 0.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Totals {
    /// The sum of `power` of the machines. Their scopes can differ.
    #[schema(required = true)]
    pub power: Option<Total>,
    /// Physical cores.
    #[schema(required = true)]
    pub cpu_cores: Option<Total>,
    #[schema(required = true)]
    pub apple_gpu_cores: Option<Total>,
    /// The number of GPUs outside Macs. A processor can contain one.
    #[schema(required = true)]
    pub other_gpus: Option<Total>,
    /// The memory that belongs to these GPUs alone.
    #[schema(required = true)]
    pub vram: Option<Total>,
    #[schema(required = true)]
    pub memory: Option<Total>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Total {
    #[schema(value_type = f64)]
    pub value: Value,
    /// See `unit` of `Metric`.
    pub unit: Cow<'static, str>,
    /// `estimated` if one part is, otherwise `measured`.
    pub status: Cow<'static, str>,
    /// The age of the oldest part. Hardware has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub age_ms: Option<u64>,
    pub sources: Vec<Cow<'static, str>>,
    /// How many machines are in the sum.
    pub machines: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Device {
    /// Stays the same for good, also after another pairing.
    pub id: String,
    pub name: String,
    /// `online`: the newest sample is less than 5 seconds old. `stale`: less than 60 seconds, or the
    /// hub itself has run for less than that. `offline`: everything else, and then only the hardware
    /// is here.
    pub state: Cow<'static, str>,
    /// The time of the newest sample by the clock of the hub.
    #[schema(required = true)]
    pub last_seen_ms: Option<u64>,
    /// `unsupported_version`: the agent needs an update. `wrong_clock`: the time of day of the
    /// machine is wrong by more than a minute. That makes no reading wrong.
    pub problems: Vec<Cow<'static, str>>,
    #[schema(required = true)]
    pub agent_version: Option<String>,
    /// `macos`, `windows` or `linux`.
    #[schema(required = true)]
    pub platform: Option<Cow<'static, str>>,
    pub facts: Facts,
    /// By the names of snapshot format 2, which `t3th3r schema` explains. Free memory is
    /// `memory_total` minus `memory_used`.
    pub metrics: BTreeMap<Cow<'static, str>, Metric>,
    pub gpus: Vec<Gpu>,
    /// The key of the GPU with the most memory of its own.
    #[schema(required = true)]
    pub main_gpu: Option<String>,
    #[schema(required = true)]
    pub power: Option<Power>,
}

/// What the machine is. A fact is null when nobody knows it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Facts {
    #[schema(required = true)]
    pub os_version: Option<Fact>,
    #[schema(required = true)]
    pub model: Option<Fact>,
    #[schema(required = true)]
    pub cpu_name: Option<Fact>,
    /// `laptop` or `desktop`.
    #[schema(required = true)]
    pub form_factor: Option<Fact>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Fact {
    pub value: String,
    pub source: Cow<'static, str>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Gpu {
    /// `apple`, or the PCI address on Windows.
    pub key: String,
    #[schema(required = true)]
    pub name: Option<Fact>,
    /// By the names of snapshot format 2. `busiest_engine_usage` and `active_residency` say how much
    /// of the time the GPU was busy. They do not say how much more it could do. Free memory is
    /// `vram_total` minus `vram_used`.
    pub metrics: BTreeMap<Cow<'static, str>, Metric>,
}

/// One reading, or the reason why there is none.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Metric {
    /// `measured` and `estimated` have a value. `unavailable` has a reason.
    pub status: Cow<'static, str>,
    /// Whole for bytes, counts and levels. The others have at most two decimals.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = f64)]
    pub value: Option<Value>,
    /// `no_window`, `not_present`, `no_driver`, `access_denied`, `incomplete`, `out_of_range`,
    /// `read_failed` or `system_default`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub reason: Option<Cow<'static, str>>,
    /// `percent`, `count`, `bytes`, `seconds`, `watts`, `celsius`, `rpm` or `level`.
    pub unit: Cow<'static, str>,
    /// The system interface that it comes from, such as `macos_smc` or `windows_pdh`.
    pub source: Cow<'static, str>,
    /// How old it is at `now_ms`. Hardware has no age.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub age_ms: Option<u64>,
    /// Whether somebody should look at it. The hub decides that for `cpu_usage` and `memory_used`
    /// from 90%, `temperature` from 85 °C, `thermal_state` from 2 and `memory_pressure` from 1.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub high: bool,
}

/// What a machine draws, as far as somebody measures it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Power {
    #[schema(value_type = f64)]
    pub value: Value,
    /// Always `watts`.
    pub unit: Cow<'static, str>,
    /// `measured` only for the whole machine.
    pub status: Cow<'static, str>,
    /// The age of the oldest part.
    pub age_ms: u64,
    pub sources: Vec<Cow<'static, str>>,
    /// What the watts contain: `machine`, `chip`, `processor_and_gpus`, `processor` or `gpus`.
    pub scope: Cow<'static, str>,
}

/// Bytes, counts and levels are whole numbers. The others have at most two decimals. utoipa takes this
/// name for any JSON, so each field says that it is a number.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Whole(u64),
    Real(f64),
}
