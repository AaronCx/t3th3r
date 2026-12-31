//! The `timing` line of the log. It says how regular the samples were and what was missing in
//! them, never a reading.

use t3th3r_proto::v2::{Clocks, Snapshot};

/// The time awake, without pauses, that the first line of a run covers, and every later line.
const LENGTHS_MS: [u64; 2] = [60_000, 600_000];
/// A step with more sleep than this says nothing about the spacing.
pub const SLEEP_MS: u64 = 1_000;

/// Counts from one line to the next. The first sample of a run only begins the first line.
pub struct Timing {
    length_ms: u64,
    /// The sample at which this line begins, and the last one.
    begin: Option<Clocks>,
    last: Option<Clocks>,
    paused_ms: u64,
    /// Whether there was a pause since the last sample.
    paused: bool,
    samples: u64,
    /// The times between two samples, without sleep and pauses.
    steps_ms: Vec<u64>,
    /// How often each reading was missing, and the last reason.
    missing: Vec<(String, u64, String)>,
}

impl Timing {
    pub fn new() -> Self {
        Self::from(None, LENGTHS_MS[0])
    }

    fn from(last: Option<Clocks>, length_ms: u64) -> Self {
        Self {
            length_ms,
            begin: last,
            last,
            paused_ms: 0,
            paused: false,
            samples: 0,
            steps_ms: Vec::new(),
            // These two are always in the line.
            missing: ["cpu_usage", "memory_used"]
                .map(|name| (name.into(), 0, String::new()))
                .into(),
        }
    }

    /// Call it at the end of a pause, before the next sample.
    pub fn resumed(&mut self, paused_ms: u64) {
        if self.last.is_some() {
            self.paused_ms += paused_ms;
            self.paused = true;
        }
    }

    /// Counts a sample, and gives the line if it is time for one.
    pub fn sample(&mut self, snapshot: &Snapshot) -> Option<String> {
        let now = Clocks {
            boot_ms: snapshot.boot_ms,
            awake_ms: snapshot.awake_ms,
        };
        let last = self.last.replace(now)?;
        let begin = *self.begin.get_or_insert(last);
        let awake = |since: Clocks| now.awake_ms - since.awake_ms;
        // Both clocks are cut to milliseconds, so this can be one below zero.
        let slept = |since: Clocks| (now.boot_ms - since.boot_ms).saturating_sub(awake(since));

        self.samples += 1;
        if !std::mem::take(&mut self.paused) && slept(last) <= SLEEP_MS {
            self.steps_ms.push(awake(last));
        }
        for (name, reason) in snapshot.metrics.missing() {
            self.count(name.into(), reason);
        }
        for (index, gpu) in snapshot.gpus.iter().enumerate() {
            for (name, reason) in gpu.metrics.missing() {
                self.count(format!("gpu{index}.{name}"), reason);
            }
        }

        let awake_ms = awake(begin) - self.paused_ms;
        if awake_ms < self.length_ms {
            return None;
        }
        let mut line = format!(
            "timing awake_ms={awake_ms} slept_ms={} paused_ms={} samples={}",
            slept(begin),
            self.paused_ms,
            self.samples
        );
        self.steps_ms.sort_unstable();
        if let (Some(min), Some(max)) = (self.steps_ms.first(), self.steps_ms.last()) {
            let median = self.steps_ms[self.steps_ms.len() / 2];
            line += &format!(" median_ms={median} min_ms={min} max_ms={max}");
        }
        for (name, count, reason) in &self.missing {
            line += &format!(" {name}={count}");
            if *count > 0 {
                line += &format!(":{reason}");
            }
        }
        *self = Self::from(Some(now), LENGTHS_MS[1]);
        Some(line)
    }

