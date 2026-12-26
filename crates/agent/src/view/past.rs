//! The last 5 minutes of all machines, for the graphs: the history of the hub, and then one point for each new answer,
//! by the rules of the page (`web/src/lines.ts`). `shown.json` has some cases, and `shown.rs` the test. All times are
//! by the clock of the hub, which is the one of this computer too.

use super::ask::Problem;
use super::card;
use super::shown::number;
use super::words;
use std::borrow::Cow;
use std::mem;
use std::time::Instant;
use t3th3r_proto::api::{Break, Device, Devices, History, Metric, Point, Series};

const SPAN_MS: u64 = 300_000;
const GAP_MS: u64 = 5_000;
/// After a gap an agent sends what the hub has missed.
const LATE_MS: u64 = 15_000;
/// The same reading comes in several answers, and the hub rounds the times of its history.
const NEXT_MS: u64 = 500;
/// After so long the hub calls a machine offline.
const SILENT_MS: u64 = 60_000;
/// More than this is no slow answer: somebody has set the clock, or the computer slept.
const JUMP_MS: u64 = 10_000;
/// So old a new reading can be. A graph ends that much before now, or its last place would blink.
const LAG_MS: u64 = 3_000;
const KEPT_MS: u64 = SPAN_MS + LAG_MS;

/// The end of the question for a history. A metric that a machine does not have is no error.
pub const QUESTION: &str =
    "metric=cpu_usage&metric=active_residency&metric=busiest_engine_usage&metric=power&range=5m";

/// A line without a hole. Nobody measured the time between two of them.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    /// What has to be the same for all points: the source, whether it is an estimate, and so on.
    key: String,
    /// The time and the value, the oldest first.
    pub points: Vec<(u64, f64)>,
}

fn key(gpu: Option<&str>, sources: &[Cow<str>], status: &str, scope: Option<&str>) -> String {
    format!("{:?}", (gpu, sources, status, scope))
}

pub fn newest(pieces: &[Piece]) -> Option<u64> {
    let (at, _) = pieces.last()?.points.last()?;
    Some(*at)
}

/// Adds a point if it is newer than all others.
fn add(pieces: &mut Vec<Piece>, key: &str, at: u64, value: f64) {
    let last = newest(pieces);
    if last.is_some_and(|last| at < last.saturating_add(NEXT_MS)) {
        return;
    }
    match pieces.last_mut() {
        Some(piece) if piece.key == key && last.is_some_and(|last| at - last <= GAP_MS) => {
            piece.points.push((at, value));
        }
        _ => pieces.push(Piece {
            key: key.into(),
            points: vec![(at, value)],
        }),
    }
}

/// The last old point of a piece stays, because the next one is about all the time since then. For a stored step that is
/// 10 seconds.
fn forget(pieces: &mut Vec<Piece>, now_ms: u64) {
    let is_old = |(at, _): &(u64, f64)| now_ms.saturating_sub(*at) > KEPT_MS;
    pieces.retain(|piece| piece.points.last().is_some_and(|last| !is_old(last)));
    for piece in pieces {
        let old = piece.points.iter().rposition(is_old);
        piece.points.drain(..old.unwrap_or(0));
    }
}

/// The past of one machine.
#[derive(Debug, Default)]
pub struct Lines {
    /// CPU, main GPU and power.
    pub kinds: [Vec<Piece>; 3],
    main_gpu: Option<String>,
    /// The last time without data that is over, as far as the hub has said it.
    gap: Option<Break>,
    /// When to ask for the history, also for what the agent has sent late.
    pub again: Option<u64>,
    /// The question after that one.
    after: Option<u64>,
    /// The machine had too many sources for one answer.
    pub is_refused: bool,
}

impl Lines {
    /// Asks at once and again after some seconds. One that waits already keeps its place before the others.
    pub fn begin(&mut self, now_ms: u64) {
        self.again = Some(self.again.map_or(now_ms, |again| again.min(now_ms)));
        self.after = Some(now_ms.saturating_add(LATE_MS));
    }

    /// The question that `again` wanted is out.
    pub fn asked(&mut self) {
        self.again = self.after.take();
    }

