//! What the machines have used since midnight: the average watts of each slot of 10 seconds, times how long
//! somebody measured the machine in it. So a sleep adds nothing, and a failed read costs nothing if the slot has
//! only one row. With more rows nobody knows which watts are from which one, so it is the least that fits.

use super::breaks::{Row, covered, has_more_rows, walk};
use super::{SLOT_MS, Window, of_slots, series};
use crate::fleet::{MEASURED, Now, POWERS, power_scope};
use crate::ingest::MAX_NUMBER;
use rusqlite::{Connection, params};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use t3th3r_proto::api::{Price, Word};
use t3th3r_proto::date::Date;

const HOUR_MS: f64 = 3_600_000.0;
/// No honest machine has as many rows in a day: one for each slot, and one more for each pause and each start
/// of its agent. SQLite sorts them, and for so many with long names it writes 10 MB to the disk. For all rows
/// of a stolen token that would be 80 MB each minute.
const MAX_ROWS: usize = 20_000;

unsafe extern "C" {
    /// Reads the time zone of the computer again. SQLite asks the C library for the local time, and that
    /// one knows only the zone from its first call, except on a Mac. The function has a lock of its own.
    #[cfg_attr(windows, link_name = "_tzset")]
    safe fn tzset();
}

/// From one midnight of the hub computer to the next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Day {
    pub from_ms: u64,
    pub to_ms: u64,
}

impl Day {
    /// The day of this moment. It can have 23 or 25 hours, and in some countries the clock changes exactly
    /// at midnight. So this looks for the quarters of an hour at which the date changes.
    pub fn of(db: &Connection, unix_ms: u64) -> rusqlite::Result<Self> {
        tzset();
        let query = "WITH RECURSIVE quarter(t) AS (
               SELECT ?1 / 900 * 900 - 108000
               UNION ALL SELECT t + 900 FROM quarter WHERE t < ?1 + 108000)
             SELECT max(t) FILTER (WHERE t <= ?1) + 900, min(t) FILTER (WHERE t > ?1) FROM quarter
             WHERE date(t, 'unixepoch', 'localtime') <> date(?1, 'unixepoch', 'localtime')";
        let ms = |second: i64| second.max(0) as u64 * 1_000;
        db.query_row(query, [(unix_ms / 1_000) as i64], |row| {
            Ok(Self {
                from_ms: ms(row.get(0)?),
                to_ms: ms(row.get(1)?),
            })
        })
    }

    pub fn has(&self, unix_ms: u64) -> bool {
        (self.from_ms..self.to_ms).contains(&unix_ms)
    }
}

/// The date of this moment in the time zone of this computer.
pub fn date_at(db: &Connection, unix_ms: u64) -> rusqlite::Result<Date> {
    tzset();
    let query = "SELECT unixepoch(date(?1, 'unixepoch', 'localtime')) / 86400";
    let second = (unix_ms / 1_000) as i64;
    db.query_row(query, [second], |row| row.get(0)).map(Date)
}

/// What one machine has used.
#[derive(Clone, Debug, PartialEq)]
pub struct Used {
    pub watt_hours: f64,
    /// The time that is in it. If its parts have different times, the shortest one.
    pub covered_ms: u64,
    /// What the watts contain, the same for the whole day.
    pub scope: &'static str,
    pub is_estimated: bool,
    pub sources: BTreeSet<Word>,
}

/// The newest sum of every machine, by its row in the database. One is missing if nobody measured it today
/// or if its sum failed.
pub struct Today {
    pub at: Now,
    pub day: Day,
    /// What electricity costs on this day.
    pub price: Option<Price>,
    pub machines: HashMap<i64, Used>,
}

/// The rows of one slot together.
#[derive(Clone, Default)]
struct Slot {
    covered_ms: i64,
    rows: i64,
    n: i64,
    /// How long one sample stands for, in the row with the shortest steps and in the one with the longest.
    shortest: f64,
    longest: f64,
}

impl Slot {
    fn add(&mut self, row: &Row, covered_ms: i64) {
        let step = covered_ms as f64 / row.n() as f64;
        self.shortest = if self.rows == 0 {
            step
        } else {
            self.shortest.min(step)
        };
        self.longest = self.longest.max(step);
        self.covered_ms += covered_ms;
        self.rows += 1;
        self.n += row.n();
    }

    /// How long somebody measured a part that has so many samples in this slot. In one row the others cover
    /// a failed read. But two rows can be from two times, for example if somebody has set the clock of the
    /// hub back, and the part can be in only one of them. So it gets the least time that its samples can
    /// stand for: they are the ones with the shortest steps, or the missing ones have the longest.
    fn covered(&self, n: i64) -> i64 {
        let missing = (self.n - n).max(0);
        if self.rows == 1 || missing == 0 {
            return self.covered_ms;
        }
        let without_missing = self.covered_ms as f64 - missing as f64 * self.longest;
        without_missing.max(n as f64 * self.shortest) as i64
    }

