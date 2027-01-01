//! What the hub knows right now. All clocks and all machines here are invented.

use rusqlite::{Connection, params};
use serde_json::{Value as Json, json};
use t3th3r_hub::fleet::{Fleet, Known, Now, known, write_facts};
use t3th3r_hub::history::energy::{Day, Today, Used};
use t3th3r_hub::ingest::store;
use t3th3r_proto::api::{Alert, Device, Devices, Metric as Shown, Price, Programs, Total, Value};
use t3th3r_proto::v2::{
    Gpu, GpuMetrics, Ingest, MAX_WHOLE, Metric, Metrics, Reason, Snapshot, Source, Unit,
};

const MACOS: &str = include_str!("../../proto/tests/fixtures/snapshot-v2-macos.json");
const WINDOWS: &str = include_str!("../../proto/tests/fixtures/snapshot-v2-windows.json");
const EXAMPLE: &str = include_str!("../../proto/tests/fixtures/ingest-v2.json");
const PROGRAMS: &str = include_str!("../../proto/tests/fixtures/programs-v2.json");
const FROZEN: &str = include_str!("fixtures/devices.json");
const FROZEN_HARD: &str = include_str!("fixtures/devices-hard.json");

/// When the hub starts.
const START: u64 = 1_800_000_000_000;
/// The boot clock of the hub computer at that time, and the one of every machine.
const HUB_BOOT: u64 = 7_000_000;
const BOOT: u64 = 50_000_000;
const HOUR: u64 = 3_600_000;

/// Both clocks of the hub, so many milliseconds after its start.
fn at(ms: u64) -> Now {
    Now {
        unix_ms: START + ms,
        boot_ms: HUB_BOOT + ms,
    }
}

/// Moves every time in a snapshot.
fn move_times(json: &mut Json, by_ms: i64) {
    match json {
        Json::Object(fields) => {
            for (name, value) in fields {
                match value.as_i64() {
                    Some(ms) if name.ends_with("_unix_ms") => *value = json!(ms + by_ms),
                    _ => move_times(value, by_ms),
                }
            }
        }
        Json::Array(items) => items.iter_mut().for_each(|item| move_times(item, by_ms)),
        _ => {}
    }
}

/// A frozen example, taken so many milliseconds after the start of the hub.
fn example(text: &str, ms: u64) -> Snapshot {
    let mut json = serde_json::from_str(text).unwrap();
    move_times(&mut json, (START + ms - 1_700_000_000_000) as i64);
    json["seq"] = json!(ms);
    json["boot_ms"] = json!(BOOT + ms);
    json["awake_ms"] = json!(BOOT + ms);
    Snapshot::read(json.to_string().as_bytes()).unwrap()
}

/// 18.5 W for the whole machine and 9.25 W for its chip.
fn mac_at(ms: u64) -> Snapshot {
    example(MACOS, ms)
}

/// 65.4321 W for the processor and 120.125 W for the first GPU. The second one is a part of the
/// processor and has no watts and no memory of its own. Rates end 12 ms before the sample.
fn pc_at(ms: u64) -> Snapshot {
    example(WINDOWS, ms)
}

/// The first example with the programs of its account, 2,012 ms older than the sample.
fn mac_with_programs(ms: u64) -> Snapshot {
    with_programs(MACOS, 0, ms)
}

/// The second one, on which somebody has switched the list off.
fn pc_without_programs(ms: u64) -> Snapshot {
    with_programs(WINDOWS, 1, ms)
}

fn with_programs(text: &str, number: usize, ms: u64) -> Snapshot {
    let mut json: Json = serde_json::from_str(text).unwrap();
    let mut lists: Json = serde_json::from_str(PROGRAMS).unwrap();
    json["programs"] = lists[number]["programs"].take();
    example(&json.to_string(), ms)
}

/// The same snapshot after a change to its list.
fn change_list(live: &Snapshot, change: impl Fn(&mut Json)) -> Snapshot {
    let mut json = json!(live);
    change(&mut json["programs"]);
    Snapshot::read(json.to_string().as_bytes()).unwrap()
}

/// An Ollama that last said at this time after the start of the hub which models are loaded, if it ever did.
/// Then it has 7 on its disk.
fn server(port: u16, state: &str, listed: Option<u64>, models: &[&str]) -> Json {
    let models: Vec<_> = models.iter().map(|name| json!({"name": name})).collect();
    json!({"kind": "ollama", "port": port, "state": state, "version": "0.41.0", "models": models,
        "observed_at_unix_ms": listed.map(|ms| START + ms), "on_disk": listed.map(|_| 7)})
}

/// The same on a port that somebody added, without a model.
fn added(port: u16, state: &str, listed: Option<u64>) -> Json {
    let mut server = server(port, state, listed, &[]);
    server["is_added"] = json!(true);
    server
}

/// A port that somebody added, and on which no server has said who it is.
fn unknown(port: u16, state: &str) -> Json {
    json!({"kind": "unknown", "port": port, "state": state, "is_added": true, "models": []})
}

fn measured(list: &[Json]) -> Json {
    json!({"status": "measured", "list": list})
}

fn without_list(reason: &str) -> Json {
    json!({"status": "unavailable", "reason": reason})
}

/// The same snapshot with this in its field `servers`. With null it has none.
fn with_servers(live: &Snapshot, servers: &Json) -> Snapshot {
    let mut json = json!(live);
    json["servers"] = servers.clone();
    let live = Snapshot::read(json.to_string().as_bytes()).unwrap();
    assert_eq!(live.servers.is_some(), !servers.is_null());
    live
}

fn request(live: Snapshot) -> Ingest {
    Ingest {
        sent_at_unix_ms: live.taken_at_unix_ms,
        sent_boot_ms: live.boot_ms,
        paused: false,
        live,
        buckets: Vec::new(),
    }
}

fn unavailable<T>(unit: Unit, source: Source, ms: u64) -> Option<Metric<T>> {
    let reason = Reason::READ_FAILED;
    Some(Metric::unavailable(unit, source, START + ms, reason))
}

fn watts(value: f64, ms: u64) -> Option<Metric<f64>> {
    let source = Source::WINDOWS_NVML;
    Some(Metric::measured(value, Unit::Watts, source, START + ms))
}

type Down = Option<(Vec<u16>, Option<i64>)>;

struct Hub(Fleet);

impl Hub {
    /// Machines 1, 2 and so on, which have not sent anything yet.
    fn new(machines: i64) -> Self {
        let mut hub = Self(Fleet::new(at(0)));
        hub.0.look(at(0), (1..=machines).map(machine).collect());
        hub
    }

    /// The machine sends its sample at once, and the way takes no time.
    fn send(&mut self, node: i64, live: Snapshot) {
        let ms = live.boot_ms - BOOT;
        self.0.take(node, at(ms), &request(live));
    }

    /// The sample waits in the machine until `sent`, and its request on the way until `arrives`.
    fn send_late(&mut self, node: i64, live: Snapshot, sent: u64, arrives: u64) {
        let mut request = request(live);
        request.sent_at_unix_ms = START + sent;
        request.sent_boot_ms = BOOT + sent;
        self.0.take(node, at(arrives), &request);
    }

    /// The agent is in a pause since this sample, and says so.
    fn send_paused(&mut self, node: i64, live: &Snapshot, sent: u64, arrives: u64) {
        let mut request = request(live.clone());
        request.sent_at_unix_ms = START + sent;
        request.sent_boot_ms = BOOT + sent;
        request.paused = true;
        self.0.take(node, at(arrives), &request);
    }

    /// The hub is awake from one time to the other. It shows that once a second. Gives the next second.
    fn run(&mut self, mut ms: u64, to: u64) -> u64 {
        while ms <= to {
            self.0.beat(at(ms));
            ms += 1_000;
        }
        ms
    }

    /// The kind, the number of the machine, and since when after the start of the hub.
    fn alerts(&self, ms: u64) -> Vec<(String, i64, Option<i64>)> {
        let answer = self.0.devices(at(ms));
        let alert = |one: Alert| {
            let since = one.since_ms.map(|since| since as i64 - START as i64);
            let node = i64::from_str_radix(&one.device, 16).unwrap();
            assert!(answer.devices.iter().any(|device| device.id == one.device));
            (one.kind.into(), node, since)
        };
        answer.alerts.iter().cloned().map(alert).collect()
    }

    /// The ports of the servers of machine 1 that are down, and since when after the start of the hub.
    fn down(&self, ms: u64) -> Down {
        let answer = self.0.devices(at(ms));
        let down = answer.alerts.iter().filter(|one| one.kind == "server_down");
        let down: Vec<_> = down.collect();
        assert!(down.len() < 2);
        let one = down.first()?;
        assert_eq!(one.device, machine(1).id);
        let since = one.since_ms.map(|since| since as i64 - START as i64);
        Some((one.ports.clone(), since))
    }

    /// Machine 1 sends one sample in each of these seconds with this in its field `servers`, and each time the hub
    /// says this about those that are down. The hub does what the real one does each second and every 5 seconds.
    fn say(&mut self, seconds: impl IntoIterator<Item = u64>, servers: &Json, expected: &Down) {
        // Only these times count here, and reading a new example each time is slow.
        let mut live = with_servers(&mac_at(0), servers);
        for second in seconds {
            let ms = second * 1_000;
            live.taken_at_unix_ms = START + ms;
            (live.seq, live.boot_ms, live.awake_ms) = (ms, BOOT + ms, BOOT + ms);
            self.0.beat(at(ms));
            if second % 5 == 0 {
                self.0.look(at(ms), vec![machine(1)]);
            }
            self.send(1, live.clone());
            assert_eq!(&self.down(ms), expected, "{second} {servers}");
        }
    }

    fn device(&self, node: i64, now: Now) -> Device {
        let id = machine(node).id;
        let mut devices = self.0.devices(now).devices.into_iter();
        devices.find(|device| device.id == id).unwrap()
    }

    fn state(&self, node: i64, ms: u64) -> String {
        self.device(node, at(ms)).state.into()
    }

    /// The watts of a machine with their scope. Every part of them is measured.
    fn power(&self, node: i64, ms: u64) -> Option<(f64, String)> {
        let power = self.device(node, at(ms)).power?;
        assert_eq!(power.status == "measured", power.scope == "machine");
        Some((real(power.value), power.scope.into()))
    }
}

fn machine(node: i64) -> Known {
    Known {
        node,
        id: format!("{node:032x}"),
        name: format!("Machine {node}"),
        facts: None,
        last_seen_ms: None,
        may_sleep: false,
    }
}

fn real(value: Value) -> f64 {
    match value {
        Value::Whole(value) => panic!("{value} is a whole number"),
        Value::Real(value) => value,
    }
}

/// The names of the readings that a machine shows, with those of its GPUs.
fn names(device: &Device) -> Vec<&str> {
    let all = device.gpus.iter().map(|gpu| &gpu.metrics);
    let all = [&device.metrics].into_iter().chain(all);
    all.flat_map(|metrics| metrics.keys().map(|name| &**name))
        .collect()
}

/// What is left of the PC when it is off.
const PC_HARDWARE: [&str; 6] = [
    "cpu_logical_cores",
    "cpu_physical_cores",
    "gpu_count",
    "memory_total",
    "vram_total",
    "vram_total",
];

#[test]
fn a_wrong_clock_never_makes_a_value_younger() {
    let days = 3 * 24 * HOUR as i64;
    for (wrong_by, sent_wrong_by, problems) in [
        (0, 0, 0),
        // Somebody corrected the clock between the sample and its request.
        (days, 0, 0),
        (-days, 0, 0),
        (days, days, 1),
        (-days, -days, 1),
        (0, 60_000, 0),
        (0, -60_000, 0),
        (0, 60_001, 1),
        (0, -60_001, 1),
    ] {
        let mut hub = Hub::new(1);
        let mut live = json!(pc_at(100_000));
        move_times(&mut live, wrong_by);
        let mut request = request(serde_json::from_value(live).unwrap());
        request.sent_boot_ms += 200;
        request.sent_at_unix_ms = (START as i64 + 100_200 + sent_wrong_by) as u64;
        hub.0.take(1, at(100_200), &request);
        let check = |now: Now, state: &str, longer: u64| {
            let pc = hub.device(1, now);
            assert_eq!(pc.state, state, "{wrong_by} {sent_wrong_by}");
            assert_eq!(pc.metrics["cpu_usage"].age_ms, Some(712 + longer));
            assert_eq!(pc.metrics["memory_used"].age_ms, Some(700 + longer));
            assert_eq!(pc.metrics["memory_total"].age_ms, None);
            assert_eq!(pc.problems, vec!["wrong_clock"; problems]);
            pc.last_seen_ms.unwrap()
        };
        let now = at(100_700);
        assert_eq!(check(now, "online", 0), START + 100_000);
        // Somebody sets the clock of the hub. The sample is 700 ms old by any clock.
        for set in [now.unix_ms - HOUR, now.unix_ms + HOUR] {
            let now = Now {
                unix_ms: set,
                ..now
            };
            assert_eq!(check(now, "online", 0), set - 700);
        }
    }

    // Somebody sets it between two requests.
    for by_ms in [-(HOUR as i64), 30_000, days] {
        let mut hub = Hub::new(1);
        hub.send(1, pc_at(100_000));
        let mut arrive = |ms, way| {
            let now = at(ms + way);
            let now = Now {
                unix_ms: now.unix_ms.saturating_add_signed(by_ms),
                ..now
            };
            hub.0.take(1, now, &request(pc_at(ms)));
            let pc = hub.device(1, now);
            (pc.state, pc.metrics["memory_used"].age_ms)
        };
        let late = arrive(101_000, 7_000);
        assert_eq!(late, ("stale".into(), Some(7_000)), "{by_ms}");
        assert_eq!(arrive(109_000, 0), ("online".into(), Some(0)), "{by_ms}");
    }
}

#[test]
fn a_hub_that_slept_begins_like_a_new_one() {
    let mut hub = Hub::new(1);
    hub.send(1, pc_at(100_000));
    hub.0.look(at(100_000), vec![machine(1)]);
    // The first answer after the sleep comes before the next look, and it must not say that all machines
    // are off.
    let awake = 100_700 + HOUR;
    hub.0.notice(at(awake - 4_900));
    assert_eq!(hub.state(1, awake - 4_900), "stale");
    // The next look sees that much time is gone.
    hub.0.look(at(awake), vec![machine(1)]);
    hub.0.notice(at(awake + 15_000));
    let pc = hub.device(1, at(awake + 59_999));
    assert_eq!(pc.state, "stale");
    let age = pc.metrics["memory_used"].age_ms;
    assert_eq!(age, Some(HOUR + 700 + 59_999));
    assert_eq!(hub.state(1, awake + 60_000), "offline");

    // The normal looks change nothing, also if somebody sets the clock of the hub meanwhile.
    let mut hub = Hub::new(1);
    hub.send(1, pc_at(100_000));
    for ms in (0..200_000).step_by(5_000) {
        let mut now = at(ms);
        if ms >= 150_000 {
            now.unix_ms += HOUR;
        }
        hub.0.look(now, vec![machine(1)]);
    }
    assert_eq!(hub.state(1, 200_000), "offline");
}

#[test]
fn a_request_that_waited_while_the_hub_slept_is_old() {
    // Longer than 5 seconds, than a minute and than ten minutes. The agent can also be a new one.
    for slept in [9_000, 120_000, 8 * HOUR] {
        for run in ["same", "new"] {
            let mut hub = Hub::new(1);
            for second in 100..110 {
                hub.send(1, pc_at(second * 1_000));
            }
            let mut arrive = |ms, way| {
                let mut live = pc_at(ms);
                live.run_id = run.into();
                hub.send_late(1, live, ms, ms + way);
                let pc = hub.device(1, at(ms + way));
                let age = pc.metrics.get("memory_used").and_then(|one| one.age_ms);
                (pc.state, age, pc.last_seen_ms.unwrap() - START)
            };
            let (state, age, last_seen) = arrive(110_000, slept);
            let expected = match slept {
                9_000 => ("stale", Some(slept)),
                _ => ("offline", None),
            };
            assert_eq!((&*state, age), expected, "{slept} {run}");
            assert_eq!(last_seen, 110_000, "{slept} {run}");
            // Then the network needs a moment.
            let awake = 110_000 + slept;
            for (ms, way, state) in [(0, 8_000, "stale"), (9_000, 0, "online")] {
                let ms = awake + ms;
                let expected = (state.into(), Some(way), ms);
                assert_eq!(arrive(ms, way), expected, "{slept} {run}");
            }
        }

        // The first one after the sleep needs 8 seconds.
        let mut hub = Hub::new(1);
        hub.send(1, pc_at(100_000));
        let awake = 100_500 + slept;
        hub.send_late(1, pc_at(awake), awake, awake + 8_000);
        let pc = hub.device(1, at(awake + 8_000));
        let age = pc.metrics["memory_used"].age_ms;
        assert_eq!((&*pc.state, age), ("stale", Some(8_000)), "{slept}");
    }

    // Two requests waited, in one sleep or each in its own.
    for [first, second] in [
        [(101_000, 110_000), (101_500, 110_000)],
        [(101_000, 1_301_000), (1_302_000, 1_422_000)],
    ] {
        let mut hub = Hub::new(1);
        hub.send(1, pc_at(100_000));
        for (sent, arrives) in [first, second] {
            hub.send_late(1, pc_at(sent), sent, arrives);
            let pc = hub.device(1, at(arrives));
            assert_ne!(pc.state, "online");
            assert_eq!(pc.last_seen_ms, Some(START + sent));
        }
    }

    // The agent started again meanwhile, and the request of the old one comes last.
    let mut hub = Hub::new(1);
    hub.send(1, pc_at(100_000));
    let mut new = pc_at(230_000);
    new.run_id = "new".into();
    hub.send(1, new);
    hub.send_late(1, pc_at(110_000), 110_000, 230_100);
    let pc = hub.device(1, at(230_100));
    let expected = ("offline", Some(START + 110_000));
    assert_eq!((&*pc.state, pc.last_seen_ms), expected);
}

