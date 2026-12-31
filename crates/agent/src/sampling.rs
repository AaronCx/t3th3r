//! The loop that takes one sample each second.

use std::time::{Duration, Instant};
use t3th3r_proto::v2::{Clocks, Collector, Moment, Snapshot, VERSION, unix_ms};

/// The least time between the beginnings of two samples, because a rate needs half a second.
const SHORTEST_STEP: Duration = Duration::from_millis(600);

/// The first whole second that is not in the past and not too close to the beginning of the last
/// sample. Both times count from the start of the loop. Skipped ticks are never made up.
fn next_tick(now: Duration, last: Duration) -> Duration {
    let earliest = now.max(last + SHORTEST_STEP);
    Duration::from_secs(earliest.as_secs() + u64::from(earliest.subsec_nanos() > 0))
}

/// A random ID of 32 digits.
pub fn new_id() -> Result<String, &'static str> {
    let mut id = [0; 16];
    getrandom::fill(&mut id).map_err(|_| "Could not get random numbers from the system.")?;
    Ok(id.map(|byte| format!("{byte:02x}")).concat())
}

fn clocks(collector: &impl Collector) -> Result<Clocks, &'static str> {
    collector
        .clocks()
        .ok_or("Could not read the system clocks.")
}

fn moment(collector: &impl Collector) -> Result<Moment, &'static str> {
    Ok(Moment {
        clocks: clocks(collector)?,
        unix_ms: unix_ms(),
    })
}

/// What the loop tells its caller.
pub enum Event<'a> {
    /// The run begins. No source is open yet.
    Started {
        run_id: &'a str,
    },
    /// The machine is in a pause. This comes again at each second of it.
    Paused {
        /// Whether the pause begins now.
        is_new: bool,
    },
    /// The next sample follows at once.
    Resumed {
        /// How long the machine was awake during the pause.
        paused_ms: u64,
    },
    Sample(Box<Snapshot>),
}

