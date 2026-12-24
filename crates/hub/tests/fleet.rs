//! What the hub knows right now. All clocks and all machines here are invented.

use rusqlite::{Connection, params};
use serde_json::{Value as Json, json};
use t3th3r_hub::fleet::{Fleet, Known, Now, known, write_facts};
use t3th3r_hub::history::energy::{Day, Today, Used};
use t3th3r_hub::ingest::store;
use t3th3r_proto::api::{Device, Devices, Metric as Shown, Total, Value};
use t3th3r_proto::v2::{
    Gpu, GpuMetrics, Ingest, MAX_WHOLE, Metric, Metrics, Reason, Snapshot, Source, Unit,
};

const MACOS: &str = include_str!("../../proto/tests/fixtures/snapshot-v2-macos.json");
const WINDOWS: &str = include_str!("../../proto/tests/fixtures/snapshot-v2-windows.json");
const EXAMPLE: &str = include_str!("../../proto/tests/fixtures/ingest-v2.json");
const FROZEN: &str = include_str!("fixtures/devices.json");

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

fn request(live: Snapshot) -> Ingest {
    Ingest {
        sent_at_unix_ms: live.taken_at_unix_ms,
        sent_boot_ms: live.boot_ms,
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
        // Somebody sets the clock of the hub. No time is later than this clock.
        let set_back = Now {
            unix_ms: now.unix_ms - HOUR,
            ..now
        };
        assert_eq!(check(set_back, "online", 0), set_back.unix_ms);
        let set_forward = Now {
            unix_ms: now.unix_ms + HOUR,
            ..now
        };
        assert_eq!(check(set_forward, "online", 0), START + 100_000);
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
    let awake = 100_700 + HOUR;
    assert_eq!(hub.state(1, awake), "offline");
    assert_eq!(names(&hub.device(1, at(awake))), PC_HARDWARE);
    // The next look sees that much time is gone.
    hub.0.look(at(awake), vec![machine(1)]);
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
fn one_machine_adds_64_kb_to_the_answer_at_most() {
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

            let first = read(live).unwrap();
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
    assert!(most <= 64 * 1024, "{most}");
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
    let mut hub = Hub::new(1);
    hub.send(1, serde_json::from_value(live).unwrap());
    let pc = hub.device(1, at(100_000));
    let all = Metrics::NAMES.len() + 16 * GpuMetrics::NAMES.len();
    assert_eq!((names(&pc).len(), pc.gpus.len()), (all, 16));
    for gpu in &pc.gpus {
        assert_eq!(gpu.name.as_ref().unwrap().value, name);
        assert_eq!(gpu.key.len(), "0000:00:00.0#12".len());
    }
    // Half of the room is still free, for example for a list of programs.
    let size = serde_json::to_string(&pc).unwrap().len();
    assert!(size < 32 * 1024, "{size}");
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
    let empty = hub.0.devices(at(100_000)).totals;
    let all =
        |totals: &Json| -> Vec<Json> { totals.as_object().unwrap().values().cloned().collect() };
    assert_eq!(all(&json!(empty)), vec![Json::Null; 7]);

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

fn sum_at<const N: usize>(ms: u64, machines: [(i64, Used); N]) -> Option<Today> {
    Some(Today {
        at: at(ms),
        day: Day {
            from_ms: START,
            to_ms: START + 24 * HOUR,
        },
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
    let midnight = 24 * HOUR;
    hub.0
        .set_today(sum_at(midnight - 5, [(1, used(1.0, 1, &["macos_smc"]))]));
    assert!(is_there(&hub, at(midnight - 1)) && !hub.0.needs_sum(at(midnight - 1)));
    // Nothing until the next sum, however long that needs.
    for later in [0, 1, 1_000, 24 * HOUR] {
        let now = at(midnight + later);
        assert!(!is_there(&hub, now) && hub.0.needs_sum(now), "{later}");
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
        |i| i.metrics.memory_pressure = level(0),
        |i| i.metrics.memory_pressure = level(1),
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

/// The answer for a Mac that is on, a PC with a card and a warm processor, and a laptop that went
/// off. Everybody who reads the hub can test with this file.
#[test]
fn the_frozen_answer_is_exactly_what_the_hub_says() {
    let mut hub = Hub(Fleet::new(at(0)));
    let known = [(1, "Example Mac"), (2, "Example PC"), (3, "Example Laptop")];
    let known = known.map(|(node, name)| Known {
        name: name.into(),
        ..machine(node)
    });
    hub.0.look(at(0), known.into());
    hub.send(3, mac_at(6_800_000));
    hub.send_late(1, mac_at(9_999_400), 9_999_410, 9_999_410);
    hub.send(2, pc_at(9_998_200));
    let mut newest = pc_at(9_999_200);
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
    let machines = [(1, mac), (2, pc), (3, laptop)];
    hub.0.set_today(sum_at(9_969_000, machines));
    let mut answer = hub.0.devices(at(10_000_000));
    // Another version of the hub does not change the file.
    assert_eq!(answer.hub_version, env!("CARGO_PKG_VERSION"));
    answer.hub_version = "0.1.0".into();
    let text = serde_json::to_string_pretty(&answer).unwrap();
    // Compare by line, because Git can check the file out with other line ends.
    let lines = |text: &str| text.lines().map(String::from).collect::<Vec<_>>();
    assert_eq!(lines(&text), lines(FROZEN), "{text}");
    let read: Devices = serde_json::from_str(FROZEN).unwrap();
    assert_eq!(read, answer);
}