#[test]
fn a_late_request_is_never_current() {
    let mut hub = Hub::new(1);
    for second in 100..110 {
        hub.send_late(
            1,
            pc_at(second * 1_000),
            second * 1_000 + 20,
            second * 1_000 + 50,
        );
    }
    // The fastest way took 30 ms, but nobody can know that.
    assert_eq!(
        hub.device(1, at(109_100)).metrics["memory_used"].age_ms,
        Some(70)
    );

    // 8 seconds on the way, in the same run and as the first request of a new one.
    for (run, ms) in [("same", 111_000), ("new", 130_000)] {
        let mut late = pc_at(ms);
        late.run_id = run.into();
        let sent = ms + 20;
        hub.send_late(1, late, sent, sent + 30 + 8_000);
        let pc = hub.device(1, at(sent + 8_030));
        assert_eq!(pc.state, "stale", "{run}");
        assert_eq!(pc.metrics["memory_used"].age_ms, Some(8_020), "{run}");
        assert_eq!(pc.last_seen_ms, Some(START + ms + 30), "{run}");
        // The next one is as fast as always.
        let mut next = pc_at(ms + 9_000);
        next.run_id = run.into();
        hub.send_late(1, next, sent + 9_000, sent + 9_030);
        assert_eq!(hub.state(1, sent + 9_030), "online", "{run}");
    }

    // Its clock is 55 seconds slow. The way of the request is no fault of the clock.
    let mut slow = request(pc_at(150_000));
    slow.sent_at_unix_ms -= 55_000;
    hub.0.take(1, at(158_000), &slow);
    assert_eq!(hub.device(1, at(158_000)).problems, [""; 0]);

    // The machine has started again, so its boot clock is far behind. That is not a late request.
    let mut started = pc_at(200_000);
    (started.boot_ms, started.run_id) = (30_000, "started".into());
    let mut fresh = request(started);
    fresh.sent_boot_ms += 20;
    hub.0.take(1, at(200_050), &fresh);
    let pc = hub.device(1, at(200_050));
    assert_eq!(
        (&*pc.state, pc.metrics["memory_used"].age_ms),
        ("online", Some(20))
    );
    // From now on this is the fastest way.
    fresh.live.seq += 1;
    hub.0.take(1, at(200_050 + 7_000), &fresh);
    assert_eq!(hub.state(1, 207_050), "stale");
    // It starts once more, and now its first request comes after a longer time than before. That
    // can also be an old request, so none is current until two in a row agree. The next start is a
    // normal one. Before the last start, a request is still on its way while the machine starts.
    for (ms, started, way, state) in [
        (400_000, 310_000, 6_000, "offline"),
        (407_000, 310_000, 0, "offline"),
        (408_000, 310_000, 0, "online"),
        (600_000, 509_000, 0, "online"),
        (610_000, 509_000, 8_000, "stale"),
        (620_000, 612_000, 0, "online"),
    ] {
        let mut live = pc_at(ms);
        (live.boot_ms, live.run_id) = (ms - started, started.to_string());
        hub.0.take(1, at(ms + way), &request(live));
        assert_eq!(hub.state(1, ms + way), state, "{ms}");
    }
}

#[test]
fn a_way_that_got_longer_counts_as_normal_after_ten_minutes() {
    let mut hub = Hub::new(1);
    let mut age_at = |ms, way| {
        hub.send_late(1, pc_at(ms), ms, ms + way);
        let last_seen = hub.device(1, at(ms + way)).last_seen_ms;
        last_seen.map(|seen| START + ms + way - seen)
    };
    assert_eq!(age_at(100_000, 0), Some(0));
    for second in 101..=702 {
        let expected = if second < 699 { 2_000 } else { 0 };
        assert_eq!(age_at(second * 1_000, 2_000), Some(expected), "{second}");
    }
    assert_eq!(age_at(703_000, 1_500), Some(0));
    assert_eq!(age_at(704_000, 2_000), Some(500));
    // More than a minute becomes normal with the second request that takes about as long.
    assert_eq!(age_at(705_000, 61_500), Some(60_000));
    assert_eq!(age_at(767_000, 1_500), Some(0));
    assert_eq!(age_at(768_000, 61_501), Some(60_001));
    assert_eq!(age_at(830_000, 66_501), Some(65_001));
    assert_eq!(age_at(897_000, 71_500), Some(4_999));
    assert_eq!(age_at(969_000, 61_501), Some(0));

    // Two of four requests are late, also the first two after 10 minutes.
    let mut hub = Hub::new(1);
    let mut age_at = |ms, way| {
        hub.send_late(1, pc_at(ms), ms, ms + way);
        let last_seen = hub.device(1, at(ms + way)).last_seen_ms;
        last_seen.map(|seen| START + ms + way - seen)
    };
    assert_eq!(age_at(100_000, 0), Some(0));
    for step in 1..=150 {
        let way = if step % 4 < 2 { 3_000 } else { 0 };
        assert_eq!(age_at(100_000 + step * 10_000, way), Some(way), "{step}");
    }
    // After a long silence every way becomes normal at once.
    assert_eq!(age_at(1_610_000, 0), Some(0));
    assert_eq!(age_at(2_300_000, 3_000), Some(3_000));
    assert_eq!(age_at(2_301_000, 3_000), Some(0));
}

#[test]
fn an_old_sample_shows_no_values() {
    // Ten minutes old in a new request, although the machine was here a second ago.
    let mut hub = Hub::new(1);
    hub.send(1, pc_at(999_000));
    let mut old = pc_at(400_000);
    old.run_id = "other".into();
    hub.send_late(1, old, 1_000_000, 1_000_000);
    let pc = hub.device(1, at(1_000_000));
    assert_eq!((&*pc.state, names(&pc)), ("offline", PC_HARDWARE.to_vec()));
    assert_eq!(pc.last_seen_ms, Some(START + 400_000));
    assert_eq!(pc.power, None);

    // An older sample of the same run changes nothing. The same one again does no harm.
    let mut hub = Hub::new(1);
    hub.send(1, pc_at(100_000));
    let mut newest = pc_at(101_000);
    newest.metrics.cpu_usage = unavailable(Unit::Percent, Source::WINDOWS_PDH, 101_000);
    hub.send(1, newest.clone());
    let before = hub.0.devices(at(102_000));
    hub.send_late(1, pc_at(100_500), 100_500, 101_500);
    assert_eq!(hub.0.devices(at(102_000)), before);
    hub.send_late(1, newest, 101_600, 101_600);
    assert_eq!(hub.0.devices(at(102_000)), before);
}

#[test]
fn every_state_ends_at_its_border() {
    let mut hub = Hub::new(2);
    // A machine that never came. The hub waits for it for a minute.
    let never = hub.device(2, at(59_999));
    assert_eq!((&*never.state, never.last_seen_ms), ("stale", None));
    assert_eq!((never.platform, never.main_gpu), (None, None));
    assert_eq!(hub.state(2, 60_000), "offline");

    hub.send(1, pc_at(100_000));
    for (ms, state) in [
        (0, "online"),
        (4_999, "online"),
        (5_000, "stale"),
        (59_999, "stale"),
        (60_000, "offline"),
    ] {
        let answer = hub.0.devices(at(100_000 + ms));
        let pc = &answer.devices[0];
        assert_eq!(pc.state, state, "{ms}");
        assert_eq!(pc.last_seen_ms, Some(START + 100_000));
        // Everything that does not change is there in every state.
        assert_eq!(pc.agent_version.as_deref(), Some("0.1.0"));
        assert_eq!(pc.platform.as_deref(), Some("windows"));
        assert_eq!(pc.main_gpu.as_deref(), Some("0000:01:00.0"));
        assert_eq!(pc.gpus.len(), 2);
        let is_off = state == "offline";
        assert_eq!(names(pc) == PC_HARDWARE, is_off, "{ms}");
        assert_eq!(pc.power.is_none(), is_off, "{ms}");
        if !is_off {
            // Also the time since its last start, which is no hardware.
            assert_eq!(pc.metrics["uptime"].age_ms, Some(ms));
            assert_eq!(pc.gpus[1].metrics["board_power"].age_ms, Some(ms));
        }
        // Only machines that are on count in the sums.
        assert_eq!(answer.totals.power.is_some(), state == "online", "{ms}");
        assert_eq!(answer.totals.memory.is_some(), state == "online", "{ms}");
        let counted = &answer.machines;
        let own = match state {
            "online" => counted.online,
            "stale" => counted.stale,
            _ => counted.offline - 1,
        };
        assert_eq!((own, counted.paused), (1, 0));
    }
}

/// The values are from before the pause, so nobody may take them for new ones.
#[test]
fn a_paused_machine_has_only_its_hardware() {
    let mut hub = Hub::new(2);
    let last = pc_at(100_000);
    hub.send(1, last.clone());
    hub.send(2, mac_at(100_000));
    hub.0
        .set_today(sum_at(100_000, [(1, used(5.0, 1_000, &["windows_pdh"]))]));
    // Half an hour, one message a second.
    for second in 101..=1_900 {
        let ms = second * 1_000;
        hub.send_paused(1, &last, ms, ms);
        if second % 100 != 1 {
            continue;
        }
        let answer = hub.0.devices(at(ms + 999));
        let pc = &answer.devices[0];
        assert_eq!((&*pc.state, names(pc)), ("paused", PC_HARDWARE.to_vec()));
        assert_eq!((&pc.power, pc.last_seen_ms), (&None, Some(START + 100_000)));
        assert_eq!(pc.main_gpu.as_deref(), Some("0000:01:00.0"));
        assert_eq!(pc.agent_version.as_deref(), Some("0.1.0"));
        assert_eq!(real(pc.energy_today.as_ref().unwrap().value), 5.0);
        let others = answer.machines.online + answer.machines.stale + answer.machines.offline;
        assert_eq!((answer.machines.paused, others), (1, 1));
        let vram = answer.totals.vram;
        assert_eq!((vram, answer.totals.other_gpus), (None, None));
        assert_eq!(answer.totals.energy_today.unwrap().machines, 1);
    }
    // Then its agent is silent. Nobody knows more than before, so there are still no values.
    for (ms, state) in [
        (4_999, "paused"),
        (5_000, "stale"),
        (59_999, "stale"),
        (60_000, "offline"),
    ] {
        let pc = hub.device(1, at(1_900_000 + ms));
        assert_eq!((&*pc.state, names(&pc)), (state, PC_HARDWARE.to_vec()));
        assert_eq!(pc.last_seen_ms, Some(START + 100_000));
        assert_eq!(pc.power, None);
    }
    // The first new sample ends the pause, also in another run.
    for run in ["same", "new"] {
        hub.send_paused(1, &last, 1_990_000, 1_990_000);
        assert_eq!(hub.state(1, 1_990_000), "paused", "{run}");
        let mut next = pc_at(1_991_000);
        next.run_id = run.into();
        hub.send(1, next);
        let pc = hub.device(1, at(1_991_000));
        assert_eq!(
            (&*pc.state, pc.last_seen_ms),
            ("online", Some(START + 1_991_000))
        );
        assert_eq!(pc.metrics["memory_used"].age_ms, Some(0));
    }
}

#[test]
fn a_request_that_comes_late_neither_begins_nor_ends_a_pause() {
    let mut hub = Hub::new(1);
    let last = pc_at(100_000);
    hub.send(1, last.clone());
    hub.send_paused(1, &last, 101_000, 101_000);
    // The agent gave up an older request, and the hub gets it only now.
    hub.send_late(1, last.clone(), 100_100, 101_500);
    assert_eq!(hub.state(1, 101_500), "paused");
    hub.send(1, pc_at(102_000));
    hub.send_paused(1, &last, 101_900, 102_500);
    assert_eq!(hub.state(1, 102_500), "online");
    // One that needed 5 seconds says nothing about now.
    let last = pc_at(102_000);
    hub.send_paused(1, &last, 110_000, 114_999);
    assert_eq!(hub.state(1, 114_999), "paused");
    hub.send_paused(1, &last, 111_000, 116_000);
    assert_eq!(hub.state(1, 116_000), "stale");
}

#[test]
fn a_new_hub_and_one_that_slept_see_a_pause_at_its_next_message() {
    let last = pc_at(100_000);
    let mut hub = Hub::new(1);
    // The hub started again in the middle of the pause, which began long before.
    hub.send_paused(1, &last, 9_000_000, 1_000);
    let pc = hub.device(1, at(1_000));
    assert_eq!((&*pc.state, names(&pc)), ("paused", PC_HARDWARE.to_vec()));
    let seen = pc.last_seen_ms.unwrap();
    assert_eq!(START as i64 - seen as i64, 8_900_000 - 1_000);
    // Then it slept for an hour. Until the next message the machine is not off.
    hub.0.look(at(1_000), vec![machine(1)]);
    hub.0.notice(at(HOUR));
    let pc = hub.device(1, at(HOUR));
    assert_eq!((&*pc.state, names(&pc)), ("stale", PC_HARDWARE.to_vec()));
    hub.send_paused(1, &last, 9_000_000 + HOUR, 2_000 + HOUR);
    assert_eq!(hub.state(1, 2_000 + HOUR), "paused");
}

/// The names of the programs with the most memory and the age of the list, if there is one.
fn list(device: &Device) -> Option<(Vec<&str>, u64)> {
    let programs = device.programs.as_ref()?;
    assert_eq!((&*programs.status, &programs.reason), ("measured", &None));
    let names = programs.by_memory.iter().map(|one| &*one.name);
    Some((names.collect(), programs.age_ms))
}

const NAMES: [&str; 3] = ["model-server", "Example Browser", "Beispiel für \"Töne\""];

#[test]
fn a_list_of_programs_is_as_old_as_its_machine_says() {
    let mut hub = Hub::new(2);
    hub.send(2, pc_without_programs(100_000));
    hub.send(1, mac_with_programs(100_000));
    for (ms, state) in [
        (0, "online"),
        (4_999, "online"),
        (5_000, "stale"),
        (59_999, "stale"),
        (60_000, "offline"),
    ] {
        let mac = hub.device(1, at(100_000 + ms));
        let expected = (state != "offline").then_some((NAMES.to_vec(), 2_012 + ms));
        assert_eq!((&*mac.state, list(&mac)), (state, expected));
        let pc = hub.device(2, at(100_000 + ms));
        assert_eq!(pc.programs.is_none(), state == "offline");
    }
    let Some(shown) = hub.device(1, at(100_500)).programs else {
        panic!("the machine is online");
    };
    let first = json!(shown.by_cpu[0]);
    let browser =
        json!({"name": "Example Browser", "cpu_percent": 12.21, "memory_bytes": 3_328_599_654_u64});
    assert_eq!(first, browser);
    assert_eq!(
        (&*shown.source, shown.scope.as_deref()),
        ("macos_libproc", Some("account"))
    );
    assert_eq!((shown.age_ms, shown.window_ms), (2_512, Some(5_000)));
    let off = Programs {
        status: "unavailable".into(),
        reason: Some("switched_off".into()),
        source: "windows_process_list".into(),
        scope: None,
        age_ms: 500,
        window_ms: None,
        by_cpu: Vec::new(),
        by_memory: Vec::new(),
    };
    assert_eq!(hub.device(2, at(100_500)).programs, Some(off));

    // The hub slept for an hour. Then the list is that old, like all readings.
    hub.0.look(at(100_000), vec![machine(1), machine(2)]);
    hub.0.notice(at(100_000 + HOUR));
    let mac = hub.device(1, at(100_000 + HOUR));
    assert_eq!(
        (&*mac.state, list(&mac).unwrap().1),
        ("stale", HOUR + 2_012)
    );
}

#[test]
fn only_the_list_of_the_newest_sample_counts() {
    let mut hub = Hub::new(1);
    let ages = |hub: &Hub, ms| list(&hub.device(1, at(ms))).map(|(_, age)| age);
    hub.send(1, mac_with_programs(100_000));
    // An older sample that comes later changes nothing.
    hub.send_late(1, mac_at(99_000), 99_000, 100_100);
    assert_eq!(ages(&hub, 100_100), Some(2_112));
    // The next sample has none, for example from an older agent. Other than a value of a metric, the last list
    // does not stay for a while.
    hub.send(1, mac_at(101_000));
    assert_eq!(hub.device(1, at(101_000)).programs, None);
    assert!(hub.device(1, at(101_000)).metrics.contains_key("cpu_usage"));

    // A sample waits in the machine for 200 ms, and then its request needs 50 ms more than the fastest one.
    hub.send_late(1, mac_with_programs(102_000), 102_200, 102_250);
    assert_eq!(ages(&hub, 102_300), Some(2_012 + 300));
    // Somebody switches it off, and the names are gone with the next sample.
    let mut live = mac_at(103_000);
    live.programs = pc_without_programs(103_000).programs;
    hub.send(1, live);
    let programs = hub.device(1, at(103_000)).programs.unwrap();
    assert_eq!(
        (programs.reason, programs.by_cpu),
        (Some("switched_off".into()), vec![])
    );

    // In a pause nobody sees an old list, also if the agent still sends it, and also while nobody knows
    // whether the pause goes on.
    let last = mac_with_programs(104_000);
    hub.send(1, last.clone());
    assert_eq!(ages(&hub, 104_000), Some(2_012));
    for second in 105..200 {
        hub.send_paused(1, &last, second * 1_000, second * 1_000);
    }
    for (ms, state) in [
        (199_000, "paused"),
        (204_000, "stale"),
        (259_000, "offline"),
    ] {
        let mac = hub.device(1, at(ms));
        assert_eq!((&*mac.state, &mac.programs), (state, &None));
    }
    hub.send(1, mac_with_programs(260_000));
    assert_eq!(ages(&hub, 260_000), Some(2_012));
}

#[test]
fn a_wrong_clock_never_makes_a_list_younger() {
    let now = at(100_000);
    let shown = |live: &Snapshot, sent_wrong_by: i64, now: Now| {
        let mut hub = Hub::new(1);
        let mut request = request(live.clone());
        request.sent_at_unix_ms = (START as i64 + 100_000 + sent_wrong_by) as u64;
        hub.0.take(1, now, &request);
        let mac = hub.device(1, now);
        assert_eq!(mac.state, "online");
        assert_eq!(mac.metrics["memory_used"].age_ms, Some(0));
        mac.programs
    };
    let good = mac_with_programs(100_000);
    let expected = shown(&good, 0, now);
    assert_eq!(expected.as_ref().unwrap().age_ms, 2_012);
    // The clock of the machine, and then the one of the hub.
    for wrong_by in [HOUR as i64, -(HOUR as i64)] {
        let mut wrong = json!(good);
        move_times(&mut wrong, wrong_by);
        let wrong = Snapshot::read(wrong.to_string().as_bytes()).unwrap();
        assert_eq!(shown(&wrong, wrong_by, now), expected);
        let unix_ms = now.unix_ms.saturating_add_signed(wrong_by);
        assert_eq!(shown(&good, 0, Now { unix_ms, ..now }), expected);
    }

    let with = |live: &Snapshot, field: &str, value: u64| {
        let live = change_list(live, |list| list[field] = json!(value));
        assert!(live.programs.is_some());
        shown(&live, 0, now)
    };
    let (observed, start) = ("observed_at_unix_ms", "window_start_unix_ms");
    let taken = START + 100_000;
    // A time after the sample. The list is not younger than the sample.
    for later in [taken, taken + 1, taken + HOUR, MAX_WHOLE] {
        assert_eq!(with(&good, observed, later).unwrap().age_ms, 0);
    }
    // Years ago, and the largest number that a browser can hold.
    let old = change_list(&good, |list| list[start] = json!(0));
    assert_eq!(with(&old, observed, 0).unwrap().age_ms, taken);
    // Nobody knows when this was, or how long.
    for (field, value) in [
        (observed, MAX_WHOLE + 1),
        (observed, u64::MAX),
        (observed, 0),
        (start, taken),
        (start, MAX_WHOLE + 1),
        (start, u64::MAX),
    ] {
        assert_eq!(with(&good, field, value), None, "{field} {value}");
    }
    let mut off = good.clone();
    off.programs = pc_without_programs(100_000).programs;
    let attempted = "attempted_at_unix_ms";
    assert_eq!(with(&off, attempted, MAX_WHOLE).unwrap().age_ms, 0);
    assert_eq!(with(&off, attempted, MAX_WHOLE + 1), None);
}

