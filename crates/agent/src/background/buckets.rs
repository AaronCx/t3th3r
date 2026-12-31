//! Buckets of 10 seconds for the hub, made from the samples of one run.

use super::timing::SLEEP_MS;
use std::sync::Arc;
use t3th3r_proto::v2::{Agg, Bucket, Clocks, Reading, Snapshot, Source, Status, Unit};

/// By the wall clock.
const LENGTH_MS: u64 = 10_000;

/// A bucket that never changes again. It is small, because hours of them can wait in memory.
pub struct Closed {
    /// All series of the run up to now. The buckets share this list.
    series: Arc<Vec<Series>>,
    times: Times,
    values: Box<[Value]>,
}

/// What makes a series. Another source or status is another series.
#[derive(Clone)]
struct Series {
    metric: &'static str,
    gpu: Option<String>,
    source: Source,
    unit: Unit,
    status: Status,
}

/// The same as in [`Bucket`]. Without a hole in the numbers of a run, nobody needs to count the
/// samples.
struct Times {
    first_seq: u64,
    last_seq: u64,
    first: Clocks,
    last: Clocks,
    max_step_ms: u64,
    max_wake_step_ms: u64,
    paused_ms: u64,
}

struct Value {
    /// The place in the list of series.
    series: u32,
    n: u32,
    sum: f64,
    min: f64,
    max: f64,
}

// `size` counts on these numbers.
const _: () = assert!(size_of::<Value>() == 32 && size_of::<Closed>() == 96);

impl Closed {
    pub fn first_seq(&self) -> u64 {
        self.times.first_seq
    }

    /// The bytes that it needs in memory while it waits.
    pub fn size(&self) -> usize {
        128 + 32 * self.values.len()
    }

    pub fn to_wire(&self) -> Bucket {
        let times = &self.times;
        let agg = |value: &Value| {
            let series = self.series[value.series as usize].clone();
            Agg {
                metric: series.metric.into(),
                gpu: series.gpu,
                source: series.source,
                unit: series.unit,
                status: series.status,
                n: value.n,
                sum: value.sum,
                min: value.min,
                max: value.max,
            }
        };
        Bucket {
            first_seq: times.first_seq,
            last_seq: times.last_seq,
            n: (times.last_seq - times.first_seq + 1) as u32,
            first_boot_ms: times.first.boot_ms,
            last_boot_ms: times.last.boot_ms,
            first_awake_ms: times.first.awake_ms,
            last_awake_ms: times.last.awake_ms,
            max_step_ms: times.max_step_ms,
            max_wake_step_ms: times.max_wake_step_ms,
            paused_ms: times.paused_ms,
            series: self.values.iter().map(agg).collect(),
        }
    }
}

/// Makes the buckets, on the thread that samples.
#[derive(Default)]
pub struct Buckets {
    series: Arc<Vec<Series>>,
    open: Option<Open>,
    /// The clocks of the last sample, also if its bucket is closed.
    last: Option<Clocks>,
    /// The pause since the last sample.
    paused_ms: u64,
}

struct Open {
    /// The number of its 10 seconds since 1970.
    slot: u64,
    times: Times,
    values: Vec<Value>,
}

impl Buckets {
    /// Call it at the end of a pause, before the next sample.
    pub fn resumed(&mut self, paused_ms: u64) {
        // The first sample has no step, so nobody needs to know what was before it.
        if self.last.is_some() {
            self.paused_ms += paused_ms;
        }
    }

    /// Adds a sample. If it does not belong to the open bucket any more, this gives that one.
    pub fn sample(&mut self, snapshot: &Snapshot) -> Option<Closed> {
        let slot = snapshot.taken_at_unix_ms / LENGTH_MS;
        let is_over = self.open.as_ref().is_some_and(|open| open.slot != slot);
        let closed = if is_over { self.close() } else { None };

        let now = Clocks {
            boot_ms: snapshot.boot_ms,
            awake_ms: snapshot.awake_ms,
        };
        let last = self.last.replace(now).unwrap_or(now);
        let awake_ms = now.awake_ms - last.awake_ms;
        // Both clocks are cut to milliseconds, so these can be a little below zero.
        let slept_ms = (now.boot_ms - last.boot_ms).saturating_sub(awake_ms);
        let paused_ms = std::mem::take(&mut self.paused_ms);
        let step_ms = awake_ms.saturating_sub(paused_ms);

        let open = self.open.get_or_insert_with(|| Open {
            slot,
            times: Times {
                first_seq: snapshot.seq,
                last_seq: snapshot.seq,
                first: now,
                last: now,
                max_step_ms: 0,
                max_wake_step_ms: 0,
                paused_ms: 0,
            },
            values: Vec::new(),
        });
        let times = &mut open.times;
        times.last_seq = snapshot.seq;
        times.last = now;
        times.paused_ms += paused_ms;
        let longest = if slept_ms > SLEEP_MS {
            &mut times.max_wake_step_ms
        } else {
            &mut times.max_step_ms
        };
        *longest = step_ms.max(*longest);

        for reading in snapshot.metrics.readings() {
            open.add(&mut self.series, None, &reading);
        }
        for gpu in &snapshot.gpus {
            for reading in gpu.metrics.readings() {
                open.add(&mut self.series, Some(&gpu.key), &reading);
            }
        }
        closed
    }

