//! What a machine has used since midnight. In these tests the day begins at `START`.

use super::*;
use t3th3r_hub::history::energy::{Day, Used, add_up};

const TODAY: Day = Day {
    from_ms: START as u64,
    to_ms: (START + DAY) as u64,
};
const CARD_2: &str = "0000:02:00.0";

fn system(value: f64) -> Reading {
    reading("system_power", "macos_smc", "watts", value)
}

fn chip(value: f64) -> Reading {
    Reading {
        status: "estimated",
        ..reading("chip_power", "macos_ioreport", "watts", value)
    }
}

/// Each 10 seconds of it are one watt-hour.
fn hot() -> Vec<Reading> {
    vec![system(360.0)]
}

impl Hub {
    fn used(&mut self) -> Option<Used> {
        self.used_on(TODAY)
    }

    fn used_on(&mut self, day: Day) -> Option<Used> {
        add_up(&mut self.db, 1, day).unwrap()
    }

    /// The covered time of a machine that always draws as much as in `hot`.
    fn covered(&mut self) -> i64 {
        let used = self.used().expect("somebody measured it");
        let covered_ms = used.covered_ms as i64;
        assert_near(used.watt_hours, covered_ms as f64 / 10_000.0);
        covered_ms
    }

    /// These buckets waited in the agent until now.
    fn receive(&mut self, agent: &Agent, buckets: &[(u32, Json)], ms: i64) {
        for (run, bucket) in buckets {
            let request = request(*run, agent.boot + ms, std::slice::from_ref(bucket));
            let arrived = (START + ms) as u64;
            store(&mut self.db, 1, arrived, &checked(&request)).unwrap();
        }
    }
}

fn assert_near(value: f64, expected: f64) {
    let is_near = (value - expected).abs() < 1e-6 * expected.abs().max(1.0);
    assert!(is_near, "{value} and not {expected}");
}

/// Compares the energy, in watts times seconds, and the covered seconds.
fn assert_used(used: Option<Used>, watt_seconds: f64, seconds: f64) -> Used {
    let used = used.expect("somebody measured it");
    assert_near(used.watt_hours, watt_seconds / 3_600.0);
    assert_near(used.covered_ms as f64, seconds * 1_000.0);
    used
}

/// What the agent did, and how long somebody measured it.
fn covered(test: &str, work: impl FnOnce(&mut Agent)) -> i64 {
    let mut hub = Hub::new(&format!("energy {test}"));
    let mut agent = Agent::new();
    work(&mut agent);
    hub.store(&agent);
    hub.covered()
}

#[test]
fn only_measured_time_has_energy() {
    // The first sample has no step before it.
    let normal = covered("normal", |agent| agent.run(0, 60_000, |_| hot()));
    assert_eq!(normal, 59_000);

    let pause = covered("pause", |agent| {
        agent.run(0, 20_000, |_| hot());
        agent.paused = 30_000;
        agent.run(50_000, 70_000, |_| hot());
    });
    assert_eq!(pause, 19_000 + 1_000 + 19_000);

    // The second awake before the sleep and after it is measured time. More than 5 seconds are a hole.
    for (awake, counted) in [(1_000, 1_000), (5_000, 5_000), (5_001, 0), (7_000, 0)] {
        let sleep = covered("sleep", |agent| {
            agent.run(0, 20_000, |_| hot());
            agent.sleep(600_000);
            agent.run(619_000 + awake, 640_000, |_| hot());
        });
        let after = (640_000 - 619_000 - awake - 1) / 1_000 * 1_000;
        assert_eq!(sleep, 19_000 + counted + after, "{awake}");
    }

    let stop = covered("stop", |agent| {
        agent.run(0, 20_000, |_| hot());
        agent.start();
        agent.run(23_000, 40_000, |_| hot());
        agent.reboot(50_000);
        agent.run(100_000, 120_000, |_| hot());
    });
    assert_eq!(stop, 19_000 + 16_000 + 19_000);
}

