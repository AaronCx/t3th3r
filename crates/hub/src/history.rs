//! What the hub knows about the past of a machine. No function here reads a clock.
//!
//! A chart must not show what nobody measured. So a line ends where a hole begins, and a value from
//! another source is on another line.

mod breaks;
pub mod energy;
mod recent;

use crate::fleet::{Now, POWERS, power_scope, real, rounded, word};
use breaks::{HOLE_MS, Hole, Row, holes, split, walk};
pub(crate) use recent::Recent;
use recent::{SHORTEST_STEP_MS, Single};
use rusqlite::{Connection, params};
use std::collections::{BTreeMap, BTreeSet};
use t3th3r_proto::api::{Break, History, Point, Series, Value, Word};
use t3th3r_proto::v2::{GpuMetrics, MAX_WHOLE, Metrics, WITHOUT_HISTORY};

const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const DAY_MS: i64 = 24 * HOUR_MS;
/// The shortest step in the database.
const SLOT_MS: i64 = 10_000;

// The largest answer, and with it the time that others wait for the database.
const MAX_METRICS: usize = 8;
/// The most series that one answer has, and that the hub reads for it.
const MAX_LINES: usize = 32;
const MAX_STEPS: i64 = 1_000;
const MAX_BREAKS: usize = 1_000;

/// The one metric that no agent sends.
const POWER: &str = "power";

/// What somebody wants to know.
pub struct Question {
    pub(crate) device: String,
    metrics: Vec<&'static str>,
    range_ms: i64,
}

impl Question {
    /// Reads what an address has behind the `?`. None if something in it is wrong. No good question
    /// needs a `%`.
    pub fn read(text: &str) -> Option<Self> {
        let (mut device, mut range, mut metrics) = (None, None, Vec::new());
        for part in text.split('&') {
            let (name, value) = part.split_once('=')?;
            let is_new = match name {
                "device" => device.replace(value).is_none(),
                "range" => range.replace(value).is_none(),
                "metric" => {
                    let metric = metric(value)?;
                    let is_new = !metrics.contains(&metric);
                    metrics.push(metric);
                    is_new && metrics.len() <= MAX_METRICS
                }
                _ => false,
            };
            if !is_new {
                return None;
            }
        }
        (!metrics.is_empty()).then_some(Self {
            device: device?.into(),
            metrics,
            range_ms: range_ms(range?)?,
        })
    }

    /// Whether the answer has seconds. Only the memory of the hub knows them.
    pub(crate) fn has_seconds(&self) -> bool {
        self.range_ms <= 5 * MINUTE_MS
    }

    /// The metrics to read. The hub calculates `power` from others.
    pub(crate) fn sources(&self) -> Vec<&'static str> {
        let mut metrics = self.metrics.clone();
        if let Some(place) = metrics.iter().position(|metric| *metric == POWER) {
            metrics.remove(place);
            metrics.extend(POWERS.iter().filter(|part| !self.metrics.contains(part)));
        }
        metrics
    }
}

fn metric(name: &str) -> Option<&'static str> {
    let mut known = Metrics::NAMES.iter().chain(GpuMetrics::NAMES);
    let known = known.find(|known| **known == name && !WITHOUT_HISTORY.contains(known));
    known.copied().or((name == POWER).then_some(POWER))
}

/// A whole number of minutes, hours or days, from `1m` to `7d`.
fn range_ms(text: &str) -> Option<i64> {
    let (number, unit) = text.split_at_checked(text.len().checked_sub(1)?)?;
    let unit_ms = match unit {
        "m" => MINUTE_MS,
        "h" => HOUR_MS,
        "d" => DAY_MS,
        _ => return None,
    };
    let is_number = (1..=5).contains(&number.len()) && number.bytes().all(|b| b.is_ascii_digit());
    let ms = is_number.then(|| number.parse::<i64>().ok())?? * unit_ms;
    (MINUTE_MS..=7 * DAY_MS).contains(&ms).then_some(ms)
}

