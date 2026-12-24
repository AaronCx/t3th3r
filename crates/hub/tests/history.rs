//! What a chart shows of the past. All clocks and all machines here are invented.

#[path = "history/energy.rs"]
mod energy;

use rusqlite::{Connection, params};
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::path::PathBuf;
use t3th3r_hub::database::{delete_old, open_and_migrate};
use t3th3r_hub::fleet::{Fleet, Known, Now};
use t3th3r_hub::history::{Question, read};
use t3th3r_hub::ingest::{Lost, store};
use t3th3r_proto::api::{History, Point, Value};
use t3th3r_proto::v2::Ingest;

const EXAMPLE: &str = include_str!("../../proto/tests/fixtures/ingest-v2.json");
const FROZEN: &str = include_str!("fixtures/history.json");

/// The beginning of a slot in every table. All times in the tests count from here.
const START: i64 = 1_800_000_000_000;
/// The boot clock of the hub computer at that time.
const HUB_BOOT: i64 = 900_000_000;
/// The boot clock of the machine at that time, and its awake clock.
const BOOT: i64 = 50_000_000;
const AWAKE: i64 = 40_000_000;
const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const CARD: &str = "0000:01:00.0";

/// A question for each length of a step, from the memory and from each table.
const RANGES: [(&str, i64); 9] = [
    ("5m", 1_000),
    ("1h", 10_000),
    ("5h", 20_000),
    ("8h", 30_000),
    ("16h", 60_000),
    ("24h", 120_000),
    ("48h", 300_000),
    ("6d", 600_000),
    ("7d", 900_000),
];

/// One value of a sample. `None` is a read that failed.
#[derive(Clone, Copy)]
struct Reading {
    metric: &'static str,
    gpu: &'static str,
    source: &'static str,
    unit: &'static str,
    status: &'static str,
    value: Option<f64>,
    /// How much older than its sample it is.
    age: i64,
}

fn reading(metric: &'static str, source: &'static str, unit: &'static str, value: f64) -> Reading {
    Reading {
        metric,
        gpu: "",
        source,
        unit,
        status: "measured",
        value: Some(value),
        age: 0,
    }
}

fn cpu(value: f64) -> Reading {
    reading("cpu_usage", "windows_pdh", "percent", value)
}

fn processor(value: f64) -> Reading {
    Reading {
        status: "estimated",
        ..reading("processor_power", "windows_pdh", "watts", value)
    }
}

fn board(value: f64) -> Reading {
    Reading {
        gpu: CARD,
        ..reading("board_power", "windows_nvml", "watts", value)
    }
}

fn failed(one: Reading) -> Reading {
    Reading { value: None, ..one }
}

struct Sample {
    run: u32,
    seq: i64,
    /// By the clock of the hub.
    ms: i64,
    boot: i64,
    awake: i64,
    paused: i64,
    readings: Vec<Reading>,
}

/// The agent of one machine. It takes its samples when a test says it.
struct Agent {
    run: u32,
    seq: i64,
    boot: i64,
    awake: i64,
    paused: i64,
    /// How much its slots begin before those of the hub.
    shift: i64,
    samples: Vec<Sample>,
}

impl Agent {
    fn new() -> Self {
        Self {
            run: 9,
            seq: 0,
            boot: BOOT,
            awake: AWAKE,
            paused: 0,
            shift: 0,
            samples: Vec::new(),
        }
    }

    fn sample(&mut self, ms: i64, readings: &[Reading]) {
        self.seq += 1;
        self.samples.push(Sample {
            run: self.run,
            seq: self.seq,
            ms,
            boot: self.boot + ms,
            awake: self.awake + ms,
            paused: std::mem::take(&mut self.paused),
            readings: readings.into(),
        });
    }

    /// One sample a second, from `from` on and before `to`.
    fn run(&mut self, from: i64, to: i64, readings: impl Fn(i64) -> Vec<Reading>) {
        for ms in (from..to).step_by(1_000) {
            self.sample(ms, &readings(ms));
        }
    }

    fn sleep(&mut self, ms: i64) {
        self.awake -= ms;
    }

    /// The agent starts again. The names of its runs say nothing about their order.
    fn start(&mut self) {
        (self.run, self.seq) = (self.run - 1, 0);
    }

    /// The machine itself starts again.
    fn reboot(&mut self, ms: i64) {
        self.start();
        (self.boot, self.awake) = (-ms, -ms);
    }

    /// The samples of each slot, as the agent sends them.
    fn buckets(&self) -> Vec<(u32, Json)> {
        let slot = |one: &Sample| (one.run, (one.ms + self.shift).div_euclid(10_000));
        let same = |a: &Sample, b: &Sample| slot(a) == slot(b) && b.paused == 0;
        let mut before: Option<&Sample> = None;
        let mut buckets = Vec::new();
        for samples in self.samples.chunk_by(same) {
            let (first, last) = (&samples[0], &samples[samples.len() - 1]);
            let (mut step, mut wake_step) = (0, 0);
            for sample in samples {
                if let Some(before) = before.filter(|before| before.run == sample.run) {
                    let awake = sample.awake - before.awake - sample.paused;
                    let slept = sample.boot - before.boot - (sample.awake - before.awake);
                    let longest = if slept > 1_000 {
                        &mut wake_step
                    } else {
                        &mut step
                    };
                    *longest = awake.max(*longest);
                }
                before = Some(sample);
            }
            let mut series: BTreeMap<_, Vec<f64>> = BTreeMap::new();
            for one in samples.iter().flat_map(|sample| &sample.readings) {
                if let Some(value) = one.value {
                    let key = (one.metric, one.gpu, one.source, one.unit, one.status);
                    series.entry(key).or_default().push(value);
                }
            }
            let series = series.into_iter().map(|(key, values)| {
                let (metric, gpu, source, unit, status) = key;
                let mut one = json!({
                    "metric": metric, "source": source, "unit": unit, "status": status,
                    "n": values.len(), "sum": values.iter().sum::<f64>(),
                    "min": values.iter().copied().fold(f64::INFINITY, f64::min),
                    "max": values.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                });
                if !gpu.is_empty() {
                    one["gpu"] = json!(gpu);
                }
                one
            });
            let bucket = json!({
                "first_seq": first.seq, "last_seq": last.seq, "n": samples.len(),
                "first_boot_ms": first.boot, "last_boot_ms": last.boot,
                "first_awake_ms": first.awake, "last_awake_ms": last.awake,
                "max_step_ms": step, "max_wake_step_ms": wake_step, "paused_ms": first.paused,
                "series": series.collect::<Vec<_>>(),
            });
            buckets.push((first.run, bucket));
        }
        buckets
    }
}

/// A request with these buckets and a snapshot without a value.
fn request(run: u32, boot: i64, buckets: &[Json]) -> Json {
    let mut request: Json = serde_json::from_str(EXAMPLE).unwrap();
    (request["sent_boot_ms"], request["live"]["boot_ms"]) = (json!(boot), json!(boot));
    request["live"]["run_id"] = json!(format!("{run:032x}"));
    request["buckets"] = json!(buckets);
    request
}

fn checked(request: &Json) -> Ingest {
    let (ingest, broken) = Ingest::read(request.to_string().as_bytes()).unwrap();
    assert_eq!(broken, 0);
    ingest
}

/// The hub with one machine. Its folder goes away at the end.
struct Hub {
    folder: PathBuf,
    db: Connection,
    fleet: Fleet,
}

/// Both clocks of the hub.
fn at(ms: i64) -> Now {
    Now {
        unix_ms: (START + ms) as u64,
        boot_ms: (HUB_BOOT + ms) as u64,
    }
}

fn machine() -> Known {
    Known {
        node: 1,
        id: format!("{:032x}", 1),
        name: "Example PC".into(),
        facts: None,
        last_seen_ms: None,
        may_sleep: false,
    }
}

