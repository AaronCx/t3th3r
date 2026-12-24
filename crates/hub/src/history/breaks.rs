//! When nobody measured a machine, and why, as far as its own clocks prove it.

use super::recent::SHORTEST_STEP_MS;
use rusqlite::{Connection, params};

/// Shorter is no hole. It is also the longest normal step between two samples.
pub const HOLE_MS: i64 = 5_000;
/// Two clocks are read one after the other, so a shorter sleep can be no sleep at all.
const SLEEP_MS: i64 = 1_000;
/// If the beginning of the boot clock moves by more, the machine itself has started again.
const STARTED_MS: i64 = 60_000;
/// No request is on its way for longer, so no row can be that late.
const LATE_MS: i64 = 60_000;
/// No honest row stands for more: the 10 seconds of its slot and the step before it.
const LONGEST_ROW_MS: i64 = 15_000;

/// The rows of a machine from this time on, and those of the newest time before it. One of them can be the
/// one before the first row.
const SINCE: &str = "node = ?1 AND first_ms >= coalesce(
  (SELECT max(first_ms) FROM buckets WHERE node = ?1 AND first_ms < ?2), ?2)";

/// A row of `buckets`: up to 10 seconds with samples.
pub struct Row {
    /// The number of its run of the agent.
    run: usize,
    first_seq: i64,
    last_seq: i64,
    /// The begin of its slot in `p10`, in milliseconds.
    pub slot_ms: i64,
    /// The first sample by the clock of the hub.
    pub first_ms: i64,
    /// False if somebody has set that clock since then by more than a minute. Then nobody knows when this
    /// row was.
    pub has_time: bool,
    first_boot: i64,
    last_boot: i64,
    first_awake: i64,
    last_awake: i64,
    /// The longest step awake to one of its samples, also from the row before. The second one is the
    /// same for the steps with a sleep.
    max_step: i64,
    max_wake_step: i64,
    paused: i64,
}

impl Row {
    /// When its last sample was, by the clock of the hub.
    pub fn end_ms(&self) -> i64 {
        self.first_ms + self.last_boot - self.first_boot
    }

    /// The number of its samples.
    pub fn n(&self) -> i64 {
        self.last_seq - self.first_seq + 1
    }

    /// When the boot clock of the machine began. A late request makes it later, never earlier.
    fn origin(&self) -> i64 {
        self.first_ms - self.first_boot
    }
}

/// Shows every row of a machine that says something about this time, each with the one before it. They
/// come in the order of their samples. That is not the order of their times, because a late request can
/// swap two of them. The first row is older, if there is one, so that nothing is missing at the
/// beginning. The last ones can be in the future, if somebody has set the clock of the hub back. A week
/// has 60,000 rows, so they are never in memory all at once.
///
/// The time of a row comes from its own request, by the clock that the hub had then. That request can have
/// been late. So the begin of the boot clock is the earlier one of this row and the one before it, or
/// `began_ms` if the caller knows it better. A row without a time is never the one before.
pub fn walk(
    db: &Connection,
    node: i64,
    from_ms: i64,
    began_ms: Option<i64>,
    mut look: impl FnMut(Option<&Row>, &Row),
) -> rusqlite::Result<()> {
    let mut runs = db.prepare(&format!(
        "SELECT run_id, min(first_seq) FROM buckets INDEXED BY buckets_by_time
         WHERE {SINCE} GROUP BY run_id ORDER BY min(first_ms)"
    ))?;
    // By the key of the table, which is the fastest way.
    let mut rows = db.prepare(
        "SELECT first_seq, last_seq, t, first_ms, first_boot_ms, last_boot_ms, first_awake_ms,
           last_awake_ms, max_step_ms, max_wake_step_ms, paused_ms
         FROM buckets WHERE node = ?1 AND run_id = ?2 AND first_seq >= ?3 ORDER BY first_seq",
    )?;
    let (mut before, mut last, mut run) = (None, None, 0);
    let mut runs = runs.query(params![node, from_ms - LATE_MS])?;
    while let Some(found) = runs.next()? {
        let (run_id, first_seq) = (found.get_ref(0)?.as_str()?, found.get::<_, i64>(1)?);
        run += 1;
        let mut rows = rows.query(params![node, run_id, first_seq])?;
        while let Some(row) = rows.next()? {
            let mut row = Row {
                run,
                first_seq: row.get(0)?,
                last_seq: row.get(1)?,
                slot_ms: row.get::<_, i64>(2)? * 1_000,
                first_ms: row.get(3)?,
                has_time: true,
                first_boot: row.get(4)?,
                last_boot: row.get(5)?,
                first_awake: row.get(6)?,
                last_awake: row.get(7)?,
                max_step: row.get(8)?,
                max_wake_step: row.get(9)?,
                paused: row.get(10)?,
            };
            let own = row.origin();
            // Another start of the machine has its own begin.
            let is_same = |began: &i64| began.abs_diff(own) <= STARTED_MS as u64;
            let last = last.replace(own).filter(is_same);
            let earlier = last.map_or(own, |last| last.min(own));
            let known = began_ms.filter(is_same);
            row.first_ms = known.unwrap_or(earlier) + row.first_boot;
            // The rows of an older start of the machine end before the newest one. If they do not, they are
            // from this start, and it is the clock of the hub that has changed.
            let is_older = |began| row.end_ms() <= began + STARTED_MS;
            row.has_time = known.is_some() || began_ms.is_none_or(is_older);
            look(before.as_ref(), &row);
            before = Some(row).filter(|row| row.has_time);
        }
    }
    Ok(())
}