/// What makes a series, as in the database.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key {
    pub metric: &'static str,
    pub gpu: Option<String>,
    pub source: Word,
    pub unit: Word,
    pub status: Word,
}

/// What the memory of the hub adds to the answer.
pub struct Latest {
    pub(crate) node: i64,
    pub(crate) is_online: bool,
    /// The first sample that is in memory.
    pub(crate) first_ms: Option<i64>,
    /// When the boot clock of the machine began. The times below come from it, so the rows need the same
    /// one. None for a longer range.
    pub(crate) began_ms: Option<i64>,
    /// When the samples of the last 5 minutes were taken, and their values. Empty for a longer range.
    pub(crate) samples: Vec<i64>,
    pub(crate) values: Vec<(Key, Vec<Single>)>,
}

/// The time of an answer, in steps that begin at whole multiples of their length. So the points stay
/// where they are from one question to the next.
struct Window {
    table: &'static str,
    /// The beginning of the first step.
    from_ms: i64,
    to_ms: i64,
    step_ms: i64,
}

impl Window {
    fn new(range_ms: i64, to_ms: i64) -> Self {
        let (table, steps): (_, &[i64]) = if range_ms <= 33 * HOUR_MS {
            ("p10", &[10, 20, 30, 60, 120])
        } else {
            ("p300", &[300, 600, 900])
        };
        // The first and the last step can both be there only in part.
        let fits = |step_ms: &i64| (range_ms + step_ms - 1) / step_ms < MAX_STEPS;
        let mut steps = steps.iter().map(|seconds| seconds * 1_000);
        let step_ms = steps.find(fits).expect("no range is that long");
        Self {
            table,
            from_ms: (to_ms - range_ms).max(0) / step_ms * step_ms,
            to_ms,
            step_ms,
        }
    }

    /// Whether a hole is long enough to be seen in this time.
    fn shows(&self, hole: &Hole) -> bool {
        let is_long = hole.length() >= self.step_ms / 2;
        is_long && hole.to_ms > self.from_ms && hole.from_ms < self.to_ms
    }

    fn place(&self, ms: i64) -> i64 {
        (ms - self.from_ms).div_euclid(self.step_ms)
    }

    /// The number of steps.
    fn steps(&self) -> usize {
        self.place(self.to_ms) as usize + 1
    }

    /// All steps. The last one ends now, so its value does not lie in the future.
    fn spans(&self) -> Vec<Span> {
        let span = |step| {
            let from_ms = self.from_ms + step as i64 * self.step_ms;
            let to_ms = self.to_ms.min(from_ms + self.step_ms);
            Span {
                step,
                from_ms,
                to_ms,
            }
        };
        (0..self.steps()).map(span).collect()
    }
}

/// A step from the database that is in the answer, with the time that it stands for.
struct Span {
    step: usize,
    from_ms: i64,
    to_ms: i64,
}

impl Span {
    fn middle(&self) -> i64 {
        self.from_ms + (self.to_ms - self.from_ms) / 2
    }

    /// Whether a sample in memory is one of this step.
    fn has(&self, ms: i64) -> bool {
        is_in(self.from_ms, self.to_ms, ms)
    }

    fn dot(&self, value: f64, limits: Option<[f64; 2]>) -> Dot {
        Dot {
            from_ms: self.from_ms,
            to_ms: self.to_ms,
            at_ms: self.middle(),
            value,
            limits,
        }
    }
}

/// Whether a sample in memory is from a time in the database. The two times come from two requests, so they
/// are not exactly the same.
fn is_in(from_ms: i64, to_ms: i64, ms: i64) -> bool {
    let away = SHORTEST_STEP_MS as i64;
    (from_ms - away..=to_ms + away).contains(&ms)
}