impl Hub {
    fn new(test: &str) -> Self {
        let name = format!("t3th3r history & {test} {}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(&folder).unwrap();
        File::create(folder.join("hub.db")).unwrap();
        let db = open_and_migrate(&folder.join("hub.db")).unwrap();
        // Only for the speed of the tests.
        db.pragma_update(None, "synchronous", "OFF").unwrap();
        let add = "INSERT INTO nodes(id, node_id, name) VALUES (1, ?1, 'Example PC')";
        db.execute(add, [machine().id]).unwrap();
        let mut hub = Self {
            folder,
            db,
            fleet: Fleet::new(at(0)),
        };
        hub.start();
        hub
    }

    /// The hub starts again, so nothing is left in its memory.
    fn start(&mut self) {
        self.fleet = Fleet::new(at(0));
        self.fleet.look(at(0), vec![machine()]);
    }

    /// Stores all buckets of the agent. The ones that are there already change nothing.
    fn store(&mut self, agent: &Agent) {
        for (run, bucket) in agent.buckets() {
            self.store_one(agent, run, bucket, 0);
        }
    }

    /// Its request needs so long.
    fn store_one(&mut self, agent: &Agent, run: u32, bucket: Json, way: i64) {
        let boot = bucket["last_boot_ms"].as_i64().unwrap();
        let mut samples = agent.samples.iter();
        let last = samples.find(|one| one.run == run && one.boot == boot);
        let arrived = START + last.unwrap().ms + way;
        let ingest = checked(&request(run, boot, &[bucket]));
        let lost = store(&mut self.db, 1, arrived as u64, &ingest).unwrap();
        assert_eq!(lost, Lost::default());
    }

    /// The snapshot of this sample arrives.
    fn see(&mut self, sample: &Sample) {
        self.see_late(sample, 0, 0);
    }

    /// The machine sends the sample later, and its request needs so long.
    fn see_late(&mut self, sample: &Sample, waited: i64, way: i64) {
        let at_ms = START + sample.ms;
        let mut request = request(sample.run, sample.boot + waited, &[]);
        request["sent_at_unix_ms"] = json!(at_ms + waited);
        let live = &mut request["live"];
        (live["seq"], live["boot_ms"]) = (json!(sample.seq), json!(sample.boot));
        (live["taken_at_unix_ms"], live["awake_ms"]) = (json!(at_ms), json!(sample.awake));
        let mut gpu = json!({"key": CARD, "name": null, "metrics": {}});
        for one in &sample.readings {
            let mut metric = json!({"unit": one.unit, "source": one.source});
            if let Some(value) = one.value {
                metric["status"] = json!(one.status);
                metric["observed_at_unix_ms"] = json!(at_ms - one.age);
                metric["value"] = match one.unit {
                    "percent" | "watts" | "celsius" => json!(value),
                    _ => json!(value as u64),
                };
            } else {
                metric["status"] = json!("unavailable");
                metric["attempted_at_unix_ms"] = json!(at_ms);
                metric["reason"] = json!("read_failed");
            }
            match one.gpu {
                "" => live["metrics"][one.metric] = metric,
                _ => gpu["metrics"][one.metric] = metric,
            }
        }
        live["gpus"] = json!([gpu]);
        self.fleet
            .take(1, at(sample.ms + waited + way), &checked(&request));
    }

    fn answer(&mut self, ms: i64, question: &str) -> Option<History> {
        self.answer_at(at(ms), question)
    }

    fn answer_at(&mut self, now: Now, question: &str) -> Option<History> {
        let question = format!("device={}&{question}", machine().id);
        let question = Question::read(&question).expect(&question);
        let latest = self.fleet.latest(now, &question).unwrap();
        read(&mut self.db, now, &question, latest).unwrap()
    }

    fn ask(&mut self, ms: i64, question: &str) -> History {
        let answer = self.answer(ms, question).unwrap();
        check(&answer);
        answer
    }

    fn run(&self, query: &str) {
        self.db.execute_batch(query).unwrap();
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        // Windows cannot delete a file that is still open.
        self.db = Connection::open_in_memory().unwrap();
        let _ = fs::remove_dir_all(&self.folder);
    }
}

fn real(value: Value) -> f64 {
    match value {
        Value::Whole(value) => value as f64,
        Value::Real(value) => value,
    }
}

/// The time of a point after `START`, and its value.
fn place(answer: &History, point: &Point) -> (i64, f64) {
    let (at, value) = match point {
        Point::Step([at, value, ..]) => (at, value),
        Point::Sample([at, value]) => (at, value),
    };
    let from_ms = answer.from_ms as i64 - START;
    (from_ms + (real(*at) * 1_000.0).round() as i64, real(*value))
}

/// What must be true for every answer.
fn check(answer: &History) {
    let (from_ms, to_ms) = (answer.from_ms as i64 - START, answer.to_ms as i64 - START);
    for series in &answer.series {
        assert!(!series.pieces.is_empty());
        assert_eq!(series.scope.is_some(), series.metric == "power");
        let mut before = i64::MIN;
        for piece in &series.pieces {
            assert!(!piece.is_empty());
            for point in piece {
                let (ms, value) = place(answer, point);
                assert!(ms > before, "{ms} comes after {before}");
                assert!((from_ms..=to_ms).contains(&ms), "{ms} is outside");
                if let Point::Step([_, _, lowest, highest]) = point {
                    assert!((real(*lowest)..=real(*highest)).contains(&value));
                }
                before = ms;
            }
        }
        assert!(series.pieces.iter().map(Vec::len).sum::<usize>() <= 1_000);
        // No line goes through a break.
        for piece in &series.pieces {
            let [first, last] =
                [&piece[0], &piece[piece.len() - 1]].map(|one| place(answer, one).0);
            for hole in &answer.breaks {
                let whole = (hole.to_ms - hole.from_ms) as i64;
                let middle = hole.from_ms as i64 - START + whole / 2;
                let is_whole = hole.ms as i64 == whole;
                // The time of a point has one decimal.
                let is_outside = middle < first || middle + 50 >= last;
                assert!(!is_whole || is_outside, "{hole:?}");
            }
        }
    }
    for hole in &answer.breaks {
        assert!(hole.from_ms >= answer.from_ms && hole.to_ms <= answer.to_ms);
        assert!(hole.from_ms < hole.to_ms && hole.ms >= hole.to_ms - hole.from_ms);
    }
}

/// The first and the last time of each piece of the only series.
fn pieces(answer: &History) -> Vec<(i64, i64)> {
    assert_eq!(answer.series.len(), 1);
    let ends = |piece: &Vec<Point>| {
        let last = place(answer, &piece[piece.len() - 1]).0;
        (place(answer, &piece[0]).0, last)
    };
    answer.series[0].pieces.iter().map(ends).collect()
}

/// The kind of each break, and its two ends after `START`.
fn breaks(answer: &History) -> Vec<(&str, i64, i64)> {
    let ms = |ms| ms as i64 - START;
    let breaks = answer.breaks.iter();
    breaks
        .map(|one| (&*one.kind, ms(one.from_ms), ms(one.to_ms)))
        .collect()
}

const CPU: &str = "metric=cpu_usage&range=";
const POWER: &str = "metric=power&range=";

#[test]
fn every_range_has_its_step() {
    let mut hub = Hub::new("steps");
    for (range, step) in [
        ("1m", 1_000),
        ("5m", 1_000),
        ("6m", 10_000),
        ("166m", 10_000),
        ("167m", 20_000),
        ("333m", 20_000),
        ("334m", 30_000),
        ("499m", 30_000),
        ("500m", 60_000),
        ("999m", 60_000),
        ("1000m", 120_000),
        ("33h", 120_000),
        ("1980m", 120_000),
        ("1981m", 300_000),
        ("34h", 300_000),
        ("83h", 300_000),
        ("84h", 600_000),
        ("166h", 600_000),
        ("167h", 900_000),
        ("7d", 900_000),
        ("168h", 900_000),
        ("10080m", 900_000),
    ] {
        let (number, unit) = range.split_at(range.len() - 1);
        let unit = match unit {
            "m" => MINUTE,
            "h" => HOUR,
            _ => DAY,
        };
        let length = (number.parse::<i64>().unwrap() * unit) as u64;
        // At the border of a step the first and the last one are whole or nearly empty.
        for now in [0, 1, 9_999, 899_999] {
            let answer = hub.ask(now, &format!("{CPU}{range}"));
            assert_eq!(answer.step_ms, step, "{range}");
            let slot = step.max(10_000);
            assert_eq!(answer.to_ms, at(now).unix_ms);
            assert_eq!(answer.from_ms % slot, 0);
            let more = answer.to_ms - length - answer.from_ms;
            assert!(more < slot, "{range} is {more} ms too long");
            let steps = answer.to_ms / slot - answer.from_ms / slot + 1;
            assert!(steps <= 1_000, "{range} has {steps} steps");
        }
    }
}

#[test]
fn a_wrong_question_has_no_answer() {
    let good = "device=a&metric=cpu_usage&range=1m";
    assert!(Question::read(good).is_some());
    let eight = "device=a&range=7d&metric=cpu_usage&metric=power&metric=memory_used&metric=vram_used\
        &metric=temperature&metric=fan_speed&metric=board_power&metric=system_power";
    assert!(Question::read(eight).is_some());
    for bad in [
        "",
        "&",
        "device=a",
        "device=a&metric=cpu_usage",
        "device=a&range=5m",
        "metric=cpu_usage&range=5m",
        "device=a&metric=cpu_usage&range=5m&",
        "device=a&metric=cpu_usage&range=5m&range=5m",
        "device=a&device=a&metric=cpu_usage&range=5m",
        "device=a&metric=cpu_usage&metric=cpu_usage&range=5m",
        "device=a&metric=power&metric=power&range=5m",
        "device=a&metric=cpu_usage&range=5m&from=1",
        "device=a&metric=cpu_usage&range",
        "device=a&metric=cpu_usage&Range=5m",
        // These have no history.
        "device=a&metric=memory_total&range=5m",
        "device=a&metric=uptime&range=5m",
        "device=a&metric=vram_total&range=5m",
        "device=a&metric=&range=5m",
        "device=a&metric=CPU_usage&range=5m",
        "device=a&metric=cpu%5Fusage&range=5m",
        "device=a&metric=cpu_usage,power&range=5m",
        &format!("{eight}&metric=core_power"),
    ] {
        assert!(Question::read(bad).is_none(), "{bad}");
    }
    for range in [
        "",
        "m",
        "5",
        "0m",
        "00001m",
        "1m",
        "00060m",
        "59s",
        "8d",
        "169h",
        "10081m",
        "-5m",
        "+5m",
        "5M",
        " 5m",
        "5 m",
        "1.5h",
        "5mm",
        "000005m",
        "99999d",
        "18446744073709551616m",
        "5\u{b5}",
        "\u{661}m",
    ] {
        let good = matches!(range, "1m" | "00001m" | "00060m");
        let question = format!("device=a&metric=cpu_usage&range={range}");
        assert_eq!(Question::read(&question).is_some(), good, "{range}");
    }
}

/// Seven days without a hole, written directly into the tables.
#[test]
fn seven_days_have_their_points() {
    let mut hub = Hub::new("seven days");
    let (first, last) = (START / 1_000 - 7 * 86_400, START / 1_000);
    hub.run(&format!(
        "INSERT INTO series VALUES
           (1, 1, 'cpu_usage', '', 'windows_pdh', 'percent', 'measured'),
           (2, 1, 'processor_power', '', 'windows_pdh', 'watts', 'estimated'),
           (3, 1, 'board_power', '{CARD}', 'windows_nvml', 'watts', 'measured');
         WITH RECURSIVE slot(t) AS (SELECT {first} UNION ALL SELECT t + 10 FROM slot WHERE t < {last} - 10)
         INSERT INTO buckets SELECT 1, 'a', (t - {first}) + 1, (t - {first}) + 10, 10, t, t * 1000,
           (t - {first}) * 1000, (t - {first}) * 1000 + 9000,
           (t - {first}) * 1000, (t - {first}) * 1000 + 9000, 1000, 0, 0 FROM slot;
         -- Percent goes up by one with each slot of a minute.
         INSERT INTO p10 SELECT t, id, 10, 10 * (t / 10 % 6 + id), t / 10 % 6, 10 FROM buckets, series
           ORDER BY t, id;
         INSERT INTO p300 SELECT t / 300 * 300, series, sum(n), sum(sum), min(lo), max(hi) FROM p10
           GROUP BY 1, 2 ORDER BY 1, 2;"
    ));
    for (range, step) in &RANGES[1..] {
        let answer = hub.ask(0, &format!("metric=cpu_usage&metric=power&range={range}"));
        assert_eq!(answer.step_ms, *step as u64);
        assert_eq!(answer.breaks, []);
        let [cpu, power] = &answer.series[..] else {
            panic!("there are two series");
        };
        let steps = (answer.to_ms - answer.from_ms) / answer.step_ms;
        for series in [cpu, power] {
            assert_eq!(series.pieces.len(), 1, "{range}");
            assert_eq!(series.pieces[0].len() as u64, steps, "{range}");
        }
        assert_eq!(power.scope.as_deref(), Some("processor_and_gpus"));
        for (place, point) in cpu.pieces[0].iter().enumerate() {
            let place = place as i64;
            // The average of all rows of the step.
            let value = match step {
                10_000 => Value::Whole(place as u64 % 6 + 1),
                20_000 => Value::Real((place % 3 * 2) as f64 + 1.5),
                30_000 => Value::Whole(place as u64 % 2 * 3 + 2),
                _ => Value::Real(3.5),
            };
            let Point::Step([at, middle, _, highest]) = point else {
                panic!("it is a step");
            };
            let expected = (place * step + step / 2) as f64 / 1_000.0;
            assert_eq!((real(*at), *middle), (expected, value), "{range}");
            assert_eq!(*highest, Value::Whole(10));
        }
        // Two powers together have no lowest and no highest value.
        assert!(matches!(power.pieces[0][0], Point::Sample(_)));
    }
}

#[test]
fn a_level_shows_its_highest_value() {
    let mut hub = Hub::new("level");
    let mut agent = Agent::new();
    let level = |ms| f64::from(ms == 13_000);
    agent.run(0, 60_000, |ms| {
        let level = reading("thermal_state", "macos_process_info", "level", level(ms));
        let fan = Reading {
            gpu: CARD,
            ..reading(
                "fan_speed",
                "macos_smc",
                "rpm",
                1_200.0 + ms as f64 / 10_000.0,
            )
        };
        let memory = reading("memory_used", "windows_memory", "bytes", 8e9 + ms as f64);
        vec![level, fan, memory]
    });
    hub.store(&agent);
    let answer = hub.ask(
        70_000,
        "metric=thermal_state&metric=fan_speed&metric=memory_used&range=1h",
    );
    let names: Vec<_> = answer.series.iter().map(|one| &*one.metric).collect();
    assert_eq!(names, ["thermal_state", "fan_speed", "memory_used"]);
    let values = |series: usize| -> Vec<Value> {
        let points = answer.series[series].pieces.iter().flatten();
        points
            .map(|point| match point {
                Point::Step([_, value, ..]) => *value,
                Point::Sample([_, value]) => *value,
            })
            .collect()
    };
    assert_eq!(values(0), [0, 1, 0, 0, 0, 0].map(Value::Whole));
    // These are whole numbers also in an average.
    assert_eq!(values(1)[..2], [1_200, 1_201].map(Value::Whole));
    assert_eq!(values(2)[1], Value::Whole(8_000_014_500));
}

#[test]
fn the_example_shows_its_pause_and_its_sleep() {
    let mut hub = Hub::new("example");
    // Then the boot clock of the machine began 5,662,970 ms before `START`.
    let arrived = START as u64 + 50;
    let ingest = Ingest::read(EXAMPLE.as_bytes()).unwrap().0;
    store(&mut hub.db, 1, arrived, &ingest).unwrap();
    let origin = 50 - 5_663_020;
    let pause = ("paused", origin + 5_014_000, origin + 5_045_000);
    let sleep = ("asleep", origin + 5_055_000, origin + 5_656_000);
    for (range, step) in RANGES {
        let answer = hub.ask(1_000, &format!("{CPU}{range}"));
        let expected = match step {
            // It began earlier, so the chart shows only its end.
            1_000 => vec![("asleep", -300_000, sleep.2)],
            ..=60_000 => vec![pause, sleep],
            // A break is at least half a step long.
            _ => vec![sleep],
        };
        assert_eq!(breaks(&answer), expected, "{range}");
        assert!(answer.breaks.iter().any(|hole| hole.ms == 601_000));
    }
}

/// The holes of one machine, each in its own run of 2 minutes.
#[test]
fn every_break_has_its_kind_and_its_place() {
    type Event = fn(&mut Agent);
    let cases: [(&str, i64, Event); 9] = [
        ("paused", 30_000, |agent| agent.paused = 30_000),
        ("asleep", 30_000, |agent| agent.sleep(30_000)),
        // Awake for 7 seconds of it. That is a normal start after a sleep and not "missing".
        ("asleep", 607_000, |agent| agent.sleep(600_000)),
        ("missing", 30_000, |_| ()),
        // The hub never got a bucket.
        ("missing", 12_000, |agent| agent.seq += 12),
        ("stopped", 30_000, Agent::start),
        ("restarted", 90_000, |agent| agent.reboot(100_000)),
        // More than one is true.
        ("paused", 60_000, |agent| {
            agent.paused = 20_000;
            agent.sleep(40_000);
        }),
        ("stopped", 60_000, |agent| {
            agent.start();
            agent.sleep(40_000);
        }),
    ];
    for (kind, length, event) in cases {
        let mut hub = Hub::new("kinds");
        let mut agent = Agent::new();
        let value = |_| vec![cpu(1.0)];
        // The hole begins after the sample at 80 seconds.
        agent.run(0, 81_000, value);
        event(&mut agent);
        let end = 80_000 + length;
        agent.run(end, end + 80_000, value);
        hub.store(&agent);
        for (range, step) in RANGES {
            let answer = hub.ask(end + 80_000, &format!("{CPU}{range}"));
            if range == "5m" && length > 300_000 {
                // It began earlier than the chart.
                let from_ms = answer.from_ms as i64 - START;
                assert_eq!(breaks(&answer), [(kind, from_ms, end)]);
                continue;
            }
            let is_long = length * 2 >= step;
            let expected = [(kind, 80_000, end)];
            let expected = if is_long { &expected[..] } else { &[] };
            assert_eq!(breaks(&answer), expected, "{kind} {range}");
            // In a longer step both sides can be in one point.
            let count = pieces(&answer).len();
            if step <= 20_000 && is_long {
                assert_eq!(count, 2, "{kind} {length} {range}");
            } else if !is_long {
                assert_eq!(count, 1, "{kind} {length} {range}");
            }
        }
    }
}

#[test]
fn a_late_request_makes_no_break() {
    let mut hub = Hub::new("late");
    let mut agent = Agent::new();
    agent.run(0, 60_000, |_| vec![cpu(1.0)]);
    for (place, (run, bucket)) in agent.buckets().into_iter().enumerate() {
        // The third one looks later than the fourth one.
        let way = if place == 2 { 12_000 } else { 0 };
        hub.store_one(&agent, run, bucket, way);
    }
    let answer = hub.ask(60_000, &format!("{CPU}1h"));
    assert_eq!(breaks(&answer), []);
    // The two are in one slot now, and the slot of the late one is empty.
    assert_eq!(pieces(&answer), [(5_000, 55_000)]);
}

/// The boot clock of the machine knows how long it was.
#[test]
fn a_late_request_does_not_move_a_break() {
    for late in [7, 8] {
        let mut hub = Hub::new("late break");
        let mut agent = Agent::new();
        agent.run(0, 80_000, |_| vec![cpu(1.0)]);
        agent.sleep(41_000);
        agent.run(120_000, 200_000, |_| vec![cpu(1.0)]);
        for (place, (run, bucket)) in agent.buckets().into_iter().enumerate() {
            // The last bucket before the sleep, or the first one after it.
            let way = if place == late { 6_000 } else { 0 };
            hub.store_one(&agent, run, bucket, way);
        }
        let answer = hub.ask(200_000, &format!("{CPU}1h"));
        assert_eq!(breaks(&answer), [("asleep", 79_000, 120_000)], "{late}");
    }
}

/// One late request has three rows, so the hub places a break between them late, but not shorter.
#[test]
fn a_late_request_does_not_shorten_a_break() {
    let mut hub = Hub::new("three late rows");
    let mut agent = Agent::new();
    for (from, to) in [
        (0, 20_000),
        (40_000, 50_000),
        (70_000, 73_000),
        (93_000, 130_000),
    ] {
        agent.run(from, to, |_| vec![cpu(1.0)]);
        agent.sleep(20_000);
    }
    for (place, (run, bucket)) in agent.buckets().into_iter().enumerate() {
        let way = if (1..4).contains(&place) { 8_000 } else { 0 };
        hub.store_one(&agent, run, bucket, way);
    }
    let answer = hub.ask(130_000, &format!("{CPU}1h"));
    let lengths: Vec<_> = answer.breaks.iter().map(|one| one.ms).collect();
    assert_eq!(lengths, [21_000; 3]);
}

/// The step from the row before is also in the row after it. That is still one hole.
#[test]
fn a_hole_between_two_buckets_counts_once() {
    let mut hub = Hub::new("between");
    let mut agent = Agent::new();
    agent.run(0, 74_000, |_| vec![cpu(1.0)]);
    agent.run(81_000, 120_000, |_| vec![cpu(1.0)]);
    hub.store(&agent);
    let answer = hub.ask(120_000, &format!("{CPU}1h"));
    assert_eq!(breaks(&answer), [("missing", 73_000, 81_000)]);
}

#[test]
fn the_newest_bucket_can_still_be_on_its_way() {
    let mut hub = Hub::new("on its way");
    let mut agent = Agent::new();
    agent.run(0, 100_000, |_| vec![cpu(1.0)]);
    hub.store(&agent);
    let end = 99_000;
    let mut ask = |ms: i64, is_online: bool| {
        hub.start();
        if is_online {
            agent.sample(ms, &[cpu(1.0)]);
            hub.see(agent.samples.last().unwrap());
        }
        let answer = hub.ask(ms, &format!("{CPU}1h"));
        answer.breaks.first().map(|one| one.ms)
    };
    assert_eq!(ask(end + 30_000, true), None);
    // Now it is late, for example after an outage of the network.
    assert_eq!(ask(end + 31_000, true), Some(31_000));
    assert_eq!(ask(end + 5_000, false), None);
    assert_eq!(ask(end + 6_000, false), Some(6_000));
}

#[test]
fn a_hole_inside_of_a_bucket_cuts_the_line_there() {
    for (samples, hole) in [
        (&[20_000, 28_500, 29_500][..], (20_000, 28_500)),
        (&[20_000, 21_000, 29_500], (21_000, 29_500)),
        (
            &[20_000, 25_500, 26_500, 27_500, 28_500, 29_500],
            (20_000, 25_500),
        ),
        (
            &[20_000, 21_000, 22_000, 23_000, 24_000, 29_500],
            (24_000, 29_500),
        ),
    ] {
        let mut hub = Hub::new("inside");
        let mut agent = Agent::new();
        agent.run(0, 20_000, |_| vec![cpu(1.0)]);
        for ms in samples {
            agent.sample(*ms, &[cpu(1.0)]);
        }
        agent.run(30_000, 60_000, |_| vec![cpu(1.0)]);
        hub.store(&agent);
        for (range, expected) in [
            // A step stands in the middle of its samples, or in the middle of its slot.
            ("5m", [(4_500, 24_800), (34_500, 54_500)]),
            ("1h", [(5_000, 15_000), (25_000, 55_000)]),
        ] {
            let answer = hub.ask(62_000, &format!("{CPU}{range}"));
            let (from_ms, to_ms) = hole;
            let [("missing", from, to)] = breaks(&answer)[..] else {
                panic!("{range} {samples:?} {:?}", answer.breaks);
            };
            assert_eq!(to - from, to_ms - from_ms);
            let middle = (from + to) / 2;
            assert!((from_ms..to_ms).contains(&middle), "{samples:?} {middle}");
            assert_eq!(pieces(&answer), expected);
        }
    }
    // Five seconds are a normal step.
    let mut hub = Hub::new("inside");
    let mut agent = Agent::new();
    for ms in (0..60_000).step_by(5_000) {
        agent.sample(ms, &[cpu(1.0)]);
    }
    hub.store(&agent);
    let answer = hub.ask(60_000, &format!("{CPU}5m"));
    assert_eq!((breaks(&answer), pieces(&answer).len()), (vec![], 1));
}

#[test]
fn a_break_that_began_earlier_begins_at_the_left_edge() {
    let mut hub = Hub::new("edge");
    let mut agent = Agent::new();
    agent.run(0, 60_000, |_| vec![cpu(1.0)]);
    agent.sleep(3 * HOUR);
    let woke = 59_000 + 3 * HOUR;
    agent.run(woke, woke + 60_000, |_| vec![cpu(1.0)]);
    hub.store(&agent);
    let answer = hub.ask(woke + 60_000, &format!("{CPU}1h"));
    let from_ms = answer.from_ms as i64 - START;
    assert_eq!(breaks(&answer), [("asleep", from_ms, woke)]);
    assert_eq!(answer.breaks[0].ms, 3 * HOUR as u64);
    // Before the first sample of a machine nothing is missing.
    let answer = hub.ask(woke + 60_000, &format!("{CPU}24h"));
    assert_eq!(breaks(&answer), [("asleep", 59_000, woke)]);
}

/// The hub deletes the row before such a break, and then nobody knows when it began.
#[test]
fn a_break_that_began_more_than_8_days_ago_is_gone_after_its_end() {
    for days in [4, 6] {
        let mut hub = Hub::new("8 days");
        let mut agent = Agent::new();
        agent.run(0, 60_000, |_| vec![cpu(1.0)]);
        agent.sleep(3 * DAY);
        let woke = 59_000 + 3 * DAY;
        let now = woke + days * DAY;
        agent.run(woke, woke + 60_000, |_| vec![cpu(1.0)]);
        agent.run(now - 60_000, now, |_| vec![cpu(1.0)]);
        hub.store(&agent);
        delete_old(&hub.db, at(now).unix_ms).unwrap();
        let answer = hub.ask(now, &format!("{CPU}7d"));
        let mut expected = vec![("missing", woke + 59_000, now - 60_000)];
        if days == 4 {
            expected.insert(0, ("asleep", 59_000, woke));
        }
        assert_eq!(breaks(&answer), expected);
    }
}

#[test]
fn a_machine_without_a_sample_has_no_data() {
    let mut hub = Hub::new("empty");
    for (range, _) in RANGES {
        let answer = hub.ask(5_000, &format!("{CPU}{range}"));
        assert_eq!(answer.series, []);
        let from_ms = answer.from_ms as i64 - START;
        assert_eq!(breaks(&answer), [("no_data", from_ms, 5_000)], "{range}");
    }
}

/// One sample a second for 35 minutes, and the card is away for some time.
#[test]
fn a_card_that_was_away_leaves_a_gap() {
    let (from, now) = (1_200_000, 2_100_000);
    for (gone, back) in [
        (from, from + 1_000),
        (from, from + 4_000),
        (from, from + 6_000),
        (from + 3_000, from + 14_000),
        (from, from + 10_000),
        (from, from + 60_000),
        (from + 7_000, from + 67_000),
        (from, from + 600_000),
    ] {
        let mut hub = Hub::new("card");
        let mut agent = Agent::new();
        agent.run(0, now, |ms| {
            let is_gone = (gone..back).contains(&ms);
            let board = board(100.0);
            vec![cpu(1.0), if is_gone { failed(board) } else { board }]
        });
        hub.store(&agent);
        for (range, step) in &RANGES[1..] {
            let answer = hub.ask(now, &format!("metric=board_power&range={range}"));
            assert_eq!(breaks(&answer), [], "the machine was there");
            // A line has a hole if a whole step has no value.
            let whole = (gone + step - 1) / step * step + step <= back;
            let count = pieces(&answer).len();
            assert_eq!(count, if whole { 2 } else { 1 }, "{range} {gone} {back}");
        }
        // In seconds, with the end of the hole in the last 5 minutes.
        let now = back + 60_000;
        let samples = agent.samples.iter();
        for sample in samples.filter(|one| (now - 300_000..=now).contains(&one.ms)) {
            hub.see(sample);
        }
        hub.run("DELETE FROM p10; DELETE FROM buckets WHERE t >= 1800001260;");
        let answer = hub.ask(now, "metric=board_power&range=5m");
        let is_seen = back - gone < 240_000;
        // The step has one second more than the readings that failed.
        let expected = if back - gone > 4_000 && is_seen { 2 } else { 1 };
        assert_eq!(pieces(&answer).len(), expected, "{gone} {back}");
    }
}

#[test]
fn another_source_is_another_line() {
    let (first, second, end) = (1_200_000, 1_800_000, 2_400_000);
    let mut agent = Agent::new();
    agent.run(0, end, |ms| {
        let is_other = (first..second).contains(&ms);
        vec![Reading {
            source: if is_other { "source_b" } else { "source_a" },
            ..cpu(10.0)
        }]
    });
    let mut stored = Hub::new("source");
    stored.store(&agent);
    let mut seen = Hub::new("source in memory");
    let last = second + 119_000;
    let samples = agent.samples.iter().filter(|one| one.ms <= last);
    samples.for_each(|one| seen.see(one));
    for (range, step) in RANGES {
        let (hub, now) = match step {
            1_000 => (&mut seen, last),
            _ => (&mut stored, end),
        };
        let answer = hub.ask(now, &format!("{CPU}{range}"));
        assert_eq!(breaks(&answer), [], "{range}");
        let sources: Vec<_> = answer.series.iter().map(|one| &one.sources[..]).collect();
        assert_eq!(sources, [["source_a"], ["source_b"]], "{range}");
        let [a, b] = [0, 1].map(|series| {
            let mut one = answer.clone();
            one.series = vec![one.series.remove(series)];
            pieces(&one)
        });
        if step == 1_000 {
            assert_eq!(a, [(second, last)]);
            assert_eq!(b, [(last - 299_000, second - 1_000)]);
            continue;
        }
        assert_eq!(b.len(), 1, "{range}");
        // The first one does not go through the time of the second one.
        let whole = (first + step - 1) / step * step + step <= second;
        assert_eq!(a.len(), if whole { 2 } else { 1 }, "{range}");
    }
}

/// The slots of the machine begin 5 seconds before those of the hub, and every other request needs a
/// moment longer. So the middle of a bucket is on both sides of the border.
#[test]
fn two_clocks_leave_slots_empty_without_a_hole() {
    let mut hub = Hub::new("clocks");
    let mut agent = Agent::new();
    agent.shift = 5_000;
    agent.run(5_000, 1_205_000, |_| vec![cpu(1.0), board(1.0)]);
    for (place, (run, bucket)) in agent.buckets().into_iter().enumerate() {
        let way = if place % 2 == 1 { 700 } else { 0 };
        hub.store_one(&agent, run, bucket, way);
    }
    let query = "SELECT count(DISTINCT t) FROM buckets";
    let slots: i64 = hub.db.query_row(query, [], |row| row.get(0)).unwrap();
    assert_eq!(slots, 61, "every other slot is empty");
    for (range, _) in RANGES {
        let answer = hub.ask(1_205_000, &format!("{CPU}{range}"));
        assert_eq!(breaks(&answer), [], "{range}");
        assert_eq!(pieces(&answer).len(), 1, "{range}");
    }
    // An empty slot at the end is not known to be empty. Its bucket can still come.
    let answer = hub.ask(1_224_000, &format!("{CPU}1h"));
    assert_eq!(pieces(&answer).len(), 1);
}

#[test]
fn late_buckets_fill_the_last_minutes() {
    for hub_was_away in [true, false] {
        let mut hub = Hub::new("late buckets");
        let mut agent = Agent::new();
        agent.run(0, 300_000, |ms| vec![cpu(ms as f64 / 10_000.0)]);
        let away = 100_000..163_000;
        for sample in &agent.samples {
            if hub_was_away && sample.ms == away.end {
                hub.start();
            }
            if !away.contains(&sample.ms) {
                hub.see(sample);
            }
        }
        // The buckets that came while the hub was there.
        for (run, bucket) in &agent.buckets()[..9] {
            hub.store_one(&agent, *run, bucket.clone(), 0);
        }
        let now = 299_000;
        let before = hub.ask(now, &format!("{CPU}5m"));
        let known = if hub_was_away { 90_000 } else { 100_000 };
        let last = if hub_was_away { 84_500 } else { 99_000 };
        assert_eq!(breaks(&before).len(), 1);
        assert_eq!(breaks(&before)[0].0, "no_data");
        assert_eq!(breaks(&before)[0].2, 163_000);
        assert!((known - 1_000..=known).contains(&breaks(&before)[0].1));
        let found = pieces(&before);
        assert_eq!((found[0].1, found[1]), (last, (163_000, now)));

        hub.store(&agent);
        let after = hub.ask(now, &format!("{CPU}5m"));
        assert_eq!(breaks(&after), []);
        assert_eq!(pieces(&after).len(), 1);
        // Every slot has its samples or its row, and never both.
        let points: Vec<_> = after.series[0].pieces[0].iter().collect();
        let mut slots: BTreeMap<i64, (usize, usize)> = BTreeMap::new();
        for point in points {
            let slot = slots.entry(place(&after, point).0 / 10_000).or_default();
            match point {
                Point::Step(_) => slot.0 += 1,
                Point::Sample(_) => slot.1 += 1,
            }
        }
        assert_eq!(slots.len(), 30);
        for (slot, found) in slots {
            // In the slot from 160 seconds on the hub has 7 of 10 samples.
            let from_memory = if hub_was_away { 17.. } else { 0.. };
            let is_away = (10..=16).contains(&slot);
            let expected = match from_memory.contains(&slot) && !is_away {
                true => (0, 10),
                false => (1, 0),
            };
            assert_eq!(found, expected, "{slot}");
        }
    }
}

#[test]
fn one_sample_more_in_the_database_says_nothing() {
    for (missing, expected) in [(0, 10), (1, 9), (2, 1), (10, 1)] {
        let mut hub = Hub::new("one more");
        let mut agent = Agent::new();
        agent.run(0, 30_000, |_| vec![cpu(1.0)]);
        hub.store(&agent);
        for (place, sample) in agent.samples.iter().enumerate() {
            if !(10..10 + missing).contains(&place) {
                hub.see(sample);
            }
        }
        let answer = hub.ask(30_000, &format!("{CPU}1m"));
        let points = answer.series[0].pieces.iter().flatten();
        let points = points.map(|point| place(&answer, point).0);
        let count = points.filter(|ms| (10_000..20_000).contains(ms)).count();
        assert_eq!(count, expected, "{missing}");
    }
}

/// What the hub knows at this time, if every request is on time: the last 5 minutes in memory, and the
/// rows of all steps that are over.
fn hub_until(test: &str, agent: &Agent, now: i64) -> Hub {
    let mut hub = Hub::new(test);
    let samples = agent.samples.iter().filter(|one| one.ms <= now);
    samples.clone().for_each(|one| hub.see(one));
    for (run, bucket) in agent.buckets() {
        let last = bucket["last_boot_ms"].as_i64().unwrap();
        // The next sample of its run closes a step. So a run loses its last one.
        let mut later = samples.clone().filter(|one| one.run == run);
        if later.any(|one| one.boot > last) {
            hub.store_one(agent, run, bucket, 0);
        }
    }
    hub
}

/// The value of each sample is its time. So this is true for every point that is at the right time and
/// counts each sample once.
fn is_true(answer: &History) {
    for point in answer.series.iter().flat_map(|one| &one.pieces).flatten() {
        let (ms, value) = place(answer, point);
        let away = (value * 1_000.0 - ms as f64).abs();
        assert!(away <= 100.0, "{value} s stands at {ms} ms");
    }
}

fn time(ms: i64) -> Vec<Reading> {
    vec![cpu(ms as f64 / 1_000.0)]
}

fn steps(answer: &History) -> usize {
    let points = answer.series.iter().flat_map(|one| &one.pieces).flatten();
    points.filter(|one| matches!(one, Point::Step(_))).count()
}

/// The hub knows the last samples of the run, but not their step.
#[test]
fn a_break_in_seconds_begins_at_the_last_sample_that_the_hub_got() {
    // The first new sample, and the break. The old run had its last one at 297.3 seconds.
    for (back, is_hole) in [
        (299_300, false),
        (302_300, false),
        (302_400, true),
        (330_300, true),
    ] {
        let mut agent = Agent::new();
        agent.run(300, 298_300, time);
        agent.start();
        agent.run(back, back + 20_000, time);
        let now = back + 19_000;
        let mut hub = hub_until("last sample", &agent, now);
        let answer = hub.ask(now, &format!("{CPU}5m"));
        is_true(&answer);
        let found = pieces(&answer);
        if is_hole {
            assert_eq!(breaks(&answer), [("stopped", 297_300, back)]);
            assert_eq!((found[0].1, &found[1..]), (297_300, &[(back, now)][..]));
        } else {
            assert_eq!(breaks(&answer), []);
            assert_eq!((found.len(), found[0].1), (1, now));
        }
    }
}

/// The disk is full for some time, so the hub has only the samples.
#[test]
fn a_hole_between_two_samples_cuts_the_line_there() {
    let mut agent = Agent::new();
    agent.run(300, 260_300, time);
    agent.start();
    agent.run(270_300, 330_300, time);
    for first_lost in [200_000, 250_000, 999_000] {
        let mut hub = hub_until("full disk", &agent, 329_300);
        let lost = (START + first_lost) / 1_000;
        let until = (START + 270_000) / 1_000;
        for table in ["buckets", "p10"] {
            hub.run(&format!(
                "DELETE FROM {table} WHERE t >= {lost} AND t < {until}"
            ));
        }
        let answer = hub.ask(329_300, &format!("{CPU}5m"));
        is_true(&answer);
        assert_eq!(breaks(&answer), [("stopped", 259_300, 270_300)]);
        let found = pieces(&answer);
        assert_eq!(
            (found[0].1, &found[1..]),
            (259_300, &[(270_300, 329_300)][..])
        );
    }
}

/// The steps of the machine begin earlier or later than those of the hub. While the hub misses nothing, a
/// chart in seconds has every sample at its own time.
#[test]
fn another_clock_changes_nothing_in_a_chart_in_seconds() {
    for shift in [
        0, 1_000, 2_500, 3_000, 4_000, 4_500, 5_000, 9_000, -1_000, -3_000,
    ] {
        for way in [0, 700] {
            let mut agent = Agent::new();
            agent.shift = shift;
            agent.run(300, 140_300, time);
            let mut buckets = agent.buckets().into_iter().enumerate().peekable();
            let mut hub = Hub::new("another clock");
            for sample in &agent.samples {
                // Every other request with a step needs longer.
                let is_over = |bucket: &Json| bucket["last_boot_ms"].as_i64() < Some(sample.boot);
                while let Some((place, (run, bucket))) = buckets.next_if(|(_, one)| is_over(&one.1))
                {
                    hub.store_one(&agent, run, bucket, way * (place as i64 % 2));
                }
                hub.see(sample);
                if sample.ms < 100_000 {
                    continue;
                }
                let now = sample.ms + 400;
                let answer = hub.ask(now, &format!("{CPU}1m"));
                assert_eq!(steps(&answer), 0, "{shift} {way} {now}");
                is_true(&answer);
                let first = answer.from_ms as i64 - START + 300;
                assert_eq!(pieces(&answer), [(first, sample.ms)], "{shift} {way}");
                assert_eq!(breaks(&answer), []);
                let count = (sample.ms - first) / 1_000 + 1;
                assert_eq!(answer.series[0].pieces[0].len() as i64, count);
            }
        }
    }
}

/// Where the hub was away, a stored step stands at the time of its samples, also with another clock.
#[test]
fn a_stored_step_stands_at_the_time_of_its_samples() {
    for shift in [0, 2_000, 4_000, -4_000, 5_000] {
        let mut agent = Agent::new();
        agent.shift = shift;
        agent.run(300, 200_300, time);
        let mut hub = Hub::new("time of a step");
        hub.store(&agent);
        let is_away = |one: &&Sample| (103_000..147_000).contains(&one.ms);
        let samples = agent.samples.iter().filter(|one| !is_away(one));
        samples.for_each(|one| hub.see(one));
        let answer = hub.ask(199_300, &format!("{CPU}2m"));
        is_true(&answer);
        assert_eq!((pieces(&answer).len(), breaks(&answer)), (1, vec![]));
        // It counts every sample once.
        let count = |point: &Point| match point {
            Point::Step([_, _, lowest, highest]) => {
                (real(*highest) - real(*lowest)).round() as i64 + 1
            }
            Point::Sample(_) => 1,
        };
        // From 70 seconds on. If a step has only one more than the memory, that one stays out.
        let count: i64 = answer.series[0].pieces[0].iter().map(count).sum();
        assert!((129..=130).contains(&count), "{shift} {count}");
        assert!((4..=6).contains(&steps(&answer)), "{shift}");
    }
}

/// One request needs 8 seconds, so its step is in the wrong slot of the database, together with the next
/// one. The agent sends nothing else meanwhile.
#[test]
fn a_late_request_moves_nothing_in_a_chart_in_seconds() {
    let mut agent = Agent::new();
    agent.run(300, 240_300, time);
    let mut hub = Hub::new("late in seconds");
    for (run, bucket) in agent.buckets() {
        let last = bucket["last_boot_ms"].as_i64().unwrap() - BOOT;
        let way = if last == 179_300 { 8_000 } else { 0 };
        hub.store_one(&agent, run, bucket, way);
    }
    for sample in &agent.samples {
        match sample.ms {
            180_300 => hub.see_late(sample, 0, 8_000),
            181_000..189_000 => {}
            _ => hub.see(sample),
        }
    }
    let answer = hub.ask(239_300, &format!("{CPU}2m"));
    is_true(&answer);
    assert_eq!((breaks(&answer), pieces(&answer).len()), (vec![], 1));
}

/// The computer falls asleep while a request with a step is on its way. Then this step is in one slot of the
/// database with the first one after the sleep, and their average is a value that nobody measured.
#[test]
fn a_step_from_before_a_sleep_is_not_mixed_with_one_from_after_it() {
    let mut agent = Agent::new();
    agent.run(300, 242_300, |_| vec![cpu(90.0)]);
    agent.sleep(18_000);
    agent.run(260_300, 290_300, |_| vec![cpu(10.0)]);
    let mut hub = Hub::new("step and sleep");
    for (run, bucket) in agent.buckets() {
        let last = bucket["last_boot_ms"].as_i64().unwrap() - BOOT;
        let way = if last == 239_300 { 28_000 } else { 0 };
        hub.store_one(&agent, run, bucket, way);
    }
    for sample in &agent.samples {
        match sample.ms {
            240_300 => hub.see_late(sample, 0, 28_000),
            // The agent sends nothing else meanwhile.
            241_000..268_000 => {}
            _ => hub.see(sample),
        }
    }
    let answer = hub.ask(289_300, &format!("{CPU}5m"));
    assert_eq!(breaks(&answer), [("asleep", 241_300, 260_300)]);
    assert_eq!(pieces(&answer), [(300, 240_300), (268_300, 289_300)]);
    assert_eq!(steps(&answer), 0);
    for point in answer.series[0].pieces.iter().flatten() {
        let (ms, value) = place(&answer, point);
        assert_eq!(value, if ms < 250_000 { 90.0 } else { 10.0 }, "{ms}");
    }
}

/// After somebody has set the clock of the hub, some slots have rows from two times, or only a row with a
/// wrong time. The machine sleeps before it and after it, or the agent starts again after it.
#[test]
fn a_new_clock_of_the_hub_shows_no_wrong_value() {
    const CHANGE: i64 = 640_000;
    for (by_ms, starts) in [
        (-600_000_i64, false),
        (-61_000, false),
        (-33_000, false),
        (-7_000, false),
        (61_000, false),
        (90_000, false),
        (-200_000, true),
        (-61_000, true),
        (61_000, true),
    ] {
        let mut agent = Agent::new();
        agent.run(400_300, 600_300, time);
        agent.sleep(19_000);
        agent.run(620_300, 660_300, time);
        if starts {
            agent.start();
        } else {
            agent.sleep(29_000);
        }
        // Until the hub is where its clock was before.
        agent.run(690_300, 740_300 + by_ms.abs(), time);
        let mut buckets = agent.buckets().into_iter().peekable();
        let mut hub = Hub::new("set clock");
        for sample in &agent.samples {
            let by_ms = if sample.ms < CHANGE { 0 } else { by_ms };
            let is_over = |(_, one): &(u32, Json)| one["last_boot_ms"].as_i64() < Some(sample.boot);
            while let Some((run, bucket)) = buckets.next_if(is_over) {
                hub.store_one(&agent, run, bucket, by_ms);
            }
            hub.see(sample);
            // Every phase of a slot.
            if by_ms == 0 || sample.ms % 7_000 != 300 {
                continue;
            }
            let mut now = at(sample.ms + 400);
            now.unix_ms = now.unix_ms.saturating_add_signed(by_ms);
            let answer = hub.answer_at(now, &format!("{CPU}5m")).unwrap();
            check(&answer);
            let points = answer.series[0].pieces.iter().flatten();
            for (ms, value) in points.map(|point| place(&answer, point)) {
                let away = (value * 1_000.0 + (by_ms - ms) as f64).abs();
                assert!(away <= 100.0, "{by_ms} {} {ms} {value}", sample.ms);
            }
            // The rows from before a large change say nothing any more, but the memory has the samples.
            let is_large = by_ms.abs() > 60_000;
            let before = if is_large { "no_data" } else { "asleep" };
            // The reason of the second one comes with the first step after it.
            let after = match (sample.ms < 700_300, starts) {
                (true, _) => "no_data",
                (false, true) => "stopped",
                (false, false) => "asleep",
            };
            let sleeps = [(before, 599_300, 620_300), (after, 659_300, 690_300)];
            let is_there = |(_, from, to): &(_, i64, i64)| {
                (sample.ms - 300_000..sample.ms).contains(from) && *to <= sample.ms
            };
            let sleeps = sleeps.into_iter().filter(is_there);
            let sleeps = sleeps.map(|(kind, from, to)| (kind, from + by_ms, to + by_ms));
            let sleeps: Vec<_> = sleeps.collect();
            let mut found = breaks(&answer);
            // The first seconds of the answer can have an older one.
            found.retain(|(_, from, _)| from - by_ms >= sample.ms - 300_000);
            assert_eq!(found, sleeps, "{by_ms} {}", sample.ms);
        }
    }
}

/// The network is away, and then one late request brings all steps. The memory knows the samples around
/// them, so it also knows when the boot clock of the machine began.
#[test]
fn many_steps_in_one_late_request_stand_at_their_time() {
    let mut agent = Agent::new();
    agent.run(300, 240_300, time);
    let mut hub = Hub::new("many late steps");
    for (run, bucket) in agent.buckets() {
        let last = bucket["last_boot_ms"].as_i64().unwrap() - BOOT;
        let arrives = if (130_000..177_000).contains(&last) {
            183_000
        } else {
            last
        };
        hub.store_one(&agent, run, bucket, arrives - last);
    }
    let is_away = |one: &&Sample| (130_000..183_000).contains(&one.ms);
    let samples = agent.samples.iter().filter(|one| !is_away(one));
    samples.for_each(|one| hub.see(one));
    let answer = hub.ask(239_300, &format!("{CPU}5m"));
    is_true(&answer);
    assert_eq!(breaks(&answer), []);
    assert_eq!(pieces(&answer), [(300, 239_300)]);
}

/// The machine starts again, and its agent begins only when the boot clock is already higher than before.
/// So the first request looks like one that has waited, and nobody knows when its sample was.
#[test]
fn a_sample_with_an_unknown_time_is_not_in_a_chart() {
    let mut agent = Agent::new();
    (agent.boot, agent.awake) = (0, 0);
    agent.run(0, 20_000, time);
    agent.reboot(70_000);
    agent.run(100_000, 120_000, time);
    let mut hub = hub_until("unknown time", &agent, 119_500);
    let answer = hub.ask(119_500, &format!("{CPU}5m"));
    is_true(&answer);
    assert_eq!(pieces(&answer), [(0, 19_000), (101_000, 119_000)]);
}

/// The hub has started again, so it knows only the rows. The request of the third one was 6 seconds late, so
/// it is in one slot with the fourth one.
#[test]
fn a_late_row_stands_at_its_time_also_without_the_memory() {
    let mut agent = Agent::new();
    agent.run(0, 60_000, time);
    let mut hub = Hub::new("late row");
    for (run, bucket) in agent.buckets() {
        let first = bucket["first_boot_ms"].as_i64().unwrap() - BOOT;
        let way = if first == 20_000 { 6_000 } else { 0 };
        hub.store_one(&agent, run, bucket, way);
    }
    let answer = hub.ask(60_000, &format!("{CPU}5m"));
    is_true(&answer);
    assert_eq!((breaks(&answer), steps(&answer)), (vec![], 5));
    assert_eq!(pieces(&answer), [(4_500, 54_500)]);
}

/// The hub has no row of the first start, only its samples.
#[test]
fn a_new_machine_that_stopped_before_its_first_step_has_a_break() {
    let mut agent = Agent::new();
    agent.run(0, 4_000, time);
    agent.start();
    agent.run(50_000, 80_000, time);
    let mut hub = Hub::new("before the first step");
    for (run, bucket) in agent.buckets() {
        if run != 9 {
            hub.store_one(&agent, run, bucket, 0);
        }
    }
    agent.samples.iter().for_each(|one| hub.see(one));
    let answer = hub.ask(79_500, &format!("{CPU}5m"));
    is_true(&answer);
    assert_eq!(breaks(&answer), [("no_data", 3_000, 50_000)]);
}

#[test]
fn a_machine_that_is_new_has_no_break() {
    let mut hub = Hub::new("new machine");
    let mut agent = Agent::new();
    agent.run(0, 60_000, |_| vec![cpu(1.0)]);
    let mut ask = |seen: std::ops::Range<usize>, now: i64| -> Vec<Vec<(String, i64, i64)>> {
        agent.samples[seen].iter().for_each(|one| hub.see(one));
        let ask = |(range, _): &(&str, i64)| {
            let answer = hub.ask(now, &format!("{CPU}{range}"));
            let breaks = breaks(&answer).into_iter();
            breaks
                .map(|(kind, from, to)| (kind.to_string(), from, to))
                .collect()
        };
        RANGES.iter().map(ask).collect()
    };
    // No step has arrived yet.
    assert!(ask(0..1, 500).iter().all(Vec::is_empty));
    assert!(ask(1..20, 19_500).iter().all(Vec::is_empty));
    // Then something is wrong, but nothing is missing before the first sample.
    let all = ask(20..40, 39_500);
    assert_eq!(all[0], []);
    let since_first = [("no_data".to_string(), 0, 39_500)];
    // A break is at least half a step long.
    assert_eq!(all[1..5], [&since_first[..]; 4]);
    assert!(all[5..].iter().all(Vec::is_empty));
}

/// After it was set back, the newest rows are in the future.
#[test]
fn a_new_clock_of_the_hub_makes_no_break() {
    for by_ms in [-600_000, -33_000, 33_000] {
        let mut hub = Hub::new("new clock");
        let mut agent = Agent::new();
        agent.run(0, 700_000, |_| vec![cpu(1.0)]);
        for (run, bucket) in agent.buckets() {
            let is_new = bucket["last_boot_ms"].as_i64() > Some(BOOT + 640_000);
            hub.store_one(&agent, run, bucket, if is_new { by_ms } else { 0 });
        }
        agent.samples[400..].iter().for_each(|one| hub.see(one));
        let mut now = at(699_500);
        now.unix_ms = now.unix_ms.saturating_add_signed(by_ms);
        for (range, _) in RANGES {
            let answer = hub.answer_at(now, &format!("{CPU}{range}")).unwrap();
            assert_eq!(breaks(&answer), [], "{by_ms} {range}");
        }
    }
}

#[test]
fn whole_numbers_are_exact() {
    let largest = (1_i64 << 53) - 1;
    let mut hub = Hub::new("whole");
    let mut agent = Agent::new();
    agent.run(0, 30_000, |ms| {
        let less = (ms / 1_000 % 2) as f64;
        vec![reading(
            "memory_used",
            "windows_memory",
            "bytes",
            largest as f64 - less,
        )]
    });
    agent.samples.iter().for_each(|one| hub.see(one));
    let ask = |hub: &mut Hub, range| hub.ask(29_000, &format!("metric=memory_used&range={range}"));
    let answer = ask(&mut hub, "5m");
    for (second, point) in answer.series[0].pieces[0].iter().enumerate() {
        let expected = Value::Whole((largest - second as i64 % 2) as u64);
        assert!(
            matches!(point, Point::Sample([_, value]) if *value == expected),
            "{point:?}"
        );
    }
    hub.store(&agent);
    let answer = ask(&mut hub, "1h");
    for point in &answer.series[0].pieces[0] {
        let Point::Step(numbers) = point else {
            panic!("it is a step");
        };
        assert!(
            numbers[1..]
                .iter()
                .all(|one| matches!(one, Value::Whole(_)))
        );
        assert_eq!(
            numbers[2..],
            [largest - 1, largest].map(|one| Value::Whole(one as u64))
        );
    }
}

#[test]
fn a_measured_and_an_estimated_value_are_two_lines() {
    let mut hub = Hub::new("status");
    let mut agent = Agent::new();
    agent.run(0, 60_000, |ms| {
        let status = if ms < 30_000 { "measured" } else { "estimated" };
        vec![Reading { status, ..cpu(1.0) }]
    });
    agent.samples.iter().for_each(|one| hub.see(one));
    hub.store(&agent);
    for (range, _) in RANGES {
        let answer = hub.ask(59_500, &format!("{CPU}{range}"));
        let lines = answer
            .series
            .iter()
            .map(|one| (&*one.status, one.pieces.len()));
        let lines: Vec<_> = lines.collect();
        assert_eq!(lines, [("estimated", 1), ("measured", 1)], "{range}");
    }
}

#[test]
fn a_short_range_leaves_out_older_samples() {
    let mut hub = Hub::new("older");
    let mut agent = Agent::new();
    agent.run(0, 300_000, time);
    agent.samples.iter().for_each(|one| hub.see(one));
    let answer = hub.ask(299_500, &format!("{CPU}1m"));
    assert_eq!(answer.from_ms as i64 - START, 230_000);
    assert_eq!(pieces(&answer), [(230_000, 299_000)]);
    is_true(&answer);
}

/// No row says it yet, so only the samples show both holes.
#[test]
fn the_newest_holes_are_there_before_the_next_row() {
    let mut hub = Hub::new("newest holes");
    let mut agent = Agent::new();
    agent.run(0, 60_000, |ms| {
        let is_gone = (38_000..50_000).contains(&ms);
        let board = board(100.0);
        vec![if is_gone { failed(board) } else { board }]
    });
    agent.samples[..30].iter().for_each(|one| hub.see(one));
    hub.store(&agent);
    hub.run("DELETE FROM buckets WHERE t >= 1800000030; DELETE FROM p10 WHERE t >= 1800000030;");
    // The hub gets nothing for 8 seconds.
    agent.samples[37..56].iter().for_each(|one| hub.see(one));
    let answer = hub.ask(55_500, "metric=board_power&range=5m");
    // Only the first one is a break of the machine.
    assert_eq!(breaks(&answer), [("no_data", 29_000, 37_000)]);
    let expected = [(0, 29_000), (37_000, 37_000), (50_000, 55_000)];
    assert_eq!(pieces(&answer), expected);
}

#[test]
fn an_answer_has_32_series_at_most_also_from_memory() {
    const SOURCES: [&str; 33] = [
        "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r",
        "s", "t", "u", "v", "w", "x", "y", "z", "a1", "b1", "c1", "d1", "e1", "f1", "g1",
    ];
    let mut hub = Hub::new("series in memory");
    let mut agent = Agent::new();
    agent.run(0, 33_000, |ms| {
        let source = SOURCES[(ms / 1_000) as usize];
        vec![Reading { source, ..cpu(1.0) }]
    });
    agent.samples[..32].iter().for_each(|one| hub.see(one));
    let answer = hub.ask(33_000, &format!("{CPU}5m"));
    assert_eq!(answer.series.len(), 32);
    hub.see(&agent.samples[32]);
    assert_eq!(hub.answer(33_000, &format!("{CPU}5m")), None);
}

/// The computer sleeps for some seconds, and one step has samples from before and after it.
#[test]
fn a_short_sleep_inside_of_a_bucket_is_a_break() {
    let mut hub = Hub::new("short sleep");
    let mut agent = Agent::new();
    agent.run(0, 21_000, time);
    agent.sleep(7_000);
    agent.run(28_000, 60_000, time);
    hub.store(&agent);
    for in_memory in [false, true] {
        if in_memory {
            agent.samples.iter().for_each(|one| hub.see(one));
        }
        let answer = hub.ask(60_000, &format!("{CPU}5m"));
        let [("asleep", from, to)] = breaks(&answer)[..] else {
            panic!("{:?}", answer.breaks);
        };
        assert_eq!(to - from, 8_000);
        assert_eq!(pieces(&answer).len(), 2);
        if in_memory {
            // Then the hub also knows where it was.
            assert_eq!((from, pieces(&answer)[0].1), (20_000, 20_000));
        }
    }
}

/// Each part fails twice, but never together. The hub missed nothing.
#[test]
fn watts_that_failed_stay_out_of_a_chart_in_seconds() {
    let mut agent = Agent::new();
    agent.run(0, 60_000, |ms| {
        let one = |fails: [i64; 2], one| match fails.contains(&(ms / 1_000 % 10)) {
            true => failed(one),
            false => one,
        };
        vec![one([2, 3], processor(40.0)), one([6, 7], board(100.0))]
    });
    let mut hub = hub_until("failed watts", &agent, 59_000);
    let answer = hub.ask(59_000, &format!("{POWER}5m"));
    assert_eq!((steps(&answer), answer.series[0].pieces.len()), (0, 1));
    assert_eq!(answer.series[0].pieces[0].len(), 36);
}

#[test]
fn a_value_that_was_kept_is_no_new_point() {
    let mut hub = Hub::new("kept");
    let mut agent = Agent::new();
    agent.run(0, 300_000, |ms| {
        let one = cpu((ms / 1_000) as f64 / 4.0);
        vec![match ms {
            // Three reads fail, and later the collector has nothing new three times.
            10_000..13_000 => failed(one),
            20_000..24_000 => Reading {
                value: Some(5.0),
                age: ms - 20_000,
                ..one
            },
            _ => one,
        }]
    });
    for sample in &agent.samples {
        hub.see(sample);
        // The same request again.
        hub.see(sample);
    }
    // An old one that was on its way for long.
    hub.see_late(&agent.samples[280], 18_000, 0);
    let answer = hub.ask(299_000, &format!("{CPU}5m"));
    let points = answer.series[0].pieces.iter().flatten();
    let points: Vec<_> = points.map(|point| place(&answer, point)).collect();
    let expected = (0..300).filter(|s| !(10..13).contains(s) && !(21..24).contains(s));
    let expected: Vec<_> = expected.map(|s| (s * 1_000, s as f64 / 4.0)).collect();
    assert_eq!(points, expected);
    assert_eq!(answer.series[0].pieces.len(), 1);
}

#[test]
fn the_time_of_a_value_survives_a_new_clock_of_the_hub() {
    let mut hub = Hub::new("clock");
    let mut agent = Agent::new();
    agent.run(0, 60_000, |_| vec![cpu(1.0)]);
    agent.samples.iter().for_each(|sample| hub.see(sample));
    for by_ms in [-HOUR, -30_000, 30_000, HOUR] {
        let mut now = at(60_000);
        now.unix_ms = now.unix_ms.saturating_add_signed(by_ms);
        let answer = hub.answer_at(now, &format!("{CPU}2m")).unwrap();
        check(&answer);
        let expected = (by_ms, by_ms + 59_000);
        assert_eq!(pieces(&answer), [expected], "{by_ms}");
    }
}

/// The card comes 20 minutes later than the processor.
#[test]
fn the_watts_have_one_scope_and_need_every_part() {
    let mut hub = Hub::new("power");
    let mut agent = Agent::new();
    agent.run(0, 2_400_000, |ms| {
        let mut all = vec![cpu(1.0), processor(40.0)];
        // It fails in one of two reads.
        let board = board(100.0 + (ms / 1_000 % 2) as f64);
        if ms >= 1_200_000 {
            all.push(if ms % 4_000 == 0 {
                failed(board)
            } else {
                board
            });
        }
        all
    });
    hub.store(&agent);
    let ask = |hub: &mut Hub, now, range: &str| {
        let answer = hub.ask(now, &format!("{POWER}{range}"));
        assert_eq!(answer.series.len(), 1, "{range}");
        let one = &answer.series[0];
        assert_eq!((&*one.metric, &*one.unit), ("power", "watts"));
        assert_eq!((&one.gpu, &*one.status), (&None, "estimated"));
        answer
    };
    for (range, step) in &RANGES[1..6] {
        let answer = ask(&mut hub, 2_400_000, range);
        let one = &answer.series[0];
        assert_eq!(one.scope.as_deref(), Some("processor_and_gpus"), "{range}");
        assert_eq!(one.sources, ["windows_nvml", "windows_pdh"]);
        // Only from the time on when both were there.
        let expected = (1_200_000 + step / 2, 2_400_000 - step / 2);
        assert_eq!(pieces(&answer), [expected], "{range}");
        let values = one.pieces.iter().flatten();
        assert!(values.clone().all(|one| matches!(one, Point::Sample(_))));
        // 40 W and the average of the good reads: 15 of 100 W and 101 W.
        for value in values.map(|point| place(&answer, point).1) {
            assert!((140.0..=141.0).contains(&value), "{range} {value}");
        }
    }
    // Before the card there is only the processor, and then its limits are known.
    let answer = ask(&mut hub, 1_190_000, "5m");
    assert_eq!(answer.series[0].scope.as_deref(), Some("processor"));
    let Point::Step([_, value, lowest, highest]) = answer.series[0].pieces[0][0] else {
        panic!("one part has limits");
    };
    assert_eq!([value, lowest, highest], [Value::Whole(40); 3]);

    // In seconds a point also needs both.
    let samples = agent.samples.iter();
    let samples = samples.filter(|one| (1_190_000..1_220_000).contains(&one.ms));
    samples.for_each(|one| hub.see(one));
    hub.run("DELETE FROM p10");
    let answer = ask(&mut hub, 1_219_000, "5m");
    let points: Vec<_> = answer.series[0].pieces.iter().flatten().collect();
    let points: Vec<_> = points.iter().map(|one| place(&answer, one)).collect();
    let expected = (1_200..1_220).filter(|s| s % 4 != 0);
    let expected: Vec<_> = expected
        .map(|s| (s * 1_000, 140.0 + (s % 2) as f64))
        .collect();
    assert_eq!(points, expected);
}

#[test]
fn the_largest_scope_is_the_only_one() {
    let watts = |metric, value| reading(metric, "macos_smc", "watts", value);
    let gpu = |metric, value| Reading {
        gpu: CARD,
        ..watts(metric, value)
    };
    let cases = [
        (
            vec![watts("system_power", 30.0), watts("chip_power", 20.0)],
            "machine",
            30.0,
            "measured",
        ),
        (
            vec![watts("chip_power", 20.0), processor(9.0)],
            "chip",
            20.0,
            "estimated",
        ),
        (
            vec![processor(9.0), watts("cpu_power", 5.0)],
            "processor",
            9.0,
            "estimated",
        ),
        (
            vec![gpu("board_power", 90.0), gpu("core_power", 60.0)],
            "gpus",
            90.0,
            "estimated",
        ),
    ];
    for (readings, scope, value, status) in cases {
        let mut hub = Hub::new("scope");
        let mut agent = Agent::new();
        agent.run(0, 60_000, |ms| match ms {
            // The one of the whole machine fails later, and nothing smaller takes its place.
            30_000.. => [&[failed(readings[0])][..], &readings[1..]].concat(),
            _ => readings.clone(),
        });
        hub.store(&agent);
        for in_memory in [false, true] {
            if in_memory {
                hub.run("DELETE FROM p10; DELETE FROM p300; DELETE FROM series;");
                agent.samples.iter().for_each(|one| hub.see(one));
            }
            let ranges = if in_memory {
                &["5m"][..]
            } else {
                &["5m", "1h"]
            };
            for range in ranges {
                let answer = hub.ask(60_000, &format!("{POWER}{range}"));
                let [one] = &answer.series[..] else {
                    panic!("{scope} {range} {:?}", answer.series);
                };
                assert_eq!(one.scope.as_deref(), Some(scope));
                assert_eq!(one.status, status);
                let mut points = one.pieces.iter().flatten();
                assert!(points.all(|point| {
                    let (ms, watts) = place(&answer, point);
                    ms < 30_000 && watts == value
                }));
            }
        }
    }
    let mut hub = Hub::new("scope");
    let mut agent = Agent::new();
    agent.run(0, 60_000, |_| vec![cpu(1.0), watts("cpu_power", 5.0)]);
    hub.store(&agent);
    assert_eq!(hub.ask(60_000, &format!("{POWER}1h")).series, []);
}

/// In a step with two sources of a part, only the one with more samples counts.
#[test]
fn a_part_with_two_sources_counts_once() {
    for (change, expected) in [(33_000, [3, 3]), (37_000, [4, 2])] {
        let mut hub = Hub::new("two sources");
        let mut agent = Agent::new();
        agent.run(0, 60_000, |ms| {
            let is_other = ms >= change;
            vec![Reading {
                source: if is_other { "source_b" } else { "source_a" },
                ..processor(40.0)
            }]
        });
        hub.store(&agent);
        let answer = hub.ask(60_000, &format!("{POWER}1h"));
        let sources: Vec<_> = answer.series.iter().map(|one| &one.sources[..]).collect();
        assert_eq!(sources, [["source_a"], ["source_b"]]);
        let points = answer.series.iter().map(|one| one.pieces[0].len());
        assert_eq!(points.collect::<Vec<_>>(), expected);
        let points = answer.series.iter().flat_map(|one| &one.pieces[0]);
        assert!(points.into_iter().all(|one| place(&answer, one).1 == 40.0));
    }
}

/// Rows for so many series, each in every slot of 33 hours.
fn many_series(hub: &Hub, count: i64) {
    let last = START / 1_000 - 10;
    hub.run(&format!(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {count})
         INSERT INTO series SELECT i, 1, 'core_power', 'card ' || i, 'windows_nvml', 'watts', 'measured'
           FROM n;
         WITH RECURSIVE slot(t) AS (SELECT {last} UNION ALL SELECT t - 120 FROM slot WHERE t > {last} - 118700)
         INSERT INTO p10 SELECT t, id, 10, 1234.5, 100.25, 199.75 FROM slot, series ORDER BY 1, 2;
         INSERT INTO p300 SELECT DISTINCT t / 300 * 300, series, 10, 1234.5, 100.25, 199.75 FROM p10;"
    ));
}