/// One stolen token must not bring a long or a misleading text into the answer, or change another machine.
#[test]
fn a_list_that_lies_harms_only_itself() {
    let now = at(100_000);
    let hub = |live: Snapshot| {
        let mut hub = Hub::new(2);
        hub.send(2, mac_with_programs(100_000));
        hub.send(1, live);
        hub.0.devices(now)
    };
    let good = hub(pc_at(100_000));
    let hidden = "\u{202e}\u{200b}\u{2800}\u{e0041}\n";
    let long = format!("{hidden}{}", "é".repeat(20_000));
    let row = |name: &str| json!({"name": name, "cpu_percent": 100, "memory_bytes": MAX_WHOLE});
    for number in [0, 1] {
        let live = with_programs(WINDOWS, number, 100_000);
        let live = change_list(&live, |list| {
            for (field, value) in list.as_object_mut().unwrap() {
                match value {
                    Json::Array(rows) => *rows = vec![row(&long), row(hidden), row("a\u{202e}b")],
                    Json::String(text) if field != "status" => *text = long.clone(),
                    _ => {}
                }
            }
        });
        let mut answer = hub(live);
        let shown = answer.devices[0].programs.take().unwrap();
        let word = Some("é".repeat(16));
        assert_eq!(Some(shown.source.to_string()), word);
        let texts = [&shown.scope, &shown.reason];
        let texts = texts.map(|text| text.as_ref().map(ToString::to_string));
        let (list, expected) = match number {
            0 => (vec!["é".repeat(64), "ab".into()], [word, None]),
            _ => (vec![], [None, word]),
        };
        assert_eq!(texts, expected);
        for rows in [&shown.by_cpu, &shown.by_memory] {
            let names: Vec<_> = rows.iter().map(|one| one.name.clone()).collect();
            assert!(names == list, "{} names", names.len());
        }
        // Everything else is as without the list, also of this machine.
        assert_eq!(answer, good);
    }

    // The reader takes each reason of the model servers, and it cuts a version by its letters.
    let live = with_servers(&pc_at(100_000), &without_list(&long));
    let mut answer = hub(live);
    let shown = answer.devices[0].servers.take().unwrap();
    assert!(shown.reason.as_deref() == Some(&*"é".repeat(16)));
    assert_eq!((&*shown.status, shown.list), ("unavailable", vec![]));
    assert_eq!(answer, good);
    let mut wide = chat(100_000);
    wide["version"] = json!("𝄞".repeat(20_000));
    let answer = hub(with_servers(&pc_at(100_000), &measured(&[wide])));
    let version = answer.devices[0].servers.as_ref().unwrap().list[0]
        .version
        .clone();
    assert!(version == Some("𝄞".repeat(32)));
}

/// The database keeps the hardware, so nothing of the list may be in there.
#[test]
fn the_database_gets_nothing_of_the_list() {
    let facts = |live: &dyn Fn(u64) -> Snapshot| {
        let mut hub = Hub::new(1);
        hub.send(1, live(100_000));
        let facts = hub.0.new_facts(1, at(100_000)).unwrap();
        hub.0.facts_written(1, facts.clone());
        // Another list is no other hardware.
        hub.send(
            1,
            change_list(&mac_with_programs(200_000), |list| {
                list["by_cpu"] = json!([]);
            }),
        );
        assert_eq!(hub.0.new_facts(1, at(200_000)), None);
        facts
    };
    let both = |ms| with_servers(&mac_with_programs(ms), &measured(&[chat(ms)]));
    assert_eq!(facts(&mac_with_programs), facts(&mac_at));
    assert_eq!(facts(&both), facts(&mac_at));
}

/// An Ollama that says at this time that one model is loaded.
fn chat(ms: u64) -> Json {
    server(11434, "up", Some(ms), &["example-chat:8b"])
}

/// The names of the models of each server and the age of its list.
type Lists<'a> = Vec<(Option<Vec<&'a str>>, Option<u64>)>;

fn servers(device: &Device) -> Option<Lists<'_>> {
    let servers = device.servers.as_ref()?;
    assert_eq!((&*servers.status, &servers.reason), ("measured", &None));
    let servers = servers.list.iter().map(|one| {
        let models = one.models.as_ref();
        let names = models.map(|all| all.iter().map(|one| &*one.name).collect());
        (names, one.age_ms)
    });
    Some(servers.collect())
}

#[test]
fn each_state_of_a_server_says_what_is_known() {
    // The state, the loaded models in the sample, the age of the list, then the models and those on the disk in the
    // answer, and whether answers can run there of which nobody knows.
    let up = [
        ("up", 1, 59_999, Some(1), Some(7), true),
        ("up", 1, 60_000, Some(1), Some(7), true),
        ("up", 0, 59_999, Some(0), Some(7), false),
        ("up", 0, 60_000, Some(0), Some(7), false),
    ];
    let others = ["no_answer", "bad_answer", "loading", "future"].map(|state| {
        [
            (state, 1, 59_999, Some(1), Some(7), true),
            (state, 1, 60_000, None, None, true),
            (state, 0, 59_999, None, Some(7), true),
            (state, 0, 60_000, None, None, true),
        ]
    });
    for row in up.into_iter().chain(others.into_iter().flatten()) {
        let (state, count, age_ms, models, on_disk, is_silent) = row;
        let names = &["example-chat:8b"][..count];
        let mut hub = Hub::new(1);
        let list = [server(11434, state, Some(100_000), names)];
        // Also with a list that is older than its sample.
        hub.send(1, with_servers(&mac_at(159_000), &measured(&list)));
        let shown = hub.device(1, at(100_000 + age_ms)).servers.unwrap();
        let one = &shown.list[0];
        assert_eq!(one.models.as_ref().map(Vec::len), models, "{row:?}");
        assert_eq!(
            (one.on_disk, one.age_ms),
            (on_disk, Some(age_ms)),
            "{row:?}"
        );
        let attention = ["no_answer", "bad_answer"].contains(&state);
        assert_eq!(
            (one.is_silent, one.attention),
            (is_silent, attention),
            "{row:?}"
        );
        assert_eq!((&*one.state, one.streams), (state, None));

        // Without a time nobody knows how old it is.
        let mut without = list[0].clone();
        without["observed_at_unix_ms"] = Json::Null;
        hub.send(1, with_servers(&mac_at(160_000), &measured(&[without])));
        let shown = hub.device(1, at(160_000)).servers.unwrap();
        let one = &shown.list[0];
        assert_eq!(
            (&one.models, one.on_disk, one.age_ms),
            (&None, None, None),
            "{row:?}"
        );
        assert!(one.is_silent, "{row:?}");
    }

    let mut both = server(
        11434,
        "up",
        Some(95_600),
        &["example-chat:8b", "example-small:3b"],
    );
    both["version"] = json!("0.40.26");
    both["models"][0]["memory_bytes"] = json!(6_549_825_126_u64);
    both["models"][0]["context"] = json!(32_768);
    let list = [
        both,
        unknown(8080, "no_answer"),
        unknown(1234, "bad_answer"),
    ];
    let mut hub = Hub::new(1);
    hub.send(1, with_servers(&mac_at(99_000), &measured(&list)));
    let expected = json!({
        "status": "measured",
        "sum": {
            "work": "unknown", "streams": null, "models": {"value": 2}, "on_disk": {"value": 7},
            "silent": 1, "silent_kinds": ["ollama"],
        },
        "list": [
            {"kind": "ollama", "port": 11434, "state": "up", "is_silent": true, "version": "0.40.26",
                "more_from": "0.41", "age_ms": 4_400, "on_disk": 7, "streams": null, "models": [
                    {"name": "example-chat:8b", "memory_bytes": 6_549_825_126_u64, "context": 32_768},
                    {"name": "example-small:3b"},
                ]},
            {"kind": "unknown", "port": 8080, "state": "no_answer", "is_added": true, "attention": true,
                "streams": null, "models": null},
            {"kind": "unknown", "port": 1234, "state": "bad_answer", "is_added": true, "attention": true,
                "streams": null, "models": null},
        ],
    });
    assert_eq!(json!(hub.device(1, at(100_000)).servers), expected);
}

#[test]
fn the_servers_are_as_old_as_their_machine_says() {
    let mut hub = Hub::new(1);
    let names = ["example-chat:8b"];
    let list = [
        server(11434, "up", Some(97_000), &names),
        server(1234, "no_answer", Some(60_000), &names),
    ];
    let last = with_servers(&mac_at(100_000), &measured(&list));
    hub.send(1, last.clone());
    for (ms, state) in [
        (0, "online"),
        (4_999, "online"),
        (5_000, "stale"),
        (19_999, "stale"),
        (20_000, "stale"),
        (59_999, "stale"),
        (60_000, "offline"),
    ] {
        let mac = hub.device(1, at(100_000 + ms));
        let old = (ms < 20_000).then_some(names.to_vec());
        let both = vec![
            (Some(names.to_vec()), Some(3_000 + ms)),
            (old, Some(40_000 + ms)),
        ];
        let expected = (state != "offline").then_some(both);
        assert_eq!((&*mac.state, servers(&mac)), (state, expected), "{ms}");
    }
    // The hub slept for an hour.
    hub.0.look(at(100_000), vec![machine(1)]);
    hub.0.notice(at(100_000 + HOUR));
    let mac = hub.device(1, at(100_000 + HOUR));
    let both = vec![
        (Some(names.to_vec()), Some(3_000 + HOUR)),
        (None, Some(40_000 + HOUR)),
    ];
    assert_eq!((&*mac.state, servers(&mac)), ("stale", Some(both)));

    // In a pause nobody sees a list, also if the agent still sends it, and also while nobody knows whether the pause
    // goes on.
    let mut hub = Hub::new(1);
    hub.send(1, last.clone());
    hub.send_paused(1, &last, 101_000, 101_000);
    for (ms, state) in [
        (101_000, "paused"),
        (106_000, "stale"),
        (161_000, "offline"),
    ] {
        let mac = hub.device(1, at(ms));
        assert_eq!((&*mac.state, &mac.servers), (state, &None));
    }
    hub.send(
        1,
        with_servers(&mac_at(162_000), &measured(&[chat(162_000)])),
    );
    let expected = vec![(Some(names.to_vec()), Some(0))];
    assert_eq!(servers(&hub.device(1, at(162_000))), Some(expected));
}

#[test]
fn only_the_servers_of_the_newest_sample_count() {
    let mut hub = Hub::new(1);
    // Right after its start the hub waits for the machine and knows nothing about it.
    let mac = hub.device(1, at(500));
    assert_eq!((&*mac.state, &mac.servers), ("stale", &None));
    assert!(mac.metrics.is_empty());

    let ages = |hub: &Hub, ms| servers(&hub.device(1, at(ms))).map(|all| all[0].1);
    hub.send(
        1,
        with_servers(&mac_at(100_000), &measured(&[chat(99_000)])),
    );
    // An older sample that comes later changes nothing.
    hub.send_late(1, mac_at(99_000), 99_000, 100_100);
    assert_eq!(ages(&hub, 100_100), Some(Some(1_100)));
    // An agent from before the servers sends none.
    hub.send(1, mac_at(101_000));
    let mac = hub.device(1, at(101_000));
    assert_eq!(mac.servers, None);
    assert!(mac.metrics.contains_key("cpu_usage"));
    // One that finds none says so.
    hub.send(1, with_servers(&mac_at(102_000), &measured(&[])));
    assert_eq!(servers(&hub.device(1, at(102_000))), Some(vec![]));

    let reasons = ["switched_off", "not_yet", "read_failed", "future"];
    for (reason, ms) in reasons.into_iter().zip((103_000..).step_by(2_000)) {
        hub.send(1, with_servers(&mac_at(ms), &measured(&[chat(ms)])));
        assert_eq!(ages(&hub, ms), Some(Some(0)));
        let next = with_servers(&mac_at(ms + 1_000), &without_list(reason));
        hub.send(1, next);
        let expected =
            json!({"status": "unavailable", "reason": reason, "sum": empty_sum(), "list": []});
        assert_eq!(json!(hub.device(1, at(ms + 1_000)).servers), expected);
    }

    // Somebody has revoked the machine and paired it again.
    hub.send(
        1,
        with_servers(&mac_at(120_000), &measured(&[chat(120_000)])),
    );
    hub.0.look(at(120_000), vec![]);
    hub.0.look(at(120_000), vec![machine(1)]);
    assert_eq!(hub.device(1, at(120_000)).servers, None);
}

/// The sum without a server.
fn empty_sum() -> Json {
    json!({"work": "unknown", "streams": null, "models": null, "on_disk": null, "silent": 0,
        "silent_kinds": []})
}

#[test]
fn a_wrong_clock_never_makes_a_server_younger() {
    let age = |live: &Snapshot, now: Now| {
        let mut hub = Hub::new(1);
        hub.0.take(1, now, &request(live.clone()));
        let mac = hub.device(1, now);
        assert_eq!(mac.state, "online");
        servers(&mac).unwrap()[0].1
    };
    let now = at(100_000);
    let with = |list: &Json| with_servers(&mac_at(100_000), &measured(std::slice::from_ref(list)));
    let good = with(&chat(97_000));
    assert_eq!(age(&good, now), Some(3_000));
    // The clock of the machine, and then the one of the hub.
    for wrong_by in [24 * HOUR as i64, -24 * HOUR as i64] {
        let mut wrong = json!(good);
        move_times(&mut wrong, wrong_by);
        let wrong = Snapshot::read(wrong.to_string().as_bytes()).unwrap();
        assert_eq!(age(&wrong, now), Some(3_000));
        let unix_ms = now.unix_ms.saturating_add_signed(wrong_by);
        assert_eq!(age(&good, Now { unix_ms, ..now }), Some(3_000));
    }
    // A time after the sample. The list is not younger than the sample.
    let taken = START + 100_000;
    for (listed, expected) in [
        (taken, 0),
        (taken + 1, 0),
        (taken + HOUR, 0),
        (MAX_WHOLE, 0),
        (0, taken),
    ] {
        let mut list = chat(0);
        list["observed_at_unix_ms"] = json!(listed);
        assert_eq!(age(&with(&list), now), Some(expected), "{listed}");
    }
    // It never grows over the largest number that a browser can hold.
    let mut list = chat(0);
    list["observed_at_unix_ms"] = json!(0);
    let mut live = with(&list);
    live.taken_at_unix_ms = MAX_WHOLE;
    let mut hub = Hub::new(1);
    hub.send(1, live);
    let mac = hub.device(1, at(101_000));
    assert_eq!(servers(&mac).unwrap()[0].1, Some(MAX_WHOLE));
}

/// So nothing moves on a page when a server stops.
#[test]
fn the_servers_stay_in_the_order_of_the_agent() {
    let mut hub = Hub::new(1);
    let states = ["up", "no_answer", "loading", "bad_answer", "future"];
    for number in 0..5 {
        let ms = 100_000 + number as u64 * 1_000;
        let ports = [11434, 8080, 1234, 65535, 1];
        let list = ports.iter().enumerate().map(|(place, port)| {
            let state = states[(number + place) % 5];
            match place {
                1 => unknown(*port, state),
                2 => added(*port, state, Some(ms)),
                _ => server(*port, state, Some(ms), &["example-chat:8b"][..place % 2]),
            }
        });
        let list: Vec<_> = list.collect();
        hub.send(1, with_servers(&mac_at(ms), &measured(&list)));
        let shown = hub.device(1, at(ms)).servers.unwrap().list;
        let own: Vec<_> = shown.iter().map(|one| one.port).collect();
        assert_eq!(own, ports, "{number}");
    }
}

/// Otherwise a machine that is off could keep the page busy, or "no model server" could stand there although
/// nobody has looked.
#[test]
fn the_sum_of_the_servers_is_that_of_the_machines_that_are_on_and_have_a_list() {
    let two = |ms| {
        let list = [
            server(11434, "up", Some(ms), &["example-chat:8b"]),
            server(1234, "up", Some(ms), &["example-small:3b"]),
        ];
        with_servers(&mac_at(ms), &measured(&list))
    };
    let total = |machines: u64, models: Json, on_disk: Json, silent: u64| {
        json!({"machines": machines, "sum": {"work": "unknown", "streams": null, "models": models,
            "on_disk": on_disk, "silent": silent, "silent_kinds": ["ollama"]}})
    };
    let (one, seven) = (json!({"value": 1}), json!({"value": 7}));
    // The first machine always has one model, and 7 on its disk.
    let alone = total(1, one.clone(), seven.clone(), 1);
    let at_least = |value: u64| json!({"value": value, "at_least": true});
    let now = 100_000;
    let sent = |live: Snapshot| move |hub: &mut Hub| hub.send(2, live.clone());
    let says = |servers: Json| sent(with_servers(&mac_at(now), &servers));
    let paused = |hub: &mut Hub| {
        hub.send(2, two(99_000));
        hub.send_paused(2, &two(99_000), now, now);
    };
    let gone = [server(1234, "no_answer", Some(1_000), &[])];
    type Send<'a> = &'a dyn Fn(&mut Hub);
    // What the second machine does, and the sum of both.
    let cases: [(&str, Send, Json); 11] = [
        (
            "online",
            &sent(two(95_001)),
            total(2, json!({"value": 3}), json!({"value": 21}), 3),
        ),
        ("stale", &sent(two(95_000)), alone.clone()),
        ("offline", &sent(two(40_000)), alone.clone()),
        ("nothing yet", &|_: &mut Hub| {}, alone.clone()),
        ("paused", &paused, alone.clone()),
        ("an older agent", &says(Json::Null), alone.clone()),
        ("off", &says(without_list("switched_off")), alone.clone()),
        ("not yet", &says(without_list("not_yet")), alone.clone()),
        ("failed", &says(without_list("read_failed")), alone),
        ("no server", &says(measured(&[])), total(2, one, seven, 1)),
        (
            "a server that is gone",
            &says(measured(&gone)),
            total(2, at_least(1), at_least(7), 2),
        ),
    ];
    for (name, send, expected) in cases {
        let mut hub = Hub::new(2);
        send(&mut hub);
        // The first machine has not sent anything yet.
        let answer = hub.0.devices(at(now)).totals.servers.unwrap();
        assert_eq!(
            answer.machines,
            expected["machines"].as_u64().unwrap() - 1,
            "{name}"
        );
        if answer.machines == 0 {
            assert_eq!(json!(answer.sum), empty_sum(), "{name}");
        }
        hub.send(1, with_servers(&mac_at(now), &measured(&[chat(now)])));
        assert_eq!(
            json!(hub.0.devices(at(now)).totals.servers),
            expected,
            "{name}"
        );
    }
}

/// 32 is the most for one machine, and not for all of them together.
#[test]
fn only_a_machine_with_32_models_can_have_more() {
    let now = 100_000;
    for (models, expected) in [
        ([20, 20], json!({"value": 40})),
        ([31, 31], json!({"value": 62})),
        ([1, 32], json!({"value": 33, "at_least": true})),
    ] {
        let mut hub = Hub::new(2);
        for (node, count) in (1..).zip(models) {
            let names: Vec<_> = (0..count).map(|one| format!("example-{one}")).collect();
            let names: Vec<_> = names.iter().map(|name| &**name).collect();
            let list = [server(11434, "up", Some(now), &names)];
            hub.send(node, with_servers(&mac_at(now), &measured(&list)));
        }
        let servers = hub.0.devices(at(now)).totals.servers.unwrap();
        assert_eq!(json!(servers.sum.models), expected);
    }
}

