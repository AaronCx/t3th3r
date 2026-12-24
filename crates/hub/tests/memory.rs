//! How much memory the last 5 minutes of a machine can need, and an answer about them. The count is for the
//! whole process, so only one test at a time runs.

use serde_json::json;
use std::alloc::{GlobalAlloc, Layout, System};
use std::fs::{self, File};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Mutex, PoisonError};
use t3th3r_hub::database::{Connection, open_and_migrate};
use t3th3r_hub::fleet::{Fleet, Known, Now};
use t3th3r_hub::history::energy::{Day, add_up};
use t3th3r_hub::history::{Question, read};
use t3th3r_proto::v2::{Gpu, Ingest};

const EXAMPLE: &str = include_str!("../../proto/tests/fixtures/ingest-v2.json");
const PC: &str = include_str!("../../proto/tests/fixtures/snapshot-v2-windows.json");

static ONE_TEST: Mutex<()> = Mutex::new(());
static NOW: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let now = NOW.fetch_add(layout.size(), SeqCst) + layout.size();
        MOST.fetch_max(now, SeqCst);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, memory: *mut u8, layout: Layout) {
        NOW.fetch_sub(layout.size(), SeqCst);
        unsafe { System.dealloc(memory, layout) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// Both clocks of the hub.
fn at(ms: u64) -> Now {
    Now {
        unix_ms: 1_800_000_000_000 + ms,
        boot_ms: 1_000_000 + ms,
    }
}

/// What the hub needs for one machine after so many samples, one for each step.
fn needed(samples: u64, step_ms: u64, change: impl Fn(&mut Ingest, u64)) -> usize {
    let empty = NOW.load(SeqCst);
    let _fleet = fleet(samples, step_ms, change);
    NOW.load(SeqCst) - empty
}

/// The hub with this machine.
fn fleet(samples: u64, step_ms: u64, change: impl Fn(&mut Ingest, u64)) -> Fleet {
    let mut request: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
    request["live"] = serde_json::from_str(PC).unwrap();
    request["buckets"] = json!([]);
    let request = Ingest::read(request.to_string().as_bytes()).unwrap().0;
    let machine = Known {
        node: 1,
        id: "1".into(),
        name: "Example PC".into(),
        facts: None,
        last_seen_ms: None,
        may_sleep: false,
    };
    let mut fleet = Fleet::new(at(0));
    fleet.look(at(0), vec![machine]);
    for sample in 1..=samples {
        let ms = sample * step_ms;
        let mut request = request.clone();
        let live = &mut request.live;
        (live.seq, live.boot_ms, live.awake_ms) = (sample, ms, ms);
        // Its wall clock stands still, so all readings stay as old as in the example.
        request.sent_boot_ms = ms;
        change(&mut request, sample);
        fleet.take(1, at(ms), &request);
    }
    fleet
}

/// Different in the part that the hub keeps.
fn long(number: usize) -> String {
    format!("{number:03}{}", "x".repeat(100))
}

/// More GPUs than the hub takes, with every reading of the example and long names.
fn hostile(request: &mut Ingest, source: impl Fn(usize) -> String) {
    let example = request.live.gpus[0].clone();
    let gpu = |number: usize| {
        let mut json = json!(example);
        for metric in json["metrics"].as_object_mut().unwrap().values_mut() {
            metric["source"] = json!(source(number));
        }
        json["key"] = json!(long(number));
        serde_json::from_value::<Gpu>(json).unwrap()
    };
    request.live.gpus = (0..40).map(gpu).collect();
}

#[test]
fn the_last_5_minutes_of_a_machine_need_little_memory() {
    let _alone = ONE_TEST.lock().unwrap_or_else(PoisonError::into_inner);
    let honest = needed(400, 1_000, |_, _| ());
    // The whole machine, with its newest sample.
    assert!((50_000..150_000).contains(&honest), "{honest} bytes");

    let many = needed(400, 500, |request, _| hostile(request, long));
    let changing = needed(400, 500, |request, sample| {
        // New series each time.
        hostile(request, |number| format!("{sample}-{}", long(number)));
    });
    println!("{honest} bytes for a PC, {many} and {changing} for a hostile machine");
    for hostile in [many, changing] {
        assert!((500_000..1_500_000).contains(&hostile), "{hostile} bytes");
    }
}

/// Ten names of 20 KB in one request. The hub must not keep that much for a machine.
#[test]
fn a_list_of_long_names_needs_little_memory() {
    let _alone = ONE_TEST.lock().unwrap_or_else(PoisonError::into_inner);
    let row = |number| {
        let name = format!("{number}{}", "\u{1f600}".repeat(5_000));
        json!({"name": name, "cpu_percent": 1.5, "memory_bytes": 1})
    };
    let rows = |numbers: std::ops::Range<u32>| numbers.map(row).collect::<Vec<_>>();
    let long = "x".repeat(5_000);
    let mut request: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
    request["live"]["programs"] = json!({"status": "measured", "source": long, "scope": long,
        "window_start_unix_ms": 1, "observed_at_unix_ms": 2,
        "by_cpu": rows(0..5), "by_memory": rows(5..10)});
    let request = Ingest::read(request.to_string().as_bytes()).unwrap().0;
    let programs = &request.live.programs;
    assert!(programs.is_some());
    let without = needed(1, 1_000, |_, _| ());
    let with = needed(1, 1_000, |ingest, _| {
        ingest.live.programs = programs.clone()
    });
    println!("{without} bytes without a list and {with} with ten long names");
    assert!(with < without + 20_000, "{with} bytes instead of {without}");
}

/// A database with one machine, and its folder.
fn database() -> (Connection, PathBuf) {
    let name = format!("t3th3r memory {}", std::process::id());
    let folder = std::env::temp_dir().join(name);
    fs::create_dir_all(&folder).unwrap();
    File::create(folder.join("hub.db")).unwrap();
    let db = open_and_migrate(&folder.join("hub.db")).unwrap();
    let add = "INSERT INTO nodes(id, node_id, name) VALUES (1, '1', 'Example PC')";
    db.execute_batch(add).unwrap();
    (db, folder)
}

/// Every row is a run of its own with the longest name, and many are in the same slot. The machine has as
/// many rows and cards as the hub takes for one sum.
#[test]
fn the_energy_of_hostile_rows_needs_little_memory() {
    const ROWS: usize = 20_000;
    let _alone = ONE_TEST.lock().unwrap_or_else(PoisonError::into_inner);
    let (mut db, folder) = database();
    db.execute_batch(&format!(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {ROWS})
         INSERT INTO buckets SELECT 1, replace(printf('%064d', i), '0', char(128512)), 1, 9, 9,
           1800003600 + i % 300 * 240, 1800003600000 + i % 300 * 240000, i, i + 8000, i, i + 8000, 1000, 0, 0 FROM n;
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 32)
         INSERT INTO series SELECT i, 1, 'board_power', i, 'a', 'watts', 'measured' FROM n;
         INSERT INTO p10 SELECT t, series.id, sum(n), sum(n) * 100, 100, 100 FROM buckets, series
           GROUP BY t, series.id;"
    ))
    .unwrap();
    let day = Day {
        from_ms: 1_800_000_000_000,
        to_ms: 1_800_086_400_000,
    };
    let before = NOW.load(SeqCst);
    MOST.store(before, SeqCst);
    let used = add_up(&mut db, 1, day).unwrap().unwrap();
    let most = MOST.load(SeqCst) - before;
    // With one more nobody sorts them, because that needs time and a file on the disk each minute.
    let more = "INSERT INTO buckets SELECT 1, 'more', 1, 9, 9, t, first_ms, 1, 1, 1, 1, 0, 0, 0
                FROM buckets LIMIT 1";
    db.execute_batch(more).unwrap();
    assert_eq!(add_up(&mut db, 1, day).unwrap(), None);
    // The minute before midnight is read too, and the newest time before it. The next day does not count.
    for (ms, is_too_much) in [(-30_000, true), (-86_400_000, true), (86_400_000, false)] {
        let first_ms = day.from_ms as i64 + ms;
        let change = "UPDATE buckets SET first_ms = ?1 WHERE run_id = 'more'";
        db.execute(change, [first_ms]).unwrap();
        let used = add_up(&mut db, 1, day).unwrap();
        assert_eq!(used.is_none(), is_too_much, "{ms}");
    }
    drop(db);
    let _ = fs::remove_dir_all(&folder);
    println!("{most} bytes for {ROWS} rows");
    assert_eq!(used.covered_ms, 8_000 * ROWS as u64);
    assert!(most < 500_000, "{most} bytes");
}