#[test]
fn an_answer_has_32_series_at_most() {
    let mut hub = Hub::new("series");
    many_series(&hub, 32);
    let answer = hub.ask(0, "metric=core_power&range=33h");
    assert_eq!(answer.series.len(), 32);
    let points: usize = answer
        .series
        .iter()
        .flat_map(|one| &one.pieces)
        .map(Vec::len)
        .sum();
    // With one hole in every step. That is the longest text for a point.
    assert_eq!(points, 32 * 990);
    let text = serde_json::to_vec(&answer).unwrap();
    assert!(text.len() < 2_500_000, "{} bytes", text.len());

    // One more in this time is too many. One from another time does not count.
    let more =
        "INSERT INTO series VALUES (99, 1, 'core_power', 'other', 'other', 'watts', 'measured');";
    hub.run(more);
    assert_eq!(hub.ask(0, "metric=core_power&range=33h").series.len(), 32);
    hub.run("INSERT INTO p300 VALUES (1799999700, 99, 1, 1, 1, 1)");
    assert_eq!(hub.answer(0, "metric=core_power&range=33h"), None);
    // Another metric of the same machine still has its answer.
    assert!(hub.answer(0, &format!("{CPU}33h")).is_some());
}

#[test]
fn an_answer_has_the_newest_1000_breaks() {
    let mut hub = Hub::new("breaks");
    // An agent that starts again every 60 seconds.
    let first = START / 1_000 - 1_100 * 60;
    hub.run(&format!(
        "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 1099)
         INSERT INTO buckets SELECT 1, 'run ' || i, 1, 1, 1, {first} + i * 60, ({first} + i * 60) * 1000,
           i * 60000, i * 60000, i * 60000, i * 60000, 0, 0, 0 FROM n;
         INSERT INTO series VALUES (1, 1, 'cpu_usage', '', 'a', 'percent', 'measured');
         INSERT INTO p10 SELECT t, 1, 1, 1, 1, 1 FROM buckets;"
    ));
    let answer = hub.ask(0, &format!("{CPU}33h"));
    // 1,099 between the starts, and the time after the last one.
    assert_eq!(answer.breaks.len(), 1_000);
    assert_eq!(answer.breaks[999].kind, "no_data");
    assert_eq!(answer.breaks[998].kind, "stopped");
    assert!(answer.breaks.is_sorted_by_key(|hole| hole.from_ms));
    // The line also ends at the ones that the answer leaves out.
    assert_eq!(answer.series[0].pieces.len(), 550);
}

