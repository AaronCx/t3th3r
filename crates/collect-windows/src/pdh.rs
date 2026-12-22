use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use t3th3r_proto::v2::{
    Metric, Metrics, Reason, SAMPLE_INTERVAL, SampleWindow, Source, Unit, unix_ms,
};

use crate::gpu::{Adapter, PerGpu};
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

/// The reason behind an error code from pdhmsg.h.
pub(super) fn reason(status: u32) -> Reason {
    const NO_OBJECT: u32 = 0xC000_0BB8;
    const NO_COUNTER: u32 = 0xC000_0BB9;
    const ACCESS_DENIED: u32 = 0xC000_0BDB;
    match status {
        NO_OBJECT | NO_COUNTER => Reason::NOT_PRESENT,
        ACCESS_DENIED => Reason::ACCESS_DENIED,
        _ => Reason::READ_FAILED,
    }
}

/// Adds a counter to a query. `add` tries it once and gives the status.
pub(super) fn add(mut add: impl FnMut() -> u32) -> Result<(), Reason> {
    // Very rarely Windows cannot read its counter names, and can right after.
    const CANNOT_READ_NAMES: u32 = 0xC000_0BC8;
    const TRIES: usize = 3;
    let mut status = add();
    for _ in 1..TRIES {
        if status != CANNOT_READ_NAMES {
            break;
        }
        status = add();
    }
    match status {
        0 => Ok(()),
        status => Err(reason(status)),
    }
}

pub(super) trait Counter<T> {
    fn collect(&self) -> Option<Sample>;
    fn read(&self) -> Result<T, Reason>;
}

/// A value and the window that it covers.
type Rate<T> = Result<(T, SampleWindow), Reason>;

fn start<T, C: Counter<T>>(counter: Result<&C, Reason>) -> Result<(&C, Sample), Reason> {
    let counter = counter?;
    Ok((counter, counter.collect().ok_or(Reason::NO_WINDOW)?))
}

fn end<T, C: Counter<T>>(start: &Result<(&C, Sample), Reason>) -> Option<Sample> {
    start.as_ref().ok()?.0.collect()
}

fn over<T>(start: Result<(&impl Counter<T>, Sample), Reason>, end: Option<Sample>) -> Rate<T> {
    let (counter, start) = start?;
    let window = end.and_then(|end| end.window_since(&start));
    let window = window.ok_or(Reason::NO_WINDOW)?;
    Ok((counter.read()?, window))
}

/// One part of a reading, over the same window.
fn part<T, U>(rate: &Rate<T>, pick: impl FnOnce(&T) -> Result<U, Reason>) -> Rate<U> {
    match rate {
        Ok((value, window)) => Ok((pick(value)?, *window)),
        Err(reason) => Err(reason.clone()),
    }
}

fn percent(rate: Rate<f64>) -> Metric<f64> {
    match rate {
        Ok((value, window)) => {
            Metric::measured_over(value, Unit::Percent, Source::WINDOWS_PDH, window)
        }
        Err(reason) => Metric::unavailable(Unit::Percent, Source::WINDOWS_PDH, unix_ms(), reason),
    }
}

fn watts(rate: Rate<f64>) -> Metric<f64> {
    match rate {
        Ok((value, window)) => {
            Metric::estimated_over(value, Unit::Watts, Source::WINDOWS_PDH, window)
        }
        Err(reason) => Metric::unavailable(Unit::Watts, Source::WINDOWS_PDH, unix_ms(), reason),
    }
}

/// What the counters say about the GPUs. Each counter covers all of them, so
/// they share one window and one time.
pub(super) struct GpuCounters {
    pub usage: Rate<PerGpu<f64>>,
    pub memory: Result<PerGpu<u64>, Reason>,
    pub memory_at_ms: u64,
}

impl GpuCounters {
    pub(super) fn usage(&self, adapter: Adapter) -> Metric<f64> {
        percent(part(&self.usage, |gpus| of(gpus, adapter)))
    }

    pub(super) fn memory(&self, adapter: Adapter) -> Metric<u64> {
        let gpus = self.memory.as_ref().map_err(Reason::clone);
        metric(
            gpus.and_then(|gpus| of(gpus, adapter)),
            Unit::Bytes,
            Source::WINDOWS_PDH,
            self.memory_at_ms,
        )
    }
}

