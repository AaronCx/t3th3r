//! What the hub answers to a program that asks for its machines.
//!
//! New fields and new words can come at any time. So a reader ignores a field that it does not know,
//! and accepts a word that it does not know. `null` means that there is no answer right now. A field
//! that is not there means that this hub does not know the question.

use crate::date::Date;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use utoipa::openapi::schema::{Array, ArrayBuilder};
use utoipa::{PartialSchema, ToSchema};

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
    /// The price of today, by the day of the hub computer. The hub reads it with each sum of the energy, once
    /// a minute. It is null if no price counts today, until the first sum after a start of the hub, and if the
    /// hub could not read it.
    ///
    /// A cost in cents is the value of `power` or `energy_today` times `cents_per_kwh`, divided by 1,000. For
    /// `power` that is the cost of an hour. **It is at least that much, also when their `status` is
    /// `measured`,** because the loss in the power supply is not in it.
    #[schema(required = true)]
    pub price: Option<Price>,
    /// What somebody should look at now. They are in the order of `devices`, and at most four are of one
    /// machine: `stale` or `offline`, then `heat`, then `memory_pressure`, then `server_down`.
    #[serde(default)]
    #[schema(required = true)]
    pub alerts: Vec<Alert>,
    /// In the order in which they were paired.
    pub devices: Vec<Device>,
}

/// What electricity costs, the same for all machines.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Price {
    /// US cents for a kilowatt-hour, with at most four decimals.
    pub cents_per_kwh: f64,
    /// The date from which it counts, such as `2026-01-01`. It counts for whole days.
    pub from: String,
}

/// One thing that somebody should look at. It is here for as long as it lasts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Alert {
    /// `stale` and `offline`: the `state` of a desktop that should be on. A laptop has no such alert, and
    /// neither has a machine that was paired with `--may-sleep`, or one of which nobody knows the
    /// `form_factor`. They also wait until the hub could hear the machine for 60 seconds: after its own
    /// start, sleep or hang, after a step that it could not store, and after the pairing. A machine that
    /// becomes silent in a pause is only an alert when it is offline.
    ///
    /// `heat`: `thermal_state` is 2 or more. `memory_pressure`: the metric with this name is 2 or more. Both
    /// last until all samples of 60 seconds were lower, until nobody knows a value for 60 seconds, or until
    /// a pause.
    ///
    /// `server_down`: at least one model server whose port somebody has added on this machine has had the
    /// state `no_answer` for 5 minutes. It is one alert for all of them. It ends as soon as they have another
    /// state, with a pause, if the machine says `switched_off`, and if the hub has heard nothing about the port
    /// for 60 seconds.
    pub kind: Cow<'static, str>,
    /// The `id` of the machine.
    pub device: String,
    /// `last_seen_ms` of the machine for `stale` and `offline`, or the last message of a pause if it became
    /// silent in it. For `heat` and `memory_pressure` the first sample that was so high. It is null if that was
    /// the first one that the hub got at all, or the first one after a minute without a value or after a pause.
    /// Then it began at an unknown time before.
    ///
    /// For `server_down` it is the earliest of these times: for each server when it last said which models are
    /// loaded, or its first sample with `no_answer` if it never did. It is null if the hub knew nothing about
    /// such a port before that sample, as after a start of the hub, after a pause, or after a minute without a
    /// word about the port.
    #[schema(required = true)]
    pub since_ms: Option<u64>,
    /// Only for `server_down`: the ports of the servers that are down. One of them can be missing in `servers`
    /// of the machine for up to a minute, for example after its agent has started again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(max_items = 16)]
    pub ports: Vec<u16>,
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

