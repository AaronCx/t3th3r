//! The performance counters of Windows. They stay open between two samples, because opening them
//! takes longer than reading them.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use t3th3r_proto::v2::{
    Clocks, Held, Metric, Metrics, Moment, Previous, Reason, SampleWindow, Source, Unit, unix_ms,
};

use crate::gpu::{
    Adapter, EngineTime, EngineTimes, Inventory, PerGpu, busiest_engine, dedicated_memory,
    engine_shares,
};
use crate::metric;
use crate::power::{Energy, EnergyRows, ProcessorWatts, processor_watts};

const CPU_TIME: &str = r"\Processor Information(_Total)\% Processor Time";
// Each wildcard is one counter with many rows. A counter for each process would need a handle each.
const GPU_ENGINE_TIME: &str = r"\GPU Engine(*)\Utilization Percentage";
const GPU_DEDICATED_USAGE: &str = r"\GPU Adapter Memory(*)\Dedicated Usage";
pub(super) const ENERGY_METER_POWER: &str = r"\Energy Meter(*)\Power";

// Keep the uncertainty of each midpoint within 50 ms before rounding.
const MAX_REFRESH: Duration = Duration::from_millis(100);

/// Refreshes a counter and gives the middle of that call on all clocks.
pub(super) fn capture(
    refresh: impl FnOnce() -> Result<(), Reason>,
    utc: impl Fn() -> SystemTime,
    clocks: impl Fn() -> Option<Clocks>,
) -> Result<Moment, Reason> {
    let started = clocks();
    let before = utc();
    let refreshed = refresh();
    let after = utc();
    let finished = clocks();
    refreshed?;
    let (started, finished) = started.zip(finished).ok_or(Reason::READ_FAILED)?;

    let middle = |start: Duration, end: Duration| {
        let span = end.checked_sub(start).filter(|&span| span <= MAX_REFRESH)?;
        u64::try_from((start + span / 2).as_millis()).ok()
    };
    let clock = |ms: fn(&Clocks) -> u64| {
        let [start, end] = [&started, &finished].map(|clocks| Duration::from_millis(ms(clocks)));
        middle(start, end)
    };
    let moment = || {
        let start = before.duration_since(UNIX_EPOCH).ok()?;
        let end = after.duration_since(UNIX_EPOCH).ok()?;
        Some(Moment {
            unix_ms: middle(start, end).filter(|&ms| ms > 0)?,
            clocks: Clocks {
                boot_ms: clock(|clocks| clocks.boot_ms)?,
                awake_ms: clock(|clocks| clocks.awake_ms)?,
            },
        })
    };
    moment().ok_or(Reason::NO_WINDOW)
}

/// The reason behind an error code from pdhmsg.h.
pub(super) fn reason(path: &str, status: u32) -> Reason {
    const NO_DATA: u32 = 0x8000_07D5;
    const NEGATIVE_DENOMINATOR: u32 = 0x8000_07D6;
    const NEGATIVE_TIMEBASE: u32 = 0x8000_07D7;
    const NEGATIVE_VALUE: u32 = 0x8000_07D8;
    const NO_OBJECT: u32 = 0xC000_0BB8;
    const NO_COUNTER: u32 = 0xC000_0BB9;
    const ACCESS_DENIED: u32 = 0xC000_0BDB;
    match status {
        NO_OBJECT | NO_COUNTER => Reason::NOT_PRESENT,
        // A PC without energy meters can still list them, but without a row.
        NO_DATA if path == ENERGY_METER_POWER => Reason::NOT_PRESENT,
        ACCESS_DENIED => Reason::ACCESS_DENIED,
        // The read was good, but PDH cannot calculate a value from it.
        NEGATIVE_DENOMINATOR | NEGATIVE_TIMEBASE | NEGATIVE_VALUE => Reason::OUT_OF_RANGE,
        _ => Reason::READ_FAILED,
    }
}

/// Adds a counter to a query and gives the last status. `add` tries it once.
pub(super) fn add(mut add: impl FnMut() -> u32) -> u32 {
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
    status
}

/// One value for each instance of a counter, by name. None if PDH calls the value invalid.
pub(super) type Rows<T> = Vec<(String, Option<T>)>;