/// The last list of the server on port 8080 is from this time.
const LISTED: u64 = 99_000;

/// Its first sample without an answer is at 101 seconds.
fn silent() -> Json {
    measured(&[added(8080, "no_answer", Some(LISTED))])
}

fn is_down() -> Down {
    Some((vec![8080], Some(LISTED as i64)))
}

/// A hub with the alert, one second after it began.
fn hub_with_a_server_down() -> Hub {
    let mut hub = Hub::new(1);
    hub.say([100], &measured(&[added(8080, "up", Some(LISTED))]), &None);
    hub.say(101..=400, &silent(), &None);
    hub.say(401..=402, &silent(), &is_down());
    hub
}

#[test]
fn an_added_server_is_down_after_5_minutes_without_an_answer() {
    let mut hub = Hub::new(1);
    hub.say([100], &measured(&[added(8080, "up", Some(LISTED))]), &None);
    // The first sample without an answer waits in the machine for 4 seconds.
    let first = with_servers(&mac_at(101_000), &silent());
    hub.send_late(1, first, 105_000, 105_000);
    hub.say(106..=400, &silent(), &None);
    hub.send(1, with_servers(&mac_at(400_999), &silent()));
    // Nobody knows what came after the last sample.
    for ms in [400_999, 401_000, 405_000, 460_000] {
        assert_eq!(hub.down(ms), None, "{ms}");
    }
    hub.say(401..=1_000, &silent(), &is_down());

    let mut two = [added(8080, "no_answer", Some(LISTED)), chat(LISTED)];
    two[0]["is_added"] = json!(false);
    let is_added = |state| measured(&[added(8080, state, Some(LISTED))]);
    for servers in [
        // Closing a server is normal, but not one that somebody has added.
        measured(&two),
        is_added("up"),
        is_added("loading"),
        is_added("bad_answer"),
        is_added("future"),
        measured(&[unknown(8080, "bad_answer")]),
    ] {
        Hub::new(1).say((100..1_100).step_by(10), &servers, &None);
    }
    // One of many servers that are slow says all of this again and again.
    let mut hub = Hub::new(1);
    for start in (100..2_100).step_by(40) {
        hub.say(start..start + 20, &is_added("loading"), &None);
        hub.say(start + 20..start + 40, &silent(), &None);
    }
    // And a good one beside them can be silent for a moment every 5 minutes.
    for start in (2_100..4_000).step_by(300) {
        hub.say((start..start + 285).step_by(5), &is_added("up"), &None);
        hub.say(start + 285..start + 300, &silent(), &None);
    }
}

#[test]
fn an_answer_ends_the_alert_at_once_and_a_minute_without_a_word_too() {
    let other = |state| measured(&[added(8080, state, Some(LISTED))]);
    let mut not_added = added(8080, "no_answer", Some(LISTED));
    not_added["is_added"] = json!(false);
    for servers in [
        Some(other("up")),
        Some(other("loading")),
        Some(other("bad_answer")),
        Some(other("future")),
        Some(measured(&[unknown(8080, "bad_answer")])),
        Some(measured(&[not_added])),
        Some(without_list("switched_off")),
        // A pause.
        None,
    ] {
        let mut hub = hub_with_a_server_down();
        match servers {
            Some(servers) => hub.say([403], &servers, &None),
            None => hub.send_paused(
                1,
                &with_servers(&mac_at(402_000), &silent()),
                403_000,
                403_000,
            ),
        }
        for ms in [403_000, 403_999, 450_000] {
            assert_eq!(hub.down(ms), None);
        }
        // Then the 5 minutes begin again.
        hub.say(404..=703, &silent(), &None);
        hub.say([704], &silent(), &is_down());
    }

    // The last word about the port is from 402.
    for servers in [
        without_list("not_yet"),
        without_list("read_failed"),
        without_list("future"),
        // An older agent.
        Json::Null,
        // Somebody has taken the port off the list, or the agent has not asked it yet.
        measured(&[]),
        measured(&[chat(LISTED), unknown(8081, "bad_answer")]),
    ] {
        let mut hub = hub_with_a_server_down();
        hub.say(403..=461, &servers, &is_down());
        assert_eq!(hub.down(461_999), is_down(), "{servers}");
        assert_eq!(hub.down(462_000), None, "{servers}");
        hub.say(462..=470, &servers, &None);
        hub.say(471..=770, &silent(), &None);
        hub.say([771], &silent(), &is_down());
    }
}

/// Such an agent has forgotten everything, and it asks one port after the other.
#[test]
fn an_agent_that_starts_again_changes_nothing_about_a_server_that_is_down() {
    // In the 5 minutes, and during the alert.
    for start in [200, 402] {
        let mut hub = Hub::new(1);
        hub.say([100], &measured(&[added(8080, "up", Some(LISTED))]), &None);
        for second in 101_u64..600 {
            let ms = second * 1_000;
            let is_before = second < start;
            let servers = match second.saturating_sub(start) {
                _ if is_before => Some(silent()),
                0..3 => None,
                3..6 => Some(without_list("not_yet")),
                6..30 => Some(measured(&[chat(ms)])),
                _ => Some(measured(&[chat(ms), unknown(8080, "no_answer")])),
            };
            if let Some(servers) = servers {
                let mut live = with_servers(&mac_at(ms), &servers);
                live.run_id = if is_before { "old" } else { "new" }.into();
                hub.send(1, live);
            }
            let expected = if second < 401 { None } else { is_down() };
            assert_eq!(hub.down(ms), expected, "{start} {second}");
        }
        // The server says who it is, but it still has no list. So the kind changes and the port does not.
        let known = measured(&[added(8080, "no_answer", None)]);
        hub.say(600..=700, &known, &is_down());
    }
}

/// Nobody knows what a server does while its machine is asleep, or while the hub is.
#[test]
fn a_time_without_samples_is_no_time_without_an_answer() {
    let hub_at_351 = || {
        let mut hub = Hub::new(1);
        hub.say(101..=351, &silent(), &None);
        hub
    };
    let hub = hub_at_351();
    for ms in (351_000..1_000_000).step_by(500) {
        assert_eq!(hub.down(ms), None, "{ms}");
    }
    // After an hour the 5 minutes begin again, but the last list is still the same.
    let mut hub = hub_at_351();
    let awake = 351 + 3_600;
    hub.say(awake..awake + 300, &silent(), &None);
    hub.say([awake + 300], &silent(), &is_down());
    // A gap of less than a minute is no news.
    for (back, expected) in [(410, is_down()), (411, None)] {
        hub_at_351().say([back], &silent(), &expected);
    }
    // Here it is a minute, although the sample waited in the machine for 6 seconds of it.
    let mut hub = hub_at_351();
    let late = with_servers(&mac_at(405_000), &silent());
    hub.send_late(1, late, 411_000, 411_000);
    assert_eq!(hub.down(411_000), None);

    let hub = hub_with_a_server_down();
    assert_eq!(hub.down(461_999), is_down());
    assert_eq!(hub.down(462_000), None);
    // The last sample waited in the machine for 7 seconds, and the minute counts from its own time.
    let mut hub = hub_with_a_server_down();
    let late = with_servers(&mac_at(403_000), &silent());
    hub.send_late(1, late, 410_000, 410_000);
    assert_eq!(hub.down(462_999), is_down());
    assert_eq!(hub.down(463_000), None);
    // A machine gets another minute after a step that the hub could not store, a pairing, and a moment in which the
    // hub hung. Its server is still down.
    let mut hub = hub_with_a_server_down();
    hub.0.not_stored(1, at(402_000));
    hub.0.paired("Machine 1", at(402_000));
    hub.0.notice(at(404_500));
    assert_eq!(hub.down(404_500), is_down());

    hub.0.look(at(404_500), vec![machine(1)]);
    hub.0.notice(at(HOUR));
    assert_eq!((&*hub.state(1, HOUR), hub.down(HOUR)), ("stale", None));
    // Then the first request comes.
    let second = HOUR / 1_000 + 1;
    hub.say(second..second + 300, &silent(), &None);
    hub.say([second + 300], &silent(), &is_down());
}

#[test]
fn the_time_of_the_alert_is_the_last_list_or_the_first_silence() {
    let no_list = measured(&[unknown(8080, "no_answer")]);
    let nothing = measured(&[]);
    // What the second 100 has, and then since when the port is silent, with 101 as the first second of that.
    for (before, since) in [
        // It was silent already when the hub started, or when somebody added the port.
        (None, None),
        (Some(&nothing), None),
        (Some(&without_list("not_yet")), None),
        // It has never said which models are loaded, but it was there.
        (
            Some(&measured(&[unknown(8080, "bad_answer")])),
            Some(101_000),
        ),
        (
            Some(&measured(&[added(8080, "loading", None)])),
            Some(101_000),
        ),
        // The agent has forgotten the list.
        (
            Some(&measured(&[added(8080, "up", Some(LISTED))])),
            Some(101_000),
        ),
    ] {
        let mut hub = Hub::new(1);
        if let Some(before) = before {
            hub.say([100], before, &None);
        }
        hub.say(101..=400, &no_list, &None);
        hub.say(401..=410, &no_list, &Some((vec![8080], since)));
    }
    // After a pause and after a minute without a word nobody knows it any more.
    for is_pause in [true, false] {
        let mut hub = Hub::new(1);
        hub.say([100], &measured(&[added(8080, "loading", None)]), &None);
        if is_pause {
            hub.send_paused(1, &mac_at(100_000), 101_000, 101_000);
        }
        hub.say(160..=459, &no_list, &None);
        hub.say([460], &no_list, &Some((vec![8080], None)));
    }

    // The date of the machine is wrong.
    for wrong_by in [24 * HOUR as i64, -24 * HOUR as i64] {
        let mut hub = Hub::new(1);
        for second in 101..=401 {
            let mut wrong = json!(with_servers(&mac_at(second * 1_000), &silent()));
            move_times(&mut wrong, wrong_by);
            hub.send(1, Snapshot::read(wrong.to_string().as_bytes()).unwrap());
        }
        assert_eq!(hub.down(401_000), is_down());
    }
    // Somebody sets the clock of the hub.
    let hub = hub_with_a_server_down();
    for by_ms in CLOCK_STEPS {
        let alerts = hub.0.devices(set_by(by_ms, 402_000)).alerts;
        let since = set_by(by_ms, LISTED).unix_ms;
        assert_eq!(alerts[0].since_ms, Some(since), "{by_ms}");
    }
    // A time after the sample is never the one of the alert.
    let later = measured(&[added(8080, "no_answer", Some(HOUR))]);
    let mut hub = Hub::new(1);
    hub.say(101..=400, &later, &None);
    hub.say([401], &later, &Some((vec![8080], Some(101_000))));
}

/// Two alerts of one kind for a machine would break the page.
#[test]
fn several_servers_that_are_down_are_one_alert() {
    let both = |first: Json, second: Json| measured(&[first, chat(LISTED), second]);
    let silent = |port, listed| added(port, "no_answer", Some(listed));
    let mut hub = Hub::new(1);
    let second = |state| added(1234, state, Some(380_000));
    hub.say(101..=380, &both(silent(8080, LISTED), second("up")), &None);
    let servers = both(silent(8080, LISTED), second("no_answer"));
    hub.say(381..=400, &servers, &None);
    // The other one is silent for 20 seconds only.
    hub.say(401..=680, &servers, &is_down());
    let since = Some(LISTED as i64);
    hub.say(681..=700, &servers, &Some((vec![1234, 8080], since)));
    // The first one is back.
    let servers = both(added(8080, "up", Some(701_000)), second("no_answer"));
    hub.say([701], &servers, &Some((vec![1234], Some(380_000))));

    // The older one is not always the first one, and one without a time can be older than each other one.
    for (ports, since) in [
        ([silent(1, 90_000), silent(2, 80_000)], Some(80_000)),
        ([silent(1, 80_000), silent(2, 90_000)], Some(80_000)),
        ([silent(1, 80_000), unknown(2, "no_answer")], None),
        ([unknown(1, "no_answer"), silent(2, 80_000)], None),
    ] {
        let mut hub = Hub::new(1);
        hub.say(101..=400, &measured(&ports), &None);
        hub.say([401], &measured(&ports), &Some((vec![1, 2], since)));
    }
}

#[test]
fn a_server_that_is_down_is_the_last_alert_of_its_machine() {
    let mut hub = Hub::new(2);
    for second in 100..=401 {
        let ms = second * 1_000;
        let mut live = pc_at(ms);
        let is_high = second > 100;
        live.metrics.thermal_state = level(if is_high { 3 } else { 0 });
        live.metrics.memory_pressure = level(if is_high { 2 } else { 0 });
        hub.send(1, with_servers(&live, &silent()));
        // The alert of one machine is not the one of another.
        hub.send(2, with_servers(&mac_at(ms), &measured(&[chat(ms)])));
    }
    let three = [
        alert("heat", 1, 101_000),
        alert("memory_pressure", 1, 101_000),
        alert("server_down", 1, LISTED as i64),
    ];
    assert_eq!(hub.alerts(401_000), three);
    let stale = [alert("stale", 1, 401_000)];
    assert_eq!(hub.alerts(406_000), [&stale[..], &three].concat());
    assert_eq!(hub.alerts(461_000), [alert("offline", 1, 401_000)]);
    // Only this kind has ports.
    let mut alerts = json!(hub.0.devices(at(406_000)).alerts);
    let last = json!({"kind": "server_down", "device": machine(1).id, "since_ms": START + LISTED, "ports": [8080]});
    assert_eq!(alerts.as_array_mut().unwrap().pop(), Some(last));
    let others = alerts.as_array().unwrap();
    assert!(others.iter().all(|one| one.get("ports").is_none()));
}

/// An agent from before the pauses in the message is only silent, and an older hub sees a new agent like
/// this too: the same sample again and again, which gets old.
#[test]
fn without_the_word_a_repeated_sample_only_gets_old() {
    let mut hub = Hub::new(1);
    let last = pc_at(100_000);
    for (second, state) in [
        (100, "online"),
        (104, "online"),
        (105, "stale"),
        (160, "offline"),
    ] {
        hub.send_late(1, last.clone(), second * 1_000, second * 1_000);
        assert_eq!(hub.state(1, second * 1_000), state, "{second}");
    }
}

fn alert(kind: &str, node: i64, since: impl Into<Option<i64>>) -> (String, i64, Option<i64>) {
    (kind.into(), node, since.into())
}

#[test]
fn a_silent_desktop_is_an_alert_from_its_border_to_its_next_sample() {
    let mut hub = Hub::new(3);
    let ms = 100_000;
    let mut next = hub.run(300, ms);
    // The way takes no time for the first one and 40 ms for the third one.
    hub.send(1, pc_at(ms));
    hub.send(2, mac_at(ms));
    hub.send_late(3, pc_at(ms - 10_000), ms - 10_000, ms - 10_000);
    hub.send_late(3, pc_at(ms), ms + 10, ms + 50);
    for (later, first, third) in [
        (4_999, None, None),
        (5_000, Some("stale"), Some("stale")),
        (59_999, Some("stale"), Some("stale")),
        (60_000, Some("offline"), Some("offline")),
        (199_999, Some("offline"), Some("offline")),
    ] {
        let first = first.map(|kind| alert(kind, 1, 100_000));
        let third = third.map(|kind| alert(kind, 3, 100_000));
        let expected: Vec<_> = first.into_iter().chain(third).collect();
        next = hub.run(next, ms + later);
        assert_eq!(hub.alerts(ms + later), expected, "{later}");
    }
    let answer = hub.0.devices(at(ms + 199_999));
    for (alert, device) in [(0, 0), (1, 2)] {
        assert_eq!(
            answer.alerts[alert].since_ms,
            answer.devices[device].last_seen_ms
        );
        assert_eq!(answer.alerts[alert].kind, answer.devices[device].state);
    }
    hub.send(1, pc_at(300_000));
    assert_eq!(hub.alerts(300_000), [alert("offline", 3, 100_000)]);
    // A pause ends the other one, from its first message on.
    hub.send_paused(3, &pc_at(ms), 300_500, 300_500);
    assert_eq!(hub.alerts(300_500), []);
}

#[test]
fn only_a_desktop_that_should_be_on_is_an_alert_when_it_is_silent() {
    type Change = fn(&mut Json);
    let changes: [(&str, Change); 5] = [
        ("desktop", |_| ()),
        ("laptop", |facts| {
            facts["form_factor"]["value"] = json!("laptop")
        }),
        ("other", |facts| {
            facts["form_factor"]["value"] = json!("future")
        }),
        ("unknown", |facts| facts["form_factor"] = Json::Null),
        ("may sleep", |_| ()),
    ];
    let mut hub = Hub::new(5);
    let mut next = hub.run(0, 100_000);
    for (node, (_, change)) in (1..).zip(&changes) {
        let mut live = json!(pc_at(100_000));
        change(&mut live["device"]);
        hub.send(node, serde_json::from_value(live).unwrap());
    }
    let machines = |may_sleep: i64| -> Vec<_> {
        let known = (1..=5).map(|node| Known {
            may_sleep: node == may_sleep,
            ..machine(node)
        });
        known.collect()
    };
    for (ms, kind) in [(105_000, "stale"), (160_000, "offline")] {
        next = hub.run(next, ms);
        hub.0.look(at(ms), machines(5));
        assert_eq!(hub.alerts(ms), [alert(kind, 1, 100_000)]);
        assert_eq!(hub.state(5, ms), kind);
        // Another pairing decides anew.
        hub.0.look(at(ms), machines(1));
        assert_eq!(hub.alerts(ms), [alert(kind, 5, 100_000)]);
    }
}