/// Sums over the machines that are online, and `energy_today` over all of them. Without a machine to add
/// up a sum is null, and never 0.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Totals {
    /// The sum of `power` of the machines. Their scopes can differ.
    #[schema(required = true)]
    pub power: Option<Total>,
    /// The sum of `energy_today` of the machines, also of those that are off now. It has no `covered_ms`,
    /// because each machine has its own.
    #[schema(required = true)]
    pub energy_today: Option<Total>,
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
    /// What the model servers do together. Without it the hub is older than this field.
    #[schema(required = true, nullable = false)]
    pub servers: Option<ServerTotal>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Total {
    #[schema(value_type = f64)]
    pub value: Value,
    /// See `unit` of `Metric`. The one of `energy_today` is `watt_hours`.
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
    /// Only for `energy_today`: see `since_ms` of `Energy`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub since_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Device {
    /// Stays the same for good, also after another pairing.
    pub id: String,
    pub name: String,
    /// `paused`: somebody has paused the agent, and it said so less than 5 seconds ago. `online`: the newest
    /// sample is less than 5 seconds old. `stale`: less than 60 seconds, or the hub could not hear the
    /// machine for that long, because the hub itself was away or has just paired it. `offline`: everything
    /// else. A machine that is paused or offline has only its hardware and `energy_today` here. That is also
    /// so for one that became silent in a pause.
    pub state: Cow<'static, str>,
    /// The time of the newest sample by the clock of the hub. It is null if the hub does not know it.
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
    #[schema(required = true)]
    pub energy_today: Option<Energy>,
    /// It is null while the machine is offline or paused, and if it sends no list that the hub can read, such
    /// as an older agent.
    #[schema(required = true)]
    pub programs: Option<Programs>,
    /// The model servers of the machine. It is null while the machine is offline or paused, until its first sample
    /// after a start of the hub, and if its agent sends no list that the hub can read, such as an older one. So
    /// only a machine that has readings here and no servers needs a newer agent.
    #[schema(required = true)]
    pub servers: Option<Servers>,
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
    /// from 90%, `temperature` from 85 °C, and `thermal_state` and `memory_pressure` from 2.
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

/// What a machine has used since midnight, as far as somebody measured it. The hub adds it up again once a
/// minute.
///
/// **It is a lower bound.** Time without a sample is not in it, and neither are the parts of the machine that
/// nobody measures. It has one scope for the whole day, as in `Power`: the largest one that had a value
/// today. The processor and each GPU count for themselves, so one goes on
/// while another one has no value. If two steps are in the same 10 seconds, for example because somebody has
/// set the clock of the hub computer back, this has the least that they can have used.
///
/// It is null if nobody measured any watts today, after a sum that failed, and if the machine has sent more
/// steps than an agent has in a day. It is also null for about a minute after midnight, and for about a minute
/// after the agent of a new machine has started, until a sum finds its first steps.
///
/// The hub knows the time of a step of 10 seconds only from the request that brought it. If requests were
/// late at midnight, up to a minute from before it can be in here, or more if the hub computer slept. If the
/// clock of that computer was fast before midnight and somebody has corrected it, as much time as it was
/// wrong can be in here.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Energy {
    #[schema(value_type = f64)]
    pub value: Value,
    /// Always `watt_hours`.
    pub unit: Cow<'static, str>,
    /// `measured` only for the whole machine, as in `Power`.
    pub status: Cow<'static, str>,
    /// The time since the hub added it up.
    pub age_ms: u64,
    pub sources: Vec<Cow<'static, str>>,
    /// The last midnight in the time zone of the hub computer.
    pub since_ms: u64,
    /// How much of the time since then is in the value. A sleep, a pause and every other time without a
    /// sample is not. If the processor and the GPUs have different times, this is the shortest one. A
    /// processor or GPU that had no value at all since midnight is missing in the value, and this does not
    /// show it.
    pub covered_ms: u64,
    /// What the value contains, as in `Power`. `processor` on a machine with a GPU means that the GPU is
    /// missing. If only one of several GPUs is missing, nothing here shows it.
    pub scope: Cow<'static, str>,
}

