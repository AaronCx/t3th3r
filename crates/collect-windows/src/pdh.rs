use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use t3th3r_proto::v1::{Metric, Metrics, SAMPLE_INTERVAL, SampleWindow, Source, Unit, unix_ms};

use crate::metric;
use crate::power::ProcessorWatts;

// Keep the uncertainty of each midpoint within 50 ms before rounding.
const MAX_REFRESH: Duration = Duration::from_millis(100);

pub(super) struct Sample {
    at_ms: u64,
    monotonic: Instant,
}

impl Sample {
    pub(super) fn capture(
        refresh: impl FnOnce() -> u32,
        mut utc: impl FnMut() -> SystemTime,
        mut monotonic: impl FnMut() -> Instant,
    ) -> Option<Self> {
        let started = monotonic();
        let before = utc();
        let status = refresh();
        let after = utc();
        let finished = monotonic();
        if status != 0 {
            return None;
        }

        // The counter is fetched during this call, before any formatting
        // or adapter enumeration. Timestamp that interval on both clocks.
        let wall_span = after.duration_since(before).ok()?;
        let elapsed = finished.checked_duration_since(started)?;
        if wall_span > MAX_REFRESH || elapsed > MAX_REFRESH {
            return None;
        }
        let since_epoch = before.duration_since(UNIX_EPOCH).ok()?;
        let midpoint = since_epoch.checked_add(wall_span / 2)?;
        let at_ms = u64::try_from(midpoint.as_millis()).ok()?;
        if at_ms == 0 {
            return None;
        }
        Some(Self {
            at_ms,
            monotonic: started.checked_add(elapsed / 2)?,
        })
    }

    fn window_since(&self, start: &Self) -> Option<SampleWindow> {
        SampleWindow::new(
            start.at_ms,
            self.at_ms,
            self.monotonic.checked_duration_since(start.monotonic)?,
        )
    }
}

pub(super) trait Counter<T> {
    fn collect(&self) -> Option<Sample>;
    fn read(&self) -> Option<T>;
}

fn start<T, C: Counter<T>>(counter: Option<&C>) -> Option<(&C, Sample)> {
    let counter = counter?;
    Some((counter, counter.collect()?))
}

fn over<T>(
    start: Option<(&impl Counter<T>, Sample)>,
    end: Option<Sample>,
) -> Option<(T, SampleWindow)> {
    let (counter, start) = start?;
    let window = end?.window_since(&start)?;
    Some((counter.read()?, window))
}

fn rate(start: Option<(&impl Counter<f64>, Sample)>, end: Option<Sample>) -> Metric<f64> {
    match over(start, end) {
        Some((value, window)) => {
            Metric::measured_over(value, Unit::Percent, Source::WindowsPdh, window)
        }
        None => Metric::unavailable(Unit::Percent, Source::WindowsPdh, unix_ms()),
    }
}

fn watts(value: Option<f64>, window: Option<SampleWindow>) -> Metric<f64> {
    match value.zip(window) {
        Some((value, window)) => {
            Metric::estimated_over(value, Unit::Watts, Source::WindowsPdh, window)
        }
        None => Metric::unavailable(Unit::Watts, Source::WindowsPdh, unix_ms()),
    }
}