/// A point of a line, with the time that it stands for.
struct Dot {
    from_ms: i64,
    to_ms: i64,
    at_ms: i64,
    value: f64,
    limits: Option<[f64; 2]>,
}

impl Dot {
    fn single(at_ms: i64, value: f64) -> Self {
        Self {
            from_ms: at_ms,
            to_ms: at_ms,
            at_ms,
            value,
            limits: None,
        }
    }
}

/// The samples of one series in one step, added up.
#[derive(Clone, Copy)]
struct Step {
    n: i64,
    sum: f64,
    lowest: f64,
    highest: f64,
}

const EMPTY: Step = Step {
    n: 0,
    sum: 0.0,
    lowest: f64::INFINITY,
    highest: f64::NEG_INFINITY,
};

impl Step {
    fn add(&mut self, other: Self) {
        self.n += other.n;
        self.sum += other.sum;
        self.lowest = self.lowest.min(other.lowest);
        self.highest = self.highest.max(other.highest);
    }

    fn average(&self) -> f64 {
        self.sum / self.n as f64
    }
}

/// What the hub knows about one series.
struct Line {
    steps: Vec<Step>,
    singles: Vec<Single>,
}

impl Line {
    fn new(window: &Window) -> Self {
        Self {
            steps: vec![EMPTY; window.steps()],
            singles: Vec::new(),
        }
    }

    fn is_empty(&self) -> bool {
        self.singles.is_empty() && self.steps.iter().all(|step| step.n == 0)
    }
}

type Lines = BTreeMap<Key, Line>;

/// Answers a question. None if the answer would have too many series.
pub fn read(
    db: &mut Connection,
    now: Now,
    question: &Question,
    latest: Latest,
) -> rusqlite::Result<Option<History>> {
    let window = Window::new(question.range_ms, now.unix_ms as i64);
    // All tables at one moment. Otherwise a bucket that comes meanwhile could look like a hole.
    let db = db.transaction()?;
    let metrics = question.sources();
    let Some(series) = series(&db, latest.node, &metrics, &window)? else {
        return Ok(None);
    };
    let mut lines = lines(&db, &series, &window)?;
    let mut known = Known::read(&db, &latest, &window)?;
    drop(db);
    known.add_rest(&latest, question, &window);
    let spans = match question.has_seconds() {
        true => known.missed(&window),
        false => window.spans(),
    };
    for (key, mut singles) in latest.values {
        singles.retain(|one| (window.from_ms..=window.to_ms).contains(&one.at_ms));
        let line = lines.entry(key).or_insert_with(|| Line::new(&window));
        line.singles = singles;
    }

    let mut holes = split(known.holes, &latest.samples);
    holes.retain(|hole| window.shows(hole));
    let cuts = Cuts::new(&holes, known.slots, question);
    let mut answer = Vec::new();
    for metric in &question.metrics {
        if *metric == POWER {
            answer.extend(power(&lines, &spans, &window, &cuts));
        }
        for (key, line) in lines.iter().filter(|(key, _)| key.metric == *metric) {
            let is_level = key.unit == "level";
            let dots = dots(singles(line), &spans, |span| {
                let sum = line.steps[span.step];
                // A level is no quantity, so nobody can say what its average means.
                let value = if is_level { sum.highest } else { sum.average() };
                let dot = span.dot(value, Some([sum.lowest, sum.highest]));
                (sum.n > 0).then_some((dot, ()))
            });
            let dots: Vec<_> = dots.into_iter().map(|(dot, ())| dot).collect();
            if !dots.is_empty() {
                answer.push(Series {
                    metric: key.metric.into(),
                    gpu: key.gpu.clone(),
                    sources: vec![key.source.clone()],
                    unit: key.unit.clone(),
                    status: key.status.clone(),
                    scope: None,
                    pieces: pieces(&dots, &key.unit, &window, &cuts),
                });
            }
        }
    }
    if answer.len() > MAX_LINES {
        return Ok(None);
    }
    let old = holes.len().saturating_sub(MAX_BREAKS);
    holes.drain(..old);
    let shown = |hole: Hole| Break {
        kind: hole.kind.into(),
        from_ms: hole.from_ms.max(window.from_ms) as u64,
        to_ms: hole.to_ms.min(window.to_ms) as u64,
        ms: (hole.length() as u64).min(MAX_WHOLE),
    };
    Ok(Some(History {
        device: question.device.clone(),
        from_ms: window.from_ms as u64,
        to_ms: window.to_ms as u64,
        step_ms: if question.has_seconds() {
            1_000
        } else {
            window.step_ms as u64
        },
        series: answer,
        breaks: holes.into_iter().map(shown).collect(),
    }))
}