/// The programs of a machine that use the most, or the reason why there is no list. The names can tell
/// something about the person who uses the machine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Programs {
    /// `measured` has the two lists. `unavailable` has a reason.
    pub status: Cow<'static, str>,
    /// `no_window`, `read_failed`, or `switched_off` if somebody does not want to send the list.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub reason: Option<Cow<'static, str>>,
    /// `macos_libproc` or `windows_process_list`.
    pub source: Cow<'static, str>,
    /// Whose programs can be in the lists: `account` for those of the account that runs the agent, `machine`
    /// for all of them.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub scope: Option<Cow<'static, str>>,
    /// How old the lists are at `now_ms`, or the last try. They can be older than the other readings.
    pub age_ms: u64,
    /// The CPU usage is the average of so much time.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub window_ms: Option<u64>,
    /// The programs with the highest CPU usage, 5 at most, in the order of the agent.
    #[schema(max_items = 5)]
    pub by_cpu: Vec<Program>,
    /// The programs with the most memory, 5 at most, in the order of the agent.
    #[schema(max_items = 5)]
    pub by_memory: Vec<Program>,
}

/// All processes with one name.
// Its own `Debug` leaves the name out, so that it cannot get into a log.
#[derive(Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Program {
    /// It has 1 to 64 characters, without control characters and without those that Unicode calls invisible.
    /// Spaces between others and the signs that join two letters in some languages stay.
    pub name: String,
    /// 100 means that all processors of the machine are full.
    pub cpu_percent: f64,
    pub memory_bytes: u64,
}

impl fmt::Debug for Program {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("Program")
            .field("cpu_percent", &self.cpu_percent)
            .field("memory_bytes", &self.memory_bytes)
            .finish_non_exhaustive()
    }
}

/// The model servers of all machines that are online.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ServerTotal {
    /// How many of these machines have a list. The sum says nothing about the others.
    pub machines: u64,
    pub sum: ServerSum,
}

/// The model servers of a machine, or the reason why there is no list. The names of the models can tell what
/// somebody works on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Servers {
    /// `measured` has a list. If that is empty, the agent looked and found none. `unavailable` has a reason.
    pub status: Cow<'static, str>,
    /// `switched_off`: somebody does not want to send them. `not_yet`: the agent has just started, or is just
    /// back from a sleep or a pause. `read_failed`: the part of the agent that asks has ended.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub reason: Option<Cow<'static, str>>,
    /// What these servers do together.
    pub sum: ServerSum,
    /// In the order of the agent, 16 at most. No server moves because its state changes.
    #[schema(max_items = 16)]
    pub list: Vec<Server>,
}

/// What several model servers do together. A server that does not say something is never a 0 in it. A port of
/// the kind `unknown` is not in it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct ServerSum {
    /// `busy`: at least one answer runs. `idle`: every server with a loaded model says that none runs.
    /// `unknown`: a server does not say it, or none has a model.
    pub work: Cow<'static, str>,
    /// How many answers run now. It is null with `unknown`.
    #[schema(required = true)]
    pub streams: Option<Count>,
    /// How many models are loaded. An agent sends 32 for its machine at most, and with so many it is `at_least`.
    /// It is null if nobody knows one and a server does not say it, and without a server. Then a port of the kind
    /// `unknown` can still be in a list.
    #[schema(required = true)]
    pub models: Option<Count>,
    /// How many models are on the disks. It is null as `models` is.
    #[schema(required = true)]
    pub on_disk: Option<Count>,
    /// How many servers are `is_silent`.
    pub silent: u64,
    /// The kinds of those servers, each one once and in the order of the list.
    pub silent_kinds: Vec<Cow<'static, str>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Count {
    pub value: u64,
    /// Whether there can be more, because a server does not say it, or because a machine has 32 models here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub at_least: bool,
}