/// The rows go back and forth between the beginning and the end of the 5 minutes, and between the samples in
/// memory is always a hole. So each hole between two rows has the same 60 holes in it.
#[test]
fn an_answer_about_hostile_rows_needs_little_memory() {
    const ROWS: usize = 20_000;
    const END: u64 = 305_061;
    let _alone = ONE_TEST.lock().unwrap_or_else(PoisonError::into_inner);
    let fleet = fleet(61, 5_001, |_, _| ());
    let (mut db, folder) = database();
    let boot = format!("{END} - i % 2 * 299000");
    db.execute_batch(&format!(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {ROWS})
         INSERT INTO buckets SELECT 1, 'a', 2 * i, 2 * i, 1, (1800000000000 + {boot}) / 10000 * 10,
           1800000000000 + {boot}, {boot}, {boot}, {boot}, {boot}, 0, 0, 0 FROM n;"
    ))
    .unwrap();

    let question = Question::read("device=1&metric=cpu_usage&range=5m").unwrap();
    let before = NOW.load(SeqCst);
    MOST.store(before, SeqCst);
    let latest = fleet.latest(at(END), &question).unwrap();
    let answer = read(&mut db, at(END), &question, latest).unwrap().unwrap();
    let most = MOST.load(SeqCst) - before;
    // Windows cannot delete a file that is still open.
    drop(db);
    let _ = fs::remove_dir_all(&folder);
    println!("{most} bytes for {ROWS} rows");
    // One for each step between two samples.
    assert_eq!(answer.breaks.len(), 59);
    assert!(most < 2_000_000, "{most} bytes");
}