/// Whether `walk` would find more than so many rows before `to_ms`. This needs no sorting.
pub fn has_more_rows(
    db: &Connection,
    node: i64,
    from_ms: i64,
    to_ms: i64,
    limit: usize,
) -> rusqlite::Result<bool> {
    let mut query = db.prepare(&format!(
        "SELECT 1 FROM buckets INDEXED BY buckets_by_time
         WHERE {SINCE} AND first_ms < ?3 LIMIT 1 OFFSET ?4"
    ))?;
    query.exists(params![node, from_ms - LATE_MS, to_ms, limit as i64])
}

/// A time without a sample, by the clock of the hub.
#[derive(Clone, Debug, PartialEq)]
pub struct Hole {
    pub kind: &'static str,
    pub from_ms: i64,
    pub to_ms: i64,
}

impl Hole {
    pub fn length(&self) -> i64 {
        self.to_ms - self.from_ms
    }

    pub fn middle(&self) -> i64 {
        self.from_ms + self.length() / 2
    }

    /// What is left of it between these samples, which come in order. Nothing as short as a normal step is
    /// a hole.
    fn parts(&self, samples: &[i64]) -> Vec<Self> {
        let first = samples.partition_point(|ms| *ms <= self.from_ms);
        let end = samples.partition_point(|ms| *ms < self.to_ms);
        let mut times = vec![self.from_ms];
        times.extend(samples.get(first..end).unwrap_or_default());
        times.push(self.to_ms);
        let part = |pair: &[i64]| Self {
            kind: self.kind,
            from_ms: pair[0],
            to_ms: pair[1],
        };
        let parts = times.windows(2).map(part);
        parts.filter(|part| part.length() > HOLE_MS).collect()
    }
}

/// What is left of all these holes between the samples that the hub knows, in order. It can have samples
/// that are in no row, because an agent loses its last one when it stops.
pub fn split(mut holes: Vec<Hole>, samples: &[i64]) -> Vec<Hole> {
    holes.sort_by_key(|hole| hole.from_ms);
    let (mut left, mut end_ms) = (Vec::new(), i64::MIN);
    for mut hole in holes {
        // If there are samples, all times come from one clock, so two holes of an honest machine have no
        // time in common. Thousands of holes from a stolen token could have the same 60 parts each.
        if !samples.is_empty() {
            hole.from_ms = hole.from_ms.max(end_ms);
            end_ms = end_ms.max(hole.to_ms);
        }
        left.extend(hole.parts(samples));
    }
    left
}