/// One port of a machine on which a model server is, or should be.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Server {
    /// `ollama`, `lm_studio`. `unknown`: somebody has added this port, and no server there has said who it is.
    pub kind: Cow<'static, str>,
    pub port: u16,
    /// `up`: it says which models are loaded. `loading`: it does not say it now, because it loads a model or is
    /// busy with one. `no_answer`: it does not answer, or it was `loading` for 5 minutes. `bad_answer`: it
    /// answers with an error, or in a way that the agent cannot read. Any other word: it is there.
    pub state: Cow<'static, str>,
    /// Whether somebody has put this port on the list of the agent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_added: bool,
    /// Whether somebody should look at it. The hub decides that: now with the states `no_answer` and
    /// `bad_answer`. It is no alert.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub attention: bool,
    /// Whether answers can run there of which nobody knows. That is so for each server that does not say
    /// `streams`, but not for one that is `up` without a model, and not for the kind `unknown`. It does not mean
    /// that the server is down.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_silent: bool,
    /// It is absent if the server does not say it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub version: Option<String>,
    /// The version from which on this kind of server says more, if this one is older and one of `models` has no
    /// `memory_bytes`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub more_from: Option<Cow<'static, str>>,
    /// The time since it last said which models are loaded. It is absent if it never said it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub age_ms: Option<u64>,
    /// How many models are on the disk. It is absent if the server does not say it, and with any other state
    /// than `up` if `age_ms` is 60,000 or more.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub on_disk: Option<u64>,
    /// How many answers run now. It is null if the server does not say it. No agent sends it yet.
    #[schema(required = true)]
    pub streams: Option<u64>,
    /// The models that are loaded, in the order of their names. An empty list says that none is. But if all
    /// servers of the machine together have 32 here, more can be loaded, also on one with an empty list. It is
    /// null if nobody knows it: with `up` they are always here, and with any other state for a minute after the
    /// server last named one.
    #[schema(required = true, max_items = 32)]
    pub models: Option<Vec<Model>>,
}

/// A model that is loaded.
// Its own `Debug` leaves the name out, so that it cannot get into a log.
#[derive(Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Model {
    /// It has 1 to 128 bytes and no invisible letters. Of a path it is only the last part.
    pub name: String,
    /// It is absent if the server does not say it, or not reliably. A part of it can lie outside of the graphics
    /// memory.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub memory_bytes: Option<u64>,
    /// The most tokens that fit into it, not those that are in use.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub context: Option<u64>,
}

impl fmt::Debug for Model {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("Model")
            .field("memory_bytes", &self.memory_bytes)
            .field("context", &self.context)
            .finish_non_exhaustive()
    }
}

/// Bytes, counts and levels are whole numbers. The others have at most two decimals. utoipa takes this
/// name for any JSON, so each field says that it is a number.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Whole(u64),
    Real(f64),
}

/// The past of one machine, from `from_ms` to `to_ms`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct History {
    /// The `id` of the machine.
    pub device: String,
    /// The beginning of the first step. That can be up to one step before the range that was asked
    /// for, and up to 10 seconds before it for the steps of one second.
    pub from_ms: u64,
    /// The clock of the hub, which is the end of the range.
    pub to_ms: u64,
    /// The time between two points. With 1,000 a point is one sample. Where the hub missed some, it is the
    /// stored step of 10 seconds that has them. It is left out if a late request has put samples from before
    /// and after a break into it, or if somebody has set the clock of the hub by more than a minute since
    /// then.
    pub step_ms: u64,
    /// In the order of the metrics in the question, and then by GPU. A metric without a value in this
    /// time has no series.
    pub series: Vec<Series>,
    /// When nobody measured the machine, the oldest first. A break is longer than 5 seconds and at least
    /// half a step long. These are the newest 1,000 at most. The time before the first sample of a
    /// machine is no break, but one that never sent a sample has `no_data` for the whole range. A break
    /// that began more than 8 days ago is not in the list once the machine is back. Then the lines only
    /// begin later.
    pub breaks: Vec<Break>,
}