    fn count(&mut self, name: String, reason: &str) {
        if let Some((_, count, last)) = self.missing.iter_mut().find(|(known, ..)| *known == name) {
            *count += 1;
            *last = reason.into();
        } else {
            self.missing.push((name, 1, reason.into()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use t3th3r_proto::v2::{
        Gpu, GpuMetrics, Metric, Metrics, Platform, Reason, Source, Unit, VERSION,
    };

    /// Counts invented samples.
    struct Run {
        timing: Timing,
        snapshot: Snapshot,
        lines: Vec<String>,
    }

    impl Run {
        /// Begins with the first sample.
        fn new() -> Self {
            let mut run = Self {
                timing: Timing::new(),
                snapshot: Snapshot {
                    version: VERSION,
                    agent_version: "invented-version".into(),
                    platform: Platform::Macos,
                    run_id: "invented-run".into(),
                    seq: 0,
                    taken_at_unix_ms: 1_700_000_000_000,
                    boot_ms: 7_000_000,
                    awake_ms: 5_000_000,
                    device: Default::default(),
                    metrics: Metrics::default(),
                    gpus: Vec::new(),
                    programs: None,
                    servers: None,
                },
                lines: Vec::new(),
            };
            run.sample(0, 0);
            run
        }

        /// The next sample, after this time awake and this sleep.
        fn sample(&mut self, awake_ms: u64, slept_ms: u64) {
            self.snapshot.seq += 1;
            self.snapshot.awake_ms += awake_ms;
            self.snapshot.boot_ms += awake_ms + slept_ms;
            self.lines.extend(self.timing.sample(&self.snapshot));
        }

        /// The only line since the last call.
        fn line(&mut self) -> String {
            assert_eq!(self.lines.len(), 1);
            self.lines.remove(0)
        }
    }

    fn missing<T>(unit: Unit, source: Source, reason: Reason) -> Option<Metric<T>> {
        Some(Metric::unavailable(unit, source, 1_700_000_000_000, reason))
    }

    #[test]
    fn the_first_line_comes_after_a_minute_and_the_next_after_ten() {
        let mut run = Run::new();
        for _ in 0..59 {
            run.sample(1_000, 0);
        }
        assert!(run.lines.is_empty());
        run.sample(1_003, 0);
        assert_eq!(
            run.line(),
            "timing awake_ms=60003 slept_ms=0 paused_ms=0 samples=60 \
             median_ms=1000 min_ms=1000 max_ms=1003 cpu_usage=0 memory_used=0"
        );
        for _ in 0..599 {
            run.sample(1_000, 0);
        }
        assert!(run.lines.is_empty());
        for _ in 0..601 {
            run.sample(1_000, 0);
        }
        assert_eq!(run.lines.len(), 2);
        assert_eq!(run.lines[0], run.lines[1]);
        assert!(
            run.lines[0].starts_with("timing awake_ms=600000 slept_ms=0 paused_ms=0 samples=600 ")
        );
    }

    #[test]
    fn a_line_names_every_missing_reading_and_holds_none() {
        let mut run = Run::new();
        let at = 1_700_000_000_000;
        run.snapshot.metrics = Metrics {
            cpu_usage: Some(Metric::measured(12.25, Unit::Percent, Source::MACH_CPU, at)),
            system_power: missing(Unit::Watts, Source::MACOS_SMC, Reason::NOT_PRESENT),
            gpu_wired_limit: missing(Unit::Bytes, Source::MACOS_SYSCTL, Reason::SYSTEM_DEFAULT),
            ..Metrics::default()
        };
        run.snapshot.gpus = ["invented-key", "other-key"]
            .map(|key| Gpu {
                key: key.into(),
                name: None,
                metrics: GpuMetrics {
                    vram_used: missing(Unit::Bytes, Source::WINDOWS_PDH, Reason::NO_WINDOW),
                    ..GpuMetrics::default()
                },
            })
            .into();
        for _ in 0..60 {
            run.sample(1_000, 0);
        }
        run.lines.clear();

        // Three samples without a rate, with two reasons.
        run.snapshot.gpus[0].metrics = GpuMetrics::default();
        for reason in [Reason::NO_WINDOW, Reason::NO_WINDOW, Reason::READ_FAILED] {
            run.snapshot.metrics.cpu_usage = missing(Unit::Percent, Source::MACH_CPU, reason);
            run.sample(1_004, 0);
        }
        run.snapshot.metrics.cpu_usage =
            Some(Metric::measured(12.25, Unit::Percent, Source::MACH_CPU, at));
        run.sample(998, 0);
        for _ in 0..596 {
            run.sample(1_000, 0);
        }
        assert_eq!(
            run.line(),
            "timing awake_ms=600010 slept_ms=0 paused_ms=0 samples=600 \
             median_ms=1000 min_ms=998 max_ms=1004 cpu_usage=3:read_failed memory_used=0 \
             system_power=600:not_present gpu1.vram_used=600:no_window"
        );
    }

    #[test]
    fn sleep_and_pauses_are_counted_but_are_no_spacing() {
        let mut run = Run::new();
        // Two clocks that are cut to milliseconds can be one apart.
        run.sample(1_000, 1);
        run.sample(1_500, 600_000);
        run.sample(1_200, 1_000);
        run.timing.resumed(300_000);
        run.sample(301_100, 0);
        for _ in 0..55 {
            run.sample(1_000, 0);
        }
        assert!(run.lines.is_empty());
        run.sample(1_000, 0);
        assert_eq!(
            run.line(),
            "timing awake_ms=60800 slept_ms=601001 paused_ms=300000 samples=60 \
             median_ms=1000 min_ms=1000 max_ms=1200 cpu_usage=0 memory_used=0"
        );
        // The next line begins with nothing.
        for _ in 0..600 {
            run.sample(1_000, 0);
        }
        assert!(
            run.line()
                .starts_with("timing awake_ms=600000 slept_ms=0 paused_ms=0 samples=600 ")
        );
    }

    #[test]
    fn a_pause_before_the_first_sample_is_in_no_line() {
        let mut run = Run::new();
        run.timing = Timing::new();
        run.timing.resumed(40_000);
        for _ in 0..61 {
            run.sample(1_000, 0);
        }
        assert!(
            run.line()
                .starts_with("timing awake_ms=60000 slept_ms=0 paused_ms=0 samples=60 ")
        );
    }

    #[test]
    fn a_line_without_any_regular_step_has_no_spacing() {
        let mut run = Run::new();
        run.sample(70_000, 5_000);
        assert_eq!(
            run.line(),
            "timing awake_ms=70000 slept_ms=5000 paused_ms=0 samples=1 cpu_usage=0 memory_used=0"
        );
    }
}
