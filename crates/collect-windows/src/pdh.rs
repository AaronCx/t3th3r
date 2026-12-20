use std::time::{Duration, Instant};

use t3th3r_proto::v1::{Metric, Metrics, SAMPLE_INTERVAL, SampleWindow, Source, Unit, unix_ms};

use crate::{filetime_to_unix_ms, metric};

pub(super) struct Sample {
    at_ms: Option<u64>,
    monotonic: Instant,
}

impl Sample {
    pub(super) fn from_collection(status: u32, filetime: i64, monotonic: Instant) -> Option<Self> {
        (status == 0).then(|| Self {
            at_ms: filetime_to_unix_ms(filetime).filter(|&time| time > 0),
            monotonic,
        })
    }

    fn window_since(&self, start: &Self) -> Option<SampleWindow> {
        SampleWindow::new(
            start.at_ms?,
            self.at_ms?,
            self.monotonic.checked_duration_since(start.monotonic)?,
        )
    }
}

pub(super) trait Counter<T> {
    fn collect(&self) -> Option<Sample>;
    fn read(&self) -> Option<T>;
}

fn start<C: Counter<f64>>(counter: Option<&C>) -> Option<(&C, Sample)> {
    let counter = counter?;
    Some((counter, counter.collect()?))
}

fn rate(start: Option<(&impl Counter<f64>, Sample)>, end: Option<Sample>) -> Metric<f64> {
    let reading = (|| {
        let (counter, start) = start?;
        let window = end?.window_since(&start)?;
        let value = counter.read()?;
        Some(Metric::measured_over(
            value,
            Unit::Percent,
            Source::WindowsPdh,
            window,
        ))
    })();
    reading.unwrap_or_else(|| Metric::unavailable(Unit::Percent, Source::WindowsPdh, unix_ms()))
}