/// The holes between the row before and this one, and inside of this one. The samples that the hub knows
/// say better where the second one is.
pub fn holes(before: Option<&Row>, row: &Row, samples: &[i64]) -> impl Iterator<Item = Hole> {
    let between = before.and_then(|before| between(before, row));
    // The longest step of a row can also be the one from the row before.
    let step = before.filter(|before| before.run == row.run);
    let step = step.map_or(0, |before| row.first_awake - before.last_awake - row.paused);
    let holes = between.into_iter().chain(inside(row, step, samples));
    holes.filter(|hole| hole.length() > HOLE_MS)
}

/// How long the samples of this row stand for, after this moment. Each one stands for the time awake since
/// the one before it, but not for a pause or a hole. If there is no row directly before this one, its first
/// sample stands for no time.
pub fn covered(before: Option<&Row>, row: &Row, from_ms: i64) -> i64 {
    let before = before.filter(|before| before.run == row.run);
    let before = before.filter(|before| before.last_seq + 1 == row.first_seq);
    let step = before.map_or(0, |before| row.first_awake - before.last_awake - row.paused);
    let step = if step > HOLE_MS { 0 } else { step.max(0) };

    let mut inside = row.last_awake - row.first_awake;
    // The longest step can be the one from the row before. The row does not say it, so it counts as a hole
    // in here if the other samples leave room for one.
    let room = inside - (row.n() - 2) * SHORTEST_STEP_MS as i64;
    for longest in [row.max_step, row.max_wake_step] {
        let hole = longest.min(room);
        if hole > HOLE_MS {
            inside -= hole;
        }
    }
    let covered = (step + inside.max(0)).min(LONGEST_ROW_MS);
    // Nobody knows on which side of this moment a hole is. So all of the time before it was measured.
    let too_early = from_ms - (row.first_ms - step);
    (covered - too_early.max(0)).max(0)
}

fn between(before: &Row, row: &Row) -> Option<Hole> {
    let is_other_run = before.run != row.run;
    if is_other_run && row.origin().abs_diff(before.origin()) > STARTED_MS as u64 {
        return Some(Hole {
            kind: "restarted",
            from_ms: before.end_ms(),
            to_ms: row.first_ms,
        });
    }
    let awake = row.first_awake - before.last_awake;
    let slept = row.first_boot - before.last_boot - awake;
    let kind = if is_other_run {
        "stopped"
    } else if row.paused > 0 {
        "paused"
    } else if slept > SLEEP_MS {
        "asleep"
    } else if row.first_seq > before.last_seq + 1 || awake > HOLE_MS {
        "missing"
    } else {
        return None;
    };
    // The boot clock knows the length. The request of one of the two can have been late.
    let origin = row.origin().min(before.origin());
    Some(Hole {
        kind,
        from_ms: origin + before.last_boot,
        to_ms: origin + row.first_boot,
    })
}

/// `step` is the one from the row before. The row knows how long its hole is, but not where. So it is in
/// the middle of the longest time without a sample. A row has at most 10 seconds, so a longer hole than 5
/// always contains the middle of the row.
fn inside(row: &Row, step: i64, samples: &[i64]) -> Option<Hole> {
    let boot = row.last_boot - row.first_boot;
    let awake = row.last_awake - row.first_awake;
    let slept = boot - awake;
    let (kind, length) = if slept > SLEEP_MS {
        ("asleep", slept + row.max_wake_step)
    } else if row.max_step > HOLE_MS && row.max_step > step && row.max_step <= awake {
        ("missing", row.max_step)
    } else {
        return None;
    };
    let row = Hole {
        kind,
        from_ms: row.first_ms,
        to_ms: row.end_ms(),
    };
    let room = row.parts(samples).into_iter().max_by_key(Hole::length)?;
    let length = length.min(room.length());
    let from_ms = room.from_ms + (room.length() - length) / 2;
    Some(Hole {
        kind,
        from_ms,
        to_ms: from_ms + length,
    })
}