/// The series of these metrics by their IDs. None if too many of them have a value in this time.
fn series(
    db: &Connection,
    node: i64,
    metrics: &[&'static str],
    window: &Window,
) -> rusqlite::Result<Option<BTreeMap<i64, Key>>> {
    let query = "SELECT id, metric, gpu, source, unit, status FROM series WHERE node = ?1";
    let mut query = db.prepare(query)?;
    let mut found = query.query([node])?;
    let mut series = BTreeMap::new();
    while let Some(row) = found.next()? {
        let name = row.get_ref(1)?.as_str()?;
        let Some(metric) = metrics.iter().find(|metric| **metric == name) else {
            continue;
        };
        let text = |column| -> rusqlite::Result<Word> { Ok(word(row.get_ref(column)?.as_str()?)) };
        let gpu = text(2)?;
        let key = Key {
            metric,
            gpu: (!gpu.is_empty()).then(|| gpu.into_owned()),
            source: text(3)?,
            unit: text(4)?,
            status: text(5)?,
        };
        series.insert(row.get(0)?, key);
    }
    if series.len() > MAX_LINES {
        // Most of them can be from another time. The table with 5 minutes says it with few rows.
        let mut query = db.prepare(&of_slots("p300", "DISTINCT series", series.keys()))?;
        let slots = params![window.from_ms / 300_000 * 300, window.to_ms / 1_000, 300];
        let rows = query.query_map(slots, |row| row.get(0))?;
        let used = rows.collect::<rusqlite::Result<BTreeSet<i64>>>()?;
        series.retain(|id, _| used.contains(id));
    }
    Ok((series.len() <= MAX_LINES).then_some(series))
}

/// Looks up every slot by the key of the table. That key begins with the time, so reading the whole
/// time would also read all other series.
fn of_slots<'a>(table: &str, columns: &str, series: impl Iterator<Item = &'a i64>) -> String {
    let series: Vec<_> = series.map(i64::to_string).collect();
    format!(
        "WITH RECURSIVE slot(t) AS (SELECT ?1 UNION ALL SELECT t + ?3 FROM slot WHERE t + ?3 <= ?2)
         SELECT {columns} FROM slot CROSS JOIN {table} AS one ON one.t = slot.t AND series IN ({})",
        series.join(", ")
    )
}

fn lines(db: &Connection, series: &BTreeMap<i64, Key>, window: &Window) -> rusqlite::Result<Lines> {
    let mut lines = Lines::new();
    let columns = "one.t, series, n, sum, lo, hi";
    let mut query = db.prepare(&of_slots(window.table, columns, series.keys()))?;
    let length = if window.table == "p10" { 10 } else { 300 };
    let slots = params![window.from_ms / 1_000, window.to_ms / 1_000, length];
    let mut rows = query.query(slots)?;
    while let Some(row) = rows.next()? {
        let key = &series[&row.get(1)?];
        if !lines.contains_key(key) {
            lines.insert(key.clone(), Line::new(window));
        }
        let steps = &mut lines.get_mut(key).expect("it is there now").steps;
        steps[window.place(row.get::<_, i64>(0)? * 1_000) as usize].add(Step {
            n: row.get(2)?,
            sum: row.get(3)?,
            lowest: row.get(4)?,
            highest: row.get(5)?,
        });
    }
    Ok(lines)
}