    /// Adds the readings of an answer.
    pub fn hear(&mut self, device: &Device, now_ms: u64) {
        let main = card::main_gpu(device);
        let of_gpu = |name| main.and_then(|gpu| gpu.metrics.get(name));
        let usage = |gpu: Option<&str>, metric: Option<&Metric>| {
            let metric = metric?;
            let key = key(
                gpu,
                std::slice::from_ref(&metric.source),
                &metric.status,
                None,
            );
            Some((key, metric.value?, metric.age_ms.unwrap_or(0)))
        };
        self.main_gpu.clone_from(&device.main_gpu);
        let gpu = of_gpu("active_residency").or_else(|| of_gpu("busiest_engine_usage"));
        let watts = device.power.as_ref().map(|power| {
            let key = key(None, &power.sources, &power.status, Some(&power.scope));
            (key, power.value, power.age_ms)
        });
        let new = [
            usage(None, device.metrics.get("cpu_usage")),
            usage(device.main_gpu.as_deref(), gpu),
            watts,
        ];
        let mut gap = None;
        for (pieces, new) in self.kinds.iter_mut().zip(new) {
            // An old one would leave the line at once, and each answer would find the same gap again.
            if let Some((key, value, age)) = new.filter(|(.., age)| *age <= KEPT_MS) {
                let at = now_ms.saturating_sub(age);
                if newest(pieces).is_none_or(|last| at.saturating_sub(last) > GAP_MS) {
                    gap = gap.max(Some(at));
                }
                add(pieces, &key, at, number(value));
            }
            forget(pieces, now_ms);
        }
        // A question that waits stays where it is. Otherwise a machine with a gap every few seconds would never get its
        // history.
        if let Some(at) = gap {
            let due = at.saturating_add(LATE_MS);
            match self.again {
                None => self.again = Some(due),
                Some(again) if due > again => self.after = self.after.max(Some(due)),
                Some(_) => {}
            }
        }
    }

    /// The history takes the place of the lines, and only newer points stay behind it.
    pub fn hear_history(&mut self, history: History) {
        let gpu = self.main_gpu.as_deref();
        let kinds: [(&[&str], _); 3] = [
            (&["cpu_usage"], None),
            (&["active_residency", "busiest_engine_usage"], gpu),
            (&["power"], None),
        ];
        for (pieces, (metrics, gpu)) in self.kinds.iter_mut().zip(kinds) {
            let own = history.series.iter();
            let own =
                own.filter(|one| metrics.contains(&&*one.metric) && one.gpu.as_deref() == gpu);
            let mut past: Vec<_> = own
                .flat_map(|one| pieces_of(one, history.from_ms))
                .collect();
            // By their ends, because a short piece of another source can lie inside of a long one.
            past.sort_by_key(|piece| piece.points.last().map(|(at, _)| *at));
            for Piece { key, points } in mem::replace(pieces, past) {
                for (at, value) in points {
                    add(pieces, &key, at, value);
                }
            }
            forget(pieces, history.to_ms);
        }
        // How long the one at the end gets, nobody knows. What stands below the graphs has its beginning.
        let breaks = history
            .breaks
            .into_iter()
            .filter(|one| one.kind != "no_data");
        self.gap = breaks.max_by_key(|one| one.to_ms);
        self.is_refused = false;
    }

    /// How long the last time without data was, and the sentence of the page about it. The lines have holes too, but
    /// only the hub knows a reason.
    pub fn gap(&self, now_ms: u64) -> Option<(u64, String)> {
        let Break {
            kind, to_ms, ms, ..
        } = self.gap.as_ref()?;
        if now_ms.saturating_sub(*to_ms) > SPAN_MS {
            return None;
        }
        let time = words::clock(to_ms.saturating_sub(*ms), now_ms);
        let time = time.map_or(String::new(), |time| format!(" at {time}"));
        let long = format!("no data for {}", words::old(*ms));
        let text = words::list([&*words::gap(kind), &long]);
        Some((*ms, format!("Gap{time}: {text}.")))
    }
}

fn pieces_of(series: &Series, from_ms: u64) -> impl Iterator<Item = Piece> {
    let scope = series.scope.as_deref();
    let key = key(
        series.gpu.as_deref(),
        &series.sources,
        &series.status,
        scope,
    );
    let point = move |point: &Point| {
        // A stored step has its lowest and highest value too.
        let (Point::Step([seconds, value, ..]) | Point::Sample([seconds, value])) = point;
        let after = (number(*seconds) * 1_000.0).round() as u64;
        (from_ms.saturating_add(after), number(*value))
    };
    series.pieces.iter().map(move |points| Piece {
        key: key.clone(),
        points: points.iter().map(point).collect(),
    })
}