#[test]
fn a_hole_has_no_energy_wherever_it_is() {
    // Each time the machine is measured from 0 on, with one hole after the first time and before the
    // second one. The last sample is at 59 seconds.
    for (from, to, hole) in [
        // Inside of a bucket.
        (11_000, 16_000, 0),
        (11_000, 16_001, 5_001),
        (10_000, 18_500, 8_500),
        // Between two buckets.
        (19_000, 24_000, 0),
        (19_000, 24_001, 5_001),
        (18_000, 41_000, 23_000),
        // The next bucket is complete.
        (14_000, 20_000, 6_000),
        (4_000, 40_000, 36_000),
    ] {
        let sum = covered("hole", |agent| {
            agent.run(0, from + 1_000, |_| hot());
            agent.run(to, 59_000, |_| hot());
            agent.sample(59_000, &hot());
        });
        assert_eq!(sum, 59_000 - hole, "{from} {to}");
    }

    // 6.5 seconds awake and a short sleep in one step of a bucket.
    let sleep = covered("hole and sleep", |agent| {
        agent.run(0, 11_000, |_| hot());
        agent.sleep(1_500);
        agent.run(18_000, 60_000, |_| hot());
    });
    assert_eq!(sleep, 59_000 - 8_000);

    // The bucket knows only the longest one of two.
    let two = covered("two holes", |agent| {
        agent.run(0, 5_000, |_| hot());
        for ms in [10_500, 17_000, 18_000, 26_000] {
            agent.sample(ms, &hot());
        }
    });
    assert_eq!(two, 4_000 + 1_000);
    // A computer that is so slow is never measured.
    let mut hub = Hub::new("energy slow");
    let mut agent = Agent::new();
    for ms in (0..600_000).step_by(6_000) {
        agent.sample(ms, &hot());
    }
    hub.store(&agent);
    assert_eq!(hub.used(), None);
}

#[test]
fn lost_buckets_have_no_energy() {
    for paused in [0, 12_000] {
        let mut agent = Agent::new();
        // The last bucket before the pause has 2 seconds.
        agent.run(0, 22_000, |_| hot());
        agent.paused = paused;
        agent.run(22_000 + paused, 60_000 + paused, |_| hot());
        let buckets = agent.buckets();
        for lost in 1..buckets.len() - 1 {
            let mut hub = Hub::new("energy lost");
            let (mut kept, end) = (buckets.clone(), 60_000 + paused);
            kept.remove(lost);
            hub.receive(&agent, &kept, end);
            // Without the row before, the second between them is lost, too.
            let gone = buckets[lost].1["n"].as_i64().unwrap() * 1_000 + 1_000;
            assert_eq!(hub.covered(), 59_000 - gone, "{paused} {lost}");
            // It comes later.
            hub.receive(&agent, &buckets, end + 1_000);
            assert_eq!(hub.covered(), 59_000, "{paused} {lost}");
        }
    }

    // After another start of the machine 2 buckets are lost. The next one goes on by chance where the first
    // run ended, with its number and with its clocks.
    let mut hub = Hub::new("energy lost at a start");
    let mut agent = Agent::new();
    agent.run(0, 20_000, |_| hot());
    agent.start();
    (agent.boot, agent.awake) = (agent.boot - 100_000, agent.awake - 100_000);
    agent.run(100_000, 140_000, |_| hot());
    let mut buckets = agent.buckets();
    buckets.drain(2..4);
    hub.receive(&agent, &buckets, 140_000);
    assert_eq!(hub.covered(), 19_000 + 19_000);
}

/// Always the same numbers, each one from 0 on and below the one that the caller gives.
fn random() -> impl FnMut(u64) -> u64 {
    let mut state = 7_u64;
    move |below| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (state >> 33) % below
    }
}