    /// The energy of a part with these samples in its covered time. In one row it is their average. In two
    /// rows a sample of one can stand for more time than a sample of the other. So each one gets the shortest
    /// step, and the time that is left gets the lowest watts.
    fn watt_hours(&self, watts: &Watts, covered_ms: i64) -> f64 {
        // First the hours, because hostile watts times milliseconds can be more than a number can be.
        let (n, covered) = (watts.n as f64, covered_ms as f64 / HOUR_MS);
        if self.rows == 1 {
            return watts.sum / n * covered;
        }
        let shortest = self.shortest / HOUR_MS;
        watts.sum * shortest + watts.lowest * (covered - n * shortest)
    }
}

/// The samples of a part in one slot.
#[derive(Default)]
struct Watts {
    n: i64,
    sum: f64,
    lowest: f64,
}

impl Watts {
    fn add(&mut self, n: i64, sum: f64, lowest: f64) {
        self.lowest = if self.n == 0 {
            lowest
        } else {
            self.lowest.min(lowest)
        };
        self.n += n;
        self.sum += sum;
    }
}

/// The processor or one card.
#[derive(Default)]
struct Part {
    watt_hours: f64,
    covered_ms: i64,
    is_estimated: bool,
    sources: BTreeSet<Word>,
    /// The slot that comes next into the sum. Another source can still have samples of it.
    place: usize,
    watts: Watts,
}

impl Part {
    fn end_slot(&mut self, slots: &[Slot]) {
        let watts = std::mem::take(&mut self.watts);
        if watts.n > 0 {
            let slot = &slots[self.place];
            let covered_ms = slot.covered(watts.n);
            self.watt_hours += slot.watt_hours(&watts, covered_ms);
            self.covered_ms += covered_ms;
        }
    }
}

/// Adds up the energy of one machine in this day. None if nobody measured its watts. If somebody has set the
/// clock of the hub back, some of its rows are later than now, but they are from today. Its rows are never in
/// memory all at once, because a stolen token can store many.
pub fn add_up(db: &mut Connection, node: i64, day: Day) -> rusqlite::Result<Option<Used>> {
    let window = Window {
        table: "p10",
        from_ms: day.from_ms as i64,
        to_ms: day.to_ms as i64 - 1,
        step_ms: SLOT_MS,
    };
    // Both tables at one moment.
    let db = db.transaction()?;
    if has_more_rows(&db, node, window.from_ms, window.to_ms, MAX_ROWS)? {
        return Ok(None);
    }
    // No machine has more watts than one answer of the history can have.
    let Some(series) = series(&db, node, &POWERS, &window)? else {
        return Ok(None);
    };
    let mut slots = vec![Slot::default(); window.steps()];
    walk(&db, node, window.from_ms, None, |before, row| {
        let place = usize::try_from(window.place(row.slot_ms)).ok();
        if let Some(slot) = place.and_then(|place| slots.get_mut(place)) {
            slot.add(row, covered(before, row, window.from_ms));
        }
    })?;

    let mut parts: BTreeMap<_, Part> = BTreeMap::new();
    let mut query = db.prepare(&of_slots("p10", "one.t, series, n, sum, lo", series.keys()))?;
    let first_and_last = params![
        window.from_ms / 1_000,
        window.to_ms / 1_000,
        SLOT_MS / 1_000
    ];
    let mut rows = query.query(first_and_last)?;
    while let Some(row) = rows.next()? {
        let place = window.place(row.get::<_, i64>(0)? * 1_000) as usize;
        if slots[place].covered_ms == 0 {
            continue;
        }
        let key = &series[&row.get(1)?];
        let part = parts.entry((key.metric, &key.gpu)).or_default();
        if part.place != place {
            part.end_slot(&slots);
        }
        part.place = place;
        part.watts.add(row.get(2)?, row.get(3)?, row.get(4)?);
        part.is_estimated |= key.status != MEASURED;
        part.sources.insert(key.source.clone());
    }
    parts.values_mut().for_each(|part| part.end_slot(&slots));
    // Without any time nobody has measured it.
    parts.retain(|_, part| part.covered_ms > 0);

    let has = |metric: &str| parts.keys().any(|(known, _)| *known == metric);
    let (scope, metrics) = power_scope(has);
    parts.retain(|(metric, _), _| metrics.contains(metric));
    let Some(covered_ms) = parts.values().map(|part| part.covered_ms).min() else {
        return Ok(None);
    };
    let mut used = Used {
        watt_hours: 0.0,
        covered_ms: covered_ms as u64,
        scope,
        is_estimated: scope != "machine",
        sources: BTreeSet::new(),
    };
    for part in parts.into_values() {
        used.watt_hours += part.watt_hours;
        used.is_estimated |= part.is_estimated;
        used.sources.extend(part.sources);
    }
    // A hostile machine can send up to this number of watts for every slot.
    used.watt_hours = used.watt_hours.clamp(-MAX_NUMBER, MAX_NUMBER);
    Ok(Some(used))
}
