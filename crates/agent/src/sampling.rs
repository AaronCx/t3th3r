//! The loop that takes one sample each second.

use std::time::{Duration, Instant};
use t3th3r_proto::v2::{Collector, Snapshot, VERSION, unix_ms};

/// The least time between the beginnings of two samples, because a rate needs half a second.
const SHORTEST_STEP: Duration = Duration::from_millis(600);

/// The first whole second that is not in the past and not too close to the beginning of the last
/// sample. Both times count from the start of the loop. Skipped ticks are never made up.
fn next_tick(now: Duration, last: Duration) -> Duration {
    let earliest = now.max(last + SHORTEST_STEP);
    Duration::from_secs(earliest.as_secs() + u64::from(earliest.subsec_nanos() > 0))
}

fn run_id() -> Result<String, &'static str> {
    let mut id = [0; 16];
    getrandom::fill(&mut id).map_err(|_| "Could not get random numbers from the system.")?;
    Ok(id.map(|byte| format!("{byte:02x}")).concat())
}

/// Takes `count` samples and passes on each snapshot. Calls `ready` once, when the sources are
/// open and nothing is read yet.
pub fn run<C: Collector>(
    collector: &mut C,
    count: u16,
    ready: impl FnOnce(),
    now: impl Fn() -> Instant,
    wait: impl Fn(Duration),
    mut pass_on: impl FnMut(Snapshot) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let run_id = run_id()?;
    collector.open();
    ready();
    let start = now();
    let mut last = Duration::ZERO;
    // This one has no rates. It only begins the windows of the first sample.
    collector.collect();
    for seq in 1..=count.into() {
        let time = now() - start;
        wait(next_tick(time, last) - time);
        last = now() - start;
        let sample = collector.collect();
        let clocks = collector
            .clocks()
            .ok_or("Could not read the system clocks.")?;
        pass_on(Snapshot {
            version: VERSION,
            agent_version: env!("CARGO_PKG_VERSION").into(),
            platform: C::PLATFORM,
            run_id: run_id.clone(),
            seq,
            taken_at_unix_ms: unix_ms(),
            boot_ms: clocks.boot_ms,
            awake_ms: clocks.awake_ms,
            device: sample.device,
            metrics: sample.metrics,
            gpus: sample.gpus,
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use t3th3r_proto::v2::{Clocks, Collected, Fact, Platform, Source, violations};

    const fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn the_next_tick_leaves_no_short_window_and_makes_up_for_none() {
        for (last, now, tick) in [
            // Work that takes no time, after a sample that began on time or a little early.
            (0, 0, 1),
            (1_000, 1_000, 2),
            (1_999, 1_999, 3),
            // Samples that began late.
            (1_050, 1_060, 2),
            (1_400, 1_410, 2),
            (1_401, 1_410, 3),
            (1_700, 1_710, 3),
            // Work of 1.2 s, and work until exactly a tick.
            (2_000, 3_200, 4),
            (2_000, 4_000, 4),
            // A jump of 10 minutes.
            (5_000, 605_300, 606),
        ] {
            let next = next_tick(ms(now), ms(last));
            assert_eq!(next, Duration::from_secs(tick), "{last} {now}");
        }
    }

    /// A collector and a clock that only the loop moves.
    struct Fake {
        now: Cell<Duration>,
        /// How long each sample takes, tick 0 first.
        work: &'static [u64],
        /// How much too long each wait takes.
        late: u64,
        has_clocks: bool,
        /// What the loop did, and when.
        log: RefCell<Vec<(&'static str, u64)>>,
    }

    impl Fake {
        fn new(work: &'static [u64]) -> Self {
            Self {
                now: Cell::new(Duration::ZERO),
                work,
                late: 0,
                has_clocks: true,
                log: RefCell::default(),
            }
        }

        fn note(&self, what: &'static str) {
            let now = self.now.get().as_millis() as u64;
            self.log.borrow_mut().push((what, now));
        }

        /// Runs the loop until `pass_on` fails, and gives the snapshots.
        fn run(
            &self,
            count: u16,
            pass_on: impl Fn() -> Result<(), &'static str>,
        ) -> (Result<(), &'static str>, Vec<Snapshot>) {
            let start = Instant::now();
            let mut snapshots = Vec::new();
            let result = run(
                &mut &*self,
                count,
                || self.note("ready"),
                || start + self.now.get(),
                |time| self.now.set(self.now.get() + time + ms(self.late)),
                |snapshot| {
                    self.note("pass on");
                    snapshots.push(snapshot);
                    pass_on()
                },
            );
            (result, snapshots)
        }
    }

    impl Collector for &Fake {
        const PLATFORM: Platform = Platform::Linux;

        fn clocks(&self) -> Option<Clocks> {
            let now = self.now.get().as_millis() as u64;
            self.has_clocks.then_some(Clocks {
                boot_ms: 5_000 + now,
                awake_ms: 3_000 + now,
            })
        }

        fn open(&mut self) {
            self.note("open");
        }

        fn collect(&mut self) -> Collected {
            self.note("collect");
            let log = self.log.borrow();
            let tick = log.iter().filter(|(what, _)| *what == "collect").count() - 1;
            self.now.set(self.now.get() + ms(self.work[tick]));
            let mut sample = Collected::default();
            sample.device.model = Some(Fact {
                value: format!("tick {tick}"),
                source: Source::MACOS_SYSCTL,
            });
            sample
        }
    }

    #[test]
    fn opens_once_drops_the_first_reading_and_stops_with_the_last_sample() {
        let fake = Fake::new(&[400, 500, 1_200, 30]);
        let before = unix_ms();
        let (result, snapshots) = fake.run(3, || Ok(()));
        assert_eq!(result, Ok(()));
        assert_eq!(
            *fake.log.borrow(),
            [
                ("open", 0),
                ("ready", 0),
                ("collect", 0),
                ("collect", 1_000),
                ("pass on", 1_500),
                ("collect", 2_000),
                ("pass on", 3_200),
                ("collect", 4_000),
                ("pass on", 4_030),
            ]
        );
        assert_eq!(fake.now.get(), ms(4_030), "no wait after the last sample");

        assert_eq!(snapshots.len(), 3);
        for ((seq, end), snapshot) in (1..).zip([1_500, 3_200, 4_030]).zip(&snapshots) {
            assert_eq!(snapshot.seq, seq);
            assert_eq!(
                snapshot.device.model.as_ref().unwrap().value,
                format!("tick {seq}")
            );
            assert_eq!(violations(snapshot), [""; 0]);
            assert_eq!(snapshot.platform, Platform::Linux);
            assert_eq!(snapshot.boot_ms, 5_000 + end);
            assert_eq!(snapshot.awake_ms, 3_000 + end);
            assert!((before..=unix_ms()).contains(&snapshot.taken_at_unix_ms));
        }
    }

    #[test]
    fn a_sample_that_begins_late_moves_the_next_one() {
        let mut fake = Fake::new(&[0; 3]);
        fake.late = 450;
        fake.run(2, || Ok(())).0.unwrap();
        let log = fake.log.borrow();
        let begun = log.iter().filter(|(what, _)| *what == "collect");
        assert!(begun.map(|(_, at)| *at).eq([0, 1_450, 3_450]));
    }

    #[test]
    fn the_samples_of_one_run_share_a_random_id() {
        let ids = [3, 1].map(|count| {
            let (_, snapshots) = Fake::new(&[0; 4]).run(count, || Ok(()));
            let id = snapshots[0].run_id.clone();
            assert!(snapshots.iter().all(|snapshot| snapshot.run_id == id));
            assert_eq!(id.len(), 32);
            assert!(id.bytes().all(|digit| b"0123456789abcdef".contains(&digit)));
            id
        });
        assert_ne!(ids[0], ids[1]);
    }

    #[test]
    fn a_failed_clock_gives_no_snapshot() {
        let mut fake = Fake::new(&[0, 0]);
        fake.has_clocks = false;
        let (result, snapshots) = fake.run(2, || Ok(()));
        assert_eq!(result, Err("Could not read the system clocks."));
        assert!(snapshots.is_empty());
        assert_eq!(fake.now.get(), ms(1_000));
    }

    #[test]
    fn stops_without_another_sample_or_wait_if_nobody_takes_the_snapshot() {
        let fake = Fake::new(&[0, 0]);
        let (result, snapshots) = fake.run(u16::MAX, || Err("closed"));
        assert_eq!(result, Err("closed"));
        assert_eq!(snapshots.len(), 1);
        assert_eq!(fake.now.get(), ms(1_000));
    }
}