/// One metric from one source. A metric with another source, unit or status has another series, which
/// begins where this one ends. They belong to one line in a chart only if it shows the difference.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Series {
    /// By the names of snapshot format 2, or `power` for what the machine draws.
    pub metric: Cow<'static, str>,
    /// The key of the GPU. It is null for a metric of the whole machine.
    #[schema(required = true)]
    pub gpu: Option<String>,
    /// Only `power` can have more than one.
    pub sources: Vec<Cow<'static, str>>,
    /// See `unit` of `Metric`.
    pub unit: Cow<'static, str>,
    /// `measured` or `estimated`.
    pub status: Cow<'static, str>,
    /// Only for `power`. It is the same for the whole answer. See `scope` of `Power`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub scope: Option<Cow<'static, str>>,
    #[schema(schema_with = pieces)]
    pub pieces: Vec<Vec<Point>>,
}

/// One point of a line. The first number is its time in seconds after `from_ms`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Point {
    /// Many samples: the time, the value, the lowest and the highest one.
    Step([Value; 4]),
    /// One sample or a sum: the time and the value.
    Sample([Value; 2]),
}

/// utoipa cannot say how long an inner list is.
fn pieces() -> Array {
    let numbers = ArrayBuilder::new().items(f64::schema());
    let point = numbers.min_items(Some(2)).max_items(Some(4));
    let piece = ArrayBuilder::new().items(point).min_items(Some(1));
    let text = "Lines without a hole. Never join two of them, because nobody measured the time between \
        them.\n\nA point is `[seconds after from_ms, value, lowest, highest]`. Its time is the middle of \
        its step, or of the part of the step before `to_ms`. If `step_ms` is 1,000, it is the time of the \
        sample, and for a stored step the middle between its first and its last sample. The value is the \
        average of all samples, and for a `level` the highest one. A point with only two numbers is one \
        sample, or a sum of the watts of more than one part. Bytes, counts, levels and rpm are whole \
        numbers. The others have at most two decimals.";
    ArrayBuilder::new()
        .items(piece)
        .description(Some(text))
        .build()
}

/// A time in which nobody measured the machine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Break {
    /// `restarted`: the machine was started again. `stopped`: only its agent was. `paused`: somebody
    /// paused the agent. `asleep`: the machine slept. `missing`: it was awake and nobody measured it.
    /// `no_data`: nothing newer has arrived. The machine can be off, asleep, away or still paused, or it
    /// still has to send the rest. If more than one is true, this is the first one in this order. A break
    /// that ends in the last 10 seconds before the agent stops can have the kind `stopped` or `restarted`
    /// too.
    pub kind: Cow<'static, str>,
    /// The time of the last sample before it, or `from_ms` of the answer if it began earlier. For more than
    /// 5 minutes only stored samples count, and the last one of them can be 20 seconds older. For a short
    /// break that is `missing` it can be wrong by up to 5 seconds.
    pub from_ms: u64,
    pub to_ms: u64,
    /// The whole length, also of the part before `from_ms`.
    pub ms: u64,
}

/// The tokens of each day in the last 53 weeks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Usage {
    /// The clock of the hub.
    pub now_ms: u64,
    /// Today in the time zone of the hub computer. It is not over, so it is never in `days`.
    #[schema(value_type = String)]
    pub today: Date,
    /// The first day of the 53 weeks. Each of them begins on a Sunday, and today is in the last one.
    #[schema(value_type = String)]
    pub from: Date,
    /// The sum of `days`. It is null if nobody has counted a day.
    #[schema(required = true)]
    pub tokens: Option<u64>,
    /// Whether nothing is missing from `from` until yesterday. Otherwise it is at least `tokens`. A source whose
    /// `state` is `none` or `does_not_count` is not missing.
    pub is_exact: bool,
    /// Always `claude_code`, `codex` and `own_models`, in this order.
    pub sources: Vec<UsageSource>,
    /// Every day with a number of at least one source, the oldest first. **A day that is not here is not a 0:** nobody
    /// has counted it.
    pub days: Vec<UsageDay>,
}