pub const LIVE: &str = "last 5 minutes";

/// What stands below the graphs of a machine. `end` is the time of the newest point, and `seen` that of the last
/// message.
pub fn caption(end: u64, seen: Option<u64>, now_ms: u64) -> String {
    let is_silent = |since: u64| now_ms.saturating_sub(since) >= SILENT_MS;
    if !is_silent(end) {
        return LIVE.into();
    }
    // The message with the last point came a bit later than its reading, and the card has the time of the message too.
    let seen = seen.filter(|seen| is_silent(*seen) && seen.saturating_sub(end) <= GAP_MS);
    match words::clock(seen.unwrap_or(end), now_ms) {
        Some(time) => format!("no data since {time}"),
        None => "no data".into(),
    }
}

/// One point each second.
#[cfg(test)]
pub fn line(from: u64, values: &[f64]) -> Vec<Piece> {
    let at = |(index, value): (usize, &f64)| (from + index as u64 * 1_000, *value);
    vec![Piece {
        key: String::new(),
        points: values.iter().enumerate().map(at).collect(),
    }]
}

/// What the upper line of a graph of watts stands for.
pub fn highest(pieces: &[Piece]) -> f64 {
    let points = pieces.iter().flat_map(|piece| &piece.points);
    let most = points.map(|(_, value)| *value).fold(0.0, f64::max);
    const STEPS: [f64; 11] = [
        10.0, 20.0, 50.0, 100.0, 150.0, 200.0, 300.0, 400.0, 500.0, 750.0, 1_000.0,
    ];
    let step = STEPS.into_iter().find(|step| most <= *step);
    step.unwrap_or_else(|| (most / 500.0).ceil() * 500.0)
}

/// About how much time a place of a graph stands for.
pub fn step_ms(places: usize) -> u64 {
    SPAN_MS / places as u64
}

/// The averages of the places of a graph, the oldest first. Each place stands for the same seconds of the clock as long
/// as it is there, so a hill keeps its form while it moves. One without data for half of its time has none.
pub fn averages(pieces: &[Piece], now_ms: u64, places: usize) -> Vec<Option<f64>> {
    // Without rounding, each 5 minutes of the clock have the same places.
    let (span, count) = (u128::from(SPAN_MS), places as u128);
    let place_of = |ms: u64| (u128::from(ms) * count / span) as u64;
    let start_of = |place: u64| (u128::from(place) * span).div_ceil(count) as u64;
    let end = now_ms.saturating_sub(LAG_MS);
    let first = (place_of(end.saturating_sub(1)) + 1).saturating_sub(places as u64);
    // How long the line is in each place, and its values times that.
    let mut sums = vec![(0, 0.0); places];
    for Piece { points, .. } in pieces {
        // A reading is about the time before it.
        let mut from = points.first().map_or(0, |(at, _)| at.saturating_sub(1_000));
        for (at, value) in points {
            let (mut start, stop) = (from.max(start_of(first)), end.min(*at));
            while start < stop {
                let place = place_of(start);
                let next = stop.min(start_of(place + 1));
                let (long, sum) = &mut sums[(place - first) as usize];
                *long += next - start;
                *sum += value * (next - start) as f64;
                start = next;
            }
            from = *at;
        }
    }
    let places = (first..).zip(sums).map(|(place, (long, sum))| {
        // The last one has only begun.
        let start = start_of(place);
        let whole = end.min(start_of(place + 1)).saturating_sub(start);
        (long * 2 > whole).then_some(sum / long as f64)
    });
    places.collect()
}

/// The past of all machines, and whose history has to be asked for.
#[derive(Debug, Default)]
pub struct Past {
    /// With the ids, in the order of the hub.
    machines: Vec<(String, Lines)>,
    /// When the last answer came, by a clock that nobody sets and that stands still while the computer sleeps, and
    /// `now_ms` of that answer.
    last: Option<(Instant, u64)>,
    has_failed: bool,
}