pub(super) fn collect(
    metrics: &mut Metrics,
    cpu: Option<&impl Counter<f64>>,
    gpu: Option<&impl Counter<f64>>,
    processor: Option<&impl Counter<ProcessorWatts>>,
    dedicated: Option<&impl Counter<u64>>,
    wait: impl FnOnce(Duration),
) {
    let cpu_start = start(cpu);
    let gpu_start = start(gpu);
    // The time of this refresh is part of the CPU and GPU windows.
    let begun = Instant::now();
    let processor_start = start(processor);
    let spent = processor.map_or(Duration::ZERO, |_| begun.elapsed());
    if cpu_start.is_some() || gpu_start.is_some() {
        wait(SAMPLE_INTERVAL.saturating_sub(spent));
    } else if processor_start.is_some() {
        wait(SAMPLE_INTERVAL);
    }
    let cpu_end = cpu_start
        .as_ref()
        .and_then(|(counter, _)| counter.collect());
    let gpu_end = gpu_start
        .as_ref()
        .and_then(|(counter, _)| counter.collect());
    let dedicated_reading = dedicated.and_then(|counter| Some((counter, counter.collect()?.at_ms)));
    // Last, so that a slow energy meter delays no other counter.
    let processor_end = processor_start
        .as_ref()
        .and_then(|(counter, _)| counter.collect());
    metrics.cpu_usage = rate(cpu_start, cpu_end);
    metrics.gpu_usage = rate(gpu_start, gpu_end);
    let (power, window) = over(processor_start, processor_end).unzip();
    metrics.package_power = watts(power.and_then(|power| power.package), window);
    metrics.cpu_power = watts(power.and_then(|power| power.cores), window);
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

    const NO_METER: Option<&SyntheticCounter<ProcessorWatts>> = None;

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

    fn sample(unix_ms: u64, monotonic: Instant) -> Option<Sample> {
        let wall = UNIX_EPOCH + Duration::from_millis(unix_ms);
        Sample::capture(|| 0, || wall, || monotonic)
    }

    fn bracket(
        before: SystemTime,
        after: SystemTime,
        start: Instant,
        end: Instant,
    ) -> Option<Sample> {
        let called = Cell::new(false);
        Sample::capture(
            || {
                assert!(!called.replace(true));
                0
            },
            || if called.get() { after } else { before },
            || if called.get() { end } else { start },
        )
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
    fn utc_times_survive_local_clock_changes() {
        // UTC brackets straddling the skipped and repeated local hours
        // in US Eastern time in 2024. No local clock enters the sampler.
        let now = Instant::now();
        for base in [1_700_000_000_000, 1_710_053_999_500, 1_730_613_599_500] {
            let refresh = |ms, half_span| {
                let utc = UNIX_EPOCH + Duration::from_millis(base + ms);
                let mono = now + Duration::from_millis(ms);
                let half = Duration::from_millis(half_span);
                bracket(utc - half, utc + half, mono - half, mono + half)
            };
            let cpu = SyntheticCounter::new([refresh(0, 1), refresh(1_000, 2)], 47.0);
            let gpu = SyntheticCounter::new([refresh(8, 2), refresh(1_008, 3)], 83.0);
            let dedicated = SyntheticCounter::new([refresh(1_020, 4)], 8192);
            let mut metrics = Metrics::default();
            collect(
                &mut metrics,
                Some(&cpu),
                Some(&gpu),
                NO_METER,
                Some(&dedicated),
                |_| {},
            );

            assert_rate(&metrics.cpu_usage, 47.0, base, base + 1_000);
            assert_rate(&metrics.gpu_usage, 83.0, base + 8, base + 1_008);
            assert!(matches!(
                metrics.gpu_memory_used,
                Metric::Measured {
                    observed_at_unix_ms,
                    window_start_unix_ms: None,
                    ..
                } if observed_at_unix_ms == base + 1_020
            ));
        }
    }

    #[test]
    fn each_refresh_uses_its_own_midpoint() {
        let start = Instant::now();
        let wall = UNIX_EPOCH + Duration::from_micros(1_000_900);
        let span = Duration::from_micros(1_200);
        let reading = bracket(wall, wall + span, start, start + span).unwrap();
        assert_eq!(reading.at_ms, 1_001);
        assert_eq!(reading.monotonic, start + span / 2);
        let slowest = bracket(wall, wall + MAX_REFRESH, start, start + MAX_REFRESH).unwrap();
        assert_eq!(slowest.at_ms, 1_050);
        assert_eq!(slowest.monotonic, start + MAX_REFRESH / 2);
        assert_eq!(bracket(wall, wall, start, start).unwrap().at_ms, 1_000);
    }

    #[test]
    fn reject_invalid_or_uncertain_refreshes() {
        let start = Instant::now();
        let wall = UNIX_EPOCH + Duration::from_secs(1);
        let tick = Duration::from_micros(1);
        let slow = MAX_REFRESH + tick;
        assert!(bracket(wall + tick, wall, start, start).is_none());
        assert!(bracket(wall, wall, start + tick, start).is_none());
        assert!(bracket(wall, wall + slow, start, start).is_none());
        assert!(bracket(wall, wall, start, start + slow).is_none());
        assert!(bracket(UNIX_EPOCH - tick, UNIX_EPOCH, start, start).is_none());
        assert!(bracket(UNIX_EPOCH, UNIX_EPOCH + tick, start, start).is_none());
    }

    #[test]
    fn actual_clock_steps_invalidate_rates() {
        let now = Instant::now();
        let later = now + SAMPLE_INTERVAL;
        let base = 10_000_000;
        let first = sample(base, now).unwrap();
        // An actual UTC jump differs from a change in local display time.
        for wall in [
            base - 3_599_000,
            base,
            base + 899,
            base + 1_101,
            base + 3_601_000,
        ] {
            assert!(sample(wall, later).unwrap().window_since(&first).is_none());
        }
        for wall in [base + 900, base + 1_100] {
            assert!(sample(wall, later).unwrap().window_since(&first).is_some());
        }
        let reversed = sample(base + 1_000, now - Duration::from_millis(1)).unwrap();
        assert!(reversed.window_since(&first).is_none());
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
            NO_METER,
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
        let invalid = UNIX_EPOCH - Duration::from_millis(1);
        let cpu = SyntheticCounter::new([bracket(invalid, invalid, now, now)], 47.0);
        // The GPU refresh finished 300 ms later than its wall timestamp indicates.
        let gpu = SyntheticCounter::new([sample(1_000, at(0)), sample(2_000, at(1_300))], 83.0);
        let dedicated = SyntheticCounter::new([sample(0, at(1_300))], 8192);
        let mut metrics = Metrics::default();

        collect(
            &mut metrics,
            Some(&cpu),
            Some(&gpu),
            NO_METER,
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
        let failed = || Sample::capture(|| 1, || UNIX_EPOCH + Duration::from_secs(2), || end);
        let cpu = SyntheticCounter::new([sample(1_000, now), sample(2_000, end)], 47.0);
        let gpu = SyntheticCounter::new([sample(1_000, now), failed()], 83.0);
        let dedicated = SyntheticCounter::new([failed()], 8192);
        let mut metrics = Metrics::default();

        collect(
            &mut metrics,
            Some(&cpu),
            Some(&gpu),
            NO_METER,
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

    #[test]
    fn processor_power_is_an_estimate_over_its_own_window() {
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        let meter = |end| {
            let power = ProcessorWatts {
                package: Some(38.25),
                cores: None,
            };
            SyntheticCounter::new([sample(1_010, at(10)), end], power)
        };
        let cpu = || SyntheticCounter::new([sample(1_000, at(0)), sample(2_000, at(1_000))], 47.0);
        let none: Option<&SyntheticCounter<f64>> = None;
        let bytes: Option<&SyntheticCounter<u64>> = None;
        let mut metrics = Metrics::default();

        let good = meter(sample(2_020, at(1_020)));
        collect(&mut metrics, Some(&cpu()), none, Some(&good), bytes, |_| {});
        assert!(matches!(
            metrics.package_power,
            Metric::Estimated {
                value: 38.25,
                unit: Unit::Watts,
                source: Source::WindowsPdh,
                observed_at_unix_ms: 2_020,
                window_start_unix_ms: Some(1_010),
            }
        ));
        assert_unavailable(&metrics.cpu_power);

        // A failed second refresh hides both values but not the CPU usage.
        let failed = meter(None);
        collect(
            &mut metrics,
            Some(&cpu()),
            none,
            Some(&failed),
            bytes,
            |_| {},
        );
        assert_unavailable(&metrics.package_power);
        assert_unavailable(&metrics.cpu_power);
        assert_eq!(failed.reads.get(), 0);
        assert_rate(&metrics.cpu_usage, 47.0, 1_000, 2_000);

        // The meter alone still gets its full window.
        let alone = meter(sample(2_020, at(1_020)));
        let mut waited = Duration::ZERO;
        collect(&mut metrics, none, none, Some(&alone), bytes, |time| {
            waited = time
        });
        assert_eq!(waited, SAMPLE_INTERVAL);
        assert!(matches!(metrics.package_power, Metric::Estimated { .. }));
    }

    #[test]
    fn a_slow_processor_refresh_does_not_stretch_the_other_windows() {
        struct SlowMeter;
        impl Counter<ProcessorWatts> for SlowMeter {
            fn collect(&self) -> Option<Sample> {
                std::thread::sleep(Duration::from_millis(40));
                None
            }
            fn read(&self) -> Option<ProcessorWatts> {
                None
            }
        }
        let now = Instant::now();
        let later = now + Duration::from_secs(1);
        let cpu = SyntheticCounter::new([sample(1_000, now), sample(2_000, later)], 47.0);
        let none: Option<&SyntheticCounter<f64>> = None;
        let bytes: Option<&SyntheticCounter<u64>> = None;
        let mut waited = Duration::MAX;
        collect(
            &mut Metrics::default(),
            Some(&cpu),
            none,
            Some(&SlowMeter),
            bytes,
            |time| waited = time,
        );
        assert!(waited <= Duration::from_millis(960), "{waited:?}");
    }

    #[test]
    fn processor_power_is_refreshed_last() {
        let order = RefCell::new(Vec::new());
        struct Logged<'a, T>(&'a RefCell<Vec<&'static str>>, &'static str, T);
        impl<T: Copy> Counter<T> for Logged<'_, T> {
            fn collect(&self) -> Option<Sample> {
                self.0.borrow_mut().push(self.1);
                sample(1_000, Instant::now())
            }
            fn read(&self) -> Option<T> {
                Some(self.2)
            }
        }
        let power = ProcessorWatts {
            package: None,
            cores: None,
        };
        collect(
            &mut Metrics::default(),
            Some(&Logged(&order, "cpu", 1.0)),
            Some(&Logged(&order, "gpu", 1.0)),
            Some(&Logged(&order, "processor", power)),
            Some(&Logged(&order, "dedicated", 1)),
            |_| order.borrow_mut().push("wait"),
        );
        assert_eq!(
            *order.borrow(),
            [
                "cpu",
                "gpu",
                "processor",
                "wait",
                "cpu",
                "gpu",
                "dedicated",
                "processor"
            ]
        );
    }
}