    /// Call it at the beginning of a pause.
    pub fn close(&mut self) -> Option<Closed> {
        let open = self.open.take()?;
        Some(Closed {
            series: self.series.clone(),
            times: open.times,
            values: open.values.into(),
        })
    }
}

impl Open {
    fn add(&mut self, all: &mut Arc<Vec<Series>>, gpu: Option<&String>, reading: &Reading) {
        let is_same = |known: &Series| {
            known.metric == reading.metric
                && known.gpu.as_ref() == gpu
                && known.source == *reading.source
                && known.unit == reading.unit
                && known.status == reading.status
        };
        let place = all.iter().position(is_same).unwrap_or_else(|| {
            // The closed buckets keep the shorter list.
            Arc::make_mut(all).push(Series {
                metric: reading.metric,
                gpu: gpu.cloned(),
                source: reading.source.clone(),
                unit: reading.unit,
                status: reading.status,
            });
            all.len() - 1
        });
        let (series, new) = (place as u32, reading.value);
        match self.values.iter_mut().find(|value| value.series == series) {
            Some(value) => {
                value.n += 1;
                value.sum += new;
                value.min = value.min.min(new);
                value.max = value.max.max(new);
            }
            None => self.values.push(Value {
                series,
                n: 1,
                sum: new,
                min: new,
                max: new,
            }),
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use t3th3r_proto::v2::{Gpu, GpuMetrics, Ingest, Metric, Metrics, Platform, Reason, VERSION};

    /// Six buckets of one run: a start, a pause of 30 seconds and a sleep of 10 minutes.
    const EXAMPLE: &str = include_str!("../../../proto/tests/fixtures/ingest-v2.json");
    const AT: u64 = 1_700_000_000_000;

    /// An invented machine. Its wall clock begins at the border of a slot.
    pub struct Machine(pub Snapshot);

    impl Machine {
        /// Before its first sample.
        pub fn new() -> Self {
            Self(Snapshot {
                version: VERSION,
                agent_version: "invented-version".into(),
                platform: Platform::Macos,
                run_id: "invented-run".into(),
                seq: 0,
                taken_at_unix_ms: AT - 1_000,
                boot_ms: 7_000_000,
                awake_ms: 5_000_000,
                device: Default::default(),
                metrics: Metrics {
                    cpu_usage: cpu(25.0),
                    ..Metrics::default()
                },
                gpus: Vec::new(),
                programs: None,
                servers: None,
            })
        }

        /// The next sample, after this time awake and this sleep.
        pub fn after(&mut self, awake_ms: u64, slept_ms: u64) -> &Snapshot {
            self.0.seq += 1;
            self.0.taken_at_unix_ms += awake_ms + slept_ms;
            self.0.awake_ms += awake_ms;
            self.0.boot_ms += awake_ms + slept_ms;
            &self.0
        }

        pub fn next(&mut self) -> &Snapshot {
            self.after(1_000, 0)
        }
    }

    pub fn cpu(value: f64) -> Option<Metric<f64>> {
        Some(Metric::measured(value, Unit::Percent, Source::MACH_CPU, AT))
    }

    fn lengths(bucket: &Closed) -> [u64; 3] {
        let bucket = bucket.to_wire();
        [
            bucket.max_step_ms,
            bucket.max_wake_step_ms,
            bucket.paused_ms,
        ]
    }

    /// `metric gpu source status n sum min max` for each series.
    fn series(bucket: &Closed) -> Vec<String> {
        let text = |one: Agg| {
            let gpu = one.gpu.unwrap_or("-".into());
            let numbers = format!("{} {} {} {}", one.n, one.sum, one.min, one.max);
            format!(
                "{} {gpu} {} {} {numbers}",
                one.metric, one.source, one.status
            )
        };
        bucket.to_wire().series.into_iter().map(text).collect()
    }

    #[test]
    fn a_run_with_a_pause_and_a_sleep_gives_the_buckets_of_the_example() {
        let (example, _) = Ingest::read(EXAMPLE.as_bytes()).unwrap();
        // The first sample after a long pause or a sleep has no rate.
        let usage: [&[Option<f64>]; 7] = [
            &[10.0, 13.5, 14.0].map(Some),
            &[3.5, 13.5, 13.5, 13.5, 13.5, 13.5, 13.5, 13.5, 13.5, 91.0].map(Some),
            &[7.5, 8.5].map(Some),
            &[
                None,
                Some(31.0),
                Some(62.5),
                Some(51.0),
                Some(51.0),
                Some(51.0),
                Some(51.0),
                Some(52.5),
            ],
            &[40.0, 40.5, 41.0].map(Some),
            &[
                None,
                Some(5.0),
                Some(9.25),
                Some(5.0),
                Some(5.0),
                Some(5.0),
                Some(5.25),
            ],
            &[Some(1.0)],
        ];
        let mut machine = Machine::new();
        machine.0.boot_ms = 4_999_000;
        machine.0.awake_ms = 2_999_000;
        // 12:00:06 of that day.
        machine.0.taken_at_unix_ms = 1_700_049_606_000;
        let mut buckets = Buckets::default();
        let mut found = Vec::new();
        for usage in usage.concat() {
            machine.0.metrics.cpu_usage = usage.and_then(cpu);
            let sample = match machine.0.seq {
                15 => {
                    found.extend(buckets.close());
                    buckets.resumed(30_000);
                    machine.after(31_000, 0)
                }
                26 => machine.after(1_000, 600_000),
                _ => machine.next(),
            };
            found.extend(buckets.sample(sample));
        }
        let found: Vec<_> = found.iter().map(Closed::to_wire).collect();
        let mut expected = example.buckets;
        for bucket in &mut expected {
            bucket.series.truncate(1);
        }
        assert_eq!(found, expected);
        // The last sample is alone in the open bucket.
        let last = buckets.close().unwrap().to_wire();
        assert_eq!((last.first_seq, last.n), (34, 1));
        assert!(buckets.close().is_none());
    }

    #[test]
    fn a_sample_of_another_slot_closes_the_bucket_also_after_a_step_back_of_the_clock() {
        let mut machine = Machine::new();
        let mut buckets = Buckets::default();
        let mut closed = |taken_at_unix_ms| {
            machine.next();
            machine.0.taken_at_unix_ms = taken_at_unix_ms;
            let closed = buckets.sample(&machine.0)?;
            let Bucket {
                first_seq,
                last_seq,
                n,
                ..
            } = closed.to_wire();
            assert_eq!(closed.first_seq(), first_seq);
            Some((first_seq, last_seq, n))
        };
        assert_eq!(closed(AT), None);
        assert_eq!(closed(AT + 9_999), None);
        assert_eq!(closed(AT + 10_000), Some((1, 2, 2)));
        // Back within the slot, and then out of it.
        assert_eq!(closed(AT + 19_000), None);
        assert_eq!(closed(AT + 11_000), None);
        assert_eq!(closed(AT + 9_000), Some((3, 5, 3)));
        assert_eq!(closed(AT + 90_000_000), Some((6, 6, 1)));
    }

    #[test]
    fn a_step_belongs_to_the_sample_at_its_end() {
        let mut machine = Machine::new();
        let mut buckets = Buckets::default();
        // The first sample has no step, whatever was before it.
        buckets.resumed(40_000);
        buckets.sample(machine.after(100, 0));
        let first = buckets.close().unwrap();
        assert_eq!(lengths(&first), [0, 0, 0]);

        // A step can begin in the bucket before. The longest one counts.
        buckets.sample(machine.after(1_700, 0));
        buckets.sample(machine.after(1_200, 0));
        let second = buckets.close().unwrap();
        assert_eq!(lengths(&second), [1_700, 0, 0]);

        // Up to a second of sleep is no sleep.
        buckets.sample(machine.after(1_100, 1_000));
        buckets.sample(machine.after(1_300, 1_001));
        // The bucket stays open while the machine sleeps, and closes with the next sample.
        let before = buckets.sample(machine.after(1_200, 60_000)).unwrap();
        assert_eq!(lengths(&before), [1_100, 1_300, 0]);
        assert_eq!(lengths(&buckets.close().unwrap()), [0, 1_200, 0]);

        // Awake time can grow a little more than the boot clock, because it is read before.
        machine.0.boot_ms -= 16;
        buckets.sample(machine.after(1_000, 0));
        assert_eq!(lengths(&buckets.close().unwrap()), [1_000, 0, 0]);
    }

    #[test]
    fn a_pause_is_not_a_part_of_the_step() {
        let mut machine = Machine::new();
        let mut buckets = Buckets::default();
        buckets.sample(machine.next());
        assert!(buckets.close().is_some());
        buckets.resumed(30_000);
        buckets.sample(machine.after(31_200, 0));
        // The next step has no pause any more.
        buckets.sample(machine.next());
        assert_eq!(lengths(&buckets.close().unwrap()), [1_200, 0, 30_000]);

        // The machine also slept in this pause.
        buckets.resumed(5_000);
        buckets.sample(machine.after(5_900, 3_600_000));
        assert_eq!(lengths(&buckets.close().unwrap()), [0, 900, 5_000]);

        // The pause can be a millisecond longer than the growth of the clock.
        buckets.resumed(2_001);
        buckets.sample(machine.after(2_000, 0));
        assert_eq!(lengths(&buckets.close().unwrap()), [0, 0, 2_001]);
    }

    #[test]
    fn each_series_counts_only_its_own_values() {
        let watts = |value| Metric::estimated(value, Unit::Watts, Source::MACOS_IOREPORT, AT);
        let gpu = |key: &str, value| Gpu {
            key: key.into(),
            name: None,
            metrics: GpuMetrics {
                core_power: Some(watts(value)),
                // It has no history.
                cores: Some(Metric::measured(
                    8,
                    Unit::Count,
                    Source::MACOS_IOREGISTRY,
                    AT,
                )),
                ..GpuMetrics::default()
            },
        };
        let level = |value| Metric::measured(value, Unit::Level, Source::MACOS_PROCESS_INFO, AT);
        let mut machine = Machine::new();
        let mut buckets = Buckets::default();

        machine.0.metrics.cpu_usage = cpu(30.0);
        machine.0.metrics.thermal_state = Some(level(0));
        machine.0.metrics.uptime = Some(Metric::measured(
            7_000,
            Unit::Seconds,
            Source::MACOS_PROCESS_INFO,
            AT,
        ));
        machine.0.gpus = vec![gpu("first", 4.0), gpu("second", 0.0)];
        buckets.sample(machine.next());
        // One reading is missing, and one GPU is gone.
        let reason = Reason::NO_WINDOW;
        machine.0.metrics.cpu_usage = Some(Metric::unavailable(
            Unit::Percent,
            Source::MACH_CPU,
            AT,
            reason,
        ));
        machine.0.metrics.thermal_state = Some(level(3));
        machine.0.gpus = vec![gpu("second", 1.5)];
        buckets.sample(machine.next());
        // The same reading from another source, and with another status.
        machine.0.metrics.cpu_usage = Some(Metric::measured(
            5.0,
            Unit::Percent,
            Source::WINDOWS_PDH,
            AT,
        ));
        buckets.sample(machine.next());
        machine.0.metrics.cpu_usage =
            Some(Metric::estimated(6.0, Unit::Percent, Source::MACH_CPU, AT));
        buckets.sample(machine.next());
        machine.0.metrics.cpu_usage = cpu(20.0);
        buckets.sample(machine.next());

        let closed = buckets.close().unwrap();
        assert_eq!(closed.to_wire().n, 5);
        assert_eq!(
            series(&closed),
            [
                "cpu_usage - mach_cpu measured 2 50 20 30",
                "thermal_state - macos_process_info measured 5 12 0 3",
                "core_power first macos_ioreport estimated 1 4 4 4",
                "core_power second macos_ioreport estimated 5 6 0 1.5",
                "cpu_usage - windows_pdh measured 1 5 5 5",
                "cpu_usage - mach_cpu estimated 1 6 6 6",
            ]
        );
        let units: Vec<_> = closed.to_wire().series.iter().map(|one| one.unit).collect();
        assert_eq!(units[..3], [Unit::Percent, Unit::Level, Unit::Watts]);

        // Only what the next bucket has is in it, and the older bucket stays as it was.
        machine.0.metrics = Metrics {
            cpu_usage: cpu(1.0),
            ..Metrics::default()
        };
        machine.0.gpus = vec![gpu("third", 7.0)];
        buckets.sample(machine.next());
        assert_eq!(
            series(&buckets.close().unwrap()),
            [
                "cpu_usage - mach_cpu measured 1 1 1 1",
                "core_power third macos_ioreport estimated 1 7 7 7",
            ]
        );
        assert_eq!(series(&closed).len(), 6);

        // A sample without any reading still counts.
        machine.0.metrics = Metrics::default();
        machine.0.gpus.clear();
        buckets.sample(machine.next());
        let empty = buckets.close().unwrap().to_wire();
        assert_eq!((empty.n, empty.series), (1, vec![]));
    }
}