/// An agent that does everything at random. The sum is never above what somebody measured, and not much
/// below it.
#[test]
fn no_accident_makes_energy_that_nobody_measured() {
    let mut random = random();
    let (mut all, mut found) = (0, 0);
    for world in 0..30 {
        let mut hub = Hub::new("energy random");
        let mut agent = Agent::new();
        agent.shift = random(10_000) as i64;
        let mut ms = -30_000 - random(9_000) as i64;
        while agent.samples.len() < 200 {
            match random(60) {
                0 => {
                    agent.paused = random(40_000) as i64;
                    ms += agent.paused;
                }
                1 => {
                    let sleep = 1_001 + random(100_000) as i64;
                    agent.sleep(sleep);
                    ms += sleep;
                }
                2 => agent.start(),
                3..8 => ms += random(9_000) as i64,
                _ => {}
            }
            ms += 1_000;
            agent.sample(ms, &hot());
        }
        let mut buckets = agent.buckets();
        for _ in 0..random(3) {
            buckets.remove(random(buckets.len() as u64) as usize);
        }
        hub.receive(&agent, &buckets, ms);
        let is_stored = |one: &Sample| {
            buckets.iter().any(|(run, bucket)| {
                let [first, last] = ["first_seq", "last_seq"].map(|name| bucket[name].as_i64());
                *run == one.run && (first.unwrap()..=last.unwrap()).contains(&one.seq)
            })
        };
        let steps = agent.samples.windows(2).map(|pair| {
            let step = pair[1].awake - pair[0].awake - pair[1].paused;
            let is_step = pair[0].run == pair[1].run && step <= 5_000;
            let is_known = is_step && pair.iter().all(is_stored);
            // After midnight.
            if is_known {
                step.min(pair[1].ms).max(0)
            } else {
                0
            }
        });
        let measured: i64 = steps.sum();
        let sum = hub.covered();
        assert!(sum <= measured, "{world}: {sum} of {measured}");
        assert!(sum >= measured * 9 / 10, "{world}: {sum} of {measured}");
        (all, found) = (all + measured, found + sum);
    }
    assert!(found >= all * 98 / 100, "{found} of {all}");
}

#[test]
fn a_failed_read_is_covered_by_the_others_of_its_slot() {
    let mut hub = Hub::new("energy failed");
    let mut agent = Agent::new();
    agent.run(-10_000, 30_000, |ms| match ms / 1_000 {
        12..14 => vec![failed(system(0.0))],
        // Nothing in the whole slot.
        20..30 => vec![failed(system(0.0)), cpu(1.0)],
        second => vec![system(100.0 + second as f64)],
    });
    hub.store(&agent);
    // The averages of the first slot and of the 8 good reads of the second one.
    let watts = [
        104.5,
        (100 * 8 + 10 + 11 + 14 + 15 + 16 + 17 + 18 + 19) as f64 / 8.0,
    ];
    assert_used(hub.used(), watts[0] * 9.0 + watts[1] * 10.0, 19.0);
}

#[test]
fn two_runs_in_one_slot_both_count() {
    let mut hub = Hub::new("energy two runs");
    let mut agent = Agent::new();
    agent.run(0, 4_000, |_| vec![system(100.0)]);
    agent.start();
    agent.run(6_000, 10_000, |_| vec![system(300.0)]);
    hub.store(&agent);
    assert_used(hub.used(), 3.0 * 100.0 + 3.0 * 300.0, 6.0);
}

#[test]
fn the_processor_and_each_card_count_for_themselves() {
    let mut hub = Hub::new("energy cards");
    let mut agent = Agent::new();
    // One sample every 5 seconds for 4 hours. The first card is away for 2 of them, and the second one
    // comes for the last one.
    for ms in (0..4 * HOUR).step_by(5_000) {
        let mut readings = vec![cpu(5.0), processor(60.0)];
        if !(HOUR..3 * HOUR).contains(&ms) {
            readings.push(board(200.0));
        }
        if ms >= 3 * HOUR {
            readings.push(Reading {
                gpu: CARD_2,
                ..board(50.0)
            });
        }
        agent.sample(ms, &readings);
    }
    hub.store(&agent);
    let seconds = [4.0, 2.0, 1.0].map(|hours| hours * 3_600.0);
    // The first bucket begins with the first sample, and the last one ends 5 seconds before the hour.
    let energy = (seconds[0] - 5.0) * 60.0 + (seconds[1] - 5.0) * 200.0 + seconds[2] * 50.0;
    let used = assert_used(hub.used(), energy, seconds[2]);
    assert_eq!(
        (used.scope, used.is_estimated),
        ("processor_and_gpus", true)
    );
    assert_eq!(used.sources, sources(&["windows_nvml", "windows_pdh"]));
    // Before the second card came, the shortest time was that of the first one.
    let energy = (3.0 * 3_600.0 - 5.0) * 60.0 + (3_600.0 - 5.0) * 200.0;
    let day = Day {
        to_ms: (START + 3 * HOUR) as u64,
        ..TODAY
    };
    assert_used(hub.used_on(day), energy, 3_600.0 - 5.0);
}