impl Past {
    pub fn of(&self, id: &str) -> Option<&Lines> {
        let mut machines = self.machines.iter();
        machines.find(|(own, _)| own == id).map(|(_, lines)| lines)
    }

    /// The next answer, or none if the hub did not give one.
    pub fn hear(&mut self, all: Option<&Devices>, now: Instant) {
        let Some(all) = all else {
            self.has_failed = true;
            return;
        };
        let now_ms = all.now_ms;
        let before = self.last.replace((now, now_ms)).map(|(time, ms)| {
            let passed = now.saturating_duration_since(time).as_millis() as u64;
            (passed, ms.saturating_add(passed).abs_diff(now_ms) > JUMP_MS)
        });
        if before.is_some_and(|(_, has_jumped)| has_jumped) {
            self.machines.clear();
        }
        let is_first = mem::take(&mut self.has_failed) || before.is_none_or(|(ms, _)| ms > GAP_MS);
        let mut old = mem::take(&mut self.machines);
        let machine = |device: &Device| {
            let place = old.iter().position(|(id, _)| *id == device.id);
            let known = place.map(|place| old.swap_remove(place).1);
            let is_first = is_first || known.is_none();
            let mut lines = known.unwrap_or_default();
            if is_first {
                lines.begin(now_ms);
            }
            lines.hear(device, now_ms);
            (device.id.clone(), lines)
        };
        self.machines = all.devices.iter().map(machine).collect();
    }

    /// The machine whose history somebody has to ask for now. The first one of those that have waited longest, because
    /// one with many gaps would come before all others each time.
    pub fn question(&mut self) -> Option<String> {
        let (_, now_ms) = self.last?;
        let waiting = self.machines.iter_mut();
        let waiting = waiting.filter(|(_, lines)| lines.again.is_some_and(|again| again <= now_ms));
        let (id, lines) = waiting.min_by_key(|(_, lines)| lines.again)?;
        lines.asked();
        Some(id.clone())
    }