/// Takes a sample for each of the numbers and passes on what happens. Calls `ready` once, when the
/// sources are open and nothing is read yet. Takes no sample while `paused` is true, apart from
/// the reading before the first one.
///
/// `programs` says for each sample whether the snapshot gets the list of the programs. None means that this
/// run never asks for one, and false that somebody has switched it off.
pub fn run<C: Collector>(
    collector: &mut C,
    numbers: impl Iterator<Item = u64>,
    ready: impl FnOnce(),
    (now, wait): (impl Fn() -> Instant, impl Fn(Duration)),
    paused: impl Fn() -> bool,
    programs: impl Fn() -> Option<bool>,
    mut pass_on: impl FnMut(Event) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let run_id = new_id()?;
    pass_on(Event::Started { run_id: &run_id })?;
    collector.open();
    ready();
    let start = now();
    let mut last = Duration::ZERO;
    // This one has no rates. It only begins the windows of the first sample.
    collector.collect();
    if let Some(wanted) = programs() {
        collector.programs(moment(collector)?, wanted);
    }
    for seq in numbers {
        // The time awake when a pause began.
        let mut pause = None;
        loop {
            let time = now() - start;
            wait(next_tick(time, last) - time);
            last = now() - start;
            if !paused() {
                break;
            }
            let is_new = pause.is_none();
            if is_new {
                pause = Some(clocks(collector)?.awake_ms);
            }
            pass_on(Event::Paused { is_new })?;
        }
        if let Some(begin) = pause {
            let paused_ms = clocks(collector)?.awake_ms - begin;
            pass_on(Event::Resumed { paused_ms })?;
        }
        let sample = collector.collect();
        // The list has its own time, so it comes last and moves no other reading.
        let now = moment(collector)?;
        let programs = programs().and_then(|wanted| collector.programs(now, wanted));
        pass_on(Event::Sample(Box::new(Snapshot {
            version: VERSION,
            agent_version: env!("CARGO_PKG_VERSION").into(),
            platform: C::PLATFORM,
            run_id: run_id.clone(),
            seq,
            taken_at_unix_ms: now.unix_ms,
            boot_ms: now.clocks.boot_ms,
            awake_ms: now.clocks.awake_ms,
            device: sample.device,
            metrics: sample.metrics,
            gpus: sample.gpus,
            programs,
            // Whoever wants them asks the servers beside this loop, because one can hang.
            servers: None,
        })))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::ops::Range;
    use t3th3r_proto::v2::{Collected, Fact, Platform, Programs, Reason, Source, violations};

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
        /// From when to when there is a pause.
        pause: Range<u64>,
        has_clocks: bool,
        /// What the caller says about the list of the programs.
        programs: Option<bool>,
        paused_ms: Cell<u64>,
        /// What the loop did, and when.
        log: RefCell<Vec<(&'static str, u64)>>,
    }

    impl Fake {
        fn new(work: &'static [u64]) -> Self {
            Self {
                now: Cell::new(Duration::ZERO),
                work,
                late: 0,
                pause: 0..0,
                has_clocks: true,
                programs: None,
                paused_ms: Cell::default(),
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
            let mut id = String::new();
            let result = run(
                &mut &*self,
                1..=count.into(),
                || self.note("ready"),
                (
                    || start + self.now.get(),
                    |time| self.now.set(self.now.get() + time + ms(self.late)),
                ),
                || self.pause.contains(&(self.now.get().as_millis() as u64)),
                || self.programs,
                |event| {
                    match event {
                        Event::Started { run_id } => {
                            self.note("started");
                            id = run_id.into();
                        }
                        Event::Paused { is_new: true } => self.note("paused"),
                        Event::Paused { is_new: false } => self.note("still paused"),
                        Event::Resumed { paused_ms } => {
                            self.note("resumed");
                            self.paused_ms.set(paused_ms);
                        }
                        Event::Sample(snapshot) => {
                            self.note("pass on");
                            assert_eq!(snapshot.run_id, id);
                            snapshots.push(*snapshot);
                            return pass_on();
                        }
                    }
                    Ok(())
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

        /// Takes 50 ms. The answer has the time and the wish that it got.
        fn programs(&mut self, now: Moment, wanted: bool) -> Option<Programs> {
            self.note(if wanted { "programs" } else { "no programs" });
            assert_eq!(Some(now.clocks), self.clocks());
            self.now.set(self.now.get() + ms(50));
            Some(Programs::Unavailable {
                source: Source::MACOS_LIBPROC,
                attempted_at_unix_ms: now.unix_ms,
                reason: Reason::NO_WINDOW,
            })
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
                ("started", 0),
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

    /// The list belongs to the time of its snapshot, and nothing else waits for it.
    #[test]
    fn asks_for_the_programs_last_and_only_if_it_should() {
        let mut fake = Fake::new(&[400, 500, 1_200]);
        let (_, snapshots) = fake.run(2, || Ok(()));
        assert!(snapshots.iter().all(|snapshot| snapshot.programs.is_none()));
        assert!(
            !fake
                .log
                .borrow()
                .iter()
                .any(|(what, _)| what.ends_with("programs"))
        );
        for (wanted, what) in [(true, "programs"), (false, "no programs")] {
            fake = Fake::new(&[400, 500, 1_200]);
            fake.programs = Some(wanted);
            let (result, snapshots) = fake.run(2, || Ok(()));
            assert_eq!(result, Ok(()));
            assert_eq!(
                fake.log.borrow()[3..],
                [
                    ("collect", 0),
                    (what, 400),
                    ("collect", 1_000),
                    (what, 1_500),
                    ("pass on", 1_550),
                    ("collect", 2_000),
                    (what, 3_200),
                    ("pass on", 3_250),
                ]
            );
            for (snapshot, end) in snapshots.iter().zip([1_500, 3_200]) {
                assert_eq!(snapshot.boot_ms, 5_000 + end);
                assert_eq!(snapshot.awake_ms, 3_000 + end);
                let Some(Programs::Unavailable {
                    attempted_at_unix_ms,
                    ..
                }) = snapshot.programs
                else {
                    panic!("no answer about the programs");
                };
                assert_eq!(attempted_at_unix_ms, snapshot.taken_at_unix_ms);
            }
        }
        // Without a clock there is no snapshot, with or without the list.
        fake = Fake::new(&[0]);
        (fake.programs, fake.has_clocks) = (Some(true), false);
        let (result, snapshots) = fake.run(1, || Ok(()));
        assert_eq!(result, Err("Could not read the system clocks."));
        assert!(snapshots.is_empty());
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
    fn a_pause_takes_no_sample_and_leaves_no_hole_in_the_numbers() {
        let mut fake = Fake::new(&[0, 0, 100, 0, 0]);
        fake.pause = 2_500..5_500;
        let (result, snapshots) = fake.run(4, || Ok(()));
        assert_eq!(result, Ok(()));
        assert_eq!(
            fake.log.borrow()[4..],
            [
                ("collect", 1_000),
                ("pass on", 1_000),
                ("collect", 2_000),
                ("pass on", 2_100),
                ("paused", 3_000),
                ("still paused", 4_000),
                ("still paused", 5_000),
                ("resumed", 6_000),
                ("collect", 6_000),
                ("pass on", 6_000),
                ("collect", 7_000),
                ("pass on", 7_000),
            ]
        );
        assert_eq!(fake.paused_ms.get(), 3_000);
        assert!(snapshots.iter().map(|snapshot| snapshot.seq).eq(1..=4));
        let id = &snapshots[0].run_id;
        assert!(snapshots.iter().all(|snapshot| snapshot.run_id == *id));
    }

    /// Before the first sample there is no last one, but the caller hears of the pause all the same.
    #[test]
    fn a_pause_can_begin_before_the_first_sample() {
        let mut fake = Fake::new(&[0, 0]);
        fake.pause = 0..2_500;
        let (result, snapshots) = fake.run(1, || Ok(()));
        assert_eq!(result, Ok(()));
        assert_eq!(
            fake.log.borrow()[3..],
            [
                ("collect", 0),
                ("paused", 1_000),
                ("still paused", 2_000),
                ("resumed", 3_000),
                ("collect", 3_000),
                ("pass on", 3_000),
            ]
        );
        assert_eq!((fake.paused_ms.get(), snapshots[0].seq), (2_000, 1));
    }

    #[test]
    fn a_failed_clock_ends_a_pause_with_an_error() {
        let mut fake = Fake::new(&[0]);
        fake.pause = 0..10_000;
        fake.has_clocks = false;
        let (result, _) = fake.run(1, || Ok(()));
        assert_eq!(result, Err("Could not read the system clocks."));
        assert_eq!(fake.now.get(), ms(1_000));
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