fn of<T: Clone>(gpus: &PerGpu<T>, adapter: Adapter) -> Result<T, Reason> {
    gpus.get(&adapter)
        .cloned()
        .unwrap_or(Err(Reason::INCOMPLETE))
}

pub(super) fn collect(
    metrics: &mut Metrics,
    cpu: Result<&impl Counter<f64>, Reason>,
    gpu: Result<&impl Counter<PerGpu<f64>>, Reason>,
    processor: Result<&impl Counter<ProcessorWatts>, Reason>,
    dedicated: Result<&impl Counter<PerGpu<u64>>, Reason>,
    wait: impl FnOnce(Duration),
) -> GpuCounters {
    let has_processor = processor.is_ok();
    let cpu_start = start(cpu);
    let gpu_start = start(gpu);
    // The time of this refresh is part of the CPU and GPU windows.
    let begun = Instant::now();
    let processor_start = start(processor);
    let spent = if has_processor {
        begun.elapsed()
    } else {
        Duration::ZERO
    };
    if cpu_start.is_ok() || gpu_start.is_ok() {
        wait(SAMPLE_INTERVAL.saturating_sub(spent));
    } else if processor_start.is_ok() {
        wait(SAMPLE_INTERVAL);
    }
    let cpu_end = end(&cpu_start);
    let gpu_end = end(&gpu_start);
    let dedicated = dedicated.and_then(|counter| {
        let sample = counter.collect().ok_or(Reason::READ_FAILED)?;
        Ok((counter, sample.at_ms))
    });
    // Last, so that a slow energy meter delays no other counter.
    let processor_end = end(&processor_start);
    metrics.cpu_usage = Some(percent(over(cpu_start, cpu_end)));
    let usage = over(gpu_start, gpu_end);
    let power = over(processor_start, processor_end);
    metrics.processor_power = Some(watts(part(&power, |power| power.package.clone())));
    metrics.cpu_power = Some(watts(part(&power, |power| power.cores.clone())));
    let memory_at_ms = dedicated
        .as_ref()
        .map_or_else(|_| unix_ms(), |(_, at_ms)| *at_ms);
    GpuCounters {
        usage,
        memory: dedicated.and_then(|(counter, _)| counter.read()),
        memory_at_ms,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;

    use super::*;

    const NO_METER: Result<&SyntheticCounter<ProcessorWatts>, Reason> = Err(Reason::NOT_PRESENT);
    const NO_GPU: Result<&SyntheticCounter<PerGpu<f64>>, Reason> = Err(Reason::NOT_PRESENT);
    const NO_MEMORY: Result<&SyntheticCounter<PerGpu<u64>>, Reason> = Err(Reason::NOT_PRESENT);
    const GPU: Adapter = Adapter {
        luid: 1,
        physical_index: 0,
    };

    fn one<T>(value: T) -> PerGpu<T> {
        [(GPU, Ok(value))].into()
    }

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

    impl<T: Clone> Counter<T> for SyntheticCounter<T> {
        fn collect(&self) -> Option<Sample> {
            self.samples.borrow_mut().pop_front().unwrap()
        }

        fn read(&self) -> Result<T, Reason> {
            assert!(self.samples.borrow().is_empty());
            self.reads.set(self.reads.get() + 1);
            Ok(self.value.clone())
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

    fn window(start_ms: u64, end_ms: u64) -> SampleWindow {
        SampleWindow::new(start_ms, end_ms, Duration::from_millis(end_ms - start_ms)).unwrap()
    }

    fn assert_rate(reading: &Metric<f64>, value: f64, start_ms: u64, end_ms: u64) {
        let (unit, source) = (Unit::Percent, Source::WINDOWS_PDH);
        let expected = Metric::measured_over(value, unit, source, window(start_ms, end_ms));
        assert_eq!(*reading, expected);
    }

    fn assert_unavailable<T: std::fmt::Debug>(reading: &Metric<T>, expected: Reason) {
        assert!(
            matches!(
                reading,
                Metric::Unavailable { source, reason, .. }
                    if *source == Source::WINDOWS_PDH && *reason == expected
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
            let gpu = SyntheticCounter::new([refresh(8, 2), refresh(1_008, 3)], one(83.0));
            let dedicated = SyntheticCounter::new([refresh(1_020, 4)], one(8192));
            let mut metrics = Metrics::default();
            let gpus = collect(
                &mut metrics,
                Ok(&cpu),
                Ok(&gpu),
                NO_METER,
                Ok(&dedicated),
                |_| {},
            );

            assert_rate(
                metrics.cpu_usage.as_ref().unwrap(),
                47.0,
                base,
                base + 1_000,
            );
            assert_rate(&gpus.usage(GPU), 83.0, base + 8, base + 1_008);
            assert!(matches!(
                gpus.memory(GPU),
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
        let gpu =
            SyntheticCounter::new([sample(1_030, at(30)), sample(2_330, at(1_330))], one(83.0));
        let dedicated = SyntheticCounter::new([sample(2_380, at(1_380))], one(8192));
        let mut metrics = Metrics::default();
        let mut waits = 0;

        let gpus = collect(
            &mut metrics,
            Ok(&cpu),
            Ok(&gpu),
            NO_METER,
            Ok(&dedicated),
            |duration| {
                waits += 1;
                assert_eq!(duration, Duration::from_secs(1));
                assert_eq!(cpu.samples.borrow().len(), 1);
                assert_eq!(gpu.samples.borrow().len(), 1);
                assert_eq!(dedicated.samples.borrow().len(), 1);
            },
        );

        assert_eq!(waits, 1);
        assert_rate(metrics.cpu_usage.as_ref().unwrap(), 47.0, 1_000, 2_030);
        assert_rate(&gpus.usage(GPU), 83.0, 1_030, 2_330);
        let expected = Metric::measured(8192, Unit::Bytes, Source::WINDOWS_PDH, 2_380);
        assert_eq!(gpus.memory(GPU), expected);
    }

    #[test]
    fn invalid_or_skewed_timestamps_suppress_formatted_reads() {
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        let invalid = UNIX_EPOCH - Duration::from_millis(1);
        let cpu = SyntheticCounter::new([bracket(invalid, invalid, now, now)], 47.0);
        // The GPU refresh finished 300 ms later than its wall timestamp indicates.
        let gpu =
            SyntheticCounter::new([sample(1_000, at(0)), sample(2_000, at(1_300))], one(83.0));
        let dedicated = SyntheticCounter::new([sample(0, at(1_300))], one(8192));
        let mut metrics = Metrics::default();

        let gpus = collect(
            &mut metrics,
            Ok(&cpu),
            Ok(&gpu),
            NO_METER,
            Ok(&dedicated),
            |_| {},
        );

        assert_unavailable(metrics.cpu_usage.as_ref().unwrap(), Reason::NO_WINDOW);
        assert_unavailable(&gpus.usage(GPU), Reason::NO_WINDOW);
        assert_unavailable(&gpus.memory(GPU), Reason::READ_FAILED);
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
        let gpu = SyntheticCounter::new([sample(1_000, now), failed()], one(83.0));
        let dedicated = SyntheticCounter::new([failed()], one(8192));
        let mut metrics = Metrics::default();

        let gpus = collect(
            &mut metrics,
            Ok(&cpu),
            Ok(&gpu),
            NO_METER,
            Ok(&dedicated),
            |_| {},
        );

        assert_rate(metrics.cpu_usage.as_ref().unwrap(), 47.0, 1_000, 2_000);
        assert_unavailable(&gpus.usage(GPU), Reason::NO_WINDOW);
        assert_unavailable(&gpus.memory(GPU), Reason::READ_FAILED);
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
                package: Ok(38.25),
                cores: Err(Reason::INCOMPLETE),
            };
            SyntheticCounter::new([sample(1_010, at(10)), end], power)
        };
        let cpu = || SyntheticCounter::new([sample(1_000, at(0)), sample(2_000, at(1_000))], 47.0);
        let no_cpu: Result<&SyntheticCounter<f64>, Reason> = Err(Reason::NOT_PRESENT);
        let mut metrics = Metrics::default();

        let good = meter(sample(2_020, at(1_020)));
        collect(
            &mut metrics,
            Ok(&cpu()),
            NO_GPU,
            Ok(&good),
            NO_MEMORY,
            |_| {},
        );
        let (unit, source) = (Unit::Watts, Source::WINDOWS_PDH);
        let expected = Metric::estimated_over(38.25, unit, source, window(1_010, 2_020));
        assert_eq!(metrics.processor_power, Some(expected));
        assert_unavailable(metrics.cpu_power.as_ref().unwrap(), Reason::INCOMPLETE);

        // A failed second refresh hides both values but not the CPU usage.
        let failed = meter(None);
        collect(
            &mut metrics,
            Ok(&cpu()),
            NO_GPU,
            Ok(&failed),
            NO_MEMORY,
            |_| {},
        );
        for power in [&metrics.processor_power, &metrics.cpu_power] {
            assert_unavailable(power.as_ref().unwrap(), Reason::NO_WINDOW);
        }
        assert_eq!(failed.reads.get(), 0);
        assert_rate(metrics.cpu_usage.as_ref().unwrap(), 47.0, 1_000, 2_000);

        // The meter alone still gets its full window.
        let alone = meter(sample(2_020, at(1_020)));
        let mut waited = Duration::ZERO;
        collect(
            &mut metrics,
            no_cpu,
            NO_GPU,
            Ok(&alone),
            NO_MEMORY,
            |time| waited = time,
        );
        assert_eq!(waited, SAMPLE_INTERVAL);
        assert!(matches!(
            metrics.processor_power,
            Some(Metric::Estimated { .. })
        ));
    }

    #[test]
    fn a_slow_processor_refresh_does_not_stretch_the_other_windows() {
        struct SlowMeter;
        impl Counter<ProcessorWatts> for SlowMeter {
            fn collect(&self) -> Option<Sample> {
                std::thread::sleep(Duration::from_millis(40));
                None
            }
            fn read(&self) -> Result<ProcessorWatts, Reason> {
                panic!("no refresh")
            }
        }
        let now = Instant::now();
        let later = now + Duration::from_secs(1);
        let cpu = SyntheticCounter::new([sample(1_000, now), sample(2_000, later)], 47.0);
        let mut waited = Duration::MAX;
        collect(
            &mut Metrics::default(),
            Ok(&cpu),
            NO_GPU,
            Ok(&SlowMeter),
            NO_MEMORY,
            |time| waited = time,
        );
        assert!(waited <= Duration::from_millis(960), "{waited:?}");
    }

    #[test]
    fn processor_power_is_refreshed_last() {
        let order = RefCell::new(Vec::new());
        struct Logged<'a, T>(&'a RefCell<Vec<&'static str>>, &'static str, T);
        impl<T: Clone> Counter<T> for Logged<'_, T> {
            fn collect(&self) -> Option<Sample> {
                self.0.borrow_mut().push(self.1);
                sample(1_000, Instant::now())
            }
            fn read(&self) -> Result<T, Reason> {
                Ok(self.2.clone())
            }
        }
        let power = ProcessorWatts {
            package: Err(Reason::NOT_PRESENT),
            cores: Err(Reason::NOT_PRESENT),
        };
        collect(
            &mut Metrics::default(),
            Ok(&Logged(&order, "cpu", 1.0)),
            Ok(&Logged(&order, "gpu", one(1.0))),
            Ok(&Logged(&order, "processor", power)),
            Ok(&Logged(&order, "dedicated", one(1))),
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
    #[test]
    fn a_missing_counter_and_a_failed_read_say_why() {
        struct Broken;
        impl<T> Counter<T> for Broken {
            fn collect(&self) -> Option<Sample> {
                let now = Instant::now();
                let since = now.duration_since(*START.get_or_init(|| now));
                sample(1_000 + since.as_millis() as u64, now)
            }
            fn read(&self) -> Result<T, Reason> {
                Err(Reason::OUT_OF_RANGE)
            }
        }
        static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        let wait = |_| std::thread::sleep(Duration::from_millis(2));
        let mut metrics = Metrics::default();
        let broken = Ok(&Broken);
        let gpus = collect(
            &mut metrics,
            broken,
            Ok(&Broken),
            Ok(&Broken),
            Ok(&Broken),
            wait,
        );
        for metric in [&metrics.cpu_usage, &metrics.cpu_power] {
            assert_unavailable(metric.as_ref().unwrap(), Reason::OUT_OF_RANGE);
        }
        assert_unavailable(&gpus.usage(GPU), Reason::OUT_OF_RANGE);
        assert_unavailable(&gpus.memory(GPU), Reason::OUT_OF_RANGE);

        let no_cpu: Result<&SyntheticCounter<f64>, Reason> = Err(Reason::ACCESS_DENIED);
        let gpus = collect(&mut metrics, no_cpu, NO_GPU, NO_METER, NO_MEMORY, |_| {
            panic!("nothing to wait for")
        });
        assert_unavailable(metrics.cpu_usage.as_ref().unwrap(), Reason::ACCESS_DENIED);
        for power in [&metrics.processor_power, &metrics.cpu_power] {
            assert_unavailable(power.as_ref().unwrap(), Reason::NOT_PRESENT);
        }
        assert_unavailable(&gpus.usage(GPU), Reason::NOT_PRESENT);
        assert_unavailable(&gpus.memory(GPU), Reason::NOT_PRESENT);
    }

    #[test]
    fn every_gpu_has_its_own_value_in_the_shared_window() {
        let now = Instant::now();
        let later = now + Duration::from_secs(1);
        let other = Adapter {
            physical_index: 1,
            ..GPU
        };
        let usage = [(GPU, Err(Reason::INCOMPLETE)), (other, Ok(40.0))].into();
        let gpu = SyntheticCounter::new([sample(1_000, now), sample(2_000, later)], usage);
        let bytes = [(GPU, Ok(7)), (other, Err(Reason::READ_FAILED))].into();
        let dedicated = SyntheticCounter::new([sample(2_010, later)], bytes);
        let no_cpu: Result<&SyntheticCounter<f64>, Reason> = Err(Reason::NOT_PRESENT);
        let mut metrics = Metrics::default();
        let gpus = collect(
            &mut metrics,
            no_cpu,
            Ok(&gpu),
            NO_METER,
            Ok(&dedicated),
            |_| {},
        );
        assert_unavailable(&gpus.usage(GPU), Reason::INCOMPLETE);
        assert_rate(&gpus.usage(other), 40.0, 1_000, 2_000);
        let expected = Metric::measured(7, Unit::Bytes, Source::WINDOWS_PDH, 2_010);
        assert_eq!(gpus.memory(GPU), expected);
        assert_unavailable(&gpus.memory(other), Reason::READ_FAILED);
    }

    #[test]
    fn a_missing_counter_and_denied_access_have_their_own_reasons() {
        for (status, expected) in [
            (0xC000_0BB8, Reason::NOT_PRESENT),
            (0xC000_0BB9, Reason::NOT_PRESENT),
            (0xC000_0BDB, Reason::ACCESS_DENIED),
            (0x8000_07D5, Reason::READ_FAILED),
            (5, Reason::READ_FAILED),
        ] {
            assert_eq!(reason(status), expected, "{status:#x}");
        }
    }

    #[test]
    fn unreadable_counter_names_are_tried_again() {
        const NAMES: u32 = 0xC000_0BC8;
        const NO_COUNTER: u32 = 0xC000_0BB9;
        for (answers, expected, tries) in [
            ([0, 0, 0, 0], Ok(()), 1),
            ([NAMES, 0, 0, 0], Ok(()), 2),
            ([NAMES, NAMES, 0, 0], Ok(()), 3),
            ([NAMES, NAMES, NAMES, 0], Err(Reason::READ_FAILED), 3),
            ([NAMES, NO_COUNTER, 0, 0], Err(Reason::NOT_PRESENT), 2),
            ([NO_COUNTER, 0, 0, 0], Err(Reason::NOT_PRESENT), 1),
            ([5, 0, 0, 0], Err(Reason::READ_FAILED), 1),
        ] {
            let mut left = answers.into_iter();
            let result = add(|| left.next().unwrap());
            assert_eq!((result, 4 - left.len()), (expected, tries), "{answers:x?}");
        }
    }
}