/// When the machine had samples.
struct Known {
    /// The slots of 10 seconds with a row. For longer steps nobody needs them.
    slots: BTreeMap<i64, Slot>,
    /// The times without a row that are long enough to be seen. The memory can know samples of them.
    holes: Vec<Hole>,
    /// The last one in the database.
    end_ms: Option<i64>,
}

/// The rows of one slot together. With two clocks they do not have to begin and end with it.
struct Slot {
    from_ms: i64,
    to_ms: i64,
    /// Whether the memory has a sample of it.
    is_known: bool,
    /// Whether the memory misses 2 samples or more of one of its rows.
    is_missed: bool,
    /// Whether its rows follow each other. If the first one was late and the machine slept before the
    /// second one, both can be in one slot, and then their sum belongs to no time.
    is_one_time: bool,
}

impl Slot {
    fn new(row: &Row) -> Self {
        Self {
            from_ms: row.first_ms,
            to_ms: row.end_ms(),
            is_known: false,
            is_missed: false,
            is_one_time: true,
        }
    }

    fn add(&mut self, row: &Row, samples: &[i64]) {
        let (from_ms, to_ms) = (row.first_ms, row.end_ms());
        let known = samples.iter().filter(|ms| is_in(from_ms, to_ms, **ms));
        let known = known.count() as i64;
        self.is_known |= known > 0;
        self.is_missed |= known + 2 <= row.n();
        let away = (from_ms - self.to_ms).max(self.from_ms - to_ms);
        self.is_one_time &= row.has_time && away <= HOLE_MS;
        self.from_ms = self.from_ms.min(from_ms);
        self.to_ms = self.to_ms.max(to_ms);
    }
}

impl Known {
    fn read(db: &Connection, latest: &Latest, window: &Window) -> rusqlite::Result<Self> {
        let mut known = Self {
            slots: BTreeMap::new(),
            holes: Vec::new(),
            end_ms: None,
        };
        let (from_ms, began_ms) = (window.from_ms, latest.began_ms);
        walk(db, latest.node, from_ms, began_ms, |before, row| {
            if window.step_ms == SLOT_MS {
                let slot = known.slots.entry(row.slot_ms);
                let slot = slot.or_insert_with(|| Slot::new(row));
                slot.add(row, &latest.samples);
            }
            if !row.has_time {
                return;
            }
            // A new machine can have stopped before its first row.
            if let (None, Some(_), Some(first_ms)) = (before, began_ms, latest.first_ms) {
                known.add_no_data(first_ms, row.first_ms, window);
            }
            let holes = holes(before, row, &latest.samples);
            known.holes.extend(holes.filter(|hole| window.shows(hole)));
            known.end_ms = Some(row.end_ms());
        })?;
        Ok(known)
    }

    /// Adds the time after the last row.
    fn add_rest(&mut self, latest: &Latest, question: &Question, window: &Window) {
        // Before the first sample of a new machine nothing is missing.
        let end_ms = self.end_ms.or(latest.first_ms).unwrap_or(window.from_ms);
        // The newest bucket is up to 20 seconds old while everything is fine.
        let is_fresh = latest.is_online && window.to_ms - end_ms <= 30_000;
        if question.has_seconds() || !is_fresh {
            self.add_no_data(end_ms, window.to_ms, window);
        }
    }

    /// Adds a time without a row. Nobody knows the reason yet.
    fn add_no_data(&mut self, from_ms: i64, to_ms: i64, window: &Window) {
        let hole = Hole {
            kind: "no_data",
            from_ms,
            to_ms,
        };
        if window.shows(&hole) {
            self.holes.push(hole);
        }
    }