/// The hub did not hear the machines, because it was not there itself.
#[test]
fn a_hub_that_was_away_makes_no_alert() {
    // It has just started, and knows the machine from its database.
    let mut hub = Hub(Fleet::new(at(0)));
    let mut old = Hub::new(1);
    old.send(1, pc_at(1_000));
    let known = Known {
        facts: old.0.new_facts(1, at(1_000)),
        last_seen_ms: Some(START - 7_000),
        ..machine(1)
    };
    hub.0.look(at(0), vec![known]);
    let next = hub.run(0, 59_999);
    assert_eq!(hub.alerts(59_999), []);
    hub.run(next, 60_000);
    assert_eq!(hub.alerts(60_000), [alert("offline", 1, -7_000)]);

    // The same if a sample came at first.
    let mut hub = Hub::new(1);
    hub.send(1, pc_at(1_000));
    let next = hub.run(0, 59_999);
    assert_eq!(
        (&*hub.state(1, 59_999), hub.alerts(59_999)),
        ("stale", vec![])
    );
    hub.run(next, 60_000);
    assert_eq!(hub.alerts(60_000), [alert("stale", 1, 1_000)]);

    // It hangs or sleeps: for a moment, for longer than the time between two looks, and for hours. Then
    // the first thing is an answer, its own work, or a request that waited in the network.
    for slept in [2_000, 5_000, 8_000, 14_400, 14_500, 55_000, 8 * HOUR] {
        for first in ["answer", "beat", "request"] {
            // An agent gives up a request after 10 seconds and needs a moment for the next one.
            for back in [100, 3_500, 10_000, 15_000, 59_900, HOUR] {
                let text = format!("{slept} {first} {back}");
                let mut hub = Hub::new(3);
                hub.run(300, 200_300);
                hub.send(1, pc_at(200_000));
                // These two are really away.
                hub.send(2, pc_at(100_000));
                hub.send(3, pc_at(194_000));
                let answer = |hub: &mut Hub, ms| {
                    hub.0.notice(at(ms));
                    hub.alerts(ms)
                };
                let away = [alert("offline", 2, 100_000), alert("stale", 3, 194_000)];
                assert_eq!(answer(&mut hub, 200_900), away);

                let awake = 200_900 + slept;
                let mut last = 200_000;
                match first {
                    "beat" => hub.0.beat(at(awake)),
                    "request" => {
                        last = 201_000;
                        hub.send_late(1, pc_at(last), last, awake);
                    }
                    _ => (),
                }
                // Nobody knows what the others did in a long time. In a short one they did nothing.
                let away_at = |ms| match ms {
                    // The hub showed 600 ms before that it was awake.
                    _ if slept > 14_400 && ms < awake + 60_000 => vec![],
                    ..254_000 => away.to_vec(),
                    _ => vec![away[0].clone(), alert("offline", 3, 194_000)],
                };
                let mut next = awake;
                for ms in (awake..awake + back.min(60_000)).step_by(500) {
                    assert_eq!(answer(&mut hub, ms), away_at(ms), "{text} {ms}");
                    next = hub.run(next, ms);
                }
                let border = awake + 60_000;
                if back > 60_000 {
                    // It is really off, too. The hub needs a minute to be sure.
                    hub.run(next, border);
                    let mut all = vec![alert("offline", 1, last as i64)];
                    all.extend(away_at(border));
                    assert_eq!(answer(&mut hub, border), all, "{text}");
                    continue;
                }
                last = awake + back;
                hub.send(1, pc_at(last));
                assert_eq!(answer(&mut hub, last), away_at(last), "{text}");
                assert_eq!(hub.state(1, last), "online", "{text}");
                // If it goes away now, the same minute counts.
                let border = border.max(last + 5_000);
                next = hub.run(next, border - 1);
                assert_eq!(answer(&mut hub, border - 1), away_at(border - 1), "{text}");
                hub.run(next, border);
                let mut all = vec![alert("stale", 1, last as i64)];
                all.extend(away_at(border));
                assert_eq!(answer(&mut hub, border), all, "{text}");
            }
        }
    }
}

/// Otherwise a computer that is too busy could hide a machine that is off for as long as it is.
#[test]
fn a_hub_that_hangs_again_and_again_still_finds_a_machine_that_is_off() {
    // Half a second more than two normal steps is nothing.
    for (step, border, kind) in [(2_500, 105_300, "stale"), (5_000, 165_300, "offline")] {
        let mut hub = Hub::new(1);
        hub.send(1, pc_at(100_000));
        hub.run(300, 100_300);
        for ms in (100_300 + step..=border).step_by(step as usize) {
            hub.0.beat(at(ms));
            assert_eq!(hub.state(1, ms) == "offline", ms >= 165_300, "{ms}");
            let expected: Vec<_> = (ms == border)
                .then(|| alert(kind, 1, 100_000))
                .into_iter()
                .collect();
            assert_eq!(hub.alerts(ms), expected, "{ms}");
        }
    }
}

/// The hub could not hear it before, so its minute begins with the pairing.
#[test]
fn a_machine_that_is_paired_again_gets_a_minute_for_its_next_sample() {
    for has_looked in [true, false] {
        let mut hub = Hub::new(1);
        let mut next = hub.run(0, 100_000);
        hub.send(1, pc_at(100_000));
        let again = Known {
            facts: hub.0.new_facts(1, at(100_000)),
            last_seen_ms: Some(START + 99_000),
            ..machine(1)
        };
        let mut last = 100_000;
        if has_looked {
            // It has no token any more, so the hub forgets it.
            hub.0.look(at(102_000), vec![]);
            assert_eq!(hub.0.devices(at(102_000)).devices, []);
            last = 99_000;
        }
        let paired = 107_300;
        next = hub.run(next, paired);
        hub.0.look(at(paired), vec![again]);
        hub.0.paired("Machine 1", at(paired));
        for ms in (paired..paired + 60_000).step_by(100) {
            next = hub.run(next, ms);
            assert_eq!((&*hub.state(1, ms), hub.alerts(ms)), ("stale", vec![]));
        }
        hub.run(next, paired + 60_000);
        let off = [alert("offline", 1, last)];
        assert_eq!(hub.alerts(paired + 60_000), off, "{has_looked}");
        hub.send(1, pc_at(168_000));
        assert_eq!(hub.alerts(168_000), []);
    }
}

/// An agent waits up to 10 seconds after an answer that the hub could not store its steps.
#[test]
fn a_hub_that_cannot_store_makes_no_alert() {
    let mut hub = Hub::new(2);
    let mut next = hub.run(0, 100_000);
    hub.send(2, pc_at(100_000));
    let mut last = 0;
    // Each try has a request without a step first, and that one works.
    for second in (100..400).step_by(11) {
        last = second * 1_000;
        hub.send(1, pc_at(last - 1_000));
        hub.send(1, pc_at(last));
        hub.0.not_stored(1, at(last));
        for ms in (last..last + 10_000).step_by(500) {
            next = hub.run(next, ms);
            let alerts = hub.alerts(ms);
            // The other one is really off.
            assert!(alerts.iter().all(|(_, node, _)| *node == 2), "{ms}");
            assert_eq!(!alerts.is_empty(), ms >= 105_000, "{ms}");
        }
    }
    // Then this one is off too.
    hub.run(next, last + 60_000);
    assert_eq!(hub.alerts(last + 59_999), [alert("offline", 2, 100_000)]);
    let both = [
        alert("offline", 1, last as i64),
        alert("offline", 2, 100_000),
    ];
    assert_eq!(hub.alerts(last + 60_000), both);
}

/// An agent reads it once in each run. If that fails, the machine is still a desktop.
#[test]
fn a_form_factor_that_nobody_could_read_stays_known() {
    let unknown = |ms| {
        let mut live = pc_at(ms);
        live.run_id = "new".into();
        live.device.form_factor = None;
        live.device.cpu_name = None;
        live
    };
    let mut old = Hub::new(1);
    old.send(1, pc_at(1_000));
    let facts = old.0.new_facts(1, at(1_000));
    assert!(facts.is_some());
    for is_new_hub in [true, false] {
        let mut hub = Hub(Fleet::new(at(0)));
        let known = Known {
            facts: facts.clone().filter(|_| is_new_hub),
            ..machine(1)
        };
        hub.0.look(at(0), vec![known]);
        if !is_new_hub {
            hub.send(1, pc_at(99_000));
        }
        let next = hub.run(0, 101_000);
        for ms in [100_000, 101_000] {
            hub.send(1, unknown(ms));
        }
        let facts = hub.device(1, at(101_000)).facts;
        assert_eq!(facts.form_factor.unwrap().value, "desktop");
        // The rest is what this run says.
        assert_eq!(facts.cpu_name, None);
        hub.run(next, 106_000);
        assert_eq!(hub.alerts(106_000), [alert("stale", 1, 101_000)]);
    }
}

/// Somebody sets the clock of the hub by so much.
const CLOCK_STEPS: [i64; 4] = [-3 * HOUR as i64, -90_000, 90_000, 3 * HOUR as i64];

/// The clocks of the hub after that.
fn set_by(by_ms: i64, ms: u64) -> Now {
    Now {
        unix_ms: at(ms).unix_ms.saturating_add_signed(by_ms),
        ..at(ms)
    }
}

/// That is no time in which a machine was silent.
#[test]
fn a_new_clock_of_the_hub_makes_no_alert() {
    for by_ms in CLOCK_STEPS {
        let mut hub = Hub::new(2);
        let next = hub.run(0, 100_000);
        let set = |ms| set_by(by_ms, ms);
        hub.send(1, pc_at(100_000));
        hub.send(2, mac_at(100_000));
        let mut hot = mac_at(101_000);
        hot.metrics.thermal_state = level(2);
        hub.send(2, hot);
        for ms in (next..=105_000).step_by(1_000) {
            hub.0.beat(set(ms));
        }
        let answer = hub.0.devices(set(104_000));
        // It began 3 seconds ago, by any clock.
        let since = answer.alerts.iter().map(|one| one.since_ms);
        assert!(since.eq([Some(set(101_000).unix_ms)]), "{by_ms}");
        // So is the last sample of the silent one.
        for (ms, kind) in [(105_000, "stale"), (160_000, "offline")] {
            for ms in (106_000..=ms).step_by(1_000) {
                hub.0.beat(set(ms));
            }
            let answer = hub.0.devices(set(ms));
            let silent = &answer.alerts[0];
            assert_eq!((&*silent.kind, &silent.device), (kind, &machine(1).id));
            assert_eq!(silent.since_ms, Some(set(100_000).unix_ms), "{by_ms}");
            assert_eq!(answer.devices[0].last_seen_ms, silent.since_ms);
        }
    }
}

/// The database has the time by the clock from before.
#[test]
fn a_new_clock_moves_the_time_of_a_machine_that_was_off_already() {
    let mut old = Hub::new(1);
    old.send(1, pc_at(1_000));
    let facts = old.0.new_facts(1, at(1_000));
    // Somebody has set the clock back before the start, if the time is later than that. Then nobody knows
    // the real one.
    for (last_seen_ms, before_ms) in [(START - 7_000, Some(7_000)), (START + 1, None)] {
        for by_ms in CLOCK_STEPS {
            let mut hub = Hub(Fleet::new(at(0)));
            let known = Known {
                facts: facts.clone(),
                last_seen_ms: Some(last_seen_ms),
                ..machine(1)
            };
            hub.0.look(at(0), vec![known]);
            hub.run(0, 200_000);
            for ms in [150_000, 200_000] {
                let now = set_by(by_ms, ms);
                let answer = hub.0.devices(now);
                let since = before_ms.map(|before| now.unix_ms - ms - before);
                assert_eq!(&*answer.alerts[0].kind, "offline");
                assert_eq!(answer.alerts[0].since_ms, since, "{by_ms} {ms}");
                assert_eq!(answer.devices[0].last_seen_ms, since);
            }
        }
    }
}

/// Otherwise one alert would look like a new one each second.
#[test]
fn an_alert_keeps_its_time_although_two_clocks_are_not_equally_fast() {
    let mut hub = Hub::new(1);
    hub.send(1, mac_at(100_000));
    let mut hot = mac_at(101_000);
    hot.metrics.thermal_state = level(2);
    hub.send(1, hot);
    for (by_ms, since) in [
        (1, 101_000),
        (-1, 101_000),
        (60_000, 101_000),
        // It is never later than now, and it was 2 seconds ago.
        (-2_001, 98_999),
        (-60_000, 41_000),
        // This is no slow clock any more.
        (60_001, 161_001),
        (-60_001, 40_999),
    ] {
        let mut now = at(103_000);
        now.unix_ms = now.unix_ms.saturating_add_signed(by_ms);
        let alerts = hub.0.devices(now).alerts;
        assert_eq!(alerts[0].since_ms, Some(START + since), "{by_ms}");
    }
}

fn level(value: u64) -> Option<Metric<u64>> {
    let source = Source::MACOS_SYSCTL;
    Some(Metric::measured(value, Unit::Level, source, START))
}

/// `heat` and `memory_pressure` have the same rule. Each step is a sample at this second, with its level or
/// with a failed read, and since when there is an alert then.
#[test]
fn a_high_level_is_an_alert_until_a_minute_of_lower_ones() {
    const FAILED: u64 = 99;
    // Nobody knows since when.
    const UNKNOWN: i64 = -1;
    type Step = (u64, u64, Option<i64>);
    let steps: [(&str, &[Step]); 8] = [
        // The border from both sides.
        (
            "levels",
            &[
                (100, 0, None),
                (101, 1, None),
                (102, 2, Some(102)),
                (103, 3, Some(102)),
                (104, 2, Some(102)),
            ],
        ),
        // It was there before the first sample.
        (
            "first",
            &[
                (100, 2, Some(UNKNOWN)),
                (101, 3, Some(UNKNOWN)),
                (102, 1, Some(UNKNOWN)),
            ],
        ),
        // The last high one is at 101, and the first low one at 102.
        (
            "end",
            &[
                (100, 0, None),
                (101, 2, Some(101)),
                (102, 1, Some(101)),
                (132, 0, Some(101)),
                (161, 1, Some(101)),
                (162, 1, None),
                (163, 2, Some(163)),
            ],
        ),
        // A dip begins the minute again.
        (
            "dip",
            &[
                (100, 0, None),
                (101, 2, Some(101)),
                (102, 0, Some(101)),
                (130, 0, Some(101)),
                (160, 2, Some(101)),
                (161, 0, Some(101)),
                (200, 0, Some(101)),
                (220, 0, Some(101)),
                (221, 0, None),
            ],
        ),
        // A failed read says nothing, whatever was before.
        (
            "failed",
            &[
                (100, FAILED, None),
                (101, 0, None),
                (102, FAILED, None),
                (103, 2, Some(103)),
                (104, FAILED, Some(103)),
                (105, 0, Some(103)),
                (130, 0, Some(103)),
                (164, FAILED, Some(103)),
                (165, FAILED, Some(103)),
                (166, 0, None),
            ],
        ),
        (
            "failed first",
            &[(100, FAILED, None), (101, 2, Some(UNKNOWN))],
        ),
        // After a minute without a value nobody knows whether it is still true.
        (
            "only failed",
            &[
                (100, 0, None),
                (101, 2, Some(101)),
                (130, FAILED, Some(101)),
                (160, FAILED, Some(101)),
                (161, FAILED, None),
                (162, 2, Some(UNKNOWN)),
            ],
        ),
        (
            "away",
            &[
                (100, 0, None),
                (101, 2, Some(101)),
                (160, 2, Some(101)),
                (220, 2, Some(UNKNOWN)),
                (221, 0, Some(UNKNOWN)),
                (281, 0, None),
            ],
        ),
    ];
    for kind in ["heat", "memory_pressure"] {
        for (name, steps) in steps {
            let mut hub = Hub::new(1);
            for (second, value, expected) in steps {
                let ms = second * 1_000;
                let mut live = mac_at(ms);
                let metric = if *value == FAILED {
                    unavailable(Unit::Level, Source::MACOS_SYSCTL, ms)
                } else {
                    level(*value)
                };
                match kind {
                    "heat" => live.metrics.thermal_state = metric,
                    _ => live.metrics.memory_pressure = metric,
                }
                hub.send(1, live);
                let since = |second: &i64| (*second != UNKNOWN).then_some(second * 1_000);
                let expected = expected
                    .as_ref()
                    .map(|second| alert(kind, 1, since(second)));
                let expected: Vec<_> = expected.into_iter().collect();
                assert_eq!(hub.alerts(ms), expected, "{kind} {name} {second}");
            }
        }
    }
}

#[test]
fn a_high_level_ends_with_the_machine_and_with_a_pause() {
    let hot = |ms| {
        let mut live = mac_at(ms);
        live.metrics.thermal_state = level(3);
        live.metrics.memory_pressure = level(2);
        live
    };
    let both =
        |since: Option<i64>| vec![alert("heat", 1, since), alert("memory_pressure", 1, since)];
    let start = || {
        let mut hub = Hub::new(1);
        hub.send(1, mac_at(100_000));
        hub.send(1, hot(101_000));
        hub
    };
    // While it is only stale, that is the last thing that anybody knows.
    let mut hub = start();
    assert_eq!(hub.alerts(101_000), both(Some(101_000)));
    assert_eq!(hub.alerts(160_999), both(Some(101_000)));
    assert_eq!(hub.alerts(161_000), []);
    // It is hot when it comes back, and nobody knows since when.
    hub.send(1, hot(170_000));
    assert_eq!(hub.alerts(170_000), both(None));

    // The agent started again. That says nothing about the heat.
    let mut hub = start();
    let mut next = hot(110_000);
    (next.run_id, next.seq) = ("new".into(), 1);
    hub.send(1, next);
    assert_eq!(hub.alerts(110_000), both(Some(101_000)));

    let mut hub = start();
    hub.send_paused(1, &hot(101_000), 102_000, 102_000);
    assert_eq!(hub.alerts(102_000), []);
    // Also after its agent became silent in the pause.
    assert_eq!(hub.alerts(110_000), []);
    hub.send(1, hot(111_000));
    assert_eq!(hub.alerts(111_000), both(None));

    // The hub slept, so the heat is an hour old.
    let mut hub = start();
    hub.0.look(at(101_000), vec![machine(1)]);
    hub.0.notice(at(HOUR));
    assert_eq!((&*hub.state(1, HOUR), hub.alerts(HOUR)), ("stale", vec![]));
    // A new hub knows nothing about the time before.
    let mut hub = Hub::new(1);
    hub.send(1, hot(1_000));
    assert_eq!(hub.alerts(1_000), both(None));

    // All three of a desktop, in this order.
    let mut hub = Hub::new(1);
    let next = hub.run(0, 101_000);
    for ms in [100_000, 101_000] {
        let mut live = json!(if ms == 100_000 { mac_at(ms) } else { hot(ms) });
        live["device"]["form_factor"]["value"] = json!("desktop");
        hub.send(1, serde_json::from_value(live).unwrap());
    }
    let next = hub.run(next, 106_000);
    let mut three = vec![alert("stale", 1, 101_000)];
    three.extend(both(Some(101_000)));
    assert_eq!(hub.alerts(106_000), three);
    hub.run(next, 161_000);
    assert_eq!(hub.alerts(161_000), [alert("offline", 1, 101_000)]);
}

/// A machine that becomes silent in a pause was here a moment ago, although its last sample is old. And
/// nobody expects a new one, so it is only an alert when it is offline.
#[test]
fn a_pause_is_no_alert_until_its_agent_is_silent_for_a_minute() {
    let mut hub = Hub::new(1);
    let last = pc_at(100_000);
    hub.send(1, last.clone());
    hub.run(500, 99_500);
    for second in 101..=400 {
        hub.0.beat(at(second * 1_000 - 500));
        // One message a minute is lost.
        if second % 60 != 0 {
            hub.send_paused(1, &last, second * 1_000, second * 1_000);
        }
        assert_eq!(hub.alerts(second * 1_000 + 499), [], "{second}");
    }
    let mut next = 400_500;
    for (ms, expected) in [
        (404_999, None),
        (405_000, None),
        (459_999, None),
        (460_000, Some("offline")),
        (500_000, Some("offline")),
    ] {
        next = hub.run(next, ms);
        let expected: Vec<_> = expected
            .map(|kind| alert(kind, 1, 400_000))
            .into_iter()
            .collect();
        assert_eq!(hub.alerts(ms), expected, "{ms}");
    }
}