/// Who counts tokens.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct UsageSource {
    /// `claude_code`: each machine counts its own sessions. `codex`: OpenAI counts a whole account, and one machine
    /// asks for it. `own_models`: the model servers of the machines.
    pub source: Cow<'static, str>,
    /// `counts`: it has days here, or the hub waits for some. `none`: neither of them. `does_not_count`: the hub
    /// cannot count it yet. `other_account`: the last answer of Codex had less than half of the tokens of
    /// the one before. So the hub keeps the days that it has and takes no new ones, until somebody runs
    /// `t3th3r hub usage forget codex`.
    pub state: Cow<'static, str>,
    /// The first day that it has counted. It can be earlier than `from`.
    #[schema(required = true, value_type = Option<String>)]
    pub since: Option<Date>,
    /// The last one.
    #[schema(required = true, value_type = Option<String>)]
    pub newest: Option<Date>,
    /// The sum of its `days` here. It is null if it has none.
    #[schema(required = true)]
    pub tokens: Option<u64>,
    /// Whether it has a whole number for every day from `from` until yesterday.
    pub is_exact: bool,
    /// For `claude_code` every machine that has counted a day, also one that is no longer paired, and every machine
    /// for which the hub waits. For `codex` only those for which it waits.
    ///
    /// The hub waits for a machine on which somebody has switched this source on. It no longer waits after somebody
    /// has switched it off or has revoked the machine, and if the machine has sent nothing at all for 30 days. Then
    /// the machine is no longer missing on the days after its last word.
    pub machines: Vec<UsageMachine>,
}

/// A machine that counts for a source.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct UsageMachine {
    /// The `id` of the machine, as in `/v1/devices`. That answer does not have a machine that is no longer paired.
    pub device: String,
    pub name: String,
    /// The first day that this machine has counted. It is always null for `codex`, because those days belong to the
    /// account.
    #[schema(required = true, value_type = Option<String>)]
    pub since: Option<Date>,
    /// When the hub got its last good reading.
    #[schema(required = true)]
    pub read_ms: Option<u64>,
    /// Why its newest reading does not count. `files_unreadable`: there were sessions that it could not read.
    /// `keep_days_unknown`: nobody knows after how many days Claude Code deletes its sessions, so a day can have lost
    /// some. It is absent if the reading counts, and if the hub no longer waits for the machine.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub problem: Option<Cow<'static, str>>,
}

/// The tokens of one day, by the calendar of each source.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct UsageDay {
    /// Such as `2026-12-31`.
    #[schema(value_type = String)]
    pub day: Date,
    /// The sum of its sources.
    pub tokens: u64,
    /// The step of its color, from 0 for no tokens to 4. It is 4 times the share of the days with tokens that have at
    /// most as many as this one, rounded up. It is absent if `tokens` is 0 and somebody is `missing`, because then
    /// nobody knows this day.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, maximum = 4)]
    pub level: Option<u8>,
    /// Who has no number for this day: everybody for whom the hub waits, and everybody else who has counted days and
    /// was still there on this day. With one of them it is at least `tokens`. One is a source without any number, such
    /// as `codex`, or a machine of a source that has one, by its place in `machines`, such as `claude_code:1` for the
    /// second machine. It is absent if nobody is missing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<Cow<'static, str>>,
    /// It is absent if this source has no number for this day.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub claude_code: Option<UsageTokens>,
    /// The same.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub codex: Option<UsageTokens>,
}

/// What one source has counted on a day. The last four are the parts of `tokens`. They are absent if the source or one
/// of its machines does not say them. Codex never does.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct UsageTokens {
    pub tokens: u64,
    /// As in `UsageDay`, among the days of this source.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, maximum = 4)]
    pub level: Option<u8>,
    /// New input.
    #[serde(rename = "in", skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub tokens_in: Option<u64>,
    /// Read again from the cache.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub cached: Option<u64>,
    /// Newly written to the cache.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub cache_new: Option<u64>,
    /// Written by the model.
    #[serde(rename = "out", skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub tokens_out: Option<u64>,
}