fn sources(names: &[&'static str]) -> BTreeSet<t3th3r_proto::api::Word> {
    names.iter().map(|name| (*name).into()).collect()
}

#[test]
fn the_day_has_one_scope_and_nothing_counts_twice() {
    type Readings = fn(i64) -> Vec<Reading>;
    let cases: [(Readings, f64, f64, &str, &[&str]); 7] = [
        // The chip is a part of the whole machine.
        (
            |_| vec![system(20.0), chip(8.0)],
            59.0 * 20.0,
            59.0,
            "machine",
            &["macos_smc"],
        ),
        (
            |_| vec![chip(8.0)],
            59.0 * 8.0,
            59.0,
            "chip",
            &["macos_ioreport"],
        ),
        // The watts of the whole machine come later. Then only they count.
        (
            |ms| {
                if ms < 30_000 {
                    vec![chip(8.0)]
                } else {
                    vec![chip(8.0), system(20.0)]
                }
            },
            30.0 * 20.0,
            30.0,
            "machine",
            &["macos_smc"],
        ),
        // They go away again, and the chip does not take their place.
        (
            |ms| {
                if ms < 30_000 {
                    vec![system(20.0)]
                } else {
                    vec![chip(8.0)]
                }
            },
            29.0 * 20.0,
            29.0,
            "machine",
            &["macos_smc"],
        ),
        (
            |_| vec![processor(60.0)],
            59.0 * 60.0,
            59.0,
            "processor",
            &["windows_pdh"],
        ),
        (
            |_| vec![board(200.0)],
            59.0 * 200.0,
            59.0,
            "gpus",
            &["windows_nvml"],
        ),
        (
            |_| vec![chip(8.0), processor(60.0), board(200.0)],
            59.0 * 8.0,
            59.0,
            "chip",
            &["macos_ioreport"],
        ),
    ];
    for (number, (readings, energy, seconds, scope, names)) in cases.into_iter().enumerate() {
        let mut hub = Hub::new("energy scope");
        let mut agent = Agent::new();
        agent.run(0, 60_000, readings);
        hub.store(&agent);
        let used = assert_used(hub.used(), energy, seconds);
        assert_eq!(used.scope, scope, "{number}");
        assert_eq!(used.is_estimated, scope != "machine", "{number}");
        assert_eq!(used.sources, sources(names), "{number}");
    }
}

#[test]
fn two_sources_of_one_part_count_once() {
    let mut hub = Hub::new("energy sources");
    let mut agent = Agent::new();
    agent.run(0, 30_000, |ms| {
        let another = Reading {
            source: "another",
            status: "estimated",
            ..system(200.0)
        };
        vec![if ms < 14_000 { system(100.0) } else { another }]
    });
    hub.store(&agent);
    let used = assert_used(hub.used(), 900.0 + 1_600.0 + 2_000.0, 29.0);
    assert!(used.is_estimated);
    assert_eq!(used.sources, sources(&["another", "macos_smc"]));
}

#[test]
fn nothing_measured_is_no_zero() {
    let mut hub = Hub::new("energy nothing");
    assert_eq!(hub.used(), None);
    let mut agent = Agent::new();
    agent.run(0, 60_000, |_| vec![cpu(5.0), failed(system(0.0))]);
    hub.store(&agent);
    assert_eq!(hub.used(), None);
    // One sample alone says nothing about any time.
    agent.start();
    agent.sample(70_000, &hot());
    hub.receive(&agent, &agent.buckets(), 70_000);
    assert_eq!(hub.used(), None);
    // Nothing drawn is an answer.
    agent.start();
    agent.run(80_000, 90_000, |_| vec![system(0.0)]);
    hub.receive(&agent, &agent.buckets(), 90_000);
    assert_used(hub.used(), 0.0, 9.0);
}

#[test]
fn a_day_begins_and_ends_at_midnight() {
    // The energy of yesterday is easy to see.
    let watts = |ms: i64| vec![system(if ms < 0 { 1e6 } else { 360.0 })];
    let mut hub = Hub::new("energy midnight");
    let mut agent = Agent::new();
    agent.run(-60_000, 60_000, watts);
    hub.store(&agent);
    assert_eq!(hub.covered(), 59_000);
    // The next day begins with nothing, although the last bucket ends with it.
    let next = |from: i64| Day {
        from_ms: (START + from) as u64,
        to_ms: (START + from + DAY) as u64,
    };
    assert_eq!(hub.used_on(next(60_000)), None);
    assert_eq!(hub.used_on(next(50_000)).unwrap().covered_ms, 9_000);

    // With two clocks a bucket can have both days. What was before midnight does not count. If its middle
    // is before midnight, it belongs to yesterday, and up to 5 seconds are lost.
    for (shift, lost) in [(1_000, 0), (4_000, 0), (6_000, 3_000), (9_000, 0)] {
        let mut hub = Hub::new("energy two clocks");
        let mut agent = Agent::new();
        agent.shift = shift;
        agent.run(-60_000, 60_000, |_| hot());
        hub.store(&agent);
        assert_eq!(hub.covered(), 59_000 - lost, "{shift}");
    }

    // The seconds before midnight do not take the place of a hole after it.
    let mut hub = Hub::new("energy hole at midnight");
    let mut agent = Agent::new();
    agent.shift = 4_000;
    agent.run(-60_000, 0, |_| hot());
    agent.run(5_000, 60_000, |_| hot());
    hub.store(&agent);
    assert_eq!(hub.covered(), 59_000 - 5_000);
}

#[test]
fn a_long_day_has_all_its_hours() {
    for hours in [23, 24, 25] {
        let mut hub = Hub::new("energy long");
        let mut agent = Agent::new();
        for from in [-60_000, 0, hours * HOUR - 60_000, hours * HOUR] {
            agent.run(from, from + 60_000, |_| hot());
        }
        let end = hours * HOUR + 60_000;
        hub.receive(&agent, &agent.buckets(), end);
        let day = |from: i64, to: i64| Day {
            from_ms: (START + from) as u64,
            to_ms: (START + to) as u64,
        };
        let covered = |hub: &mut Hub, day: Day| hub.used_on(day).unwrap().covered_ms;
        let today = day(0, hours * HOUR);
        assert_eq!(covered(&mut hub, today), 118_000);
        let tomorrow = day(hours * HOUR, 2 * DAY);
        assert_eq!(covered(&mut hub, tomorrow), 59_000);
    }
}

#[test]
fn late_buckets_count_on_their_own_day() {
    let mut hub = Hub::new("energy late");
    let mut agent = Agent::new();
    (agent.boot, agent.awake) = (3 * DAY, 3 * DAY);
    agent.run(-2 * DAY, -2 * DAY + 60_000, |_| hot());
    agent.run(0, 60_000, |_| hot());
    let buckets = agent.buckets();
    let (old, new) = buckets.split_at(6);
    hub.receive(&agent, &new[..3], 30_000);
    // The first one of today follows a bucket that the hub does not have yet.
    assert_eq!(hub.covered(), 29_000);
    hub.receive(&agent, &new[3..], 660_000);
    assert_eq!(hub.covered(), 59_000);
    hub.receive(&agent, old, 670_000);
    assert_eq!(hub.covered(), 59_000);
}

/// The hub knows the time of a bucket only from its request. The bucket before says how late that was,
/// unless its own request was late, too.
#[test]
fn a_late_request_at_midnight() {
    for (late, counted) in [([0, 8_000], 0), ([8_000, 8_000], 7_000), ([8_000, 0], 0)] {
        let mut hub = Hub::new("energy late request");
        let mut agent = Agent::new();
        agent.run(-60_000, 0, |_| hot());
        let buckets = agent.buckets();
        for (number, (run, bucket)) in buckets.into_iter().enumerate() {
            let way = if number < 4 { 0 } else { late[number - 4] };
            hub.store_one(&agent, run, bucket, way);
        }
        let covered = hub.used().map_or(0, |used| used.covered_ms);
        assert_eq!(covered, counted, "{late:?}");
    }
}

#[test]
fn another_clock_of_the_hub_does_not_count_twice() {
    let mut hub = Hub::new("energy clock");
    let mut agent = Agent::new();
    agent.run(0, 60_000, |_| hot());
    let buckets = agent.buckets();
    for (number, (run, bucket)) in buckets.into_iter().enumerate() {
        // For the first 3 buckets the clock was 10 minutes fast.
        let fast = if number < 3 { 600_000 } else { 0 };
        hub.store_one(&agent, run, bucket, fast);
    }
    // They keep their time, and it is still today.
    assert_eq!(hub.covered(), 59_000);
}

/// Somebody sets the clock of the hub back by 5 minutes, so each slot of these minutes has two rows.
#[test]
fn a_part_has_only_the_time_of_its_own_rows() {
    let (set, end) = (600_000, 900_000);
    // The time with a card, the step between two samples before the clock was set and after it, and the
    // time of the card that the hub can be sure of.
    for (card, steps, seconds) in [
        (300_000..set, [1_000, 1_000], 300.0),
        (set..end, [1_000, 1_000], 300.0),
        // Its first sample has a step of 2 seconds.
        (set..end, [2_000, 1_000], 301.0),
        // The 5 samples of each 10 seconds can also be from the other row, and there they are 5 seconds,
        // or 5.5 in the first one.
        (300_000..set, [2_000, 1_000], 150.5),
    ] {
        let mut hub = Hub::new("energy rows");
        let mut agent = Agent::new();
        let before = (0..set).step_by(steps[0] as usize);
        for ms in before.chain((set..end).step_by(steps[1] as usize)) {
            let mut readings = vec![processor(50.0)];
            if card.contains(&ms) {
                readings.push(board(300.0));
            }
            agent.sample(ms, &readings);
        }
        for (run, bucket) in agent.buckets() {
            let is_before = bucket["first_boot_ms"].as_i64().unwrap() < agent.boot + set;
            hub.store_one(&agent, run, bucket, if is_before { 0 } else { -300_000 });
        }
        // The first sample has no step before it.
        let processor = (end - steps[1]) as f64 / 1_000.0 * 50.0;
        assert_used(hub.used(), processor + seconds * 300.0, seconds);
    }

    // Of 6 samples only one has a card, and all others together can stand for the whole time.
    let mut hub = Hub::new("energy one of two rows");
    let mut agent = Agent::new();
    agent.sample(0, &[]);
    agent.sample(5_000, &[]);
    agent.start();
    agent.sample(6_000, &[board(300.0)]);
    agent.run(7_000, 10_000, |_| Vec::new());
    hub.store(&agent);
    assert_used(hub.used(), 0.75 * 300.0, 0.75);

    // The only sample with a card is the first one of a run, so it stands for no time.
    let mut hub = Hub::new("energy first of two rows");
    let mut agent = Agent::new();
    agent.sample(0, &[board(300.0)]);
    agent.start();
    agent.run(5_000, 10_000, |_| Vec::new());
    hub.store(&agent);
    assert_eq!(hub.used(), None);
}

/// Somebody sets the clock of the hub back by 10 minutes. The machine had other watts then, and it was too slow
/// for one sample a second in one of the two times. A sample of that time stands for more, and nobody knows
/// which watts it had. So the hub takes the least energy that it can be.
#[test]
fn a_long_step_does_not_give_its_time_to_the_watts_of_another_row() {
    let length = 600_000;
    let set = HOUR + length;
    // The steps and the watts before the clock was set and after it, the energy that somebody measured, and
    // how much of it is missing in the sum.
    for (steps, watts, energy, missing) in [
        (
            [2_000, 1_000],
            [50.0, 300.0],
            598.0 * 50.0 + 601.0 * 300.0,
            0.0,
        ),
        (
            [3_000, 1_000],
            [50.0, 300.0],
            597.0 * 50.0 + 602.0 * 300.0,
            0.0,
        ),
        (
            [1_000, 2_000],
            [300.0, 50.0],
            599.0 * 300.0 + 599.0 * 50.0,
            0.0,
        ),
        // The first sample of all has no step, so one second in the first slot can be from both.
        (
            [1_000, 1_000],
            [50.0, 300.0],
            599.0 * 50.0 + 600.0 * 300.0,
            250.0,
        ),
        // Here the long steps had the high watts. 5 seconds of each slot can be from both, and 2.5 seconds of
        // the first one.
        (
            [2_000, 1_000],
            [300.0, 50.0],
            598.0 * 300.0 + 601.0 * 50.0,
            59.0 * 5.0 * 250.0 + 2.5 * 250.0,
        ),
    ] {
        let mut hub = Hub::new("energy long steps");
        let mut agent = Agent::new();
        for (from, step, watts) in [(HOUR, steps[0], watts[0]), (set, steps[1], watts[1])] {
            for ms in (from..from + length).step_by(step) {
                agent.sample(ms, &[system(watts)]);
            }
        }
        for (run, bucket) in agent.buckets() {
            let is_before = bucket["first_boot_ms"].as_i64().unwrap() < agent.boot + set;
            hub.store_one(&agent, run, bucket, if is_before { 0 } else { -length });
        }
        let last = (2 * length - steps[1] as i64) as f64 / 1_000.0;
        assert_used(hub.used(), energy - missing, last);
    }
}

/// A card comes and goes while somebody sets the clock of the hub again and again, and in every second world
/// it is always there. It has few watts while the machine is slow.
#[test]
fn no_accident_gives_a_card_the_time_or_the_watts_of_another_row() {
    let mut random = random();
    let (mut all, mut found) = ([0.0; 2], [0.0; 2]);
    for world in 0..20 {
        let mut hub = Hub::new("energy random card");
        let mut agent = Agent::new();
        let (mut ms, mut is_there, mut is_slow) = (HOUR, true, false);
        for _ in 0..600 {
            let step = [1_000, 1_000, 1_000, 1_500, 3_000, 7_000][random(6) as usize];
            ms += if is_slow { step.max(3_000) } else { step };
            is_there ^= random(40) == 0;
            is_slow ^= random(100) == 0;
            // Now and then a read fails.
            let is_read = world % 2 == 1 || is_there && random(20) > 0;
            let card = is_read.then(|| board(if is_slow { 40.0 } else { 360.0 }));
            let mut readings = vec![processor(0.0)];
            readings.extend(card);
            agent.sample(ms, &readings);
        }
        // The energy, in watts times seconds, and the seconds.
        let (mut measured, mut set) = ([0.0; 2], 0);
        for (run, bucket) in agent.buckets() {
            let [first, last] =
                ["first_seq", "last_seq"].map(|name| bucket[name].as_u64().unwrap() as usize);
            let samples = agent.samples[first - 1..last].iter();
            let watts = samples.filter_map(|one| one.readings.get(1)?.value);
            let watts: Vec<_> = watts.collect();
            if !watts.is_empty() {
                let steps = agent.samples[first.max(2) - 2..last].windows(2);
                let steps = steps.map(|pair| pair[1].ms - pair[0].ms);
                let ms: i64 = steps.filter(|step| *step <= 5_000).sum();
                let (n, seconds) = (watts.len() as f64, ms as f64 / 1_000.0);
                measured[0] += watts.iter().sum::<f64>() / n * seconds;
                measured[1] += seconds;
            }
            if random(15) == 0 {
                set = random(4) as i64 * -150_000;
            }
            hub.store_one(&agent, run, bucket, set);
        }
        let used = hub.used().unwrap();
        let sum = [used.watt_hours * 3_600.0, used.covered_ms as f64 / 1_000.0];
        println!("{world}: {sum:?} of {measured:?}");
        for index in 0..2 {
            assert!(
                sum[index] <= measured[index],
                "{world}: {sum:?} of {measured:?}"
            );
            all[index] += measured[index];
            found[index] += sum[index];
        }
    }
    println!("{found:?} of {all:?}");
    assert!(found[1] >= all[1] * 0.8, "{found:?} of {all:?}");
}

#[test]
fn the_energy_of_another_machine_stays_out() {
    let mut hub = Hub::new("energy others");
    let mut agent = Agent::new();
    agent.run(0, 60_000, |_| hot());
    hub.run("INSERT INTO nodes(id, node_id, name) VALUES (2, 'b', 'Other')");
    for (run, bucket) in agent.buckets() {
        let request = request(run, agent.boot + 60_000, &[bucket]);
        let arrived = (START + 60_000) as u64;
        store(&mut hub.db, 2, arrived, &checked(&request)).unwrap();
    }
    assert_eq!(hub.used(), None);
}

/// A stolen token can store anything that has the right form.
#[test]
fn hostile_rows_give_a_number() {
    let largest = (1_i64 << 53) - 1;
    let mut hub = Hub::new("energy hostile");
    let mut seq = 0;
    for (first_boot, last_boot, first_awake, last_awake, step, paused) in [
        (0, largest, 0, largest, 0, 0),
        (largest, largest, largest, largest, largest, largest),
        (largest, largest, 0, 0, 0, 0),
        (largest, largest, 0, largest, largest, 0),
        (largest, largest, 0, largest, 0, largest),
        (largest, largest, 0, largest, 0, 0),
    ] {
        seq += 1;
        let bucket = json!({
            "first_seq": seq, "last_seq": seq, "n": 1,
            "first_boot_ms": first_boot, "last_boot_ms": last_boot,
            "first_awake_ms": first_awake, "last_awake_ms": last_awake,
            "max_step_ms": step, "max_wake_step_ms": step, "paused_ms": paused,
            "series": [{"metric": "system_power", "source": "a", "unit": "bytes",
                "status": "measured", "n": 1, "sum": 1e300, "min": -1e300, "max": 1e300}],
        });
        let request = request(1, largest, &[bucket]);
        store(&mut hub.db, 1, START as u64 + 5_000, &checked(&request)).unwrap();
    }
    let used = hub.used().unwrap();
    assert!(used.watt_hours.is_finite(), "{used:?}");
    // No bucket has more than 10 seconds and the step before it.
    assert!((1..=6 * 15_000).contains(&used.covered_ms), "{used:?}");

    // Many rows in one slot. Their watts times their milliseconds are more than a number can be.
    for watts in ["1e300", "-1e300"] {
        hub.run(&format!(
            "DELETE FROM buckets; DELETE FROM p10;
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 20000)
             INSERT INTO buckets SELECT 1, 'a', i * 2, i * 2 + 1, 2, {0} / 1000, {0}, 0, 0,
               i * 10000, i * 10000 + 5000, 5000, 0, 0 FROM n;
             INSERT INTO p10 SELECT {0} / 1000, id, 40000, {watts} * 40000, {watts}, {watts} FROM series;",
            START
        ));
        let used = hub.used().unwrap();
        assert_eq!(used.covered_ms, 20_000 * 5_000);
        assert_eq!(used.watt_hours.abs(), 1e300, "{used:?}");
    }

    // More parts than any machine has. Reading them would hold up the others.
    let insert = |count: i64| {
        format!(
            "DELETE FROM series; DELETE FROM p10; DELETE FROM p300;
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {count})
             INSERT INTO series SELECT i, 1, 'board_power', i, 'a', 'watts', 'measured' FROM n;
             INSERT INTO p10 SELECT {0}, id, 1, 1, 1, 1 FROM series;
             INSERT INTO p300 SELECT {0}, id, 1, 1, 1, 1 FROM series;",
            START / 1_000
        )
    };
    hub.run(&insert(32));
    assert!(hub.used().is_some());
    hub.run(&insert(33));
    assert_eq!(hub.used(), None);
}