#[test]
fn a_hostile_machine_breaks_no_answer() {
    let mut hub = Hub::new("hostile");
    let largest = (1_i64 << 53) - 1;
    let buckets = [
        (1, 0, largest, 0, 0),
        (2, largest, largest, largest, largest),
    ];
    for (seq, first, last, step, paused) in buckets {
        let bucket = json!({
            "first_seq": seq, "last_seq": seq, "n": 1, "first_boot_ms": first, "last_boot_ms": last,
            "first_awake_ms": largest - first, "last_awake_ms": largest, "max_step_ms": step,
            "max_wake_step_ms": step, "paused_ms": paused,
            "series": [{"metric": "cpu_usage", "source": "\u{1f600}".repeat(16), "unit": "u".repeat(5000),
                "status": "measured", "n": 1, "sum": 1e300, "min": -1e300, "max": 1e300}],
        });
        let mut request = request(1, largest, &[bucket]);
        request["live"]["taken_at_unix_ms"] = json!(largest);
        store(&mut hub.db, 1, START as u64, &checked(&request)).unwrap();
        hub.fleet.take(1, at(0), &checked(&request));
    }
    for (range, _) in RANGES {
        let answer = hub.ask(1_000, &format!("metric=power&{CPU}{range}"));
        let text = serde_json::to_string(&answer).unwrap();
        assert!(text.len() < 3_000, "{range} {} bytes", text.len());
        assert_eq!(serde_json::from_str::<History>(&text).unwrap(), answer);
    }
}