    /// The steps for an answer in seconds: the ones of which the memory misses 2 samples or more. Then the
    /// hub was away, or the network. For a single one a chart does not have to give up the others.
    fn missed(&self, window: &Window) -> Vec<Span> {
        let mut spans = Vec::new();
        for (slot_ms, slot) in &self.slots {
            let span = Span {
                step: window.place(*slot_ms) as usize,
                from_ms: slot.from_ms,
                to_ms: slot.to_ms,
            };
            let is_missed = slot.is_missed || !slot.is_known;
            let is_inside = (window.from_ms..=window.to_ms).contains(&span.middle());
            if is_missed && slot.is_one_time && is_inside && span.step < window.steps() {
                spans.push(span);
            }
        }
        spans
    }
}

/// Where a line ends.
struct Cuts {
    /// The middle of each hole, in order.
    middles: Vec<i64>,
    /// See `Known`. None in seconds, because there every point stands at the time of its samples.
    slots: Option<BTreeMap<i64, Slot>>,
}

impl Cuts {
    fn new(holes: &[Hole], slots: BTreeMap<i64, Slot>, question: &Question) -> Self {
        let mut middles: Vec<_> = holes.iter().map(Hole::middle).collect();
        middles.sort();
        let slots = (!question.has_seconds()).then_some(slots);
        Self { middles, slots }
    }

    fn is_between(&self, before: &Dot, after: &Dot) -> bool {
        let next = self.middles.partition_point(|ms| *ms < before.at_ms);
        if self.middles.get(next).is_some_and(|ms| *ms < after.at_ms) {
            return true;
        }
        let ms = after.from_ms - before.to_ms;
        ms > HOLE_MS && !(ms == SLOT_MS && self.is_skipped(before.to_ms))
    }

    /// Two clocks that are 5 seconds apart leave a slot empty now and then, and its samples are in the
    /// slots beside it. A whole step of 20 seconds or more never stays empty like this. If the machine
    /// really has no sample in this slot, there is a hole.
    fn is_skipped(&self, slot_ms: i64) -> bool {
        let slots = self.slots.as_ref();
        slots.is_some_and(|slots| !slots.contains_key(&slot_ms))
    }
}

/// The values of a line in memory, in the form for `dots`.
fn singles(line: &Line) -> Vec<(Dot, ())> {
    let dot = |one: &Single| (Dot::single(one.at_ms, one.value), ());
    line.singles.iter().map(dot).collect()
}

/// The points of a line, each with its label: these steps, and the single samples outside of them.
/// `stored` gives the point of a step, if the database has one.
fn dots<T>(
    singles: Vec<(Dot, T)>,
    spans: &[Span],
    stored: impl Fn(&Span) -> Option<(Dot, T)>,
) -> Vec<(Dot, T)> {
    let (mut all, mut steps) = (singles, Vec::new());
    for span in spans {
        if let Some(step) = stored(span) {
            all.retain(|(one, _)| !span.has(one.at_ms));
            steps.push(step);
        }
    }
    all.extend(steps);
    all.sort_by_key(|(dot, _)| dot.at_ms);
    all
}