pub(super) fn collect(
    metrics: &mut Metrics,
    cpu: Option<&impl Counter<f64>>,
    gpu: Option<&impl Counter<f64>>,
    dedicated: Option<&impl Counter<u64>>,
    wait: impl FnOnce(Duration),
) {
    let cpu_start = start(cpu);
    let gpu_start = start(gpu);
    if cpu_start.is_some() || gpu_start.is_some() {
        wait(SAMPLE_INTERVAL);
    }
    let cpu_end = cpu_start
        .as_ref()
        .and_then(|(counter, _)| counter.collect());
    let gpu_end = gpu_start
        .as_ref()
        .and_then(|(counter, _)| counter.collect());
    let dedicated_reading = dedicated.and_then(|counter| {
        let at_ms = counter.collect()?.at_ms?;
        Some((counter, at_ms))
    });
    metrics.cpu_usage = rate(cpu_start, cpu_end);
    metrics.gpu_usage = rate(gpu_start, gpu_end);
    metrics.gpu_memory_used = match dedicated_reading {
        Some((counter, at_ms)) => metric(counter.read(), Unit::Bytes, Source::WindowsPdh, at_ms),
        None => Metric::unavailable(Unit::Bytes, Source::WindowsPdh, unix_ms()),
    };
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;

    use super::*;

    const UNIX_EPOCH_FILETIME: i64 = 116_444_736_000_000_000;

    struct SyntheticCounter<T> {
        samples: RefCell<VecDeque<Option<Sample>>>,
        reads: Cell<usize>,
        value: T,
    }

    impl<T> SyntheticCounter<T> {
        fn new<const N: usize>(samples: [Option<Sample>; N], value: T) -> Self {
            Self {
                samples: RefCell::new(samples.into()),
                reads: Cell::new(0),
                value,
            }
        }
    }

    impl<T: Copy> Counter<T> for SyntheticCounter<T> {
        fn collect(&self) -> Option<Sample> {
            self.samples.borrow_mut().pop_front().unwrap()
        }

        fn read(&self) -> Option<T> {
            assert!(self.samples.borrow().is_empty());
            self.reads.set(self.reads.get() + 1);
            Some(self.value)
        }
    }

    fn sample(unix_ms: i64, monotonic: Instant) -> Option<Sample> {
        Sample::from_collection(0, filetime(unix_ms), monotonic)
    }

    fn filetime(unix_ms: i64) -> i64 {
        UNIX_EPOCH_FILETIME + unix_ms * 10_000
    }

    fn assert_rate(reading: &Metric<f64>, expected_value: f64, start_ms: u64, end_ms: u64) {
        assert!(
            matches!(
                reading,
                Metric::Measured {
                    value,
                    unit: Unit::Percent,
                    source: Source::WindowsPdh,
                    observed_at_unix_ms,
                    window_start_unix_ms: Some(window_start_unix_ms),
                } if *value == expected_value && *window_start_unix_ms == start_ms && *observed_at_unix_ms == end_ms
            ),
            "{reading:?}"
        );
    }

    fn assert_unavailable<T: std::fmt::Debug>(reading: &Metric<T>) {
        assert!(
            matches!(
                reading,
                Metric::Unavailable {
                    source: Source::WindowsPdh,
                    ..
                }
            ),
            "{reading:?}"
        );
    }

    #[test]
    fn independent_samples_preserve_their_values_and_times_after_one_shared_wait() {
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        let cpu = SyntheticCounter::new([sample(1_000, at(0)), sample(2_030, at(1_030))], 47.0);
        let gpu = SyntheticCounter::new([sample(1_030, at(30)), sample(2_330, at(1_330))], 83.0);
        let dedicated = SyntheticCounter::new([sample(2_380, at(1_380))], 8192);
        let mut metrics = Metrics::default();
        let mut waits = 0;

        collect(
            &mut metrics,
            Some(&cpu),
            Some(&gpu),
            Some(&dedicated),
            |duration| {
                waits += 1;
                assert_eq!(duration, Duration::from_secs(1));
                assert_eq!(cpu.samples.borrow().len(), 1);
                assert_eq!(gpu.samples.borrow().len(), 1);
                assert_eq!(dedicated.samples.borrow().len(), 1);
            },
        );

        assert_eq!(waits, 1);
        assert_rate(&metrics.cpu_usage, 47.0, 1_000, 2_030);
        assert_rate(&metrics.gpu_usage, 83.0, 1_030, 2_330);
        assert!(matches!(
            metrics.gpu_memory_used,
            Metric::Measured {
                value: 8192,
                unit: Unit::Bytes,
                source: Source::WindowsPdh,
                observed_at_unix_ms: 2_380,
                window_start_unix_ms: None,
            }
        ));
    }

    #[test]
    fn invalid_or_skewed_timestamps_suppress_formatted_reads() {
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        let cpu = SyntheticCounter::new([sample(-1, at(0)), sample(2_000, at(1_000))], 47.0);
        // The GPU refresh finished 300 ms later than its wall timestamp indicates.
        let gpu = SyntheticCounter::new([sample(1_000, at(0)), sample(2_000, at(1_300))], 83.0);
        let dedicated = SyntheticCounter::new([sample(0, at(1_300))], 8192);
        let mut metrics = Metrics::default();

        collect(
            &mut metrics,
            Some(&cpu),
            Some(&gpu),
            Some(&dedicated),
            |_| {},
        );

        assert_unavailable(&metrics.cpu_usage);
        assert_unavailable(&metrics.gpu_usage);
        assert_unavailable(&metrics.gpu_memory_used);
        assert_eq!(
            [cpu.reads.get(), gpu.reads.get(), dedicated.reads.get()],
            [0, 0, 0]
        );
    }

    #[test]
    fn failed_refreshes_skip_stale_values_and_leave_other_counters_measured() {
        let now = Instant::now();
        let end = now + Duration::from_secs(1);
        let failed = Sample::from_collection(1, filetime(2_000), end);
        let cpu = SyntheticCounter::new([sample(1_000, now), sample(2_000, end)], 47.0);
        let gpu = SyntheticCounter::new([sample(1_000, now), failed], 83.0);
        let dedicated =
            SyntheticCounter::new([Sample::from_collection(1, filetime(2_010), end)], 8192);
        let mut metrics = Metrics::default();

        collect(
            &mut metrics,
            Some(&cpu),
            Some(&gpu),
            Some(&dedicated),
            |_| {},
        );

        assert_rate(&metrics.cpu_usage, 47.0, 1_000, 2_000);
        assert_unavailable(&metrics.gpu_usage);
        assert_unavailable(&metrics.gpu_memory_used);
        assert_eq!(
            [cpu.reads.get(), gpu.reads.get(), dedicated.reads.get()],
            [1, 0, 0]
        );
    }
}