#[test]
fn the_history_of_another_machine_stays_out() {
    let mut hub = Hub::new("others");
    let mut agent = Agent::new();
    agent.run(0, 60_000, |_| vec![cpu(1.0)]);
    hub.store(&agent);
    hub.run("INSERT INTO nodes(id, node_id, name) VALUES (2, 'b', 'Other')");
    let add = "INSERT INTO series VALUES (99, 2, 'cpu_usage', '', ?1, 'percent', 'measured')";
    hub.db.execute(add, params!["windows_pdh"]).unwrap();
    hub.run("INSERT INTO p10 SELECT t, 99, 1, 99, 99, 99 FROM p10");
    hub.run("INSERT INTO buckets SELECT 2, 'x', first_seq, last_seq, n, t, first_ms + 7000, first_boot_ms,
        last_boot_ms, first_awake_ms, last_awake_ms, 9000, 0, 0 FROM buckets");
    let answer = hub.ask(60_000, &format!("{CPU}1h"));
    assert_eq!((answer.series.len(), breaks(&answer)), (1, vec![]));
    let values: BTreeSet<_> = answer.series[0].pieces[0]
        .iter()
        .map(|point| place(&answer, point).1 as i64)
        .collect();
    assert_eq!(values, [1].into());
}

/// A PC with one sample every 5 seconds. The hub has started 30 seconds ago, and somebody paused the
/// agent before that.
#[test]
fn the_frozen_answer_is_exactly_what_the_hub_says() {
    let mut hub = Hub::new("frozen");
    let mut agent = Agent::new();
    let readings = |ms: i64| {
        let seconds = ms as f64 / 1_000.0;
        let usage = cpu(10.0 + seconds / 7.0);
        let is_bad = ms == 50_000;
        let card = board(120.0 + seconds);
        vec![
            usage,
            processor(60.0),
            if is_bad { failed(card) } else { card },
        ]
    };
    for ms in (0..15_000).step_by(5_000) {
        agent.sample(ms, &readings(ms));
    }
    agent.paused = 12_000;
    for ms in (25_000..60_000).step_by(5_000) {
        agent.sample(ms, &readings(ms));
    }
    let buckets = agent.buckets();
    for (run, bucket) in &buckets[..buckets.len() - 1] {
        hub.store_one(&agent, *run, bucket.clone(), 0);
    }
    let samples = agent.samples.iter();
    samples
        .filter(|one| one.ms >= 30_000)
        .for_each(|one| hub.see(one));
    let answer = hub.ask(59_500, "metric=cpu_usage&metric=power&range=1m");
    let text = serde_json::to_string_pretty(&answer).unwrap();
    // Compare by line, because Git can check the file out with other line ends.
    let lines = |text: &str| text.lines().map(String::from).collect::<Vec<_>>();
    assert_eq!(lines(&text), lines(FROZEN), "{text}");
    let read: History = serde_json::from_str(FROZEN).unwrap();
    assert_eq!(read, answer);
}
