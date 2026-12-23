//! What the hub answers to a program that asks for its machines.
//!
//! New fields and new words can come at any time. So a reader ignores a field that it does not know,
//! and accepts a word that it does not know. `null` means that there is no answer right now. A field
//! that is not there means that this hub does not know the question.

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeMap;

/// A text with known words, to which new ones can come.
pub type Word = Cow<'static, str>;

/// All machines that are paired, and what they have together.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Devices {
    /// The clock of the hub.
    pub now_ms: u64,
    pub hub_version: String,
    pub machines: Machines,
    pub totals: Totals,
    /// In the order in which they were paired.
    pub devices: Vec<Device>,
}

/// How many machines are in each state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Machines {
    pub online: u64,
    pub stale: u64,
    pub offline: u64,
    pub paused: u64,
}

/// Sums over the machines that are online. Without such a machine a sum is null, and never 0.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Totals {
    /// The sum of `power` of the machines. Their scopes can differ.
    pub power: Option<Total>,
    /// Physical cores.
    pub cpu_cores: Option<Total>,
    pub apple_gpu_cores: Option<Total>,
    /// The number of GPUs outside Macs. A processor can contain one.
    pub other_gpus: Option<Total>,
    /// The memory that belongs to these GPUs alone.
    pub vram: Option<Total>,
    pub memory: Option<Total>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Total {
    pub value: Value,
    /// See [`Metric::unit`].
    pub unit: Word,
    /// `estimated` if one part is, otherwise `measured`.
    pub status: Word,
    /// The age of the oldest part. Hardware has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub age_ms: Option<u64>,
    pub sources: Vec<Word>,
    /// How many machines are in the sum.
    pub machines: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Device {
    /// Stays the same for good, also after another pairing.
    pub id: String,
    pub name: String,
    /// `online`: the newest sample is less than 5 seconds old. `stale`: less than 60 seconds, or the
    /// hub itself has run for less than that. `offline`: everything else, and then only the hardware
    /// is here.
    pub state: Word,
    /// The time of the newest sample by the clock of the hub.
    pub last_seen_ms: Option<u64>,
    /// `unsupported_version`: the agent needs an update. `wrong_clock`: the time of day of the
    /// machine is wrong by more than a minute. That makes no reading wrong.
    pub problems: Vec<Word>,
    pub agent_version: Option<String>,
    /// `macos`, `windows` or `linux`.
    pub platform: Option<Word>,
    pub facts: Facts,
    /// By the names of snapshot format 2.
    pub metrics: BTreeMap<Word, Metric>,
    pub gpus: Vec<Gpu>,
    /// The key of the GPU with the most memory of its own.
    pub main_gpu: Option<String>,
    pub power: Option<Power>,
}

/// What the machine is. A fact is null when nobody knows it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Facts {
    pub os_version: Option<Fact>,
    pub model: Option<Fact>,
    pub cpu_name: Option<Fact>,
    /// `laptop` or `desktop`.
    pub form_factor: Option<Fact>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fact {
    pub value: String,
    pub source: Word,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Gpu {
    /// `apple`, or the PCI address on Windows.
    pub key: String,
    pub name: Option<Fact>,
    pub metrics: BTreeMap<Word, Metric>,
}

/// One reading, or the reason why there is none.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Metric {
    /// `measured` and `estimated` have a value. `unavailable` has a reason.
    pub status: Word,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Word>,
    /// `percent`, `count`, `bytes`, `seconds`, `watts`, `celsius`, `rpm` or `level`.
    pub unit: Word,
    /// The system interface that it comes from.
    pub source: Word,
    /// How old it is at `now_ms`. Hardware has no age.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub age_ms: Option<u64>,
    /// Whether somebody should look at it. The hub decides that for `cpu_usage` and `memory_used`
    /// from 90%, `temperature` from 85 °C, `thermal_state` from 2 and `memory_pressure` from 1.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub high: bool,
}

/// What a machine draws, as far as somebody measures it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Power {
    pub value: Value,
    /// Always `watts`.
    pub unit: Word,
    /// `measured` only for the whole machine.
    pub status: Word,
    /// The age of the oldest part.
    pub age_ms: u64,
    pub sources: Vec<Word>,
    /// What the watts contain: `machine`, `chip`, `processor_and_gpus`, `processor` or `gpus`.
    pub scope: Word,
}

/// Bytes, counts and levels are whole numbers. The others have at most two decimals.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Whole(u64),
    Real(f64),
}
