//! Stores what an agent sent.

use rusqlite::{Connection, TransactionBehavior, params};
use std::collections::HashMap;
use t3th3r_proto::v2::{Agg, Bucket, GpuMetrics, Ingest, MAX_WHOLE, Metrics, WITHOUT_HISTORY};

/// The age limit of a bucket. `delete_old` in the database keeps its key for a day longer.
const MAX_AGE_MS: i64 = 7 * 86_400_000;
// The limits of one machine, so that a stolen token cannot fill the disk. Normal are about 69,000
// buckets in 8 days and 15 series.
const MAX_BUCKETS: i64 = 150_000;
pub(crate) const MAX_SERIES: usize = 200;
/// No reading is this large. Below it, not even all buckets of a machine add up to infinity.
pub(crate) const MAX_NUMBER: f64 = 1e300;

/// What one request had and the hub did not store.
#[derive(Debug, Default, PartialEq)]
pub struct Lost {
    /// Whole buckets that broke a rule.
    pub buckets: u64,
    /// Series of the other buckets. A machine with too many series would lose them silently.
    pub series: u64,
}

/// Stores the buckets of one request. A bucket that is already there counts as stored. `node` is
/// the row of the machine, and `arrived_unix_ms` is the clock of the hub when the header of the
/// request arrived. After an error nothing is stored.
pub fn store(
    db: &mut Connection,
    node: i64,
    arrived_unix_ms: u64,
    ingest: &Ingest,
) -> rusqlite::Result<Lost> {
    let placed = |bucket| Some((bucket, place(bucket, ingest, arrived_unix_ms as i64)?));
    let good: Vec<_> = ingest.buckets.iter().filter_map(placed).collect();
    let mut lost = Lost::default();
    if !good.is_empty() {
        let change = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        lost = add(&change, node, &ingest.live.run_id, &good)?;
        change.commit()?;
    }
    lost.buckets += (ingest.buckets.len() - good.len()) as u64;
    Ok(lost)
}

/// Where a bucket belongs by the clock of the hub.
struct Place {
    /// Its slot of 10 seconds, in Unix seconds.
    t: i64,
    first_ms: i64,
}

/// None if the bucket breaks a rule. The wall clock of the machine is not in here, so a wrong or
/// corrected clock moves nothing. A slow request makes the time late, never early.
fn place(bucket: &Bucket, ingest: &Ingest, arrived: i64) -> Option<Place> {
    let numbers = [
        bucket.first_seq,
        bucket.last_seq,
        bucket.first_boot_ms,
        bucket.last_boot_ms,
        bucket.first_awake_ms,
        bucket.last_awake_ms,
        bucket.max_step_ms,
        bucket.max_wake_step_ms,
        bucket.paused_ms,
        ingest.sent_boot_ms,
    ];
    // Then no calculation below can overflow.
    if numbers.iter().any(|number| *number > MAX_WHOLE) {
        return None;
    }
    let [
        first_seq,
        last_seq,
        first_boot,
        last_boot,
        first_awake,
        last_awake,
        ..,
        sent,
    ] = numbers.map(|number| number as i64);
    let origin = arrived - sent;
    // The middle is far from the border of a slot while the two clocks agree.
    let t = (origin + (first_boot + last_boot) / 2).div_euclid(10_000) * 10;
    // No rule compares the boot clock with the awake clock. They are read one after the other, so
    // awake time can grow a clock tick more.
    let good = first_seq >= 1
        && first_seq <= last_seq
        && i64::from(bucket.n) == last_seq - first_seq + 1
        && first_boot <= last_boot
        && last_boot <= sent
        && first_awake <= last_awake
        && arrived - t * 1_000 <= MAX_AGE_MS
        && is_text(&ingest.live.run_id);
    good.then_some(Place {
        t,
        first_ms: origin + first_boot,
    })
}

/// Never looks at more than 65 letters, because `place` asks for each bucket about the same text.
fn is_text(text: &str) -> bool {
    (1..=64).contains(&text.chars().take(65).count())
}