/// What the machine drew, by the same rule as for its newest watts. There is one scope for the whole
/// time, and a point needs a value of every part.
fn power(lines: &Lines, spans: &[Span], window: &Window, cuts: &Cuts) -> Vec<Series> {
    let lines = lines.iter().filter(|(_, line)| !line.is_empty());
    let mut of: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for (key, line) in lines {
        let one = of.entry((key.metric, &key.gpu)).or_default();
        one.push((key, line));
    }
    let has = |metric: &str| of.keys().any(|(known, _)| *known == metric);
    let (scope, metrics) = power_scope(has);
    of.retain(|(metric, _), _| metrics.contains(metric));
    // From here on these are the parts that one point adds up.
    let parts = of;
    if parts.is_empty() {
        return Vec::new();
    }
    let label = |keys: &mut dyn Iterator<Item = &Key>| {
        let mut sources = BTreeSet::new();
        let mut is_estimated = scope != "machine";
        for key in keys {
            sources.insert(key.source.clone());
            is_estimated |= key.status != "measured";
        }
        (sources, is_estimated)
    };

    let mut samples: BTreeMap<u32, Vec<(&Key, &Single)>> = BTreeMap::new();
    for (key, line) in parts.values().flatten() {
        for one in &line.singles {
            samples.entry(one.sample).or_default().push((key, one));
        }
    }
    let whole = samples.values().filter(|all| all.len() == parts.len());
    let singles: Vec<_> = whole
        .map(|all| {
            // As old as its oldest part.
            let at_ms = all.iter().map(|(_, one)| one.at_ms).min();
            let value = all.iter().map(|(_, one)| one.value).sum();
            let dot = Dot::single(at_ms.unwrap_or_default(), value);
            (dot, label(&mut all.iter().map(|(key, _)| *key)))
        })
        .collect();
    let stored = |span: &Span| {
        let part = |lines: &Vec<_>| largest(lines, span.step);
        let all: Option<Vec<_>> = parts.values().map(part).collect();
        let all = all?;
        let value = all.iter().map(|(_, sum)| sum.average()).sum();
        // The lowest values of two parts do not have to come together.
        let limits = match &all[..] {
            [(_, only)] => Some([only.lowest, only.highest]),
            _ => None,
        };
        let label = label(&mut all.iter().map(|(key, _)| *key));
        Some((span.dot(value, limits), label))
    };

    let mut found: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for (dot, label) in dots(singles, spans, stored) {
        found.entry(label).or_default().push(dot);
    }
    let series = |((sources, is_estimated), dots): ((BTreeSet<Word>, bool), Vec<Dot>)| Series {
        metric: POWER.into(),
        gpu: None,
        sources: sources.into_iter().collect(),
        unit: "watts".into(),
        status: if is_estimated {
            "estimated"
        } else {
            "measured"
        }
        .into(),
        scope: Some(scope.into()),
        pieces: pieces(&dots, "watts", window, cuts),
    };
    found.into_iter().map(series).collect()
}

/// A part with two sources in one step counts with the one that has more samples.
fn largest<'a>(lines: &[(&'a Key, &Line)], step: usize) -> Option<(&'a Key, Step)> {
    let steps = lines.iter().map(|(key, line)| (*key, line.steps[step]));
    let steps = steps.filter(|(_, sum)| sum.n > 0);
    steps.max_by_key(|(_, sum)| sum.n)
}

fn pieces(dots: &[Dot], unit: &str, window: &Window, cuts: &Cuts) -> Vec<Vec<Point>> {
    let is_real = matches!(unit, "percent" | "watts" | "celsius");
    let value = |value: f64| match is_real {
        true => short(value),
        false => whole(value.round()),
    };
    let point = |dot: &Dot| {
        // A tenth of a second is enough for any chart.
        let at = ((dot.at_ms - window.from_ms) as f64 / 100.0).round() / 10.0;
        let (at, middle) = (short(at), value(dot.value));
        match dot.limits {
            Some([lowest, highest]) => Point::Step([at, middle, value(lowest), value(highest)]),
            None => Point::Sample([at, middle]),
        }
    };
    let pieces = dots.chunk_by(|before, after| !cuts.is_between(before, after));
    pieces
        .map(|piece| piece.iter().map(point).collect())
        .collect()
}

/// With two decimals at most. A long answer has many thousands.
fn short(value: f64) -> Value {
    whole(real(rounded(Value::Real(value))))
}

/// As a whole number if it is one.
fn whole(value: f64) -> Value {
    if value.fract() == 0.0 && (0.0..=MAX_WHOLE as f64).contains(&value) {
        Value::Whole(value as u64)
    } else {
        Value::Real(value)
    }
}