/// An open counter.
pub(super) trait Counter {
    /// Fetches new values and says when.
    fn refresh(&self) -> Result<Moment, Reason>;
    /// What PDH calculates from its last two refreshes.
    fn percent(&self) -> Result<f64, Reason>;
    /// The raw values of the last refresh. The type of the counter says what both numbers mean.
    /// PDH formats a rate only for a row that both refreshes contain. A program that starts to
    /// use a GPU in between would hide the load of all others.
    fn rows<T>(&self, decode: fn(i64, i64) -> T) -> Result<Rows<T>, Reason>;
}

/// Refreshes a counter and reads its raw values.
fn read<T>(counter: &impl Counter, decode: fn(i64, i64) -> T) -> Result<(Rows<T>, Moment), Reason> {
    let at = counter.refresh()?;
    Ok((counter.rows(decode)?, at))
}

/// A counter that stays open, and its reading before this one. Both begin again together.
struct Tracked<C, T> {
    path: &'static str,
    held: Held<(C, Previous<T>)>,
}

impl<C, T> Tracked<C, T> {
    fn new(path: &'static str) -> Self {
        Self {
            path,
            held: Held::default(),
        }
    }

    fn get(
        &mut self,
        now: Instant,
        open: impl FnOnce(&'static str) -> Result<C, Reason>,
    ) -> Result<&mut (C, Previous<T>), Reason> {
        let path = self.path;
        self.held
            .get(now, || Ok((open(path)?, Previous::default())))
    }

    fn sample<U>(
        &mut self,
        now: Instant,
        open: impl FnOnce(&'static str) -> Result<C, Reason>,
        read: impl FnOnce(&C, &mut Previous<T>) -> Result<U, Reason>,
    ) -> Result<U, Reason> {
        let source = self.get(now, open);
        let result = source.and_then(|(counter, previous)| read(counter, previous));
        // A bad time or an impossible value does not mean that the counter is broken.
        let harmless = [Reason::NO_WINDOW, Reason::OUT_OF_RANGE];
        let failed = result.as_ref().is_err_and(|why| !harmless.contains(why));
        self.held.report(now, failed);
        result
    }
}

/// A value and the window that it covers.
type Rate<T> = Result<(T, SampleWindow), Reason>;

/// Every counter of the agent.
pub(super) struct Counters<C> {
    /// PDH keeps the values before these itself.
    cpu: Tracked<C, ()>,
    gpu: Tracked<C, EngineTimes>,
    /// No rate, so nothing is kept.
    memory: Tracked<C, ()>,
    power: Tracked<C, EnergyRows>,
}

impl<C> Default for Counters<C> {
    fn default() -> Self {
        Self {
            cpu: Tracked::new(CPU_TIME),
            gpu: Tracked::new(GPU_ENGINE_TIME),
            memory: Tracked::new(GPU_DEDICATED_USAGE),
            power: Tracked::new(ENERGY_METER_POWER),
        }
    }
}

impl<C: Counter> Counters<C> {
    /// Opens everything without a refresh, so that no window begins yet. A failure waits for the
    /// next sample.
    pub(super) fn open(&mut self, now: Instant, open: impl Fn(&'static str) -> Result<C, Reason>) {
        let _ = self.cpu.get(now, &open);
        let _ = self.gpu.get(now, &open);
        let _ = self.memory.get(now, &open);
        let _ = self.power.get(now, &open);
    }

    pub(super) fn collect(
        &mut self,
        now: Instant,
        open: impl Fn(&'static str) -> Result<C, Reason>,
    ) -> Sampled {
        let cpu = self.cpu.sample(now, &open, |counter, previous| {
            let new = counter.refresh().map(|at| ((), at));
            previous.rate(new, |(), (), _| counter.percent())
        });
        let gpu = self.gpu.sample(now, &open, |counter, previous| {
            // A PERF_100NSEC_TIMER: busy time, then the clock.
            let new = read(counter, |running, at| EngineTime { running, at });
            previous.rate(new, |before, after, _| {
                let shares = engine_shares(before, after).ok_or(Reason::NO_WINDOW)?;
                let owned = |(name, share): (&str, _)| (name.to_owned(), share);
                Ok(shares.into_iter().map(owned).collect())
            })
        });
        let memory = self.memory.sample(now, &open, |counter, _| {
            // A PERF_COUNTER_LARGE_RAWCOUNT: the first number is the reading.
            read(counter, |bytes, _| bytes)
        });
        // Last, so that a slow energy meter delays no other counter.
        let power = self.power.sample(now, &open, |counter, previous| {
            // A PERF_AVERAGE_BULK: energy used, then the clock.
            let new = read(counter, |used, clock| Energy { used, clock });
            previous.rate(new, |before, after, _| Ok(processor_watts(before, after)))
        });
        Sampled {
            cpu,
            gpu,
            memory,
            power,
        }
    }
}

/// What the counters say in one sample. The rows of the GPUs are not sorted yet.
pub(super) struct Sampled {
    cpu: Rate<f64>,
    gpu: Rate<Rows<f64>>,
    memory: Result<(Rows<i64>, Moment), Reason>,
    power: Rate<ProcessorWatts>,
}

impl Sampled {
    /// Fills in the readings of the whole PC, and sorts the others by GPU.
    pub(super) fn sort(
        self,
        metrics: &mut Metrics,
        gpus: Result<&Inventory, Reason>,
    ) -> GpuCounters {
        metrics.cpu_usage = Some(percent(self.cpu));
        metrics.processor_power = Some(watts(part(&self.power, |power| power.package.clone())));
        metrics.cpu_power = Some(watts(part(&self.power, |power| power.cores.clone())));

        fn borrowed<T: Copy>(rows: &Rows<T>) -> impl Iterator<Item = (&str, Option<T>)> {
            rows.iter().map(|(name, value)| (name.as_str(), *value))
        }
        let usage = self.gpu.and_then(|(rows, window)| {
            let usage = busiest_engine(gpus.clone()?, window.length(), borrowed(&rows))?;
            Ok((usage, window))
        });
        let (memory, memory_at_ms) = match self.memory {
            Ok((rows, at)) => (
                gpus.and_then(|gpus| dedicated_memory(gpus, borrowed(&rows))),
                at.unix_ms,
            ),
            // This is no rate, so a refresh at an uncertain time is just a failed read.
            Err(reason) if reason == Reason::NO_WINDOW => (Err(Reason::READ_FAILED), unix_ms()),
            Err(reason) => (Err(reason), unix_ms()),
        };
        GpuCounters {
            usage,
            memory,
            memory_at_ms,
        }
    }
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

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;
    use crate::gpu::Readings;

    const CPU: usize = 0;
    const GPU: usize = 1;
    const MEMORY: usize = 2;
    const POWER: usize = 3;
    /// Every counter, in the order of the refreshes.
    const PATHS: [&str; 4] = [
        CPU_TIME,
        GPU_ENGINE_TIME,
        GPU_DEDICATED_USAGE,
        ENERGY_METER_POWER,
    ];

    const FIRST: Adapter = Adapter {
        luid: 1,
        physical_index: 0,
    };
    const SECOND: Adapter = Adapter {
        luid: 2,
        physical_index: 0,
    };

    /// The clocks this long after the first sample.
    fn at(ms: u64) -> Moment {
        Moment {
            unix_ms: 1_700_000_000_000 + ms,
            clocks: Clocks {
                boot_ms: 900_000 + ms,
                awake_ms: 300_000 + ms,
            },
        }
    }

    fn window(start_ms: u64, end_ms: u64) -> SampleWindow {
        SampleWindow::between(at(start_ms), at(end_ms)).unwrap()
    }

    /// An invented PC. Each counter refreshes 10 ms after the one before it, and the GPU has been
    /// busy for the same share of the time since the start.
    struct Pc {
        ms: Cell<u64>,
        /// What fails now, for which counter and why.
        broken: RefCell<Option<(&'static str, usize, Reason)>>,
        gpu_percent: Cell<i64>,
        gpus: Inventory,
        /// Why there is no list of GPUs now.
        no_gpus: RefCell<Option<Reason>>,
        log: RefCell<Vec<(&'static str, usize)>>,
        start: Instant,
    }

    impl Default for Pc {
        fn default() -> Self {
            let mut gpus = Inventory::default();
            for gpu in [FIRST, SECOND] {
                let readings = |_| Readings::default();
                gpus.add(gpu.luid, 1, || Some(1), readings).unwrap();
            }
            Self {
                ms: Cell::new(0),
                broken: RefCell::new(None),
                gpu_percent: Cell::new(40),
                gpus,
                no_gpus: RefCell::new(None),
                log: RefCell::default(),
                start: Instant::now(),
            }
        }
    }

    /// Value, start and end of a reading, or why there is none.
    type Seen = Result<(f64, Option<u64>, u64), Reason>;

    fn seen<T: Copy>(metric: &Metric<T>, value_of: fn(T) -> f64) -> Seen {
        match metric {
            Metric::Measured {
                value,
                observed_at_unix_ms: end,
                window_start_unix_ms: start,
                ..
            }
            | Metric::Estimated {
                value,
                observed_at_unix_ms: end,
                window_start_unix_ms: start,
                ..
            } => {
                let after = |unix_ms: u64| unix_ms - at(0).unix_ms;
                Ok((value_of(*value), start.map(after), after(*end)))
            }
            Metric::Unavailable { reason, .. } => Err(reason.clone()),
        }
    }

    impl Pc {
        fn step(&self, what: &'static str, counter: usize) -> Result<(), Reason> {
            self.log.borrow_mut().push((what, counter));
            match &*self.broken.borrow() {
                Some((step, broken, why)) if (*step, *broken) == (what, counter) => {
                    Err(why.clone())
                }
                _ => Ok(()),
            }
        }

        fn open(&self, path: &'static str) -> Result<Synthetic<'_>, Reason> {
            let counter = PATHS.iter().position(|known| *known == path).unwrap();
            self.step("open", counter)?;
            Ok(Synthetic {
                pc: self,
                counter,
                refreshes: Cell::new(0),
            })
        }

        /// Runs one sample, this long after the first one.
        fn collect<'a>(
            &'a self,
            counters: &mut Counters<Synthetic<'a>>,
            ms: u64,
        ) -> (Metrics, GpuCounters) {
            self.ms.set(ms);
            let now = self.start + Duration::from_millis(ms);
            let sampled = counters.collect(now, |path| self.open(path));
            let mut metrics = Metrics::default();
            let missing = self.no_gpus.borrow().clone();
            let gpus = sampled.sort(&mut metrics, missing.map_or(Ok(&self.gpus), Err));
            (metrics, gpus)
        }

        /// The same, with one reading of each counter.
        fn sample<'a>(&'a self, counters: &mut Counters<Synthetic<'a>>, ms: u64) -> [Seen; 4] {
            let (metrics, gpus) = self.collect(counters, ms);
            [
                seen(&metrics.cpu_usage.unwrap(), |percent| percent),
                seen(&gpus.usage(FIRST), |percent| percent),
                seen(&gpus.memory(FIRST), |bytes| bytes as f64),
                seen(&metrics.processor_power.unwrap(), |watts| watts),
            ]
        }

        fn opened(&self, counter: usize) -> usize {
            let log = self.log.borrow();
            log.iter()
                .filter(|step| **step == ("open", counter))
                .count()
        }
    }

    /// What a counter reads at this time if its last reading was at the other one.
    fn good(counter: usize, start_ms: u64, end_ms: u64) -> Seen {
        let value = [47.0, 40.0, 8_192.0, 38.25][counter];
        let delay = 10 * counter as u64;
        let start = (counter != MEMORY).then_some(start_ms + delay);
        Ok((value, start, end_ms + delay))
    }

    struct Synthetic<'a> {
        pc: &'a Pc,
        counter: usize,
        refreshes: Cell<u32>,
    }

    impl Synthetic<'_> {
        fn ms(&self) -> u64 {
            self.pc.ms.get() + 10 * self.counter as u64
        }
    }

    impl Counter for Synthetic<'_> {
        fn refresh(&self) -> Result<Moment, Reason> {
            self.pc.step("refresh", self.counter)?;
            self.refreshes.set(self.refreshes.get() + 1);
            Ok(at(self.ms()))
        }

        fn percent(&self) -> Result<f64, Reason> {
            self.pc.step("read", self.counter)?;
            assert_eq!(self.counter, CPU);
            assert!(self.refreshes.get() >= 2, "PDH needs two refreshes");
            Ok(47.0)
        }

        fn rows<T>(&self, decode: fn(i64, i64) -> T) -> Result<Rows<T>, Reason> {
            self.pc.step("read", self.counter)?;
            let ms = self.ms() as i64;
            // Both numbers of the first row, and a second row that PDH calls invalid.
            let (first, numbers, second) = match self.counter {
                GPU => (
                    "pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D",
                    (ms * 100 * self.pc.gpu_percent.get(), ms * 10_000),
                    "pid_1_luid_0x0_0x2_phys_0_eng_0_engtype_3D",
                ),
                MEMORY => ("luid_0x0_0x1_phys_0", (8_192, 0), "luid_0x0_0x2_phys_0"),
                POWER => (
                    "rapl_package0_pkg",
                    (ms * 38_250, ms),
                    "rapl_package0_core0_core",
                ),
                _ => panic!("no rows"),
            };
            let value = decode(numbers.0, numbers.1);
            Ok(vec![(first.into(), Some(value)), (second.into(), None)])
        }
    }

    #[test]
    fn windows_touch_and_a_failed_read_costs_only_its_own_counter_two_samples() {
        let failures = [("none", 0)].into_iter();
        let failures = failures.chain((0..4).map(|counter| ("refresh", counter)));
        // The formatted CPU value has a test of its own.
        let failures = failures.chain((1..4).map(|counter| ("read", counter)));
        for failure @ (what, broken) in failures {
            let pc = Pc::default();
            let mut counters = Counters::default();
            for second in 0..=4 {
                let fails = second == 2 && what != "none";
                *pc.broken.borrow_mut() = fails.then_some((what, broken, Reason::ACCESS_DENIED));
                let sample = pc.sample(&mut counters, second * 1_000);
                for (counter, reading) in sample.into_iter().enumerate() {
                    let after_a_gap = second == 3 && what != "none" && counter == broken;
                    let expected = if fails && counter == broken {
                        Err(Reason::ACCESS_DENIED)
                    } else if counter != MEMORY && (second == 0 || after_a_gap) {
                        Err(Reason::NO_WINDOW)
                    } else {
                        good(counter, second.max(1) * 1_000 - 1_000, second * 1_000)
                    };
                    assert_eq!(reading, expected, "{failure:?} {second} {counter}");
                }
            }
        }
    }

    #[test]
    fn everything_opens_before_the_first_refresh_and_then_stays_open() {
        let pc = Pc::default();
        let mut counters = Counters::default();
        counters.open(pc.start, |path| pc.open(path));
        let all = |what| [CPU, GPU, MEMORY, POWER].map(|counter| (what, counter));
        assert_eq!(pc.log.take(), all("open"));

        let rows = |counter| [("refresh", counter), ("read", counter)];
        let others = [GPU, MEMORY, POWER].map(rows).concat();
        pc.collect(&mut counters, 0);
        assert_eq!(pc.log.take(), [&[("refresh", CPU)], &*others].concat());
        pc.collect(&mut counters, 1_000);
        assert_eq!(pc.log.take(), [&rows(CPU), &*others].concat());
    }

    #[test]
    fn a_counter_that_does_not_open_says_why_and_heals_without_the_others() {
        for broken in 0..4 {
            let pc = Pc::default();
            let mut counters = Counters::default();
            *pc.broken.borrow_mut() = Some(("open", broken, Reason::NOT_PRESENT));
            for second in 0..60 {
                let sample = pc.sample(&mut counters, second * 1_000);
                assert_eq!(sample[broken], Err(Reason::NOT_PRESENT), "{second}");
            }
            assert_eq!(pc.opened(broken), 1);

            *pc.broken.borrow_mut() = None;
            let first = pc.sample(&mut counters, 60_000);
            let second = pc.sample(&mut counters, 61_000);
            for counter in 0..4 {
                let healed = counter == broken && counter != MEMORY;
                let expected = if healed {
                    Err(Reason::NO_WINDOW)
                } else {
                    good(counter, 59_000, 60_000)
                };
                assert_eq!(first[counter], expected, "{broken} {counter}");
                assert_eq!(second[counter], good(counter, 60_000, 61_000));
                assert_eq!(pc.opened(counter), 1 + usize::from(counter == broken));
            }
        }
    }

    #[test]
    fn only_a_counter_that_gives_nothing_is_opened_again() {
        let opened_again = |what, counter, why: Reason| {
            let pc = Pc::default();
            let mut counters = Counters::default();
            pc.collect(&mut counters, 0);
            *pc.broken.borrow_mut() = Some((what, counter, why));
            for second in 1..=60 {
                pc.collect(&mut counters, second * 1_000);
            }
            pc.opened(counter) > 1
        };
        for counter in 0..4 {
            for what in ["refresh", "read"] {
                let place = format!("{what} {counter}");
                assert!(opened_again(what, counter, Reason::READ_FAILED), "{place}");
                assert!(opened_again(what, counter, Reason::NOT_PRESENT), "{place}");
            }
            // The refresh was slow, or a clock changed.
            assert!(!opened_again("refresh", counter, Reason::NO_WINDOW));
        }
        // PDH calculated an impossible value, or could not calculate one.
        assert!(!opened_again("read", CPU, Reason::OUT_OF_RANGE));
    }

    #[test]
    fn a_cpu_value_that_pdh_does_not_give_costs_one_sample_and_no_window() {
        let pc = Pc::default();
        let mut counters = Counters::default();
        pc.collect(&mut counters, 0);
        *pc.broken.borrow_mut() = Some(("read", CPU, Reason::READ_FAILED));
        let mut cpu = |second: u64| pc.sample(&mut counters, second * 1_000)[CPU].clone();
        assert_eq!(cpu(1), Err(Reason::READ_FAILED));
        *pc.broken.borrow_mut() = None;
        assert_eq!(cpu(2), good(CPU, 1_000, 2_000));

        // A new counter has no refresh before this one, although the last time is known.
        *pc.broken.borrow_mut() = Some(("read", CPU, Reason::READ_FAILED));
        for second in 3..60 {
            assert_eq!(cpu(second), Err(Reason::READ_FAILED));
        }
        *pc.broken.borrow_mut() = None;
        assert_eq!(cpu(60), Err(Reason::NO_WINDOW));
        assert_eq!(cpu(61), good(CPU, 60_000, 61_000));
        assert_eq!(pc.opened(CPU), 2);
    }

    #[test]
    fn each_reading_has_its_own_unit_status_and_window() {
        let pc = Pc::default();
        let mut counters = Counters::default();
        pc.collect(&mut counters, 0);
        let (metrics, gpus) = pc.collect(&mut counters, 1_000);
        let source = || Source::WINDOWS_PDH;
        let cpu = Metric::measured_over(47.0, Unit::Percent, source(), window(0, 1_000));
        assert_eq!(metrics.cpu_usage, Some(cpu));
        let gpu = Metric::measured_over(40.0, Unit::Percent, source(), window(10, 1_010));
        assert_eq!(gpus.usage(FIRST), gpu);
        let memory = Metric::measured(8_192, Unit::Bytes, source(), at(1_020).unix_ms);
        assert_eq!(gpus.memory(FIRST), memory);
        let power = Metric::estimated_over(38.25, Unit::Watts, source(), window(30, 1_030));
        assert_eq!(metrics.processor_power, Some(power));

        // An invalid row costs only its own part of the processor and its own GPU.
        let cores = seen(&metrics.cpu_power.unwrap(), |watts| watts);
        assert_eq!(cores, Err(Reason::INCOMPLETE));
        let usage = seen(&gpus.usage(SECOND), |percent| percent);
        assert_eq!(usage, Err(Reason::INCOMPLETE));
        let memory = seen(&gpus.memory(SECOND), |bytes| bytes as f64);
        assert_eq!(memory, Err(Reason::READ_FAILED));
    }

    #[test]
    fn both_powers_and_all_gpus_share_the_reason_of_their_counter() {
        for (counter, unit, why) in [
            (GPU, Unit::Percent, Reason::ACCESS_DENIED),
            (POWER, Unit::Watts, Reason::NOT_PRESENT),
        ] {
            let pc = Pc::default();
            *pc.broken.borrow_mut() = Some(("refresh", counter, why.clone()));
            let (metrics, gpus) = pc.collect(&mut Counters::default(), 0);
            let both = if counter == GPU {
                [gpus.usage(FIRST), gpus.usage(SECOND)]
            } else {
                [metrics.processor_power.unwrap(), metrics.cpu_power.unwrap()]
            };
            for metric in both {
                let Metric::Unavailable {
                    unit: of,
                    source,
                    reason,
                    ..
                } = metric
                else {
                    panic!("a reading without a counter");
                };
                assert_eq!((of, source), (unit, Source::WINDOWS_PDH));
                assert_eq!(reason, why);
            }
        }
    }

    #[test]
    fn memory_is_no_rate_so_an_uncertain_time_is_a_failed_read() {
        let pc = Pc::default();
        *pc.broken.borrow_mut() = Some(("refresh", MEMORY, Reason::NO_WINDOW));
        let sample = pc.sample(&mut Counters::default(), 0);
        assert_eq!(sample[MEMORY], Err(Reason::READ_FAILED));
    }

    #[test]
    fn a_failed_list_of_gpus_costs_no_window() {
        let pc = Pc::default();
        let mut counters = Counters::default();
        pc.collect(&mut counters, 0);
        *pc.no_gpus.borrow_mut() = Some(Reason::ACCESS_DENIED);
        let [cpu, usage, memory, power] = pc.sample(&mut counters, 1_000);
        assert_eq!([usage, memory], [const { Err(Reason::ACCESS_DENIED) }; 2]);
        assert_eq!(
            [cpu, power],
            [CPU, POWER].map(|counter| good(counter, 0, 1_000))
        );
        *pc.no_gpus.borrow_mut() = None;
        let expected = [CPU, GPU, MEMORY, POWER].map(|counter| good(counter, 1_000, 2_000));
        assert_eq!(pc.sample(&mut counters, 2_000), expected);
    }

    #[test]
    fn the_limit_of_the_gpu_follows_the_length_of_the_window() {
        // Late work can fill four windows of 0.6 s, but not 2.4 windows of 2 s.
        for (ms, percent, expected) in [
            (600, 400, Ok(100.0)),
            (2_000, 240, Err(Reason::OUT_OF_RANGE)),
        ] {
            let pc = Pc::default();
            pc.gpu_percent.set(percent);
            let mut counters = Counters::default();
            pc.collect(&mut counters, 0);
            let usage = pc.sample(&mut counters, ms)[GPU].clone();
            assert_eq!(usage.map(|(percent, ..)| percent), expected, "{ms}");
        }
    }

    /// The time of a refresh between two readings of all clocks.
    fn bracket(
        (before, after): (SystemTime, SystemTime),
        (started, finished): (Clocks, Clocks),
    ) -> Result<Moment, Reason> {
        let called = Cell::new(false);
        capture(
            || {
                assert!(!called.replace(true));
                Ok(())
            },
            || if called.get() { after } else { before },
            || Some(if called.get() { finished } else { started }),
        )
    }

    fn clocks(boot_ms: u64, awake_ms: u64) -> Clocks {
        Clocks { boot_ms, awake_ms }
    }

    #[test]
    fn each_refresh_uses_its_own_midpoint_on_every_clock() {
        let start = clocks(5_000, 3_000);
        let wall = UNIX_EPOCH + Duration::from_micros(1_000_900);
        let middle = |micros, end| {
            let end_of_wall = wall + Duration::from_micros(micros);
            let moment = bracket((wall, end_of_wall), (start, end)).unwrap();
            (moment.unix_ms, moment.clocks)
        };
        assert_eq!(middle(0, start), (1_000, start));
        assert_eq!(middle(1_200, start), (1_001, start));
        let slowest = middle(100_000, clocks(5_100, 3_050));
        assert_eq!(slowest, (1_050, clocks(5_050, 3_025)));
    }

    #[test]
    fn an_uncertain_time_of_a_refresh_is_no_window() {
        let start = clocks(5_000, 3_000);
        let wall = UNIX_EPOCH + Duration::from_secs(1);
        let tick = Duration::from_micros(1);
        for (before, after, end) in [
            // Slower than 100 ms, on any clock.
            (wall, wall + MAX_REFRESH + tick, start),
            (wall, wall, clocks(5_101, 3_000)),
            (wall, wall, clocks(5_000, 3_101)),
            // Set back.
            (wall + tick, wall, start),
            (wall, wall, clocks(4_999, 3_000)),
            (wall, wall, clocks(5_000, 2_999)),
            // A clock that nobody has set.
            (UNIX_EPOCH - tick, UNIX_EPOCH + tick, start),
            (UNIX_EPOCH, UNIX_EPOCH + tick, start),
        ] {
            let moment = bracket((before, after), (start, end));
            assert_eq!(moment, Err(Reason::NO_WINDOW), "{after:?} {end:?}");
        }
    }

    #[test]
    fn a_failed_refresh_and_a_clock_without_an_answer_say_so() {
        let now = || UNIX_EPOCH + Duration::from_secs(1);
        let denied = || Err(Reason::ACCESS_DENIED);
        let clock = || Some(clocks(5_000, 3_000));
        assert_eq!(capture(denied, now, clock), Err(Reason::ACCESS_DENIED));
        assert_eq!(capture(|| Ok(()), now, || None), Err(Reason::READ_FAILED));
        assert_eq!(capture(denied, now, || None), Err(Reason::ACCESS_DENIED));
    }

    #[test]
    fn utc_times_survive_local_clock_changes() {
        // UTC times around the skipped and repeated local hours in US Eastern
        // time in 2024. No local clock enters the times.
        for base in [1_700_000_000_000, 1_710_053_999_500, 1_730_613_599_500] {
            let refresh = |ms, half_span| {
                let half = Duration::from_millis(half_span);
                let utc = UNIX_EPOCH + Duration::from_millis(base + ms);
                let end = clocks(5_000 + ms + half_span, 3_000 + ms + half_span);
                let start = clocks(end.boot_ms - 2 * half_span, end.awake_ms - 2 * half_span);
                bracket((utc - half, utc + half), (start, end)).unwrap()
            };
            let (start, end) = (refresh(0, 1), refresh(1_000, 2));
            assert_eq!((start.unix_ms, end.unix_ms), (base, base + 1_000));
            let window = SampleWindow::between(start, end).unwrap();
            assert_eq!(window.length(), Duration::from_secs(1));
        }
    }

    #[test]
    fn a_missing_counter_denied_access_and_a_bad_result_have_their_own_reasons() {
        for (status, expected) in [
            (0xC000_0BB8, Reason::NOT_PRESENT),
            (0xC000_0BB9, Reason::NOT_PRESENT),
            (0xC000_0BDB, Reason::ACCESS_DENIED),
            (0x8000_07D6, Reason::OUT_OF_RANGE),
            (0x8000_07D7, Reason::OUT_OF_RANGE),
            (0x8000_07D8, Reason::OUT_OF_RANGE),
            (0x8000_07D9, Reason::READ_FAILED),
            (5, Reason::READ_FAILED),
        ] {
            for path in PATHS {
                assert_eq!(reason(path, status), expected, "{status:#x}");
            }
        }
        // Without a row, only the energy meter is a part that this PC does not have.
        let without_rows = PATHS.map(|path| reason(path, 0x8000_07D5));
        let [cpu, gpu, memory, power] = without_rows;
        assert_eq!([cpu, gpu, memory], [const { Reason::READ_FAILED }; 3]);
        assert_eq!(power, Reason::NOT_PRESENT);
    }

    #[test]
    fn unreadable_counter_names_are_tried_again() {
        const NAMES: u32 = 0xC000_0BC8;
        const NO_COUNTER: u32 = 0xC000_0BB9;
        for (answers, last, tries) in [
            ([0, 0, 0, 0], 0, 1),
            ([NAMES, 0, 0, 0], 0, 2),
            ([NAMES, NAMES, 0, 0], 0, 3),
            ([NAMES, NAMES, NAMES, 0], NAMES, 3),
            ([NAMES, NO_COUNTER, 0, 0], NO_COUNTER, 2),
            ([NO_COUNTER, 0, 0, 0], NO_COUNTER, 1),
            ([5, 0, 0, 0], 5, 1),
        ] {
            let mut left = answers.into_iter();
            let status = add(|| left.next().unwrap());
            assert_eq!((status, 4 - left.len()), (last, tries), "{answers:x?}");
        }
    }
}