/// Gives the number of buckets above the limit of the machine, and of series that it left out.
fn add(
    db: &Connection,
    node: i64,
    run_id: &str,
    buckets: &[(&Bucket, Place)],
) -> rusqlite::Result<Lost> {
    let count = "SELECT count(*) FROM buckets WHERE node = ?1";
    let mut stored: i64 = db.query_row(count, [node], |row| row.get(0))?;
    let mut series = Series::read(db, node)?;
    let mut insert = db.prepare(
        "INSERT INTO buckets VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
         ON CONFLICT(node, run_id, first_seq) DO NOTHING",
    )?;
    let merge = |table| {
        db.prepare(&format!(
            "INSERT INTO {table}(t, series, n, sum, lo, hi) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(t, series) DO UPDATE SET n = n + excluded.n, sum = sum + excluded.sum,
               lo = min(lo, excluded.lo), hi = max(hi, excluded.hi)"
        ))
    };
    let (mut p10, mut p300) = (merge("p10")?, merge("p300")?);
    let mut lost = Lost::default();
    for (bucket, Place { t, first_ms }) in buckets {
        if stored >= MAX_BUCKETS {
            lost.buckets += 1;
            continue;
        }
        let new = insert.execute(params![
            node,
            run_id,
            bucket.first_seq as i64,
            bucket.last_seq as i64,
            bucket.n,
            t,
            first_ms,
            bucket.first_boot_ms as i64,
            bucket.last_boot_ms as i64,
            bucket.first_awake_ms as i64,
            bucket.last_awake_ms as i64,
            bucket.max_step_ms as i64,
            bucket.max_wake_step_ms as i64,
            bucket.paused_ms as i64,
        ])?;
        if new == 0 {
            continue;
        }
        stored += 1;
        let found = series.find(bucket)?;
        lost.series += (bucket.series.len() - found.len()) as u64;
        for (id, agg) in found {
            p10.execute(params![t, id, agg.n, agg.sum, agg.min, agg.max])?;
            p300.execute(params![t / 300 * 300, id, agg.n, agg.sum, agg.min, agg.max])?;
        }
    }
    Ok(lost)
}

/// What makes a series: metric, GPU, source, unit and status. The GPU is empty for a metric of the
/// whole machine.
type Key = [String; 5];

fn key(agg: &Agg) -> Key {
    [
        agg.metric.clone(),
        agg.gpu.clone().unwrap_or_default(),
        agg.source.to_string(),
        agg.unit.to_string(),
        agg.status.to_string(),
    ]
}

/// The series of one machine.
struct Series<'a> {
    db: &'a Connection,
    node: i64,
    ids: HashMap<Key, i64>,
}

impl<'a> Series<'a> {
    fn read(db: &'a Connection, node: i64) -> rusqlite::Result<Self> {
        let query = "SELECT metric, gpu, source, unit, status, id FROM series WHERE node = ?1";
        let mut query = db.prepare(query)?;
        let rows = query.query_map([node], |row| {
            let column = |index| row.get(index);
            let key = [column(0)?, column(1)?, column(2)?, column(3)?, column(4)?];
            Ok((key, row.get(5)?))
        })?;
        let ids = rows.collect::<Result<_, _>>()?;
        Ok(Self { db, node, ids })
    }

    /// The good series of a bucket with their IDs. New ones get an ID, and the others are left out.
    fn find<'b>(&mut self, bucket: &'b Bucket) -> rusqlite::Result<Vec<(i64, &'b Agg)>> {
        let keys: Vec<Key> = bucket.series.iter().map(key).collect();
        let mut uses = HashMap::new();
        for key in &keys {
            *uses.entry(key).or_insert(0) += 1;
        }
        let mut found = Vec::new();
        for (agg, key) in bucket.series.iter().zip(&keys) {
            // With the same key twice, nobody can say which one is right.
            if uses[key] > 1 || !is_good(agg, key, bucket.n) {
                continue;
            }
            let id = match self.ids.get(key) {
                Some(id) => *id,
                None if self.ids.len() >= MAX_SERIES => continue,
                None => {
                    let [metric, gpu, source, unit, status] = key;
                    self.db.execute(
                        "INSERT INTO series(node, metric, gpu, source, unit, status)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![self.node, metric, gpu, source, unit, status],
                    )?;
                    let id = self.db.last_insert_rowid();
                    self.ids.insert(key.clone(), id);
                    id
                }
            };
            found.push((id, agg));
        }
        Ok(found)
    }
}

/// Whether a series can go into the history.
fn is_good(agg: &Agg, [metric, gpu, source, ..]: &Key, samples: u32) -> bool {
    let of_gpu = agg.gpu.is_some();
    let names = if of_gpu {
        GpuMetrics::NAMES
    } else {
        Metrics::NAMES
    };
    names.contains(&metric.as_str())
        && !WITHOUT_HISTORY.contains(&metric.as_str())
        && (!of_gpu || is_text(gpu))
        && is_text(source)
        && (1..=samples).contains(&agg.n)
        && [agg.sum, agg.min, agg.max]
            .iter()
            .all(|n| n.abs() <= MAX_NUMBER)
        && agg.min <= agg.max
}