/// One stolen token must not make many alerts, and none of them in the future.
#[test]
fn a_machine_that_lies_has_four_alerts_at_most() {
    let honest = |hub: &mut Hub, ms| {
        let mut live = mac_at(ms);
        live.metrics.memory_pressure = level(2);
        hub.send(2, live);
    };
    let mut hub = Hub::new(2);
    let mut alone = Hub::new(2);
    let clocks = [0, 1, BOOT, BOOT + 90_000_000, MAX_WHOLE];
    let levels = [0, 1, 2, 3, 99, MAX_WHOLE, u64::MAX];
    let states = ["no_answer", "up", "loading", "bad_answer", "future"];
    for second in 100..1_100 {
        let ms = second * 1_000;
        for hub in [&mut hub, &mut alone] {
            honest(hub, ms);
            hub.0.beat(at(ms));
        }
        let number = second as usize;
        let servers = (0..16).map(|place| {
            let state = if place < 8 {
                "no_answer"
            } else {
                states[(number / 2 + place) % 5]
            };
            let mut server = added(1 + (number % 2 * 8 + place) as u16, state, Some(0));
            server["observed_at_unix_ms"] = json!([0, 1, MAX_WHOLE][(number + place) % 3]);
            server
        });
        let servers = measured(&servers.collect::<Vec<_>>());
        let mut live = with_servers(&pc_at(ms), &servers);
        live.metrics.thermal_state = level(levels[number % 7]);
        live.metrics.memory_pressure = level(levels[number / 3 % 7]);
        live.run_id = (number / 11 % 3).to_string();
        live.boot_ms = clocks[number % 5];
        live.taken_at_unix_ms = clocks[number / 2 % 5];
        let mut request = request(live);
        request.sent_boot_ms = clocks[number / 5 % 5];
        request.sent_at_unix_ms = clocks[number / 7 % 5];
        request.paused = number % 4 == 1 || number / 100 % 3 == 1;
        hub.0.take(1, at(ms), &request);
        for later in [0, 7_000, 61_000] {
            let (answer, expected) = (
                hub.0.devices(at(ms + later)),
                alone.0.devices(at(ms + later)),
            );
            let of = |answer: &Devices, node: i64| -> Vec<Alert> {
                let id = machine(node).id;
                let own = answer.alerts.iter().filter(|one| one.device == id);
                own.cloned().collect()
            };
            assert!(of(&answer, 1).len() <= 4);
            let is_past = |one: &Alert| one.since_ms.is_none_or(|since| since <= answer.now_ms);
            assert!(answer.alerts.iter().all(is_past), "{second}");
            assert_eq!(of(&answer, 2), of(&expected, 2));
            assert_eq!(answer.devices[1], expected.devices[1]);
        }
    }

    // Its servers are only down if its boot clock is right for 5 minutes. All other times are wrong, and each sample
    // has other ports.
    let mut hub = Hub::new(1);
    for second in 100..=500 {
        let ms = second * 1_000;
        let number = second as usize;
        let servers = (0..16).map(|place| {
            let mut server = added(1 + (number % 3 * 16 + place) as u16, "no_answer", Some(0));
            server["observed_at_unix_ms"] = json!([0, 1, MAX_WHOLE][(number + place) % 3]);
            server
        });
        let servers = measured(&servers.collect::<Vec<_>>());
        let mut live = with_servers(&mac_at(ms), &servers);
        live.taken_at_unix_ms = clocks[number % 5];
        hub.send(1, live);
        let down = hub.down(ms);
        assert_eq!(down.is_some(), second >= 400, "{second}");
        if let Some((ports, since)) = down {
            assert_eq!(ports.len(), 16);
            assert!(since.is_some_and(|since| since <= ms as i64));
        }
    }
}

#[test]
fn a_new_hub_knows_the_hardware_and_when_a_machine_was_here() {
    let mut db = Connection::open_in_memory().unwrap();
    for step in [
        include_str!("../src/schema-1.sql"),
        include_str!("../src/schema-2.sql"),
    ] {
        db.execute_batch(step).unwrap();
    }
    let ids: Vec<String> = (1..=4).map(|node| machine(node).id).collect();
    for (id, name) in ids.iter().zip(["PC", "Mac", "Revoked", "New"]) {
        let insert = "INSERT INTO nodes(node_id, name) VALUES (?1, ?2)";
        db.execute(insert, params![id, name]).unwrap();
    }
    // The second one paired again later, and the third one has no token any more.
    for (hash, role, node) in [
        ("a", "machine", Some(1)),
        ("b", "machine", Some(4)),
        ("c", "machine", Some(2)),
        ("d", "viewer", None),
    ] {
        let insert = "INSERT INTO credentials(hash, role, node) VALUES (CAST(?1 AS BLOB), ?2, ?3)";
        db.execute(insert, params![hash, role, node]).unwrap();
    }
    let mut first = Hub(Fleet::new(at(0)));
    first.0.look(at(0), known(&db).unwrap());
    first.send(1, pc_at(100_000));
    let facts = first.0.new_facts(1, at(100_000)).unwrap();
    write_facts(&db, 1, &facts).unwrap();
    // The newest step began at 1,700,050,263,030 and lasted 6 seconds.
    let ingest = Ingest::read(EXAMPLE.as_bytes()).unwrap().0;
    store(&mut db, 1, 1_700_050_270_050, &ingest).unwrap();
    // Nobody can read these facts.
    write_facts(&db, 2, r#"{"platform": 7}"#).unwrap();

    let mut hub = Hub(Fleet::new(at(500_000)));
    hub.0.look(at(500_000), known(&db).unwrap());
    let answer = hub.0.devices(at(500_000));
    let of = |device: &Device| (device.name.clone(), device.last_seen_ms);
    assert_eq!(
        answer.devices.iter().map(of).collect::<Vec<_>>(),
        [
            ("PC".into(), Some(1_700_050_269_030)),
            ("Mac".into(), None),
            ("New".into(), None)
        ]
    );
    // The same as in the old hub after the machine went off, apart from the time.
    let mut expected = first.device(1, at(200_000));
    assert_eq!(expected.state, "offline");
    expected.last_seen_ms = Some(1_700_050_269_030);
    assert_eq!(hub.device(1, at(560_000)), expected);
    expected.state = "stale".into();
    assert_eq!(hub.device(1, at(559_999)), expected);

    // Its first sample has the same hardware, so nobody writes it again.
    hub.send(1, pc_at(501_000));
    assert_eq!(hub.state(1, 501_000), "online");
    assert_eq!(hub.0.new_facts(1, at(501_000)), None);
    assert!(hub.0.new_facts(2, at(501_000)).is_none(), "nothing new");
}

#[test]
fn facts_that_always_change_are_written_once_a_minute() {
    let mut hub = Hub::new(2);
    let mut writes = Vec::new();
    for second in 0..=180 {
        let ms = second * 1_000;
        let mut live = pc_at(ms);
        live.device.cpu_name.as_mut().unwrap().value = format!("CPU {second}");
        hub.send(1, live);
        hub.send(2, mac_at(ms));
        if let Some(facts) = hub.0.new_facts(1, at(ms)) {
            assert!(facts.contains(&format!("CPU {second}\"")));
            hub.0.facts_written(1, facts);
            writes.push(second);
        }
        // Without an answer that it is written, it comes again.
        assert_eq!(hub.0.new_facts(2, at(ms)).is_some(), second % 60 == 0);
    }
    assert_eq!(writes, [0, 60, 120, 180]);
    // Nothing that changes with each sample is in there.
    let ms = 240_000;
    hub.send(1, pc_at(ms));
    let facts = hub.0.new_facts(1, at(ms)).unwrap();
    hub.0.facts_written(1, facts);
    hub.send(1, pc_at(ms + 90_000));
    assert_eq!(hub.0.new_facts(1, at(ms + 90_000)), None);
}

#[test]
fn a_failed_read_keeps_the_last_value_for_five_seconds() {
    let mut hub = Hub::new(1);
    let failed = |ms: u64| {
        let mut live = pc_at(ms);
        live.metrics.processor_power = unavailable(Unit::Watts, Source::WINDOWS_PDH, ms - 12);
        live.gpus[0].metrics.vram_total = unavailable(Unit::Bytes, Source::WINDOWS_D3DKMT, ms);
        live
    };
    let shown = |hub: &Hub, ms| {
        let pc = hub.device(1, at(ms));
        let shown = pc.metrics["processor_power"].clone();
        let is_whole = pc.power.is_some();
        assert_eq!(is_whole, shown.value.is_some());
        assert_eq!(hub.0.devices(at(ms)).totals.power.is_some(), is_whole);
        // Hardware does not change, so a failed read says nothing about it.
        let vram = pc.gpus.iter().find(|gpu| gpu.key == "0000:01:00.0");
        let vram = &vram.unwrap().metrics["vram_total"];
        assert_eq!(vram.value, Some(Value::Whole(8 << 30)));
        assert_eq!(pc.main_gpu.as_deref(), Some("0000:01:00.0"));
        (shown.value, shown.age_ms.unwrap(), shown.reason)
    };
    let value = Some(Value::Real(65.43));
    hub.send(1, pc_at(100_000));
    hub.send(1, failed(101_000));
    assert_eq!(shown(&hub, 101_100), (value, 1_112, None));
    hub.send(1, pc_at(102_000));
    assert_eq!(shown(&hub, 102_100), (value, 112, None));
    for second in 103..=107 {
        hub.send(1, failed(second * 1_000));
    }
    // The last value was read at 101,988.
    assert_eq!(shown(&hub, 106_987), (value, 4_999, None));
    let reason = || Some("read_failed".into());
    hub.send(1, failed(108_000));
    assert_eq!(shown(&hub, 108_000), (None, 12, reason()));

    // The PC does not say anything about this one any more.
    for second in 109..=113 {
        let mut without = pc_at(second * 1_000);
        without.metrics.cpu_power = None;
        hub.send(1, without);
        let is_there = names(&hub.device(1, at(second * 1_000))).contains(&"cpu_power");
        assert_eq!(is_there, second < 113, "{second}");
    }

    // Another run knows nothing of the old one.
    hub.send(1, pc_at(114_000));
    let mut other = failed(115_000);
    other.run_id = "other".into();
    other.gpus.truncate(1);
    hub.send(1, other);
    let pc = hub.device(1, at(115_000));
    let failure = &pc.metrics["processor_power"];
    assert_eq!((failure.value, &failure.reason), (None, &reason()));
    assert_eq!(pc.gpus[0].metrics["vram_total"].value, None);
    assert_eq!(pc.gpus.len(), 1);
}

#[test]
fn a_setting_that_goes_back_to_its_default_is_no_failed_read() {
    let mut hub = Hub::new(1);
    let limit = |ms, limit| {
        let mut live = mac_at(ms);
        live.metrics.gpu_wired_limit = limit;
        live
    };
    let shown = |hub: &Hub, ms| {
        let limit = hub.device(1, at(ms)).metrics["gpu_wired_limit"].clone();
        (limit.value, limit.reason)
    };
    let (unit, source) = (Unit::Bytes, Source::MACOS_SYSCTL);
    let set = Metric::measured(8 << 30, unit, source.clone(), START);
    let value = (Some(Value::Whole(8 << 30)), None);
    hub.send(1, limit(100_000, Some(set)));
    assert_eq!(shown(&hub, 100_000), value);
    hub.send(1, limit(101_000, unavailable(unit, source, 101_000)));
    assert_eq!(shown(&hub, 101_000), value);
    // The example has the default.
    hub.send(1, mac_at(102_000));
    let default = (None, Some("system_default".into()));
    assert_eq!(shown(&hub, 102_000), default);
}

#[test]
fn a_gpu_that_is_away_for_a_moment_stays() {
    let mut hub = Hub::new(1);
    let empty = |ms| {
        let mut live = pc_at(ms);
        live.gpus.clear();
        live.metrics.gpu_count = unavailable(Unit::Count, Source::WINDOWS_D3DKMT, ms);
        live
    };
    hub.send(1, pc_at(100_000));
    let before = hub.device(1, at(100_000));
    // Windows gives no list of GPUs for one sample.
    hub.send(1, empty(101_000));
    let after = hub.device(1, at(101_000));
    let without_age = |device: &Device| {
        let mut device = device.clone();
        for gpu in &mut device.gpus {
            gpu.metrics.values_mut().for_each(|one| one.age_ms = None);
        }
        (device.gpus, device.main_gpu, device.power.unwrap().value)
    };
    assert_eq!(without_age(&after), without_age(&before));
    let board = |device: &Device| device.gpus[1].metrics["board_power"].age_ms;
    assert_eq!(board(&after), Some(1_000));
    // Without another sample it gets old, although the machine is still online.
    let last = hub.device(1, at(104_999));
    assert!(last.power.is_some() && board(&last) == Some(4_999));
    let late = hub.device(1, at(105_000));
    assert_eq!((&*late.state, late.power), ("online", None));
    assert!(!late.gpus[1].metrics.contains_key("board_power"));

    // After 5 seconds it is gone. The power never falls to that of the processor alone.
    for second in 102..=105 {
        hub.send(1, empty(second * 1_000));
    }
    let pc = hub.device(1, at(105_000));
    assert_eq!((pc.gpus.len(), pc.main_gpu, pc.power), (0, None, None));
    hub.send(1, pc_at(106_000));
    assert_eq!(hub.device(1, at(106_000)).gpus, before.gpus);
}

/// One stolen token must not spoil the answer for the others.
#[test]
fn a_machine_that_lies_harms_only_itself() {
    let honest = |ms| {
        let mut hub = Hub::new(2);
        hub.send(2, mac_at(ms));
        hub
    };
    let now = at(100_000);
    let good = honest(100_000).0.devices(now);
    // The honest machine is still the only one in every sum.
    let check = |lie: &dyn Fn(&mut Ingest)| -> Devices {
        let mut hub = honest(100_000);
        let mut request = request(pc_at(100_000));
        lie(&mut request);
        hub.0.take(1, now, &request);
        let answer = hub.0.devices(now);
        assert_eq!(answer.devices[1], good.devices[1]);
        let json = json!(answer);
        let read: Devices = serde_json::from_value(json).unwrap();
        assert_eq!(read, answer);
        answer
    };
    let clocks: [fn(&mut Ingest) -> &mut u64; 5] = [
        |i| &mut i.sent_at_unix_ms,
        |i| &mut i.sent_boot_ms,
        |i| &mut i.live.taken_at_unix_ms,
        |i| &mut i.live.boot_ms,
        |i| &mut i.live.awake_ms,
    ];
    for clock in clocks {
        for wrong in [MAX_WHOLE + 1, u64::MAX] {
            let answer = check(&|i| *clock(i) = wrong);
            assert_eq!(answer, {
                let mut good = good.clone();
                good.devices[0] = answer.devices[0].clone();
                good
            });
            assert_eq!(answer.devices[0].last_seen_ms, None);
        }
        // This is the largest number that is still a clock.
        check(&|i| *clock(i) = MAX_WHOLE);
        check(&|i| *clock(i) = 0);
    }

    // Two cards add up to infinity, which is null in JSON.
    let answer = check(&|i| {
        let mut other = i.live.gpus[0].clone();
        other.key = "other".into();
        i.live.gpus.push(other);
        for (gpu, value) in [(0, 1.7e308), (2, 1.7e308), (1, -1.7e308)] {
            i.live.gpus[gpu].metrics.board_power = watts(value, 100_000);
        }
    });
    assert!(answer.devices[0].gpus.iter().all(|gpu| {
        let metrics = &gpu.metrics;
        !metrics.contains_key("board_power") && metrics.contains_key("vram_used")
    }));
    // Without its lies this PC has only the watts of its processor.
    assert_eq!(real(answer.totals.power.unwrap().value), 65.43 + 18.5);

    // Whole numbers and times.
    let answer = check(&|i| {
        let bytes = |value, at| {
            let source = Source::WINDOWS_MEMORY;
            Some(Metric::measured(value, Unit::Bytes, source, at))
        };
        i.live.metrics.memory_total = bytes(u64::MAX, START);
        i.live.metrics.memory_used = bytes(MAX_WHOLE + 1, START);
        i.live.metrics.page_file_used = bytes(1, u64::MAX);
        let (unit, source) = (Unit::Seconds, Source::WINDOWS_TICK_COUNT);
        let reason = Reason::READ_FAILED;
        let uptime = Metric::unavailable(unit, source, MAX_WHOLE + 1, reason);
        i.live.metrics.uptime = Some(uptime);
    });
    for name in ["memory_total", "memory_used", "page_file_used", "uptime"] {
        assert!(!answer.devices[0].metrics.contains_key(name), "{name}");
    }
    assert_eq!(answer.totals.memory, good.totals.memory);
    // The largest numbers that are allowed.
    let answer = check(&|i| {
        let total = i.live.metrics.memory_total.as_mut().unwrap();
        let (unit, source) = (Unit::Bytes, Source::WINDOWS_MEMORY);
        *total = Metric::measured(MAX_WHOLE, unit, source, START);
        i.live.gpus = (0..64)
            .map(|number| Gpu {
                key: number.to_string(),
                name: None,
                metrics: GpuMetrics {
                    board_power: watts(1e300, 100_000),
                    ..GpuMetrics::default()
                },
            })
            .collect();
    });
    let memory = answer.totals.memory.unwrap();
    assert_eq!(memory.value, Value::Whole(MAX_WHOLE));
    assert!(real(answer.totals.power.unwrap().value).is_finite());

    // Every text has an end.
    let answer = check(&|i| {
        let long = "é".repeat(250_000);
        let live = &mut i.live;
        live.agent_version = long.clone();
        live.run_id = long.clone();
        let source: Source = serde_json::from_value(json!(long)).unwrap();
        let reason: Reason = serde_json::from_value(json!(long)).unwrap();
        for fact in [
            &mut live.device.cpu_name,
            &mut live.device.model,
            &mut live.gpus[0].name,
        ] {
            *fact = Some(t3th3r_proto::v2::Fact {
                value: long.clone(),
                source: source.clone(),
            });
        }
        live.device.form_factor = Some(
            serde_json::from_value(json!({
                "value": long, "source": long
            }))
            .unwrap(),
        );
        live.gpus[0].key = long;
        live.metrics.cpu_usage = Some(Metric::measured(1.0, Unit::Percent, source, START));
        live.metrics.memory_used = Some(Metric::unavailable(
            Unit::Bytes,
            Source::WINDOWS_MEMORY,
            START,
            reason,
        ));
    });
    fn longest(json: &Json) -> usize {
        match json {
            Json::String(text) => text.len(),
            Json::Array(items) => items.iter().map(longest).max().unwrap_or(0),
            Json::Object(fields) => {
                let names = fields.keys().map(|name| name.len());
                names.chain(fields.values().map(longest)).max().unwrap_or(0)
            }
            _ => 0,
        }
    }
    assert_eq!(longest(&json!(answer)), 128);
    // The cut goes between two letters, and the key is still the one of a GPU.
    let pc = &answer.devices[0];
    assert_eq!(pc.gpus[1].key, "é".repeat(16));
    assert!(
        pc.gpus
            .iter()
            .any(|gpu| Some(&gpu.key) == pc.main_gpu.as_ref())
    );
}

/// Everybody gets the answer again each second, so one stolen token must not make it long.
#[test]
fn one_machine_adds_80_kb_to_the_answer_at_most() {
    let size = |machine: &[&Snapshot]| {
        let mut hub = Hub::new(2);
        hub.send(2, mac_at(101_000));
        machine.iter().for_each(|live| hub.send(1, (*live).clone()));
        if !machine.is_empty() {
            // A sum has 32 sources at most, and the hub has cut them.
            let sources = (0..32).map(|number| format!("{number:04}{}", "x".repeat(28)).into());
            let used = Used {
                watt_hours: -1.2345678901234567e299,
                covered_ms: MAX_WHOLE,
                scope: "processor_and_gpus",
                is_estimated: true,
                sources: sources.collect(),
            };
            hub.0.set_today(sum_at(102_000, [(1, used)]));
        }
        let answer = hub.0.devices(at(102_000));
        serde_json::to_string(&answer).unwrap().len()
    };
    let alone = size(&[]);
    let read = |json: Json| serde_json::from_value::<Snapshot>(json).ok();
    // The longest number that this metric can have. Some are whole.
    let longest = |list: &str, name: &str| {
        let (mut live, real) = (json!(pc_at(101_000)), json!(-1.2345678901234567e299));
        let metric = json!({"status": "measured", "value": real, "unit": "watts", "source": "",
            "observed_at_unix_ms": START});
        match list {
            "gpus" => live["gpus"][0]["metrics"] = json!({ name: metric }),
            _ => live["metrics"] = json!({ name: metric }),
        }
        read(live).map_or(json!(MAX_WHOLE), |_| real)
    };

    // A metric has a value or a reason. With values the sums also name their sources.
    let in_a_sum = |name: &str| {
        let watts = ["processor_power", "board_power"];
        watts.contains(&name) || name.ends_with("_total") || name.ends_with("cores")
    };
    let has_value: [&dyn Fn(&str) -> bool; 3] = [&|_| true, &|_| false, &in_a_sum];
    let mut most = 0;
    for letter in ["x", "\"", "\\", "\n", "\u{1}", "\u{7f}", "é", "\u{10ffff}"] {
        for has_value in has_value {
            // No two are the same, also after the hub has cut them.
            let mut number = 0;
            let mut text = || {
                number += 1;
                format!("{number:04}{}", letter.repeat(500))
            };
            let mut metrics = |list: &str, names: &[&str]| -> Json {
                let metric = |name: &&str| {
                    let mut metric = json!({"unit": "percent", "source": text()});
                    if has_value(name) {
                        metric["status"] = json!("estimated");
                        metric["value"] = longest(list, name);
                        metric["observed_at_unix_ms"] = json!(START);
                    } else {
                        metric["status"] = json!("unavailable");
                        metric["reason"] = json!(text());
                        metric["attempted_at_unix_ms"] = json!(START);
                    }
                    (name.to_string(), metric)
                };
                names.iter().map(metric).collect()
            };
            let mut live = json!(pc_at(101_000));
            live["metrics"] = metrics("metrics", Metrics::NAMES);
            let gpus = (0..64).map(|_| metrics("gpus", GpuMetrics::NAMES));
            let gpus: Vec<_> = gpus.collect();
            let mut fact = || json!({"value": text(), "source": text()});
            let gpu = |metrics| {
                let name = fact();
                json!({"key": name["source"], "name": name, "metrics": metrics})
            };
            live["gpus"] = gpus.into_iter().map(gpu).collect();
            for name in ["os_version", "model", "cpu_name", "form_factor"] {
                live["device"][name] = fact();
            }
            live["agent_version"] = json!(text());
            let mut rows = || -> Json {
                let row = |_| {
                    json!({"name": text(), "cpu_percent": 1.2345678901234567e-300,
                        "memory_bytes": MAX_WHOLE})
                };
                (0..5).map(row).collect()
            };
            let (by_cpu, by_memory) = (rows(), rows());
            let programs = json!({"status": "measured", "source": text(), "scope": text(),
                "window_start_unix_ms": 0, "observed_at_unix_ms": START / 2,
                "by_cpu": by_cpu, "by_memory": by_memory});

            // The names are 128 bytes long, and each one is new.
            let model = |number: usize| {
                let name = format!("{number:04}{}", letter.repeat(500));
                json!({"name": name, "memory_bytes": MAX_WHOLE, "context": MAX_WHOLE})
            };
            let server = |number: usize| {
                let word = |letter: &str| format!("{number:02}{}", letter.repeat(30));
                let (first, last) = (number * 2, number * 2 + 2);
                json!({"kind": word("k"), "port": 65_000 + number, "state": "no_answer", "is_added": true,
                    "version": letter.repeat(64), "on_disk": u32::MAX, "observed_at_unix_ms": START + 60_000,
                    "models": (first..last).map(model).collect::<Json>()})
            };
            let servers: Vec<_> = (0..16).map(server).collect();

            let mut first = read(live).unwrap();
            first.programs =
                change_list(&mac_with_programs(0), |list| *list = programs.clone()).programs;
            first.servers = with_servers(&mac_at(0), &measured(&servers)).servers;
            // The hub keeps for a while what the next sample does not have.
            let mut next = first.clone();
            (next.seq, next.boot_ms) = (102_000, BOOT + 102_000);
            next.gpus = next.gpus.split_off(32);
            next.gpus.truncate(10);
            for machine in [&[&first][..], &[&first, &next]] {
                most = most.max(size(machine) - alone);
            }
        }
    }
    println!("{most} bytes for one machine");
    assert!(most <= 80 * 1024, "{most}");
}

/// No honest machine loses something by these limits.
#[test]
fn a_pc_with_16_gpus_shows_everything() {
    let mut live = json!(pc_at(100_000));
    let name = "Example GPU with a name that is longer than that of any real GPU, 24 GB";
    // Everything that a machine of any kind can have.
    let metrics = |names: &[&str]| -> Json {
        let metric = |name: &&str| {
            (
                name.to_string(),
                json!({"status": "measured", "value": MAX_WHOLE, "unit": "percent",
                    "source": "windows_system_info", "observed_at_unix_ms": START}),
            )
        };
        names.iter().map(metric).collect()
    };
    live["metrics"] = metrics(Metrics::NAMES);
    live["gpus"] = (0..16)
        .map(|bus| {
            json!({"key": format!("0000:{bus:02x}:00.0#12"), "metrics": metrics(GpuMetrics::NAMES),
                "name": {"value": name, "source": "windows_d3dkmt"}})
        })
        .collect();
    let row = |number: u64| {
        json!({"name": format!("Example program {number} with a long name"),
            "cpu_percent": 12.34, "memory_bytes": MAX_WHOLE})
    };
    let rows = |numbers: std::ops::Range<u64>| numbers.map(row).collect::<Vec<_>>();
    live["programs"] = json!({"status": "measured", "source": "windows_process_list",
        "scope": "machine", "window_start_unix_ms": START, "observed_at_unix_ms": START + 5_000,
        "by_cpu": rows(0..5), "by_memory": rows(5..10)});
    let server = |number: u64| {
        let model = |number: u64| {
            json!({"name": format!("example-model-{number}-with-a-long-name:70b-instruct-q4_K_M"),
                "memory_bytes": MAX_WHOLE, "context": 131_072})
        };
        json!({"kind": "llama_cpp", "port": 11_434 + number, "state": "up", "is_added": true,
            "version": "0.41.0-rc1", "on_disk": 1_000, "observed_at_unix_ms": START + 90_000,
            "models": [model(2 * number), model(2 * number + 1)]})
    };
    let servers: Vec<_> = (0..5).map(server).collect();
    live["servers"] = measured(&servers);
    let mut hub = Hub::new(1);
    hub.send(1, Snapshot::read(live.to_string().as_bytes()).unwrap());
    let pc = hub.device(1, at(100_000));
    let programs = pc.programs.as_ref().unwrap();
    assert_eq!((programs.by_cpu.len(), programs.by_memory.len()), (5, 5));
    let shown = pc.servers.as_ref().unwrap();
    for (own, sent) in shown.list.iter().zip(&servers) {
        assert_eq!(
            json!([own.kind, own.version, own.models]),
            json!([sent["kind"], sent["version"], sent["models"]])
        );
    }
    assert_eq!(shown.list.len(), 5);
    let all = Metrics::NAMES.len() + 16 * GpuMetrics::NAMES.len();
    assert_eq!((names(&pc).len(), pc.gpus.len()), (all, 16));
    for gpu in &pc.gpus {
        assert_eq!(gpu.name.as_ref().unwrap().value, name);
        assert_eq!(gpu.key.len(), "0000:00:00.0#12".len());
    }
    // Half of the room is still free.
    let size = serde_json::to_string(&pc).unwrap().len();
    assert!(size < 40 * 1024, "{size}");
}

#[test]
fn a_machine_has_200_series_and_32_gpus_at_most() {
    let mut hub = Hub::new(1);
    // Other GPUs in every sample. The hub would keep each one for 5 seconds.
    for sample in 0..40 {
        let ms = 100_000 + sample * 100;
        let mut live = pc_at(ms);
        let mut template = live.gpus[0].clone();
        template.metrics.core_power = watts(1.0, ms);
        template.metrics.active_residency = template.metrics.busiest_engine_usage.clone();
        let gpu = |number| Gpu {
            key: format!("{sample} {number}"),
            ..template.clone()
        };
        // The rest of the places goes to those of the samples before.
        live.gpus = (0..if sample % 2 == 0 { 64 } else { 10 })
            .map(gpu)
            .collect();
        hub.send(1, live);
        let pc = hub.device(1, at(ms));
        assert_eq!(pc.gpus.len(), 32);
        let hardware = ["memory_total", "vram_total", "gpu_count"];
        let live = names(&pc)
            .into_iter()
            .filter(|name| !hardware.contains(name) && !name.ends_with("_cores"));
        assert_eq!(live.count(), 200);
        // What the machine itself has comes first.
        assert!(pc.metrics.contains_key("processor_power"));
    }
    // The same key twice. Nobody can say which one is right, so the first one counts.
    let mut twice = pc_at(110_000);
    twice.gpus[1].key = twice.gpus[0].key.clone();
    hub.send(1, twice);
    let pc = hub.device(1, at(110_000));
    assert_eq!(pc.gpus.len(), 1);
    assert_eq!(
        pc.gpus[0].metrics["busiest_engine_usage"].value,
        Some(Value::Real(98.7))
    );
}

#[test]
fn the_watts_of_a_machine_never_count_twice() {
    // The system, the chip, the processor and the cards, in watts.
    type Watts<'a> = (Option<f64>, Option<f64>, Option<f64>, &'a [Option<f64>]);
    let live = |ms: u64, (system, chip, processor, cards): Watts| {
        let mut live = pc_at(ms);
        let power = |value: Option<f64>| value.and_then(|value| watts(value, ms));
        live.metrics = Metrics {
            system_power: power(system),
            chip_power: power(chip),
            processor_power: power(processor),
            // A part of the others in every case.
            cpu_power: watts(1_000.0, ms),
            ane_power: watts(1_000.0, ms),
            ..Metrics::default()
        };
        let card = |(number, value): (usize, &Option<f64>)| Gpu {
            key: number.to_string(),
            name: None,
            metrics: GpuMetrics {
                core_power: watts(1_000.0, ms),
                board_power: power(*value),
                ..GpuMetrics::default()
            },
        };
        live.gpus = cards.iter().enumerate().map(card).collect();
        live
    };
    let shown = |watts: Watts| {
        let mut hub = Hub::new(1);
        hub.send(1, live(100_000, watts));
        hub.power(1, 100_000)
    };
    let is = |value: f64, scope: &str| Some((value, scope.to_string()));
    for (watts, expected) in [
        (
            (Some(12.4), Some(8.1), None, &[None][..]),
            is(12.4, "machine"),
        ),
        (
            (Some(12.4), Some(8.1), Some(9.0), &[Some(5.0)]),
            is(12.4, "machine"),
        ),
        ((None, Some(8.1), None, &[None]), is(8.1, "chip")),
        ((None, None, Some(64.2), &[]), is(64.2, "processor")),
        ((None, None, Some(64.2), &[None]), is(64.2, "processor")),
        (
            (None, None, Some(64.2), &[Some(222.0)]),
            is(286.2, "processor_and_gpus"),
        ),
        // Two cards, and one that nobody measures beside them.
        (
            (None, None, Some(64.2), &[Some(222.0), None, Some(0.107)]),
            is(286.31, "processor_and_gpus"),
        ),
        (
            (None, None, None, &[Some(222.0), Some(30.0)]),
            is(252.0, "gpus"),
        ),
        // A plain sum of these two is a little more.
        (
            (None, None, Some(0.1), &[Some(0.2)]),
            is(0.3, "processor_and_gpus"),
        ),
        // A card at 0 W is measured.
        ((None, None, None, &[Some(0.0)]), is(0.0, "gpus")),
        ((None, None, None, &[None]), None),
        ((None, None, None, &[]), None),
    ] {
        assert_eq!(shown(watts), expected, "{watts:?}");
    }

    // A part that fails later never makes the scope smaller.
    let full = (
        Some(12.4),
        Some(8.1),
        Some(64.2),
        &[Some(222.0), Some(30.0)][..],
    );
    for (first, later, expected) in [
        (full, (None, full.1, full.2, full.3), is(12.4, "machine")),
        (
            (None, full.1, None, &[]),
            (None, None, full.2, full.3),
            is(8.1, "chip"),
        ),
        (
            (None, None, full.2, full.3),
            (None, None, full.2, &[Some(222.0), None]),
            is(316.2, "processor_and_gpus"),
        ),
        (
            (None, None, full.2, full.3),
            (None, None, None, full.3),
            is(316.2, "processor_and_gpus"),
        ),
        (
            (None, None, full.2, &[]),
            (None, None, None, &[]),
            is(64.2, "processor"),
        ),
    ] {
        let mut hub = Hub::new(1);
        hub.send(1, live(100_000, first));
        for second in 101..=105 {
            let ms = second * 1_000;
            hub.send(1, live(ms, later));
            let expected = expected.clone().filter(|_| second < 105);
            assert_eq!(hub.power(1, ms), expected, "{first:?} {later:?} {second}");
        }
        // Another run begins with what it has.
        let mut other = live(106_000, (None, None, Some(1.0), &[]));
        other.run_id = "other".into();
        hub.send(1, other);
        assert_eq!(hub.power(1, 106_000), is(1.0, "processor"));
    }

    // A card that comes later makes the scope larger.
    let mut hub = Hub::new(1);
    hub.send(1, live(100_000, (None, None, Some(64.2), &[])));
    hub.send(1, live(101_000, (None, None, Some(64.2), &[Some(222.0)])));
    assert_eq!(hub.power(1, 101_000), is(286.2, "processor_and_gpus"));
}

