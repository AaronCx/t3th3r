//! The last 5 minutes of a machine, one value a second. They are only in memory, because the database
//! holds nothing shorter than 10 seconds.

use super::Key;
use crate::fleet::Now;
use crate::ingest::MAX_SERIES;
use std::collections::{BTreeMap, VecDeque};

const TIME_MS: u64 = 300_000;
// Five minutes with one sample a second. A machine that sends more has a shorter time in memory. So
// with `MAX_SERIES` it needs about 1 MB at most, whatever it sends. A PC with 25 series needs an eighth of
// that.
const MAX_SAMPLES: usize = 300;
/// No agent takes two samples within a shorter time, so this is the same one again.
pub const SHORTEST_STEP_MS: u64 = 500;

#[derive(Default)]
pub struct Recent {
    /// The number of each sample, and its time by the boot clock of the hub.
    samples: VecDeque<(u32, u64)>,
    series: BTreeMap<Key, VecDeque<Value>>,
}

struct Value {
    /// The number of its sample.
    sample: u32,
    /// How much older than the sample it was.
    before_ms: u32,
    value: f64,
}

/// A value that the hub got directly from the agent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Single {
    /// The same for all values of one sample.
    pub sample: u32,
    /// Its time by the clock of the hub now.
    pub at_ms: i64,
    pub value: f64,
}

impl Recent {
    /// Adds a sample. Each value comes with how much older than the sample it is.
    pub fn add(&mut self, at_ms: u64, values: impl Iterator<Item = (Key, u64, f64)>) {
        let last = self.samples.back();
        if last.is_some_and(|(_, last)| at_ms < last + SHORTEST_STEP_MS) {
            return;
        }
        let sample = last.map_or(0, |(number, _)| number.wrapping_add(1));
        self.samples.push_back((sample, at_ms));
        let is_old = |(_, first): &(u32, u64)| first + TIME_MS < at_ms;
        while self.samples.len() > MAX_SAMPLES || self.samples.front().is_some_and(is_old) {
            self.samples.pop_front();
        }
        let samples = &self.samples;
        self.series.retain(|_, values| {
            while values
                .front()
                .is_some_and(|one| time(samples, one).is_none())
            {
                values.pop_front();
            }
            !values.is_empty()
        });

        for (key, before_ms, value) in values {
            let (true, Ok(before_ms)) = (before_ms < TIME_MS, before_ms.try_into()) else {
                continue;
            };
            let is_known = self.series.contains_key(&key);
            if !is_known && self.series.len() >= MAX_SERIES {
                continue;
            }
            let own = self.series.entry(key);
            let own = own.or_insert_with(|| VecDeque::with_capacity(MAX_SAMPLES));
            let new = Value {
                sample,
                before_ms,
                value,
            };
            // The collector had nothing new and gave its last reading again.
            let last = own.back().and_then(|last| time(samples, last));
            if last.is_none_or(|last| time(samples, &new) >= Some(last + SHORTEST_STEP_MS)) {
                own.push_back(new);
            }
        }
    }

    /// When the samples were taken, by the clock of the hub now.
    pub fn samples(&self, now: Now) -> Vec<i64> {
        let samples = self.samples.iter();
        samples.map(|(_, at_ms)| unix_ms(*at_ms, now)).collect()
    }

    /// When the first sample was that is still here.
    pub fn first(&self, now: Now) -> Option<i64> {
        self.samples.front().map(|(_, at_ms)| unix_ms(*at_ms, now))
    }

    /// The values of these metrics.
    pub fn values(&self, now: Now, metrics: &[&str]) -> Vec<(Key, Vec<Single>)> {
        let wanted = self.series.iter();
        let wanted = wanted.filter(|(key, _)| metrics.contains(&key.metric));
        let single = |one: &Value| {
            Some(Single {
                sample: one.sample,
                at_ms: unix_ms(time(&self.samples, one)?, now),
                value: one.value,
            })
        };
        wanted
            .map(|(key, values)| (key.clone(), values.iter().filter_map(single).collect()))
            .collect()
    }
}

/// None if its sample is gone.
fn time(samples: &VecDeque<(u32, u64)>, value: &Value) -> Option<u64> {
    let (first, _) = samples.front()?;
    let place = value.sample.wrapping_sub(*first);
    let (_, at_ms) = samples.get(place as usize)?;
    at_ms.checked_sub(value.before_ms.into())
}

/// Somebody can set the clock of the hub, so the boot clock says how long ago something was.
fn unix_ms(boot_ms: u64, now: Now) -> i64 {
    now.unix_ms as i64 - now.boot_ms.saturating_sub(boot_ms) as i64
}
