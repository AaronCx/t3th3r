//! What an agent sends to the hub, and what the hub answers.

use super::{ReadError, Snapshot, Source, Unit};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;
use std::fmt;

/// One request of an agent. Read it only with [`Ingest::read`].
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Ingest {
    /// Only for the age of values and a clock warning. The place of a bucket does not depend on it.
    pub sent_at_unix_ms: u64,
    /// The boot clock when this request was built.
    pub sent_boot_ms: u64,
    /// The newest one. All buckets belong to its run.
    pub live: Snapshot,
    pub buckets: Vec<Bucket>,
}

/// The samples of up to 10 seconds. These fields never change. A length is time awake between two
/// samples, without a pause.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bucket {
    pub first_seq: u64,
    pub last_seq: u64,
    /// The number of samples.
    pub n: u32,
    pub first_boot_ms: u64,
    pub last_boot_ms: u64,
    pub first_awake_ms: u64,
    pub last_awake_ms: u64,
    /// The longest step to a sample of this bucket, also from the bucket before.
    pub max_step_ms: u64,
    /// The same for the steps in which the machine slept for more than a second.
    pub max_wake_step_ms: u64,
    pub paused_ms: u64,
    #[serde(deserialize_with = "read_series")]
    pub series: Vec<Agg>,
}

/// One metric of one bucket.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Agg {
    pub metric: String,
    /// The key of the GPU, only for a GPU metric.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu: Option<String>,
    pub source: Source,
    pub unit: Unit,
    pub status: Status,
    /// The number of samples with a value.
    pub n: u32,
    pub sum: f64,
    pub min: f64,
    pub max: f64,
}

/// The status of a reading that has a value.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Measured,
    Estimated,
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.serialize(f)
    }
}

/// The answer to an [`Ingest`] when everything else is stored.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stored {
    /// Buckets that broke a rule. Sending them again does not help.
    pub rejected: u64,
}

/// Has no `Debug`, so that the code cannot get into a log.
#[derive(Serialize, Deserialize)]
pub struct PairRequest {
    pub code: String,
    pub node_id: String,
    pub name: String,
}

/// The answer to a [`PairRequest`]. Has no `Debug`, so that the token cannot get into a log.
#[derive(Serialize, Deserialize)]
pub struct Paired {
    pub token: String,
    /// The name that the hub gave to the machine.
    pub name: String,
}

/// Every other answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Problem {
    pub error: String,
}

impl Ingest {
    /// Also gives the number of buckets that nobody can read. They do not stop the others.
    pub fn read(json: &[u8]) -> Result<(Self, u64), ReadError> {
        #[derive(Deserialize)]
        struct Header<'a> {
            #[serde(borrow)]
            live: &'a RawValue,
        }
        #[derive(Deserialize)]
        struct Envelope<'a> {
            sent_at_unix_ms: u64,
            sent_boot_ms: u64,
            #[serde(borrow)]
            buckets: Vec<&'a RawValue>,
        }
        // Another version can have any other shape, so the snapshot checks its version first.
        let header: Header = serde_json::from_slice(json).map_err(|_| ReadError::Invalid)?;
        let live = Snapshot::read(header.live.get().as_bytes())?;
        let envelope: Envelope = serde_json::from_slice(json).map_err(|_| ReadError::Invalid)?;
        let buckets: Vec<Bucket> = readable(&envelope.buckets);
        let broken = (envelope.buckets.len() - buckets.len()) as u64;
        let ingest = Self {
            sent_at_unix_ms: envelope.sent_at_unix_ms,
            sent_boot_ms: envelope.sent_boot_ms,
            live,
            buckets,
        };
        Ok((ingest, broken))
    }
}

/// Leaves out the series that it cannot read, such as one with a newer unit.
fn read_series<'de, D: Deserializer<'de>>(json: D) -> Result<Vec<Agg>, D::Error> {
    Vec::deserialize(json).map(|series: Vec<&RawValue>| readable(&series))
}

/// The items that have the right shape.
fn readable<'de, T: Deserialize<'de>>(items: &[&'de RawValue]) -> Vec<T> {
    let items = items.iter().map(|item| serde_json::from_str(item.get()));
    items.filter_map(Result::ok).collect()
}