    /// The answer to that question. None if the hub refuses it.
    pub fn hear_history(&mut self, id: &str, answer: Result<Option<History>, Problem>) {
        let mut machines = self.machines.iter_mut();
        let Some((_, lines)) = machines.find(|(own, _)| own == id) else {
            return;
        };
        match answer {
            Ok(Some(history)) => lines.hear_history(history),
            Ok(None) => lines.is_refused = true,
            // The page waits 10 seconds for an answer, and this view less than one. So it tries again.
            Err(_) if lines.again.is_none() => {
                lines.again = self.last.map(|(_, now_ms)| now_ms.saturating_add(LATE_MS));
            }
            Err(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value as Json, json};
    use std::time::Duration;

    const DEVICES: &str = include_str!("../../../hub/tests/fixtures/devices.json");
    const HISTORY: &str = include_str!("../../../hub/tests/fixtures/history.json");
    const NOW: u64 = 1_800_000_100_000;

    /// A Mac and a PC with two GPUs.
    fn devices() -> Devices {
        serde_json::from_str(DEVICES).unwrap()
    }

    fn of(id: &str, percent: f64) -> Json {
        let cpu = json!({
            "status": "measured", "value": percent, "unit": "percent", "source": "one", "age_ms": 0,
        });
        json!({
            "id": id, "name": id, "state": "online", "last_seen_ms": NOW, "problems": [], "agent_version": null,
            "platform": "macos", "facts": {"os_version": null, "model": null, "cpu_name": null, "form_factor": null},
            "metrics": {"cpu_usage": cpu}, "gpus": [], "main_gpu": null, "power": null, "energy_today": null,
            "programs": null,
        })
    }

    /// An answer about machines that have only a CPU, so many milliseconds after `NOW`.
    fn answer(ids: &[&str], ms: u64) -> Devices {
        let mut all = devices();
        all.now_ms = NOW + ms;
        let devices = ids.iter().map(|id| of(id, 50.0));
        all.devices = serde_json::from_value(devices.collect()).unwrap();
        all
    }

    fn history(to_ms: u64, series: Json) -> History {
        let all = json!({
            "device": "a", "from_ms": NOW, "to_ms": to_ms, "step_ms": 1_000, "series": series, "breaks": [],
        });
        serde_json::from_value(all).unwrap()
    }

    fn series(metric: &str, gpu: Option<&str>, pieces: Json) -> Json {
        json!({
            "metric": metric, "gpu": gpu, "sources": ["one"], "unit": "percent", "status": "measured",
            "pieces": pieces,
        })
    }

    /// The times after a moment, and the values.
    fn points(pieces: &[Piece], from: u64) -> Vec<Vec<(i64, f64)>> {
        let point = |(at, value): &(u64, f64)| (*at as i64 - from as i64, *value);
        let points = |piece: &Piece| piece.points.iter().map(point).collect();
        pieces.iter().map(points).collect()
    }

    #[test]
    fn the_frozen_history_of_the_hub_becomes_three_lines() {
        let history: History = serde_json::from_str(HISTORY).unwrap();
        let (from, mut lines) = (history.from_ms, Lines::default());
        lines.hear_history(history);
        let [cpu, gpu, power] = lines.kinds.each_ref().map(|kind| points(kind, from));
        // Of the four numbers of a stored step only the average counts, and its hole of 7.5 s is no gap.
        assert_eq!(cpu[0], [(12_500, 10.36), (20_000, 11.43)]);
        assert_eq!(
            (cpu.len(), cpu[1].len(), cpu[1][0]),
            (2, 7, (35_000, 13.57))
        );
        assert!(gpu.is_empty());
        let sizes: Vec<_> = power.iter().map(Vec::len).collect();
        assert_eq!((sizes, power[2][0]), (vec![2, 5, 1], (65_000, 235.0)));
    }

    #[test]
    fn an_answer_adds_a_point_at_the_time_of_each_reading() {
        let all = devices();
        let now = all.now_ms;
        let of = |place: usize| {
            let mut lines = Lines::default();
            lines.hear(&all.devices[place], now);
            lines.kinds.map(|kind| points(&kind, now))
        };
        assert_eq!(
            of(0),
            [[[(-612, 12.35)]], [[(-612, 100.0)]], [[(-600, 18.5)]]]
        );
        // The line of the GPU is the main one, which is the second in the list.
        let [_, gpu, power] = of(1);
        assert_eq!(gpu, [[(-812, 98.7)]]);
        assert_eq!(power, [[(-1_800, 185.56)]]);
    }

    #[test]
    fn a_machine_can_get_another_main_gpu() {
        let mut all = devices();
        let (now, main) = (all.now_ms, all.devices[1].main_gpu.clone());
        let mut lines = Lines::default();
        lines.hear(&all.devices[1], now);
        let other = all.devices[1].gpus[0].key.clone();
        assert_ne!(main.as_ref(), Some(&other));
        all.devices[1].main_gpu = Some(other.clone());
        lines.hear(&all.devices[1], now + 1_000);
        assert_eq!(lines.kinds[1].len(), 2);
        // The history of the old one is not in the line any more.
        let usage = |gpu| series("busiest_engine_usage", Some(gpu), json!([[[0, 9]]]));
        let mut both = history(
            NOW + 1_000,
            json!([usage(main.as_deref().unwrap()), usage(&other)]),
        );
        both.series[1].pieces[0][0] = Point::Sample([0, 7].map(t3th3r_proto::api::Value::Whole));
        let mut lines = Lines {
            main_gpu: Some(other),
            ..Lines::default()
        };
        lines.hear_history(both);
        assert_eq!(points(&lines.kinds[1], NOW), [[(0, 7.0)]]);
        // A Mac has another metric for it.
        lines.main_gpu = Some("apple".into());
        let mac = series("active_residency", Some("apple"), json!([[[0, 40]]]));
        lines.hear_history(history(NOW, json!([mac])));
        assert_eq!(points(&lines.kinds[1], NOW), [[(0, 40.0)]]);
    }

    /// An invented clock, by which `Past` gets one answer after the other.
    struct Clock {
        start: Instant,
        past: Past,
    }

    impl Clock {
        fn new() -> Self {
            Self {
                start: Instant::now(),
                past: Past::default(),
            }
        }

        /// `own` is the clock that stands still in a sleep. Gives the machines whose history is asked for then.
        fn hear(&mut self, ids: &[&str], own: u64, ms: u64) -> Vec<String> {
            let now = self.start + Duration::from_millis(own);
            self.past.hear(Some(&answer(ids, ms)), now);
            std::iter::from_fn(|| self.past.question()).collect()
        }

        fn points(&self, id: &str) -> Vec<Vec<i64>> {
            let all = points(&self.past.of(id).unwrap().kinds[0], NOW).into_iter();
            all.map(|piece| piece.into_iter().map(|(at, _)| at).collect())
                .collect()
        }
    }

    /// Both clocks go on for so many seconds, with an answer in each.
    fn go_on(
        clock: &mut Clock,
        ids: &[&str],
        seconds: std::ops::RangeInclusive<u64>,
    ) -> Vec<(u64, String)> {
        let of = |second| {
            let asked = clock.hear(ids, second * 1_000, second * 1_000);
            asked.into_iter().map(move |id| (second, id))
        };
        seconds.flat_map(of).collect()
    }

    fn at(times: &[(u64, &str)]) -> Vec<(u64, String)> {
        times
            .iter()
            .map(|(second, id)| (*second, id.to_string()))
            .collect()
    }

    #[test]
    fn the_history_is_asked_for_at_the_start_and_after_a_gap() {
        let mut clock = Clock::new();
        assert_eq!(clock.past.question(), None);
        let both = ["a", "b"];
        // Again 15 s later, for what the agents have sent late.
        let asked = go_on(&mut clock, &both, 0..=60);
        assert_eq!(asked, at(&[(0, "a"), (0, "b"), (15, "a"), (15, "b")]));
        // One machine was silent for some seconds.
        go_on(&mut clock, &["b"], 61..=61);
        assert_eq!(go_on(&mut clock, &both, 62..=62), at(&[(62, "a")]));
        assert_eq!(go_on(&mut clock, &both, 63..=100), at(&[(77, "a")]));
        // One that comes is asked for at once. The one that has left is forgotten.
        assert_eq!(
            go_on(&mut clock, &["c", "b"], 101..=140),
            at(&[(101, "c"), (116, "c")])
        );
        assert!(clock.past.of("a").is_none());
        assert_eq!(
            clock.points("b"),
            [(0..=140).map(|at| at * 1_000).collect::<Vec<_>>()]
        );
    }

    #[test]
    fn after_a_pause_and_a_new_connection_all_are_asked_for_again() {
        let mut clock = Clock::new();
        go_on(&mut clock, &["a"], 0..=30);
        // Ctrl-Z for 9 seconds.
        assert_eq!(
            go_on(&mut clock, &["a"], 39..=70),
            at(&[(39, "a"), (54, "a")])
        );
        assert_eq!(clock.points("a").len(), 2);
        // The hub did not answer once.
        clock.past.hear(None, clock.start + Duration::from_secs(71));
        assert_eq!(clock.past.question(), None);
        assert_eq!(
            go_on(&mut clock, &["a"], 72..=99),
            at(&[(72, "a"), (87, "a")])
        );
        assert_eq!(clock.points("a").len(), 2);
    }

    #[test]
    fn a_clock_that_jumps_starts_the_lines_again() {
        let mut clock = Clock::new();
        go_on(&mut clock, &["a"], 0..=30);
        // The computer slept, somebody has set the clock forward, and then back.
        for (own, ms) in [(31_000, 9_000_000), (32_000, 9_012_000), (33_000, 31_000)] {
            assert_eq!(clock.hear(&["a"], own, ms), ["a"]);
            assert_eq!(clock.points("a"), [[ms as i64]]);
        }
        // An answer that was slow is no jump.
        assert_eq!(clock.hear(&["a"], 35_000, 32_100), [""; 0]);
        assert_eq!(clock.points("a"), [[31_000, 32_100]]);
    }

    #[test]
    fn a_question_without_an_answer_comes_again() {
        let mut clock = Clock::new();
        let mut times = Vec::new();
        for second in 0..100 {
            if !clock
                .hear(&["a"], second * 1_000, second * 1_000)
                .is_empty()
            {
                times.push(second);
                clock.past.hear_history("a", Err(Problem::NoAnswer));
            }
        }
        assert_eq!(times, [0, 15, 30, 45, 60, 75, 90]);
        assert_eq!(clock.points("a")[0].len(), 100);
        // The machine has left in the meantime.
        clock.past.hear_history("b", Err(Problem::NoAnswer));
        clock.past.hear_history("b", Ok(None));
        assert!(clock.past.of("b").is_none());
        // The hub refuses the question, until it does not.
        clock.past.hear_history("a", Ok(None));
        assert!(clock.past.of("a").unwrap().is_refused);
        let cpu = series("cpu_usage", None, json!([[[98, 1]]]));
        let answer = history(NOW + 99_000, json!([cpu]));
        clock.past.hear_history("a", Ok(Some(answer)));
        assert!(!clock.past.of("a").unwrap().is_refused);
        assert_eq!(clock.points("a"), [[98_000, 99_000]]);
    }

    /// Only one question has time in each second here.
    #[test]
    fn each_machine_gets_its_turn_also_after_many_bad_answers() {
        let mut clock = Clock::new();
        let mut asked = Vec::new();
        for second in 0..9 {
            let now = clock.start + Duration::from_secs(second);
            clock.past.hear(None, now);
            clock
                .past
                .hear(Some(&answer(&["a", "b", "c"], second * 1_000)), now);
            asked.extend(clock.past.question());
        }
        for id in ["a", "b", "c"] {
            assert!(
                asked.iter().filter(|own| *own == id).count() >= 2,
                "{asked:?}"
            );
        }
    }

    /// 40 machines, and the source of their readings changes all the time.
    #[test]
    fn the_past_does_not_grow() {
        let mut clock = Clock::new();
        let ids: Vec<_> = (0..40).map(|id| id.to_string()).collect();
        let ids: Vec<_> = ids.iter().map(|id| &**id).collect();
        let mut most = 0;
        let mut all = answer(&ids, 0);
        for second in 0..1_500_u64 {
            all.now_ms = NOW + second * 1_000;
            for device in &mut all.devices {
                let cpu = device.metrics.get_mut("cpu_usage").unwrap();
                cpu.source = (second / 2 % 3).to_string().into();
            }
            clock
                .past
                .hear(Some(&all), clock.start + Duration::from_secs(second));
            let lines = clock
                .past
                .machines
                .iter()
                .flat_map(|(_, lines)| &lines.kinds);
            most = lines
                .flatten()
                .map(|piece| piece.points.len())
                .sum::<usize>()
                .max(most);
        }
        // Those of the time that is kept, and one before it.
        assert_eq!(most, 40 * 305);
        clock.hear(&[], 1_500_000, 1_500_000);
        assert!(clock.past.machines.is_empty());
    }

    /// A graph with places of 10 seconds. `NOW` is a multiple of that.
    const PLACES: usize = 30;

    /// Each place with its number since the beginning of the clock.
    fn places(pieces: &[Piece], now_ms: u64) -> Vec<(u64, Option<f64>)> {
        let all = averages(pieces, now_ms, PLACES);
        assert_eq!(all.len(), PLACES);
        let last = (now_ms - LAG_MS - 1) / 10_000;
        (last + 1 - PLACES as u64..).zip(all).collect()
    }

    #[test]
    fn a_hill_keeps_its_form_while_it_moves() {
        let values: Vec<_> = (0..700)
            .map(|second| f64::from(second * second % 97))
            .collect();
        let pieces = line(NOW, &values);
        let mut before: Option<Vec<(u64, Option<f64>)>> = None;
        for ms in (320_000..600_000).step_by(700) {
            let own = places(&pieces, NOW + ms);
            assert!(own.iter().all(|(_, value)| value.is_some()));
            if let Some(before) = before {
                // The last one is not yet at its end.
                let old = &before[..PLACES - 1];
                let stays = own.iter().filter(|(place, _)| *place <= old[PLACES - 2].0);
                for (place, value) in stays {
                    let known = old.iter().find(|(own, _)| own == place).unwrap();
                    assert_eq!(known.1, *value, "{ms}");
                }
            }
            before = Some(own);
        }
    }

    /// One leaves after the other, and the time of the first one that stays is still full.
    #[test]
    fn stored_steps_leave_no_hole_at_the_beginning() {
        let steps = (0..=30).map(|step| json!([step * 10 + 5, 1, 1, 1]));
        let cpu = series("cpu_usage", None, json!([steps.collect::<Vec<_>>()]));
        let mut lines = Lines::default();
        lines.hear_history(history(NOW + 300_000, json!([cpu])));
        for second in 310..500 {
            forget(&mut lines.kinds[0], NOW + second * 1_000);
            // Places of a bit more than 4 seconds, as in a very wide window.
            let all = averages(&lines.kinds[0], NOW + second * 1_000, 67);
            assert!(all[0].is_some(), "{second}");
        }
    }

    /// Each quarter of an hour has the same places. So a frozen picture is the same in each time zone.
    #[test]
    fn a_time_zone_changes_no_graph() {
        let values: Vec<_> = (0..400)
            .map(|second| f64::from(second * second % 97))
            .collect();
        for places in [7, 22, 36, 43, 299] {
            let own = averages(&line(NOW, &values), NOW + 399_600, places);
            assert!(own.iter().all(Option::is_some));
            let later = 15 * 60_000;
            let other = averages(&line(NOW + later, &values), NOW + later + 399_600, places);
            assert_eq!(own, other, "{places}");
        }
    }

    #[test]
    fn a_place_has_the_average_of_its_seconds() {
        // A reading is about the time before it.
        let values: Vec<_> = (0..=20).map(f64::from).collect();
        let all = averages(&line(NOW, &values), NOW + 23_000, PLACES);
        assert_eq!(all[PLACES - 3..], [None, Some(5.5), Some(15.5)]);
        // Two seconds later the graph has moved. Of the new place only these two have been.
        let more = [&values[..], &[21.0, 22.0]].concat();
        let all = averages(&line(NOW, &more), NOW + 25_000, PLACES);
        assert_eq!(all[PLACES - 4..], [None, Some(5.5), Some(15.5), Some(21.5)]);
    }

    #[test]
    fn a_place_without_data_for_half_of_its_time_is_empty() {
        let all = |pieces: &[Piece], ms| averages(pieces, NOW + ms, PLACES).split_off(PLACES - 3);
        let ones = |seconds: usize| vec![1.0; seconds + 1];
        for (seconds, expected) in [(24, None), (25, None), (26, Some(1.0)), (30, Some(1.0))] {
            let all = all(&line(NOW, &ones(seconds)), 33_000);
            assert_eq!(all, [Some(1.0), Some(1.0), expected], "{seconds}");
        }
        // A gap in the middle of a place, and one point alone.
        let mut pieces = line(NOW, &ones(12));
        pieces.extend(line(NOW + 17_000, &ones(13)));
        assert_eq!(all(&pieces, 33_000), [Some(1.0); 3]);
        assert_eq!(all(&line(NOW + 15_000, &[1.0]), 33_000), [None; 3]);
        assert_eq!(all(&[], 33_000), [None; 3]);
        // It is not shown before 3 s have gone, and the place that has just begun is not empty.
        assert_eq!(all(&line(NOW, &ones(1)), 3_000)[2], None);
        assert_eq!(all(&line(NOW, &ones(1)), 3_001)[2], Some(1.0));
    }

    /// After the hub is gone nobody takes the old points away.
    #[test]
    fn an_old_line_moves_out_of_the_graph() {
        let pieces = line(NOW, &[1.0; 100]);
        let count = |ms| averages(&pieces, NOW + ms, PLACES).iter().flatten().count();
        assert_eq!(
            [103_000, 303_000, 353_000, 403_000].map(count),
            [10, 10, 5, 0]
        );
    }

    /// Something else could answer in place of the hub.
    #[test]
    fn nonsense_makes_no_fault() {
        let mut lines = Lines::default();
        for (from, to) in [(0, 0), (0, u64::MAX), (u64::MAX, 0), (u64::MAX, u64::MAX)] {
            for at in [json!(-1e300), json!(1e300), json!(0), json!(u64::MAX)] {
                let pieces = json!([[], [[at, 1e300], [0, -5]], [[at, 0]]]);
                let mut odd = history(to, json!([series("cpu_usage", None, pieces)]));
                odd.from_ms = from;
                odd.breaks = vec![Break {
                    kind: "".into(),
                    from_ms: from,
                    to_ms: to,
                    ms: u64::MAX,
                }];
                lines.hear_history(odd);
                lines.begin(to);
                for now in [0, 1, NOW, u64::MAX] {
                    lines.gap(now);
                    lines.hear(&devices().devices[0], now);
                    for places in [1, 7, 300] {
                        assert_eq!(averages(&lines.kinds[0], now, places).len(), places);
                    }
                    highest(&lines.kinds[0]);
                }
            }
        }
    }
}
