use rusqlite::{Connection, OpenFlags, params};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use t3th3r_hub::database::{OpenError, delete_old, open, open_and_migrate};
use t3th3r_hub::ingest::{Lost, store};
use t3th3r_proto::v2::{Agg, Ingest, MAX_WHOLE};

/// Six buckets of one run: a start, a pause of 30 seconds and a sleep of 10 minutes.
const EXAMPLE: &str = include_str!("../../proto/tests/fixtures/ingest-v2.json");
/// The clock of the hub when the example arrives. By this clock, the boot clock of the machine
/// began at 1,700,044,607,030.
const ARRIVED: u64 = 1_700_050_270_050;
/// 12:00:00 of that day in seconds.
const NOON: i64 = 1_700_049_600;
const HOUR: i64 = 3_600;
const DAY: i64 = 24 * HOUR;
/// Everything was stored.
const NOTHING: Lost = lost(0, 0);

const fn lost(buckets: u64, series: u64) -> Lost {
    Lost { buckets, series }
}

/// The database of one test, with two machines in it. Its folder goes away at the end.
struct Hub {
    folder: PathBuf,
    db: Connection,
}

const FIRST: i64 = 1;
const SECOND: i64 = 2;

impl Hub {
    fn new(test: &str) -> Self {
        // A name that is hard to quote.
        let name = format!("t3th3r hub & {test} {}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(&folder).unwrap();
        File::create(folder.join("hub.db")).unwrap();
        let db = open_and_migrate(&folder.join("hub.db")).unwrap();
        let add = "INSERT INTO nodes(id, node_id, name) VALUES (?1, ?2, ?3)";
        db.execute(add, params![FIRST, "a", "First"]).unwrap();
        db.execute(add, params![SECOND, "b", "Second"]).unwrap();
        Self { folder, db }
    }

    /// Stores a request that arrives with the example, and gives the number of rejected buckets.
    fn store(&mut self, ingest: &Ingest) -> u64 {
        self.store_all(ingest).buckets
    }

    fn store_all(&mut self, ingest: &Ingest) -> Lost {
        store(&mut self.db, FIRST, ARRIVED, ingest).unwrap()
    }

    /// The rows of a query, as text.
    fn rows(&self, query: &str) -> Vec<String> {
        rows(&self.db, query)
    }

    fn count(&self, table: &str) -> i64 {
        let query = format!("SELECT count(*) FROM {table}");
        self.db.query_row(&query, [], |row| row.get(0)).unwrap()
    }

    /// Everything that a repeated bucket could change.
    fn stored(&self) -> [Vec<String>; 4] {
        ["buckets", "series", "p10", "p300"]
            .map(|table| self.rows(&format!("SELECT * FROM {table} ORDER BY 1, 2, 3")))
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        // Windows cannot delete a file that is still open.
        self.db = Connection::open_in_memory().unwrap();
        let _ = fs::remove_dir_all(&self.folder);
    }
}

fn rows(db: &Connection, query: &str) -> Vec<String> {
    use rusqlite::types::Value;
    let mut query = db.prepare(query).unwrap();
    let columns = query.column_count();
    let row = |row: &rusqlite::Row| {
        let value = |column| -> rusqlite::Result<String> {
            Ok(match row.get(column)? {
                Value::Integer(number) => number.to_string(),
                Value::Real(number) => format!("{number:?}"),
                Value::Text(text) => text,
                other => format!("{other:?}"),
            })
        };
        let values = (0..columns).map(value).collect::<Result<Vec<_>, _>>()?;
        Ok(values.join(" "))
    };
    let rows = query.query_map([], row).unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}

fn example() -> Ingest {
    Ingest::read(EXAMPLE.as_bytes()).unwrap().0
}

/// Only the first bucket of the example: three samples from 12:00:07 to 12:00:09.
fn one_bucket() -> Ingest {
    let mut ingest = example();
    ingest.buckets.truncate(1);
    ingest
}

#[test]
fn every_column_of_the_example_is_right() {
    let mut hub = Hub::new("example");
    assert_eq!(hub.store(&example()), 0);
    let run = "00000000000000000000000000000001";
    assert_eq!(
        hub.rows("SELECT * FROM buckets ORDER BY first_seq"),
        [
            "1 3 3 1700049600 1700049607030 5000000 5002000 3000000 3002000 1000 0 0",
            "4 13 10 1700049610 1700049610030 5003000 5012000 3003000 3012000 1000 0 0",
            "14 15 2 1700049620 1700049620030 5013000 5014000 3013000 3014000 1000 0 0",
            "16 23 8 1700049650 1700049652030 5045000 5052000 3045000 3052000 1000 0 30000",
            "24 26 3 1700049660 1700049660030 5053000 5055000 3053000 3055000 1000 0 0",
            "27 33 7 1700050260 1700050263030 5656000 5662000 3056000 3062000 1000 1000 0",
        ]
        .map(|row| format!("{FIRST} {run} {row}"))
    );
    assert_eq!(
        hub.rows("SELECT node, metric, gpu, source, unit, status FROM series ORDER BY metric"),
        [
            "1 core_power apple macos_ioreport watts estimated",
            "1 cpu_usage  mach_cpu percent measured",
            "1 memory_used  mach_vm bytes estimated",
        ]
    );
    let of_cpu = |table| {
        let columns = "SELECT t, n, sum, lo, hi";
        hub.rows(&format!(
            "{columns} FROM {table} JOIN series ON id = series WHERE metric = 'cpu_usage'"
        ))
    };
    assert_eq!(
        of_cpu("p10"),
        [
            "1700049600 3 37.5 10.0 14.0",
            "1700049610 10 202.5 3.5 91.0",
            "1700049620 2 16.0 7.5 8.5",
            "1700049650 7 350.0 31.0 62.5",
            "1700049660 3 121.5 40.0 41.0",
            "1700050260 6 34.5 5.0 9.25",
        ]
    );
    // The first five rows, and the row after the sleep.
    assert_eq!(
        of_cpu("p300"),
        ["1700049600 25 727.5 3.5 91.0", "1700050200 6 34.5 5.0 9.25"]
    );
}

#[test]
fn the_middle_of_a_bucket_decides_its_slot() {
    let mut hub = Hub::new("middle");
    let mut ingest = example();
    // From 12:00:10.030 to 12:00:19.030, so the middle is at 12:00:14.530.
    ingest.buckets = vec![ingest.buckets[1].clone()];
    for (run, (shift, slot)) in [(-4_531, 0), (-4_530, 10), (5_469, 10), (5_470, 20)]
        .into_iter()
        .enumerate()
    {
        ingest.live.run_id = run.to_string();
        let arrived = (ARRIVED as i64 + shift) as u64;
        assert_eq!(store(&mut hub.db, FIRST, arrived, &ingest), Ok(NOTHING));
        let query = format!("SELECT t FROM buckets WHERE run_id = '{run}'");
        assert_eq!(hub.rows(&query), [(NOON + slot).to_string()], "{shift}");
    }
}

#[test]
fn a_late_request_swaps_the_times_but_not_the_order() {
    let mut hub = Hub::new("late");
    let mut next = example();
    next.buckets.truncate(2);
    let mut late = next.clone();
    late.buckets.truncate(1);
    next.buckets.remove(0);
    late.sent_boot_ms = 5_010_000;
    next.sent_boot_ms = 5_013_000;
    let origin = ARRIVED - example().sent_boot_ms;
    let delay = 25_000;
    store(&mut hub.db, FIRST, origin + 5_013_000, &next).unwrap();
    store(&mut hub.db, FIRST, origin + 5_010_000 + delay, &late).unwrap();
    let query = "SELECT first_seq, first_ms FROM buckets ORDER BY";
    let (first, second) = ("1 1700049632030", "4 1700049610030");
    assert_eq!(hub.rows(&format!("{query} first_seq")), [first, second]);
    assert_eq!(hub.rows(&format!("{query} first_ms")), [second, first]);
}

#[test]
fn a_repeated_bucket_counts_once() {
    let mut hub = Hub::new("repeat");
    // The same bucket twice in one request.
    let mut twice = one_bucket();
    twice.buckets.push(twice.buckets[0].clone());
    assert_eq!(hub.store(&twice), 0);
    assert_eq!(hub.rows("SELECT DISTINCT n FROM p10"), ["3"]);
    assert_eq!(hub.rows("SELECT DISTINCT n FROM p300"), ["3"]);
    assert_eq!(hub.count("buckets"), 1);

    // And in another request, which was slow enough for another slot.
    let before = hub.stored();
    let ingest = one_bucket();
    assert_eq!(
        store(&mut hub.db, FIRST, ARRIVED + 30_000, &ingest),
        Ok(NOTHING)
    );
    assert_eq!(hub.stored(), before);

    // Another machine can have the same numbers.
    assert_eq!(store(&mut hub.db, SECOND, ARRIVED, &ingest), Ok(NOTHING));
    assert_eq!((hub.count("buckets"), hub.count("series")), (2, 6));
}

#[test]
fn two_runs_in_one_slot_are_added_up() {
    let mut hub = Hub::new("two runs");
    hub.store(&one_bucket());
    let mut other = one_bucket();
    other.live.run_id = "2".into();
    other.buckets[0].series.truncate(1);
    let Agg {
        n, sum, min, max, ..
    } = &mut other.buckets[0].series[0];
    (*n, *sum, *min, *max) = (2, 30.0, 9.0, 21.0);
    hub.store(&other);
    for table in ["p10", "p300"] {
        let query = format!("SELECT t, n, sum, lo, hi FROM {table} WHERE series = 1");
        assert_eq!(hub.rows(&query), ["1700049600 5 67.5 9.0 21.0"], "{table}");
    }
}

#[test]
fn each_rule_for_a_bucket_ends_at_its_limit() {
    let mut hub = Hub::new("rules");
    let mut runs = 0;
    let mut check = |rule: &str, good: fn(&mut Ingest), bad: fn(&mut Ingest)| {
        for (change, rejected) in [(good, 0), (bad, 1)] {
            let mut ingest = one_bucket();
            runs += 1;
            ingest.live.run_id = runs.to_string();
            change(&mut ingest);
            let before = hub.count("buckets");
            assert_eq!(hub.store(&ingest), rejected, "{rule}");
            let added = hub.count("buckets") - before;
            assert_eq!(added, 1 - rejected as i64, "{rule}");
        }
    };
    check(
        "first_seq begins at 1",
        |i| (i.buckets[0].first_seq, i.buckets[0].last_seq) = (1, 3),
        |i| (i.buckets[0].first_seq, i.buckets[0].last_seq) = (0, 2),
    );
    check(
        "n is the number of samples",
        |i| i.buckets[0].last_seq = 3,
        |i| i.buckets[0].last_seq = 4,
    );
    check(
        "no hole and no repeat",
        |i| i.buckets[0].n = 3,
        |i| i.buckets[0].n = 4,
    );
    check(
        "at least one sample",
        |i| (i.buckets[0].last_seq, i.buckets[0].n) = (1, 1),
        |i| {
            (
                i.buckets[0].first_seq,
                i.buckets[0].last_seq,
                i.buckets[0].n,
            ) = (2, 1, 0)
        },
    );
    check(
        "seq is a whole number of a browser",
        |i| (i.buckets[0].first_seq, i.buckets[0].last_seq) = (MAX_WHOLE - 2, MAX_WHOLE),
        |i| (i.buckets[0].first_seq, i.buckets[0].last_seq) = (MAX_WHOLE - 1, MAX_WHOLE + 1),
    );
    check(
        "the boot clock does not go back",
        |i| i.buckets[0].last_boot_ms = i.buckets[0].first_boot_ms,
        |i| i.buckets[0].last_boot_ms = i.buckets[0].first_boot_ms - 1,
    );
    check(
        "the awake clock does not go back",
        |i| i.buckets[0].last_awake_ms = i.buckets[0].first_awake_ms,
        |i| i.buckets[0].last_awake_ms = i.buckets[0].first_awake_ms - 1,
    );
    check(
        "no sample after the request",
        |i| i.sent_boot_ms = i.buckets[0].last_boot_ms,
        |i| i.sent_boot_ms = i.buckets[0].last_boot_ms - 1,
    );
    check(
        "last_awake_ms",
        |i| i.buckets[0].last_awake_ms = MAX_WHOLE,
        |i| i.buckets[0].last_awake_ms = MAX_WHOLE + 1,
    );
    check(
        "max_step_ms",
        |i| i.buckets[0].max_step_ms = MAX_WHOLE,
        |i| i.buckets[0].max_step_ms = MAX_WHOLE + 1,
    );
    check(
        "max_wake_step_ms",
        |i| i.buckets[0].max_wake_step_ms = MAX_WHOLE,
        |i| i.buckets[0].max_wake_step_ms = u64::MAX,
    );
    check(
        "paused_ms",
        |i| i.buckets[0].paused_ms = MAX_WHOLE,
        |i| i.buckets[0].paused_ms = MAX_WHOLE + 1,
    );
    check(
        "sent_boot_ms",
        |i| {
            i.sent_boot_ms = MAX_WHOLE;
            i.buckets[0].first_boot_ms = MAX_WHOLE - 2_000;
            i.buckets[0].last_boot_ms = MAX_WHOLE;
        },
        |i| {
            i.sent_boot_ms = MAX_WHOLE + 1;
            i.buckets[0].first_boot_ms = MAX_WHOLE - 2_000;
            i.buckets[0].last_boot_ms = MAX_WHOLE;
        },
    );
    check(
        "the longest run_id",
        |i| i.live.run_id = "é".repeat(64),
        |i| i.live.run_id = "é".repeat(65),
    );
    check(
        "the shortest run_id",
        |i| i.live.run_id = "é".into(),
        |i| i.live.run_id.clear(),
    );
}

#[test]
fn a_clock_tick_between_the_two_clocks_is_no_error() {
    let mut hub = Hub::new("tick");
    let mut ingest = one_bucket();
    // The awake clock was read first, and then both moved by 16 ms.
    ingest.buckets[0].first_awake_ms -= 16;
    assert_eq!(hub.store(&ingest), 0);
    assert_eq!(
        hub.rows(
            "SELECT last_boot_ms - first_boot_ms, last_awake_ms - first_awake_ms FROM buckets"
        ),
        ["2000 2016"]
    );
}

#[test]
fn the_wall_clock_of_the_machine_moves_nothing() {
    let mut hub = Hub::new("wall clock");
    let days = 3 * DAY as u64 * 1_000;
    let sent = example().sent_at_unix_ms;
    for (run, sent_at) in [sent - days, sent, sent + days].into_iter().enumerate() {
        let mut ingest = one_bucket();
        ingest.live.run_id = run.to_string();
        ingest.sent_at_unix_ms = sent_at;
        ingest.live.taken_at_unix_ms = sent_at;
        assert_eq!(hub.store(&ingest), 0);
    }
    assert_eq!(hub.count("buckets"), 3);
    assert_eq!(
        hub.rows("SELECT DISTINCT t, first_ms FROM buckets"),
        ["1700049600 1700049607030"]
    );
}

#[test]
fn a_bucket_of_seven_days_ago_never_counts_twice() {
    let mut hub = Hub::new("seven days");
    let week = 7 * DAY as u64 * 1_000;
    let mut ingest = one_bucket();
    // The middle of the bucket is exactly the begin of a slot, a week before the request.
    let middle = ingest.buckets[0].first_boot_ms + 1_000;
    let arrived = NOON as u64 * 1_000 + week;
    ingest.sent_boot_ms = middle + week;
    assert_eq!(store(&mut hub.db, FIRST, arrived, &ingest), Ok(NOTHING));
    assert_eq!(hub.rows("SELECT t FROM buckets"), [NOON.to_string()]);

    let before = hub.stored();
    delete_old(&hub.db, arrived).unwrap();
    assert_eq!(store(&mut hub.db, FIRST, arrived, &ingest), Ok(NOTHING));
    assert_eq!(hub.stored(), before);

    // One millisecond later it is too old.
    ingest.sent_boot_ms += 1;
    assert_eq!(
        store(&mut hub.db, FIRST, arrived + 1, &ingest),
        Ok(lost(1, 0))
    );
    // Its row in p10 goes in the next second, but its key stays for another day.
    let later = |seconds: u64| arrived + seconds * 1_000;
    delete_old(&hub.db, later(1)).unwrap();
    assert_eq!((hub.count("p10"), hub.count("p300")), (0, 3));
    delete_old(&hub.db, later(86_400)).unwrap();
    assert_eq!(hub.count("buckets"), 1);
    delete_old(&hub.db, later(86_401)).unwrap();
    assert_eq!((hub.count("buckets"), hub.count("p300")), (0, 3));
}

/// Fills all three tables with one row for each 5 minutes from `from` to `to`.
fn fill(db: &Connection, from: i64, to: i64) {
    let times = format!(
        "WITH RECURSIVE times(t) AS
         (VALUES ({from}) UNION ALL SELECT t + 300 FROM times WHERE t + 300 < {to})"
    );
    db.execute_batch(&format!(
        "{times} INSERT INTO buckets
           SELECT 1, 'fill', t, t, 1, t, t * 1000, 0, 0, 0, 0, 0, 0, 0 FROM times;
         {times} INSERT INTO p10 SELECT t, 1, 1, 1.0, 1.0, 1.0 FROM times;
         {times} INSERT INTO p300 SELECT t, 1, 1, 1.0, 1.0, 1.0 FROM times;"
    ))
    .unwrap();
}

#[test]
fn a_wrong_clock_of_the_hub_deletes_two_hours_at_most() {
    let hub = Hub::new("wrong clock");
    fill(&hub.db, NOON, NOON + 5 * HOUR);
    let oldest = |hub: &Hub| {
        ["buckets", "p10", "p300"].map(|table| {
            let query = format!("SELECT min(t) - {NOON} FROM {table}");
            hub.db
                .query_row(&query, [], |row| row.get::<_, i64>(0))
                .unwrap()
        })
    };
    let now = (NOON + 5 * HOUR) as u64 * 1_000;
    let years = 10 * 365 * DAY as u64 * 1_000;
    delete_old(&hub.db, now + years).unwrap();
    assert_eq!(oldest(&hub), [2 * HOUR; 3]);
    // With the right clock again, nothing more goes.
    delete_old(&hub.db, now).unwrap();
    assert_eq!(oldest(&hub), [2 * HOUR; 3]);
}

#[test]
fn each_table_keeps_its_own_time() {
    let hub = Hub::new("retention");
    for days in [7, 8, 400] {
        fill(&hub.db, NOON - days * DAY - 300, NOON - days * DAY + 300);
    }
    // One pass for the two oldest hours, and one for each of the later groups.
    for _ in 0..3 {
        delete_old(&hub.db, NOON as u64 * 1_000).unwrap();
    }
    for (table, days, rows) in [("p10", 7, 1), ("buckets", 8, 3), ("p300", 400, 5)] {
        let query = format!("SELECT {NOON} - min(t), count(*) FROM {table}");
        assert_eq!(hub.rows(&query), [format!("{} {rows}", days * DAY)]);
    }
}

#[test]
fn a_machine_at_its_limit_does_not_stop_the_others() {
    let mut hub = Hub::new("rows");
    hub.db
        .execute_batch(
            "WITH RECURSIVE seq(n) AS (VALUES (1) UNION ALL SELECT n + 1 FROM seq WHERE n < 149999)
             INSERT INTO buckets SELECT 1, 'fill', n, n, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0 FROM seq;",
        )
        .unwrap();
    // There is room for one of the six.
    assert_eq!(hub.store(&example()), 5);
    assert_eq!(hub.count("buckets"), 150_000);
    assert_eq!(hub.rows("SELECT DISTINCT t FROM p10"), [NOON.to_string()]);
    assert_eq!(hub.store(&example()), 6);
    assert_eq!(store(&mut hub.db, SECOND, ARRIVED, &example()), Ok(NOTHING));
    assert_eq!(hub.count("buckets"), 150_006);
}

#[test]
fn a_machine_has_200_series_at_most() {
    let mut hub = Hub::new("series");
    let mut ingest = one_bucket();
    let template = ingest.buckets[0].series[2].clone();
    let series = |numbers: std::ops::Range<u32>| -> Vec<Agg> {
        let agg = |number| Agg {
            gpu: Some(format!("gpu {number}")),
            ..template.clone()
        };
        numbers.map(agg).collect()
    };
    ingest.buckets[0].series = series(0..199);
    assert_eq!(hub.store(&ingest), 0);
    assert_eq!(hub.count("series"), 199);

    // The bucket stays, also with a series too many, and the known ones go on.
    ingest.live.run_id = "2".into();
    ingest.buckets[0].series = series(198..202);
    assert_eq!(hub.store_all(&ingest), lost(0, 2));
    assert_eq!((hub.count("buckets"), hub.count("series")), (2, 200));
    let query = "SELECT gpu, n FROM p10 JOIN series ON id = series WHERE id >= 199 ORDER BY id";
    assert_eq!(hub.rows(query), ["gpu 198 6", "gpu 199 3"]);

    assert_eq!(store(&mut hub.db, SECOND, ARRIVED, &example()), Ok(NOTHING));
    assert_eq!(hub.count("series"), 203);
}

#[test]
fn a_bad_series_does_not_take_its_bucket_along() {
    let mut hub = Hub::new("bad series");
    let mut ingest = one_bucket();
    let [cpu, memory, gpu] = &ingest.buckets[0].series[..] else {
        panic!("the example has three series");
    };
    // Every change gives one more series, so that no key appears twice.
    let mut number = 0;
    let mut one = |good: bool, base: &Agg, change: &dyn Fn(&mut Agg)| {
        let mut agg = base.clone();
        number += 1;
        if base.gpu.is_some() {
            agg.gpu = Some(format!("{} {number}", if good { "good" } else { "bad" }));
        }
        change(&mut agg);
        agg
    };
    let series = vec![
        one(true, gpu, &|agg| agg.n = 1),
        one(false, gpu, &|agg| agg.n = 0),
        one(true, gpu, &|agg| agg.n = 3),
        one(false, gpu, &|agg| agg.n = 4),
        one(true, gpu, &|agg| agg.min = agg.max),
        one(false, gpu, &|agg| agg.min = agg.max + 1.0),
        one(false, gpu, &|agg| agg.sum = f64::NAN),
        one(false, gpu, &|agg| agg.min = f64::NEG_INFINITY),
        one(false, gpu, &|agg| agg.max = f64::INFINITY),
        one(false, gpu, &|agg| agg.max = f64::NAN),
        // Larger numbers could add up to infinity.
        one(true, gpu, &|agg| agg.sum = 1e300),
        one(false, gpu, &|agg| agg.sum = 1.1e300),
        one(false, gpu, &|agg| agg.min = -1.1e300),
        one(false, gpu, &|agg| agg.max = 1.1e300),
        one(true, gpu, &|agg| agg.gpu = Some("good".repeat(16))),
        one(false, gpu, &|agg| agg.gpu = Some("bad ".repeat(16) + "!")),
        one(false, gpu, &|agg| agg.gpu = Some("".into())),
        one(false, gpu, &|agg| agg.metric = "future_metric".into()),
        // These have no history.
        one(false, gpu, &|agg| agg.metric = "vram_total".into()),
        one(false, memory, &|agg| agg.metric = "uptime".into()),
        // A metric of the machine on a GPU, and the other way round.
        one(false, gpu, &|agg| agg.metric = "cpu_usage".into()),
        one(false, cpu, &|agg| agg.metric = "core_power".into()),
        // The same key twice. Nobody can say which one is right.
        one(false, memory, &|_| ()),
        one(false, memory, &|agg| agg.n = 1),
        // Another source is another series.
        one(true, cpu, &|_| ()),
        one(true, cpu, &|agg| {
            agg.source = serde_json::from_str("\"future_source\"").unwrap();
        }),
        one(false, cpu, &|agg| {
            agg.source = serde_json::from_str("\"\"").unwrap();
        }),
        one(false, cpu, &|agg| {
            let long = format!("\"{}\"", "x".repeat(65));
            agg.source = serde_json::from_str(&long).unwrap();
        }),
    ];
    let all = series.len() as u64;
    ingest.buckets[0].series = series;
    assert_eq!(hub.store_all(&ingest), lost(0, all - 7));
    // The bucket is already there, so nothing more is lost.
    assert_eq!(hub.store_all(&ingest), NOTHING);
    let stored: BTreeSet<_> = hub
        .rows("SELECT metric || ' ' || source || ' ' || gpu FROM series JOIN p10 ON series = id")
        .into_iter()
        .collect();
    let long = "good".repeat(16);
    let expected = ["good 1", "good 3", "good 5", "good 11", &long]
        .map(|gpu| format!("core_power macos_ioreport {gpu}"));
    let expected = expected
        .into_iter()
        .chain(["mach_cpu", "future_source"].map(|source| format!("cpu_usage {source} ")));
    assert_eq!(stored, expected.collect());
    assert_eq!((hub.count("buckets"), hub.count("series")), (1, 7));
}

#[test]
fn one_broken_bucket_among_three() {
    let mut hub = Hub::new("broken");
    let text = EXAMPLE
        .replace("\"first_seq\": 4,", "\"first_seq\": \"4\",")
        .replace("\"first_seq\": 14,", "\"first_seq\": 13,");
    let (mut ingest, unreadable) = Ingest::read(text.as_bytes()).unwrap();
    ingest.buckets.truncate(3);
    // One that nobody can read, and one that breaks a rule.
    assert_eq!((unreadable, hub.store(&ingest)), (1, 1));
    assert_eq!(hub.rows("SELECT first_seq FROM buckets"), ["1", "16"]);
}

#[test]
fn a_request_without_a_good_bucket_needs_no_transaction() {
    let mut hub = Hub::new("nothing");
    let other = open(&hub.folder.join("hub.db")).unwrap();
    // Now a transaction of the hub would wait and fail.
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    hub.db.busy_timeout(Duration::ZERO).unwrap();
    let mut ingest = one_bucket();
    assert!(store(&mut hub.db, FIRST, ARRIVED, &ingest).is_err());
    ingest.buckets[0].n = 0;
    assert_eq!(hub.store(&ingest), 1);
    ingest.buckets.clear();
    assert_eq!(hub.store(&ingest), 0);
}

/// Looking at all of this `run_id` for each bucket would take half a minute.
#[test]
fn a_long_run_id_costs_no_time() {
    let mut hub = Hub::new("long run_id");
    let mut ingest = one_bucket();
    ingest.live.run_id = "r".repeat(16_000_000);
    ingest.buckets[0].series.clear();
    ingest.buckets = vec![ingest.buckets[0].clone(); 50_000];
    let start = Instant::now();
    assert_eq!(hub.store(&ingest), 50_000);
    let took = start.elapsed();
    assert!(took < Duration::from_secs(5), "{took:?}");
}

#[test]
fn a_request_waits_for_another_writer() {
    let mut hub = Hub::new("wait");
    let other = open(&hub.folder.join("hub.db")).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    thread::scope(|scope| {
        scope.spawn(move || {
            thread::sleep(Duration::from_millis(200));
            other.execute_batch("COMMIT").unwrap();
        });
        assert_eq!(hub.store(&example()), 0);
    });
    assert_eq!(hub.count("buckets"), 6);
}

#[test]
fn an_error_stores_nothing_and_the_next_try_stores_everything() {
    let mut hub = Hub::new("error");
    let fail = "CREATE TRIGGER fail BEFORE INSERT ON p300 WHEN new.t > 1700049600
                BEGIN SELECT RAISE(ABORT, 'full'); END";
    hub.db.execute_batch(fail).unwrap();
    assert!(store(&mut hub.db, FIRST, ARRIVED, &example()).is_err());
    assert_eq!(hub.stored().concat(), [""; 0]);
    hub.db.execute_batch("DROP TRIGGER fail").unwrap();
    assert_eq!(hub.store(&example()), 0);
    assert_eq!((hub.count("buckets"), hub.count("p300")), (6, 6));

    // Only a paired machine can have a history.
    assert!(store(&mut hub.db, 3, ARRIVED, &example()).is_err());
}

#[test]
fn a_copy_during_ingest_is_complete() {
    let mut hub = Hub::new("copy");
    let folder = hub.folder.clone();
    let (stored, news) = mpsc::channel();
    thread::scope(|scope| {
        let db = &mut hub.db;
        scope.spawn(move || {
            for run in 0.. {
                let mut ingest = example();
                ingest.live.run_id = run.to_string();
                store(db, FIRST, ARRIVED, &ingest).unwrap();
                if stored.send(()).is_err() {
                    break;
                }
            }
        });
        // The way in which a script makes a copy: another connection that can only read.
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY;
        let reader = Connection::open_with_flags(folder.join("hub.db"), flags).unwrap();
        let mut last = 0;
        for number in 0..4 {
            news.recv().unwrap();
            let copy = folder.join(format!("copy {number}.db"));
            let path = copy.to_str().unwrap();
            reader.execute("VACUUM INTO ?1", [path]).unwrap();
            let copy = Connection::open(&copy).unwrap();
            assert_eq!(rows(&copy, "PRAGMA integrity_check"), ["ok"]);
            let sum = |query: &str| -> i64 { copy.query_row(query, [], |row| row.get(0)).unwrap() };
            let samples = sum("SELECT sum(n) FROM buckets");
            for table in ["p10", "p300"] {
                let query = format!(
                    "SELECT sum(n) FROM {table} JOIN series ON id = series
                     WHERE metric = 'memory_used'"
                );
                assert_eq!(sum(&query), samples, "{table}");
            }
            assert!(samples > last && samples % 33 == 0, "{samples}");
            last = samples;
            while news.try_recv().is_ok() {}
        }
        drop(news);
    });
}

#[test]
fn a_connection_has_safe_settings_and_never_creates_a_file() {
    let hub = Hub::new("settings");
    let file = hub.folder.join("hub.db");
    let other = open(&file).unwrap();
    // A command waits longer than the hub, because the agents wait with the hub.
    for (db, patience) in [(&hub.db, "5000"), (&other, "30000")] {
        for (setting, value) in [
            ("journal_mode", "wal"),
            ("synchronous", "2"),
            ("fullfsync", "1"),
            ("busy_timeout", patience),
            ("foreign_keys", "1"),
        ] {
            assert_eq!(rows(db, &format!("PRAGMA {setting}")), [value], "{setting}");
        }
    }

    let missing = hub.folder.join("missing.db");
    assert!(matches!(open(&missing), Err(OpenError::NotYet)));
    assert!(matches!(
        open_and_migrate(&missing),
        Err(OpenError::Sqlite(_))
    ));
    assert!(!missing.exists());
    // SQLite cannot keep its log beside a database in memory.
    let memory = open_and_migrate(":memory:".as_ref());
    assert!(matches!(memory, Err(OpenError::NoWal)));
}

/// The hub of a machine that has run since version 1. Its first start with this one adds columns.
#[test]
fn a_database_of_version_1_keeps_all_its_rows() {
    let mut hub = Hub::new("version 1");
    let file = hub.folder.join("old.db");
    let mut old = Connection::open(&file).unwrap();
    old.execute_batch(include_str!("../src/schema-1.sql"))
        .unwrap();
    old.execute_batch(
        "INSERT INTO settings VALUES ('port', '7433');
         INSERT INTO nodes(id, node_id, name) VALUES (1, 'a', 'First'), (2, 'b', 'Second');
         INSERT INTO credentials(hash, role, node, address)
           VALUES (x'01', 'machine', 1, '127.0.0.1'), (x'02', 'machine', 2, '100.64.0.2');
         INSERT INTO pair_codes(hash, role, expires, wrong) VALUES (x'03', 'machine', 5, 1);
         PRAGMA user_version = 1;",
    )
    .unwrap();
    store(&mut old, FIRST, ARRIVED, &example()).unwrap();
    let columns = [
        ("settings", "name, value"),
        ("nodes", "id, node_id, name"),
        ("credentials", "hex(hash), role, node, address"),
        ("pair_codes", "hex(hash), role, expires, wrong"),
        ("series", "*"),
        ("buckets", "*"),
        ("p10", "*"),
        ("p300", "*"),
    ];
    let all = |db: &Connection| {
        columns.map(|(table, columns)| rows(db, &format!("SELECT {columns} FROM {table}")))
    };
    let before = all(&old);
    assert!(before.iter().all(|rows| !rows.is_empty()));
    // A command does not change it, only the hub.
    assert!(matches!(open(&file), Err(OpenError::OtherVersion)));
    drop(old);

    hub.db = open_and_migrate(&file).unwrap();
    assert_eq!(hub.rows("PRAGMA user_version"), ["3"]);
    assert_eq!(all(&hub.db), before);
    let new = "SELECT facts IS NULL, may_sleep FROM nodes";
    assert_eq!(hub.rows(new), ["1 0", "1 0"]);
    assert_eq!(hub.rows("SELECT name IS NULL FROM credentials"), ["1", "1"]);
    let new = "SELECT name IS NULL, may_sleep FROM pair_codes";
    assert_eq!(hub.rows(new), ["1 0"]);
    // It goes on where it was: the same steps again, and then new ones.
    assert_eq!(hub.store(&example()), 0);
    assert_eq!(all(&hub.db), before);
    let mut other = example();
    other.live.run_id = "2".into();
    assert_eq!(hub.store(&other), 0);
    assert_eq!(hub.count("buckets"), 12);
    // Its tables are those of a new database.
    let schema = "SELECT type, name FROM sqlite_schema ORDER BY name";
    let columns = "SELECT m.name, c.* FROM sqlite_schema m, pragma_table_xinfo(m.name) c
                   WHERE m.type = 'table' ORDER BY m.name, c.cid";
    let new = Hub::new("new version");
    for query in [schema, columns] {
        assert_eq!(hub.rows(query), new.rows(query));
    }
}

/// The next step adds a table and touches nothing else. There is no way back, so somebody tries it with a copy
/// first.
#[test]
fn a_copy_of_version_2_gets_the_days_and_the_original_stays() {
    let mut hub = Hub::new("version 2");
    let (file, copy) = (hub.folder.join("old.db"), hub.folder.join("copy.db"));
    let mut old = Connection::open(&file).unwrap();
    for step in [
        include_str!("../src/schema-1.sql"),
        include_str!("../src/schema-2.sql"),
    ] {
        old.execute_batch(step).unwrap();
    }
    old.execute_batch(
        "INSERT INTO settings VALUES ('port', '7433'), ('price 2026-01-01', '0.2');
         INSERT INTO nodes VALUES (1, 'a', 'First', '{}', 1), (2, 'b', 'Second', NULL, 0);
         INSERT INTO credentials VALUES (x'01', 'machine', 1, '127.0.0.1', NULL),
           (x'02', 'viewer', NULL, '100.64.0.2', 'A phone');
         INSERT INTO pair_codes VALUES (x'03', 'viewer', 5, 1, 'A tablet', 0);
         PRAGMA user_version = 2;",
    )
    .unwrap();
    store(&mut old, FIRST, ARRIVED, &example()).unwrap();
    let tables = [
        "settings",
        "nodes",
        "credentials",
        "pair_codes",
        "series",
        "buckets",
        "p10",
        "p300",
    ];
    let all = |db: &Connection| tables.map(|table| rows(db, &format!("SELECT * FROM {table}")));
    let before = all(&old);
    assert!(before.iter().all(|rows| !rows.is_empty()));
    let path = copy.to_str().unwrap();
    old.execute("VACUUM INTO ?1", [path]).unwrap();

    hub.db = open_and_migrate(&copy).unwrap();
    assert_eq!(hub.rows("PRAGMA user_version"), ["3"]);
    assert_eq!(all(&hub.db), before);
    assert_eq!(rows(&old, "PRAGMA user_version"), ["2"]);
    assert_eq!(all(&old), before);
    let table = "SELECT count(*) FROM sqlite_schema WHERE name = 'token_days'";
    assert_eq!(rows(&old, table), ["0"]);

    // A day with 0 is not the same as a day that nobody counted.
    hub.db
        .execute_batch(
            "INSERT INTO token_days(source, node, day, model, tokens, read_ms)
             VALUES ('codex', 0, '2026-12-10', '', 0, 1), ('codex', 0, '2026-12-12', '', 5, 1);",
        )
        .unwrap();
    let day = |day| {
        hub.rows(&format!(
            "SELECT tokens FROM token_days WHERE day = '2026-12-{day}'"
        ))
    };
    assert_eq!([day(10), day(11), day(12)], [vec!["0"], vec![], vec!["5"]]);
    let columns = "SELECT m.name, c.* FROM sqlite_schema m, pragma_table_xinfo(m.name) c
                   WHERE m.type = 'table' ORDER BY m.name, c.cid";
    assert_eq!(hub.rows(columns), Hub::new("new version 2").rows(columns));
}

#[test]
fn another_version_is_refused() {
    let hub = Hub::new("version");
    let file = hub.folder.join("hub.db");
    let version = |version: u32| {
        hub.db.pragma_update(None, "user_version", version).unwrap();
    };
    assert_eq!(hub.rows("PRAGMA user_version"), ["3"]);
    let before = hub.rows("SELECT * FROM sqlite_schema");
    version(4);
    assert!(matches!(open(&file), Err(OpenError::OtherVersion)));
    let newer = open_and_migrate(&file);
    assert!(matches!(newer, Err(OpenError::OtherVersion)));
    assert_eq!(hub.rows("PRAGMA user_version"), ["4"]);
    assert_eq!(hub.rows("SELECT * FROM sqlite_schema"), before);

    // Only the hub itself may create the tables.
    let empty = hub.folder.join("empty.db");
    File::create(&empty).unwrap();
    assert!(matches!(open(&empty), Err(OpenError::NotYet)));
    assert_eq!(fs::metadata(&empty).unwrap().len(), 0);

    // A second start changes nothing.
    version(3);
    drop(open_and_migrate(&file).unwrap());
    assert_eq!(hub.rows("SELECT * FROM sqlite_schema"), before);
}