#[test]
fn the_sums_are_those_of_the_machines_that_are_on() {
    let mut hub = Hub::new(3);
    let mut empty = json!(hub.0.devices(at(100_000)).totals);
    // The sum of the model servers says itself that nobody has a list.
    let servers = json!({"machines": 0, "sum": empty_sum()});
    assert_eq!(
        empty.as_object_mut().unwrap().remove("servers"),
        Some(servers)
    );
    let all =
        |totals: &Json| -> Vec<Json> { totals.as_object().unwrap().values().cloned().collect() };
    assert_eq!(all(&empty), vec![Json::Null; 7]);

    // One Mac with 18.5 W, 12 cores and 48 GB of memory.
    hub.send(2, mac_at(100_000));
    let totals = hub.0.devices(at(100_300)).totals;
    let total = |value, unit: &str, age_ms, source: &str| Total {
        value,
        unit: unit.to_string().into(),
        status: "measured".into(),
        age_ms,
        sources: vec![source.to_string().into()],
        machines: 1,
        since_ms: None,
    };
    let sysctl = "macos_sysctl";
    assert_eq!(
        totals.power,
        Some(total(Value::Real(18.5), "watts", Some(300), "macos_smc"))
    );
    assert_eq!(
        totals.cpu_cores,
        Some(total(Value::Whole(12), "count", None, sysctl))
    );
    assert_eq!(
        totals.apple_gpu_cores,
        Some(total(Value::Whole(20), "count", None, "macos_ioregistry"))
    );
    assert_eq!((&totals.other_gpus, &totals.vram), (&None, &None));
    assert_eq!(
        totals.memory,
        Some(total(Value::Whole(48 << 30), "bytes", None, sysctl))
    );

    // Two PCs more, each with 185.56 W, two GPUs and 8 GB of memory on one of them.
    hub.send(1, pc_at(100_200));
    hub.send(3, pc_at(100_100));
    let answer = hub.0.devices(at(100_300));
    let Totals3 {
        power,
        other_gpus,
        vram,
        memory,
        cpu_cores,
        apple_gpu_cores,
    } = Totals3::of(&answer);
    assert_eq!(power, (389.62, 3));
    assert_eq!(other_gpus, (4, 2));
    assert_eq!(vram, (16 << 30, 2));
    assert_eq!(apple_gpu_cores, (20, 1));
    let of_pc = |name: &str| match answer.devices[0].metrics[name].value {
        Some(Value::Whole(value)) => value,
        other => panic!("{other:?}"),
    };
    assert_eq!(memory, ((48 << 30) + 2 * of_pc("memory_total"), 3));
    assert_eq!(cpu_cores, (12 + 2 * of_pc("cpu_physical_cores"), 3));
    let total = answer.totals.power.unwrap();
    assert_eq!((&*total.status, total.age_ms), ("estimated", Some(300)));
    let sources = ["macos_smc", "windows_nvml", "windows_pdh"];
    assert_eq!(total.sources, sources);

    // The third one is off, and the first one has lost its watts.
    let mut without = pc_at(200_000);
    (without.run_id, without.metrics) = ("other".into(), Metrics::default());
    without.gpus.clear();
    hub.send(1, without);
    hub.send(2, mac_at(200_000));
    let answer = hub.0.devices(at(200_000));
    assert_eq!(answer.machines.online, 2);
    assert_eq!(answer.totals, hub_with_one_mac().totals);
}

/// So much energy since the start of the hub, which is a midnight here.
fn used(watt_hours: f64, covered_ms: u64, sources: &[&'static str]) -> Used {
    let is_mac = sources == ["macos_smc"];
    Used {
        watt_hours,
        covered_ms,
        scope: if is_mac {
            "machine"
        } else {
            "processor_and_gpus"
        },
        is_estimated: !is_mac,
        sources: sources.iter().map(|source| (*source).into()).collect(),
    }
}

fn price() -> Price {
    Price {
        cents_per_kwh: 20.0,
        from: "2026-01-01".into(),
    }
}

fn sum_at<const N: usize>(ms: u64, machines: [(i64, Used); N]) -> Option<Today> {
    Some(Today {
        at: at(ms),
        day: Day {
            from_ms: START,
            to_ms: START + 24 * HOUR,
        },
        price: Some(price()),
        machines: machines.into(),
    })
}

#[test]
fn the_energy_of_all_machines_is_there_also_while_they_are_off() {
    let mut hub = Hub::new(3);
    hub.send(1, mac_at(HOUR));
    // The second one was here only before midnight, and nobody measured its watts since then.
    let pc = used(1_200.004, 7_000_000, &["windows_nvml", "windows_pdh"]);
    let mac = used(30.006, 3_000_000, &["macos_smc"]);
    let machines = [(1, mac.clone()), (3, pc.clone())];
    hub.0.set_today(sum_at(HOUR, machines.clone()));
    let answer = json!(hub.0.devices(at(HOUR + 31_000)));
    let is = |state: &str, energy: Json, number: usize| {
        let device = &answer["devices"][number];
        assert_eq!(
            (&device["state"], &device["energy_today"]),
            (&json!(state), &energy)
        );
    };
    let mac_shown = json!({"value": 30.01, "unit": "watt_hours", "status": "measured",
        "age_ms": 31_000, "sources": ["macos_smc"], "since_ms": START, "covered_ms": 3_000_000,
        "scope": "machine"});
    is("stale", mac_shown, 0);
    is("offline", Json::Null, 1);
    let pc_shown = json!({"value": 1200.0, "unit": "watt_hours", "status": "estimated",
        "age_ms": 31_000, "sources": ["windows_nvml", "windows_pdh"], "since_ms": START,
        "covered_ms": 7_000_000, "scope": "processor_and_gpus"});
    is("offline", pc_shown, 2);
    // The sum of what the machines show.
    let total = json!({"value": 1230.01, "unit": "watt_hours", "status": "estimated",
        "age_ms": 31_000, "sources": ["macos_smc", "windows_nvml", "windows_pdh"],
        "machines": 2, "since_ms": START});
    assert_eq!(answer["totals"]["energy_today"], total);
    assert_eq!(answer["totals"]["power"], Json::Null);

    // A revoked machine is not in the answer and not in the sum. After another pairing it is the same one.
    hub.0.look(at(HOUR), vec![machine(1), machine(2)]);
    let totals = hub.0.devices(at(HOUR)).totals;
    let total = totals.energy_today.unwrap();
    assert_eq!((real(total.value), total.machines), (30.01, 1));
    assert_eq!(&*total.status, "measured");
    hub.0.look(at(HOUR), (1..=3).map(machine).collect());
    let total = hub.0.devices(at(HOUR)).totals.energy_today.unwrap();
    assert_eq!(total.machines, 2);

    // The next sum failed for one machine, and then for all.
    let [mac, _] = machines;
    hub.0.set_today(sum_at(HOUR + 60_000, [mac]));
    let devices = hub.0.devices(at(HOUR + 60_000));
    assert_eq!(devices.devices[2].energy_today, None);
    assert_eq!(devices.totals.energy_today.unwrap().machines, 1);
    hub.0.set_today(None);
    let devices = hub.0.devices(at(HOUR + 60_000));
    assert_eq!(devices.totals.energy_today, None);
    assert_eq!(devices.devices[0].energy_today, None);
    assert_eq!(devices.price, None);
}

#[test]
fn the_energy_of_yesterday_is_never_the_one_of_today() {
    let mut hub = Hub::new(1);
    let is_there = |hub: &Hub, now: Now| {
        let answer = hub.0.devices(now);
        let is_there = answer.totals.energy_today.is_some();
        assert_eq!(answer.devices[0].energy_today.is_some(), is_there);
        is_there
    };
    assert!(hub.0.needs_sum(at(0)));
    // Without this field a reader would think that the hub is older.
    let first = json!(hub.0.devices(at(0)));
    assert_eq!(first.get("price"), Some(&Json::Null));
    let midnight = 24 * HOUR;
    hub.0
        .set_today(sum_at(midnight - 5, [(1, used(1.0, 1, &["macos_smc"]))]));
    assert!(is_there(&hub, at(midnight - 1)) && !hub.0.needs_sum(at(midnight - 1)));
    // Nothing until the next sum, however long that needs.
    for later in [0, 1, 1_000, 24 * HOUR] {
        let now = at(midnight + later);
        assert!(!is_there(&hub, now) && hub.0.needs_sum(now), "{later}");
        // Otherwise a page would say every night for a moment that there is no price.
        assert_eq!(hub.0.devices(now).price, Some(price()), "{later}");
    }
    // Somebody sets the clock of the hub back to the day before.
    let mut now = at(0);
    assert!(is_there(&hub, now));
    now.unix_ms -= 1;
    assert!(!is_there(&hub, now) && hub.0.needs_sum(now));

    // A sum is due every minute, by the clock that nobody can set.
    hub.0.set_today(sum_at(HOUR, []));
    for (ms, set, is_due) in [
        (59_999, 0, false),
        (60_000, 0, true),
        (59_999, HOUR, false),
        (60_000, HOUR, true),
    ] {
        let mut now = at(HOUR + ms);
        now.unix_ms += set;
        assert_eq!(hub.0.needs_sum(now), is_due, "{ms} {set}");
    }
}

/// A program from before the energy, with the fields that it knew.
#[test]
fn an_older_reader_and_an_older_hub_still_work() {
    let mut old: Json = serde_json::from_str(FROZEN).unwrap();
    let new = old.clone();
    old["totals"]
        .as_object_mut()
        .unwrap()
        .remove("energy_today");
    for device in old["devices"].as_array_mut().unwrap() {
        device
            .as_object_mut()
            .unwrap()
            .remove("energy_today")
            .unwrap();
    }
    // The new fields are the only difference, and a reader ignores what it does not know.
    assert_ne!(old, new);
    let read: Devices = serde_json::from_value(old).unwrap();
    assert_eq!(read.totals.energy_today, None);
    assert!(read.devices.iter().all(|one| one.energy_today.is_none()));
    assert_eq!(
        read.totals.power,
        serde_json::from_value(new["totals"]["power"].clone()).unwrap()
    );
}

fn hub_with_one_mac() -> Devices {
    let mut hub = Hub::new(1);
    hub.send(1, mac_at(200_000));
    hub.0.devices(at(200_000))
}

/// The values of the sums, each with the number of machines.
struct Totals3 {
    power: (f64, u64),
    cpu_cores: (u64, u64),
    apple_gpu_cores: (u64, u64),
    other_gpus: (u64, u64),
    vram: (u64, u64),
    memory: (u64, u64),
}

impl Totals3 {
    fn of(answer: &Devices) -> Self {
        let whole = |total: &Option<Total>| {
            let total = total.as_ref().unwrap();
            match total.value {
                Value::Whole(value) => (value, total.machines),
                Value::Real(value) => panic!("{value} is not whole"),
            }
        };
        let totals = &answer.totals;
        let power = totals.power.as_ref().unwrap();
        Self {
            power: (real(power.value), power.machines),
            cpu_cores: whole(&totals.cpu_cores),
            apple_gpu_cores: whole(&totals.apple_gpu_cores),
            other_gpus: whole(&totals.other_gpus),
            vram: whole(&totals.vram),
            memory: whole(&totals.memory),
        }
    }
}

#[test]
fn the_main_gpu_is_the_one_with_the_most_memory() {
    let gpu = |key: &str, gigabytes: Option<u64>, usage: f64, ms: u64| {
        let of = Source::WINDOWS_D3DKMT;
        let total = gigabytes.map(|size| Metric::measured(size << 30, Unit::Bytes, of, START + ms));
        let usage = Metric::measured(usage, Unit::Percent, Source::WINDOWS_PDH, START + ms);
        Gpu {
            key: key.into(),
            name: None,
            metrics: GpuMetrics {
                vram_total: total,
                busiest_engine_usage: Some(usage),
                ..GpuMetrics::default()
            },
        }
    };
    let main = |gpus: &[(&str, Option<u64>)]| {
        let mut hub = Hub::new(1);
        let mut mains = Vec::new();
        for second in 100..106 {
            let ms = second * 1_000;
            let mut live = pc_at(ms);
            // They take turns, and so does their place in the list.
            let busy = second as usize % gpus.len().max(1);
            let list = gpus.iter().enumerate().map(|(number, (key, size))| {
                gpu(key, *size, if number == busy { 99.0 } else { 0.0 }, ms)
            });
            live.gpus = list.collect();
            live.gpus.rotate_left(busy);
            hub.send(1, live);
            mains.push(hub.device(1, at(ms)).main_gpu);
        }
        mains.dedup();
        assert_eq!(mains.len(), 1, "{mains:?}");
        mains.remove(0)
    };
    let is = |key: &str| Some(key.to_string());
    assert_eq!(main(&[("b", Some(8)), ("a", Some(4))]), is("b"));
    assert_eq!(main(&[("b", Some(8)), ("a", Some(8))]), is("a"));
    assert_eq!(
        main(&[("a", None), ("b", Some(0)), ("c", Some(1))]),
        is("c")
    );
    assert_eq!(main(&[("a", Some(0))]), is("a"));
    assert_eq!(main(&[("apple", None)]), is("apple"));
    assert_eq!(main(&[]), None);
}

#[test]
fn a_value_that_needs_a_look_is_high() {
    let check = |good: fn(&mut Snapshot), high: fn(&mut Snapshot), path: &str| {
        for (change, expected) in [(good, false), (high, true)] {
            let mut live = if path.starts_with("mac") {
                mac_at(100_000)
            } else {
                pc_at(100_000)
            };
            change(&mut live);
            let mut hub = Hub::new(1);
            hub.send(1, live);
            let device = hub.device(1, at(100_000));
            let name = path.split('.').nth(1).unwrap();
            let mut all = vec![&device.metrics];
            all.extend(device.gpus.iter().map(|gpu| &gpu.metrics));
            let found: Vec<&Shown> = all.iter().filter_map(|one| one.get(name)).collect();
            assert_eq!(found.iter().any(|one| one.high), expected, "{path}");
            // It is only in the text when it is true.
            assert_eq!(json!(found).to_string().contains("high"), expected);
        }
    };
    fn percent(value: f64) -> Option<Metric<f64>> {
        Some(Metric::measured(
            value,
            Unit::Percent,
            Source::MACH_CPU,
            START,
        ))
    }
    fn level(value: u64) -> Option<Metric<u64>> {
        Some(Metric::measured(
            value,
            Unit::Level,
            Source::MACOS_SYSCTL,
            START,
        ))
    }
    fn bytes(value: u64) -> Option<Metric<u64>> {
        Some(Metric::estimated(
            value,
            Unit::Bytes,
            Source::MACH_VM,
            START,
        ))
    }
    fn heat(value: f64) -> Option<Metric<f64>> {
        let source = Source::WINDOWS_D3DKMT;
        Some(Metric::measured(value, Unit::Celsius, source, START))
    }
    // The page shows two decimals, so 89.996 is 90.
    check(
        |i| i.metrics.cpu_usage = percent(89.994),
        |i| i.metrics.cpu_usage = percent(89.996),
        "mac.cpu_usage",
    );
    check(
        |i| (i.metrics.memory_total, i.metrics.memory_used) = (bytes(1_000), bytes(899)),
        |i| (i.metrics.memory_total, i.metrics.memory_used) = (bytes(1_000), bytes(900)),
        "mac.memory_used",
    );
    check(
        |i| i.metrics.thermal_state = level(1),
        |i| i.metrics.thermal_state = level(2),
        "mac.thermal_state",
    );
    check(
        |i| i.metrics.memory_pressure = level(1),
        |i| i.metrics.memory_pressure = level(2),
        "mac.memory_pressure",
    );
    check(
        |i| i.gpus[0].metrics.temperature = heat(84.99),
        |i| i.gpus[0].metrics.temperature = heat(85.0),
        "pc.temperature",
    );
    // A Mac chip may get this hot, and a GPU may be busy.
    check(
        |i| i.metrics.die_temperature = heat(99.0),
        |i| i.metrics.cpu_usage = percent(90.0),
        "mac.cpu_usage",
    );
    let mut live = pc_at(100_000);
    live.gpus[0].metrics.busiest_engine_usage = percent(100.0);
    live.metrics.memory_total = None;
    let mut hub = Hub::new(1);
    hub.send(1, live);
    assert!(
        !json!(hub.device(1, at(100_000)))
            .to_string()
            .contains("high")
    );
}

#[test]
fn an_agent_with_another_version_needs_an_update() {
    let mut hub = Hub::new(1);
    hub.send(1, pc_at(100_000));
    hub.0.other_version(1);
    // Nobody knows this one. It could have lost its token a moment ago.
    hub.0.other_version(7);
    hub.0.take(7, at(100_000), &request(pc_at(100_000)));
    let pc = hub.device(1, at(101_000));
    // It says nothing about the readings that are here, and they get old like all others.
    assert_eq!(
        (pc.problems, &*pc.state),
        (vec!["unsupported_version".into()], "online")
    );
    assert_eq!(hub.state(1, 160_000), "offline");
    hub.send(1, pc_at(170_000));
    assert_eq!(hub.device(1, at(170_000)).problems, [""; 0]);
}

#[test]
fn only_paired_machines_are_in_the_list() {
    let mut hub = Hub::new(2);
    hub.send(1, pc_at(100_000));
    hub.send(2, mac_at(100_000));
    let mut renamed = machine(2);
    renamed.name = "Renamed".into();
    // The values of a machine stay when it pairs again, and the others leave.
    hub.0.look(at(100_000), vec![renamed.clone(), machine(3)]);
    let answer = hub.0.devices(at(100_000));
    let names: Vec<_> = answer.devices.iter().map(|one| &*one.name).collect();
    assert_eq!(names, ["Renamed", "Machine 3"]);
    assert_eq!(answer.devices[0].state, "online");
    assert_eq!(answer.totals.power.unwrap().machines, 1);
    // A machine that comes back begins with what the database knows.
    hub.0.look(at(100_000), vec![machine(1), renamed]);
    assert_eq!(hub.device(1, at(100_000)).last_seen_ms, None);
}

/// The answer for a Mac that is hot and short of memory and has two loaded models, a PC with a card and a warm
/// processor that sends no list of programs and has no model loaded, a laptop that went off, and a machine in a
/// pause. Everybody who reads the hub can test with this file.
#[test]
fn the_frozen_answer_is_exactly_what_the_hub_says() {
    let mut hub = Hub(Fleet::new(at(0)));
    let known = [
        (1, "Example Mac"),
        (2, "Example PC"),
        (3, "Example Laptop"),
        (4, "Example Desktop"),
    ];
    let known = known.map(|(node, name)| Known {
        name: name.into(),
        ..machine(node)
    });
    hub.0.look(at(0), known.into());
    hub.send(3, mac_with_programs(6_800_000));
    // It was hot already when the hub started, and its memory became tight later. Nobody answers on the port that
    // somebody has added.
    for (ms, pressure) in [(9_950_000, 1), (9_960_000, 2), (9_999_400, 1)] {
        let names = ["example-chat:8b", "example-small:3b"];
        let mut ollama = server(11434, "up", Some(ms - 3_800), &names);
        ollama["version"] = json!("0.40.26");
        ollama["models"][0]["memory_bytes"] = json!(6_549_825_126_u64);
        for model in ollama["models"].as_array_mut().unwrap() {
            model["context"] = json!(32_768);
        }
        let servers = measured(&[ollama, unknown(8080, "no_answer")]);
        let mut live = with_servers(&mac_with_programs(ms), &servers);
        let level = |value, source| Metric::measured(value, Unit::Level, source, START + ms);
        live.metrics.thermal_state = Some(level(2, Source::MACOS_PROCESS_INFO));
        live.metrics.memory_pressure = Some(level(pressure, Source::MACOS_SYSCTL));
        hub.send_late(1, live, ms + 10, ms + 10);
    }
    hub.send(2, pc_at(9_998_200));
    let empty = measured(&[server(11434, "up", Some(9_996_600), &[])]);
    let mut newest = with_servers(&pc_without_programs(9_999_200), &empty);
    // The card gives no watts this time.
    newest.gpus[0].metrics.board_power = unavailable(Unit::Watts, Source::WINDOWS_NVML, 9_999_200);
    let usage = Metric::measured(
        93.456,
        Unit::Percent,
        Source::WINDOWS_PDH,
        START + 9_999_188,
    );
    newest.metrics.cpu_usage = Some(usage);
    // Its clock is two minutes slow.
    let mut request = request(newest);
    request.sent_at_unix_ms -= 120_000;
    hub.0.take(2, at(9_999_200), &request);
    let pc = used(462.345, 8_990_000, &["windows_nvml", "windows_pdh"]);
    let laptop = used(7.7, 1_500_000, &["macos_smc"]);
    let mac = used(51.25, 9_969_000, &["macos_smc"]);
    // It was paused ten minutes ago.
    let mut paused = json!(mac_with_programs(9_400_000));
    paused["device"]["form_factor"]["value"] = json!("desktop");
    let paused = Snapshot::read(paused.to_string().as_bytes()).unwrap();
    hub.send_paused(4, &paused, 9_999_500, 9_999_500);
    let desktop = used(20.5, 9_390_000, &["macos_smc"]);
    let machines = [(1, mac), (2, pc), (3, laptop), (4, desktop)];
    hub.0.set_today(sum_at(9_969_000, machines));
    assert_frozen(hub.0.devices(at(10_000_000)), FROZEN);
}

/// The answer for a PC without a graphics card and without watts whose model servers do not say what they do now, a
/// machine that has just been paired and sent nothing yet, a laptop whose agent needs an update, and a desktop that
/// is silent for 22 seconds, as its model server was before. No price counts today.
#[test]
fn the_frozen_answer_with_the_hard_cases_is_exactly_what_the_hub_says() {
    let mut hub = Hub(Fleet::new(at(0)));
    let known = [(1, "Desk"), (2, "Studio"), (3, "Laptop"), (4, "Rack")];
    let known = known.map(|(node, name)| Known {
        name: name.into(),
        ..machine(node)
    });
    let [desk, studio, laptop, rack] = known;
    hub.0
        .look(at(0), vec![desk.clone(), laptop.clone(), rack.clone()]);
    hub.send(3, mac_with_programs(25_000));
    hub.0.other_version(3);
    hub.run(0, 77_000);
    let names = ["example-chat:8b"];
    let silent = measured(&[server(11434, "no_answer", Some(70_000), &names)]);
    hub.send(4, with_servers(&pc_at(78_000), &silent));
    hub.run(78_000, 94_000);
    hub.0.look(at(94_000), vec![desk, studio, laptop, rack]);
    hub.run(95_000, 100_000);
    // Nobody knows any more what the second one has.
    let both = measured(&[
        server(11434, "loading", Some(90_000), &names),
        added(8080, "bad_answer", Some(30_000)),
    ]);
    let mut plain = with_servers(&pc_at(99_400), &both);
    plain.gpus.clear();
    let time = START + 99_400;
    let none = Metric::measured(0, Unit::Count, Source::WINDOWS_D3DKMT, time);
    plain.metrics.gpu_count = Some(none);
    let (pdh, reason) = (Source::WINDOWS_PDH, Reason::NOT_PRESENT);
    plain.metrics.processor_power = Some(Metric::unavailable(Unit::Watts, pdh, time, reason));
    hub.send(1, plain);
    let today = sum_at(69_000, [(3, used(0.12, 24_000, &["macos_smc"]))]);
    hub.0.set_today(today.map(|today| Today {
        price: None,
        ..today
    }));
    assert_frozen(hub.0.devices(at(100_000)), FROZEN_HARD);
}

fn assert_frozen(mut answer: Devices, file: &str) {
    // Another version of the hub does not change the file.
    assert_eq!(answer.hub_version, env!("CARGO_PKG_VERSION"));
    answer.hub_version = "0.1.0".into();
    let text = serde_json::to_string_pretty(&answer).unwrap();
    // Compare by line, because Git can check the file out with other line ends.
    let lines = |text: &str| text.lines().map(String::from).collect::<Vec<_>>();
    assert_eq!(lines(&text), lines(file), "{text}");
    let read: Devices = serde_json::from_str(file).unwrap();
    assert_eq!(read, answer);
}
