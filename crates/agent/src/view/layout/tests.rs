use super::super::cells::{BLOCKS, changes, is_drawing};
use super::super::screen::{Screen, Shown};
use super::*;
use lists::{chosen_at, running};
use machines::Form;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;
use std::time::Instant;
use t3th3r_proto::api::{Break, Count, Device, History, Point, Series, Value};

mod lists;
mod models;

/// Four machines and two alerts.
const FOUR: &str = include_str!("../../../../hub/tests/fixtures/devices.json");
/// Values that are missing, and states that are rare.
const HARD: &str = include_str!("../../../../hub/tests/fixtures/devices-hard.json");
const LIVE: State = State {
    machine: None,
    explained: None,
    scrolled: 0,
    sort: Sort::Cpu,
    is_hidden: false,
    is_followed: false,
    moved_ms: None,
    list: None,
    scheme: Some(Scheme::FIRST),
    old_scheme: None,
    computer: String::new(),
};

fn devices(json: &str) -> Devices {
    serde_json::from_str(json).unwrap()
}

/// The day of the first machine has a gap, and the energy of the second one has only its processor.
fn partly(mut all: Devices) -> Devices {
    for (one, (scope, hours)) in all
        .devices
        .iter_mut()
        .zip([("machine", 2), ("processor", 14)])
    {
        let energy = json!({
            "value": 900.0, "unit": "watt_hours", "status": "estimated", "age_ms": 30_000, "sources": [],
            "since_ms": at(0), "covered_ms": hours * 3_600_000, "scope": scope,
        });
        one.energy_today = Some(serde_json::from_value(energy).unwrap());
    }
    all.totals.energy_today.as_mut().unwrap().machines = 2;
    all
}

/// The minutes after midnight on an invented day.
#[cfg(target_os = "macos")]
fn at(minutes: i32) -> u64 {
    words::time_here([2026, 12, 23, minutes / 60, minutes % 60])
}

#[cfg(not(target_os = "macos"))]
fn at(minutes: i32) -> u64 {
    1_800_000_000_000 + minutes as u64 * 60_000
}

const NOW: i32 = 14 * 60 + 14;

/// An online machine with numbers in place of its metrics: sizes in GB, and a negative one is high.
fn machine(name: &str, is_mac: bool, metrics: Json, of_gpu: Json) -> Json {
    let of = |metrics: Json| {
        let all = metrics.as_object().unwrap().iter().map(|(name, value)| {
            let number = value.as_f64().unwrap();
            let is_size = name.contains("memory_") && name != "memory_pressure"
                || name.contains("vram")
                || name.contains("swap")
                || name.contains("page_file");
            let size = (number.abs() * f64::from(1 << 30)) as u64;
            let is_watts = name.ends_with("power");
            let is_guess = name == "processor_power" || is_mac && name == "memory_used";
            let metric = json!({
                "value": if is_size { json!(size) } else { json!(number.abs()) }, "source": "example",
                "unit": if is_watts { "watts" } else { "other" }, "age_ms": 600, "high": number < 0.0,
                "status": if is_guess { "estimated" } else { "measured" },
            });
            (name.clone(), metric)
        });
        all.collect::<BTreeMap<_, _>>()
    };
    let watts = match is_mac {
        true => metrics["system_power"].as_f64(),
        false => metrics["processor_power"]
            .as_f64()
            .zip(of_gpu["board_power"].as_f64())
            .map(|(a, b)| a + b),
    };
    let fact = |text: &str| json!({"value": text, "source": "example"});
    let gpu = json!({"key": "one", "name": null, "metrics": of(of_gpu.clone())});
    let has_gpu = !of_gpu.as_object().unwrap().is_empty();
    json!({
        "id": name, "name": name, "state": "online", "last_seen_ms": at(NOW), "problems": [],
        "agent_version": "0.1.0", "platform": if is_mac { "macos" } else { "windows" },
        "facts": {
            "os_version": null, "model": null, "cpu_name": fact("Example Chip"),
            "form_factor": fact(if name == "Laptop" { "laptop" } else { "desktop" }),
        },
        "metrics": of(metrics), "gpus": if has_gpu { json!([gpu]) } else { json!([]) },
        "main_gpu": if has_gpu { json!("one") } else { json!(null) },
        "power": watts.map(|watts| json!({
            "value": watts, "unit": "watts", "status": if is_mac { "measured" } else { "estimated" }, "age_ms": 600,
            "sources": [], "scope": if is_mac { "machine" } else { "processor_and_gpus" },
        })),
        "energy_today": null, "programs": null,
    })
}

// The numbers are those of the drawings.
fn studio() -> Json {
    let metrics = json!({
        "cpu_usage": 41, "cpu_physical_cores": 12, "gpu_count": 1, "die_temperature": 68, "thermal_state": 0,
        "memory_total": 48, "memory_used": 31.2, "memory_pressure": 0, "swap_used": 6.2, "system_power": 58,
        "system_fan_speed": 1_450, "uptime": 932_400,
    });
    let one = machine(
        "Studio",
        true,
        metrics,
        json!({"active_residency": 72, "cores": 20}),
    );
    serving(one, &[server("ollama", 11_434, "up", Some(4), &[])])
}

fn desk() -> Json {
    let metrics = json!({
        "cpu_usage": 34, "cpu_physical_cores": 8, "gpu_count": 1, "memory_total": 32, "memory_used": 19.4,
        "page_file_used": 0.3, "processor_power": 65, "uptime": 176_400,
    });
    let of_gpu = json!({
        "busiest_engine_usage": 96, "vram_total": 16, "vram_used": 12.8, "board_power": 221, "temperature": 64,
        "fan_speed": 1_620,
    });
    let one = machine("Desk", false, metrics, of_gpu);
    serving(one, &[server("ollama", 11_434, "up", Some(4), &three())])
}

fn laptop() -> Json {
    let metrics = json!({
        "cpu_usage": 17, "cpu_physical_cores": 8, "gpu_count": 1, "die_temperature": 46, "thermal_state": 0,
        "memory_total": 16, "memory_used": 9.6, "memory_pressure": 0, "swap_used": 0, "system_power": 13.6,
        "uptime": 34_560,
    });
    let one = machine(
        "Laptop",
        true,
        metrics,
        json!({"active_residency": 9, "cores": 8}),
    );
    serving(one, &[])
}

fn named(mut one: Json, name: &str) -> Json {
    one["name"] = json!(name);
    one["id"] = json!(name);
    one
}

/// With other metrics, such as `studio()` with too little memory.
fn with(mut one: Json, metrics: Json) -> Json {
    for (name, value) in metrics.as_object().unwrap() {
        let own = &mut one["metrics"][name];
        own["high"] = json!(value.as_f64().unwrap() < 0.0);
        let is_size = own["value"].as_f64().unwrap() > 1e6;
        let scale = if is_size { f64::from(1 << 30) } else { 1.0 };
        own["value"] = json!(value.as_f64().unwrap().abs() * scale);
    }
    one
}

fn tight() -> Json {
    with(
        studio(),
        json!({"memory_used": 44.7, "memory_pressure": -2}),
    )
}

fn hot() -> Json {
    with(
        studio(),
        json!({"die_temperature": -97, "thermal_state": -2, "cpu_usage": 88}),
    )
}

/// Silent for so many minutes. Only its hardware stays.
fn away(mut one: Json, state: &str, minutes: i32) -> Json {
    one["state"] = json!(state);
    one["last_seen_ms"] = json!(at(NOW - minutes));
    one["power"] = json!(null);
    one["servers"] = json!(null);
    let stays = ["cpu_physical_cores", "gpu_count", "memory_total"];
    let keep = |metrics: &mut Json| {
        let metrics = metrics.as_object_mut().unwrap();
        metrics
            .retain(|name, _| stays.contains(&&**name) || name == "cores" || name == "vram_total");
        for metric in metrics.values_mut() {
            metric.as_object_mut().unwrap().remove("age_ms");
        }
    };
    keep(&mut one["metrics"]);
    one["gpus"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .for_each(|gpu| keep(&mut gpu["metrics"]));
    one
}

fn stale(mut one: Json) -> Json {
    one["state"] = json!("stale");
    one["last_seen_ms"] = json!(at(NOW) - 22_000);
    one
}

fn unfit(one: Json) -> Json {
    let mut one = away(one, "offline", 1);
    one["problems"] = json!(["unsupported_version"]);
    one
}

/// A PC without a graphics card and without sensors.
fn bare() -> Json {
    let metrics = json!({
        "cpu_usage": 23, "cpu_physical_cores": 4, "gpu_count": 0, "memory_total": 8, "memory_used": 5.2,
        "page_file_used": 3.1, "uptime": 15_120,
    });
    let one = machine("DESKTOP-EXAMPLE", false, metrics, json!({}));
    serving(one, &[])
}

/// A model server as the hub gives it. `age` is in seconds.
fn server(kind: &str, port: u16, state: &str, age: Option<u64>, models: &[&str]) -> Json {
    let is_up = state == "up";
    let is_known = age.is_some_and(|age| is_up || age < 60);
    let has = is_known && (is_up || !models.is_empty());
    let names: Vec<_> = models
        .iter()
        .map(|name| json!({"name": name, "context": 32_768}))
        .collect();
    let mut one = json!({"kind": kind, "port": port, "state": state, "streams": null,
        "models": if has { json!(names) } else { json!(null) },
        "attention": matches!(state, "no_answer" | "bad_answer"),
        "is_silent": (kind != "unknown" && !(has && names.is_empty()))});
    if let Some(age) = age {
        one["age_ms"] = json!(age * 1_000);
    }
    if is_known && kind != "unknown" {
        one["on_disk"] = json!(7);
    }
    one
}

/// The sum that the hub makes. Each machine has a list, and one with 32 models can have more.
fn sum_of(lists: &[&[Json]]) -> Json {
    let loaded = |one: &Json| Some(one["models"].as_array()?.len() as u64);
    let is_full = |list: &&[Json]| list.iter().filter_map(loaded).sum::<u64>() >= 32;
    let has_full = lists.iter().any(is_full);
    let list = lists.iter().copied().flatten();
    let known: Vec<_> = list.filter(|one| one["kind"] != "unknown").collect();
    let count = |parts: Vec<Option<u64>>| {
        let least = parts.contains(&None);
        let value: u64 = parts.iter().flatten().sum();
        match parts.iter().flatten().next() {
            Some(_) if value > 0 || !least => json!({"value": value, "at_least": least}),
            _ => json!(null),
        }
    };
    let silent: Vec<_> = known
        .iter()
        .filter(|one| one["is_silent"] == true)
        .collect();
    let mut kinds: Vec<_> = silent.iter().map(|one| one["kind"].clone()).collect();
    kinds.dedup();
    let mut models = count(known.iter().map(|one| loaded(one)).collect());
    if has_full {
        models["at_least"] = json!(true);
    }
    json!({"work": "unknown", "streams": null, "models": models,
        "on_disk": count(known.iter().map(|one| one["on_disk"].as_u64()).collect()),
        "silent": silent.len(), "silent_kinds": kinds})
}

fn serving(mut one: Json, list: &[Json]) -> Json {
    let sum = sum_of(&[list]);
    one["servers"] = json!({"status": "measured", "sum": sum, "list": list});
    one
}

fn three() -> [&'static str; 3] {
    [
        "example-chat:8b",
        "example-embed:latest",
        "example-small:3b",
    ]
}

/// What the hub says about these machines. An alert has a kind, the place of its machine and a minute.
fn fleet(devices: &[Json], alerts: &[(&str, usize, i32)]) -> Devices {
    let on: Vec<_> = devices
        .iter()
        .filter(|one| one["state"] == "online")
        .collect();
    let count = |state: &str| devices.iter().filter(|one| one["state"] == state).count();
    let total = |value: Option<f64>, machines: usize| {
        let is_guess = devices.iter().any(|one| one["platform"] == "windows");
        let status = if is_guess { "estimated" } else { "measured" };
        value.map(|value| {
            json!({"value": value, "unit": "other", "status": status, "sources": [], "machines": machines})
        })
    };
    let sum = |place: &str| {
        let of = |one: &&Json| one.pointer(place).and_then(Json::as_f64);
        let all: Vec<_> = on.iter().filter_map(of).collect();
        total((!all.is_empty()).then(|| all.iter().sum()), all.len())
    };
    let alert = |(kind, place, minute): &(&str, usize, i32)| json!({"kind": kind, "device": devices[*place]["id"], "since_ms": at(*minute)});
    let cards = on.iter().filter(|one| one["platform"] == "windows");
    let cards: Vec<_> = cards
        .map(|one| one["gpus"].as_array().unwrap().len())
        .collect();
    let others = (!cards.is_empty()).then(|| cards.iter().sum::<usize>() as f64);
    let mut all = json!({
        "now_ms": at(NOW), "hub_version": "0.1.0", "price": {"cents_per_kwh": 25.0, "from": "2026-01-01"},
        "machines": {
            "online": on.len(), "stale": count("stale"), "offline": count("offline"), "paused": count("paused"),
        },
        "totals": {
            "power": sum("/power/value"), "energy_today": total(Some(3_110.0), devices.len()),
            "cpu_cores": sum("/metrics/cpu_physical_cores/value"),
            "apple_gpu_cores": sum("/gpus/0/metrics/cores/value"), "other_gpus": total(others, cards.len()),
            "vram": sum("/gpus/0/metrics/vram_total/value"), "memory": sum("/metrics/memory_total/value"),
        },
        "alerts": alerts.iter().map(alert).collect::<Vec<_>>(), "devices": devices,
    });
    let lists = on
        .iter()
        .filter(|one| one["servers"]["status"] == "measured");
    let lists: Vec<_> = lists
        .map(|one| &**one["servers"]["list"].as_array().unwrap())
        .collect();
    let sum = sum_of(&lists);
    all["totals"]["servers"] = json!({"machines": lists.len(), "sum": sum});
    serde_json::from_value(all).unwrap()
}

fn alert() -> Devices {
    fleet(
        &[tight(), desk(), laptop()],
        &[("memory_pressure", 0, 14 * 60 + 9)],
    )
}

/// All states of a machine at once.
fn six() -> Devices {
    let garage = away(named(desk(), "Garage"), "offline", 3);
    let attic = away(named(laptop(), "Attic"), "paused", 12);
    let alerts = [
        ("memory_pressure", 0, 849),
        ("offline", 3, 851),
        ("stale", 4, 853),
    ];
    partly(fleet(
        &[
            tight(),
            desk(),
            laptop(),
            garage,
            stale(named(desk(), "Rack")),
            attic,
        ],
        &alerts,
    ))
}

/// What can be missing: a sensor, the watts, a price, all readings, and an agent that fits.
fn bad() -> Devices {
    let attic = unfit(named(studio(), "Attic"));
    let mut all = fleet(&[studio(), bare(), away(laptop(), "stale", 1), attic], &[]);
    all.price = None;
    all
}

fn twelve() -> Devices {
    let all = (1..=12).map(|number| match number {
        11 => away(named(desk(), "Rack 11"), "offline", 3),
        number if number % 3 == 0 => named(laptop(), &format!("Rack {number}")),
        number => named(studio(), &format!("Rack {number}")),
    });
    fleet(&all.collect::<Vec<_>>(), &[("offline", 10, 851)])
}

/// Long and wide names, codes for the terminal, and letters that turn the direction.
fn names() -> Devices {
    let long = named(tight(), "Studio\u{200b} Upstairs by the Window (2)");
    let wide = named(laptop(), "書斎のノートパソコン");
    let code = named(desk(), "\u{1b}[31m#[fg=red]\u{202e}#(date)\u{1b}]0;x\u{7}");
    let same = named(
        away(laptop(), "offline", 2),
        "Studio Upstairs by the Window (3)",
    );
    let mut all = fleet(&[long, code, wide, same], &[("memory_pressure", 0, 849)]);
    all.devices[0].facts.cpu_name.as_mut().unwrap().value = "Chip\u{1b}[2J\u{202e}書".into();
    all
}

/// Large numbers, two cards, and a clock that is wrong.
fn large() -> Json {
    let mut one = desk();
    let more = json!({
        "vram_total": 192, "vram_used": 100.4, "board_power": 1_185, "temperature": -101, "fan_speed": 12_000,
        "busiest_engine_usage": 100,
    });
    let metrics = json!({
        "cpu_usage": -100, "cpu_physical_cores": 128, "gpu_count": 2, "memory_total": 1_024, "memory_used": -1_001.5,
        "page_file_used": 1_200, "processor_power": 350, "uptime": 99_999_999,
    });
    let own = machine("Desk", false, metrics, more);
    one["metrics"] = own["metrics"].clone();
    one["power"] = own["power"].clone();
    let mut second = own["gpus"][0].clone();
    second["key"] = json!("two");
    one["gpus"] = json!([own["gpus"][0], second]);
    one["problems"] = json!(["wrong_clock"]);
    one
}

/// A value for each second of the last 5 minutes, with the hills of the drawings: until each of these seconds one
/// level.
fn hills(swing: f64, highest: f64, levels: [(usize, f64); 3], seed: u64) -> Vec<f64> {
    let (mut random, mut now) = (seed, levels[0].1);
    let value = |second| {
        random = random * 48_271 % 2_147_483_647;
        let (_, level) = levels.into_iter().find(|(end, _)| second < *end).unwrap();
        now += (level - now) * 0.4 + (random as f64 / 2_147_483_647.0 - 0.5) * swing;
        now.clamp(0.0, highest)
    };
    (0..300).map(value).collect()
}

/// The gap of "Desk", in seconds.
const GAP: std::ops::Range<usize> = 40..58;

fn point_at(point: &Point) -> Value {
    let (Point::Sample([at, _]) | Point::Step([at, ..])) = point;
    *at
}

/// What the hub has of this machine until it was silent.
fn history(device: &Device, now_ms: u64) -> History {
    let (cpu, gpu, watts) = match &*device.name {
        name if name.starts_with("Desk") => (
            hills(8.0, 100.0, [(118, 12.0), (236, 34.0), (300, 34.0)], 1),
            hills(4.0, 100.0, [(118, 3.0), (236, 96.0), (300, 96.0)], 2),
            hills(10.0, 300.0, [(118, 74.0), (236, 286.0), (300, 286.0)], 3),
        ),
        name if name.starts_with("Laptop") => (
            hills(8.0, 100.0, [(190, 9.0), (235, 44.0), (300, 17.0)], 4),
            hills(4.0, 100.0, [(190, 3.0), (235, 21.0), (300, 9.0)], 5),
            hills(1.5, 30.0, [(190, 8.0), (235, 24.0), (300, 13.6)], 6),
        ),
        _ => (
            hills(9.0, 100.0, [(100, 18.0), (170, 62.0), (300, 41.0)], 7),
            hills(7.0, 100.0, [(100, 4.0), (170, 88.0), (300, 72.0)], 8),
            hills(4.0, 80.0, [(100, 14.0), (170, 71.0), (300, 58.0)], 9),
        ),
    };
    let from_ms = now_ms - 300_000;
    let end = device.last_seen_ms.unwrap_or(0).saturating_sub(from_ms) / 1_000;
    let has_gap = device.name.starts_with("Desk");
    let series = |(metric, gpu, values): (&'static str, Option<&String>, &Vec<f64>)| {
        let points = values.iter().enumerate().take(end as usize);
        let point = |(second, value): (usize, &f64)| (second, [second as f64 + 0.4, *value]);
        let pieces = points
            .map(point)
            .fold(vec![vec![]], |mut pieces, (second, point)| {
                match has_gap && GAP.contains(&second) {
                    true if pieces.last().is_some_and(Vec::is_empty) => {}
                    true => pieces.push(vec![]),
                    false => pieces
                        .last_mut()
                        .unwrap()
                        .push(Point::Sample(point.map(Value::Real))),
                }
                pieces
            });
        Series {
            metric: metric.into(),
            gpu: gpu.cloned(),
            sources: vec!["example".into()],
            unit: "other".into(),
            status: "measured".into(),
            scope: None,
            pieces: pieces
                .into_iter()
                .filter(|piece| !piece.is_empty())
                .collect(),
        }
    };
    let main = device.main_gpu.as_ref();
    let mut all = vec![("cpu_usage", None, &cpu)];
    all.extend(main.map(|_| ("busiest_engine_usage", main, &gpu)));
    all.extend(main.map(|_| ("power", None, &watts)));
    let gap = Break {
        kind: "missing".into(),
        from_ms: from_ms + GAP.start as u64 * 1_000,
        to_ms: from_ms + GAP.end as u64 * 1_000,
        ms: GAP.len() as u64 * 1_000,
    };
    History {
        device: device.id.clone(),
        from_ms,
        to_ms: now_ms,
        step_ms: 1_000,
        series: all.into_iter().map(series).collect(),
        breaks: if has_gap && end > 60 {
            vec![gap]
        } else {
            vec![]
        },
    }
}

/// The last 5 minutes of these machines, after an answer of the hub.
fn past_of(all: &Devices) -> Past {
    past_with(all, |_| {})
}

/// The same with a change in each history.
fn past_with(all: &Devices, change: impl Fn(&mut History)) -> Past {
    let mut past = Past::default();
    past.hear(Some(all), Instant::now());
    for device in &all.devices {
        let mut history = history(device, all.now_ms);
        change(&mut history);
        past.hear_history(&device.id, Ok(Some(history)));
    }
    past
}

fn shown_with(link: Link, past: &Past, size: (usize, usize), state: &State) -> Screen {
    let grid = draw(link, past, at(NOW), size, state);
    let mut screen = Screen::new(size, true);
    screen.read(changes(None, &grid, Colors::All).as_bytes());
    screen
}

fn shown(link: Link, size: (usize, usize), state: &State) -> Screen {
    let past = link.devices().map(past_of).unwrap_or_default();
    shown_with(link, &past, size, state)
}

/// The letters of the picture, without the way through the codes, which takes much longer.
fn text(link: Link, size: (usize, usize), state: &State) -> String {
    let past = link.devices().map(past_of).unwrap_or_default();
    lines(&mut draw(link, &past, at(NOW), size, state)).join("\n")
}

/// The code of a color, as the cells of a `Screen` have it.
fn code(color: Color) -> String {
    let code = Colors::All.code(38, color, Scheme::FIRST).unwrap();
    code.split_once(';').unwrap().1.into()
}

/// The color of the first letter of this text, in the first line that has it.
fn ink_of(screen: &Screen, text: &str) -> String {
    let rows = screen.cells.chunks(screen.size.0);
    let mut starts = rows.flat_map(|row| (0..row.len()).map(move |x| &row[x..]));
    let is_here = |cells: &&[Shown]| {
        let own: String = cells
            .iter()
            .take(text.len())
            .map(|cell| &*cell.text)
            .collect();
        own.starts_with(text)
    };
    let cells = starts.find(is_here);
    cells.unwrap_or_else(|| panic!("no {text:?} in\n{}", screen.text()))[0]
        .ink
        .clone()
}

/// How many lines the arrows can scroll away.
fn last_scroll(link: Link, size: (usize, usize), state: &State) -> usize {
    match uses(link, size, state).arrows {
        Arrows::Machines(last) | Arrows::Programs(last) | Arrows::Explanation(last) => last,
        Arrows::Nothing | Arrows::Choice(_) => 0,
    }
}

fn only(name: &str) -> State {
    State {
        machine: Some(name.into()),
        ..LIVE
    }
}

fn explained(start: usize) -> State {
    State {
        explained: Some(start),
        ..LIVE
    }
}

/// Whole screens, without the colors. Only a Mac can say the time so far.
#[cfg(target_os = "macos")]
#[test]
fn the_screens_are_the_frozen_ones() {
    let [alert, six, bad] = [alert(), six(), bad()].map(running);
    let (names, large, twelve) = (names(), fleet(&[large()], &[]), twelve());
    let away = fleet(&[studio(), desk(), away(laptop(), "offline", 4)], &[]);
    let hot = fleet(&[hot(), desk(), laptop()], &[("heat", 0, 14 * 60 + 12)]);
    let [away, hot, one] = [away, hot, fleet(&[studio()], &[])].map(running);
    let none = fleet(&[], &[]);
    // A name that is short enough for "not reported" beside it.
    let short = ["example:14b", "test-embed:latest", "test-small:3b"];
    let short = serving(desk(), &[server("ollama", 11_434, "up", Some(4), &short)]);
    let [calm, short, two] = [
        fleet(&[studio(), desk(), laptop()], &[]),
        fleet(&[studio(), short, laptop()], &[]),
        fleet(&[studio(), desk()], &[]),
    ]
    .map(running);
    let port = server("unknown", 8_080, "no_answer", None, &[]);
    let empty = server("ollama", 11_434, "up", Some(4), &[]);
    let silent = server("ollama", 11_434, "no_answer", Some(20), &three());
    let busy = server("ollama", 11_434, "loading", None, &[]);
    let needy = running(fleet(
        &[
            serving(studio(), &[empty, port]),
            serving(desk(), &[silent]),
            serving(laptop(), &[busy]),
        ],
        &[],
    ));
    let older = [studio(), desk(), laptop()].map(|mut one| {
        one["servers"] = json!(null);
        one
    });
    let agents = running(fleet(&older, &[]));
    let mut hub = agents.clone();
    hub.totals.servers = None;
    let hidden = State {
        is_hidden: true,
        sort: Sort::Memory,
        ..LIVE
    };
    // The one of "Laptop" was in the list a minute ago.
    let last = chosen_at(3, LIVE, &alert);
    let mut left = alert.clone();
    left.now_ms += 60_000;
    let lists = left.devices[2].programs.as_mut().unwrap();
    for list in [&mut lists.by_cpu, &mut lists.by_memory] {
        list.retain(|one| one.name != "Example Browser");
    }
    let live = Link::Live;
    let wide = [
        ("Three machines", live(&alert), (120, 40), LIVE),
        ("What can be missing", live(&bad), (120, 28), LIVE),
        (
            "A program of a Mac",
            live(&alert),
            (120, 40),
            chosen_at(1, LIVE, &alert),
        ),
        ("One of three", live(&alert), (120, 40), only("Desk")),
        ("One of three", live(&alert), (120, 18), only("Desk")),
        ("Six", live(&six), (120, 36), LIVE),
        ("Three", live(&alert), (80, 24), LIVE),
        ("One of three", live(&alert), (80, 24), only("Desk")),
        ("One is offline", live(&away), (80, 24), LIVE),
        (
            "The one that is offline",
            live(&away),
            (80, 24),
            only("Laptop"),
        ),
        ("Large numbers", live(&large), (80, 16), LIVE),
        ("What can be missing", live(&bad), (80, 20), LIVE),
        ("Six", live(&six), (80, 16), LIVE),
        (
            "Twelve, and there is no room",
            live(&twelve),
            (100, 14),
            LIVE,
        ),
        ("One in a very wide window", live(&one), (200, 14), LIVE),
        ("Three machines", live(&calm), (108, 31), LIVE),
        ("Three machines", live(&calm), (83, 49), LIVE),
        ("One of three", live(&calm), (108, 31), only("Desk")),
        ("One of three", live(&calm), (83, 49), only("Desk")),
    ];
    let narrow = [
        ("Three machines", live(&alert), (45, 42), LIVE),
        ("One of three", live(&alert), (45, 42), only("Desk")),
        ("One of three", live(&alert), (45, 24), only("Desk")),
        ("Three", live(&alert), (45, 24), LIVE),
        ("One is hot", live(&hot), (45, 30), LIVE),
        ("One is offline", live(&away), (45, 24), LIVE),
        ("What can be missing", live(&bad), (45, 34), LIVE),
        ("What can be missing", live(&bad), (45, 19), LIVE),
        ("Six", live(&six), (45, 24), LIVE),
        ("Names", live(&names), (45, 19), LIVE),
        ("Three", live(&alert), (40, 30), LIVE),
        ("Twelve", live(&twelve), (38, 12), LIVE),
        ("Large numbers", live(&large), (38, 12), LIVE),
        ("Three machines", live(&short), (47, 32), LIVE),
        ("Two", live(&two), (47, 32), LIVE),
        ("One of two", live(&two), (47, 32), only("Desk")),
    ];
    let gone = |problem| Link::Gone(problem, Some(&alert));
    let states = [
        ("Start", Link::Connecting, (80, 12), LIVE),
        ("No machine", live(&none), (80, 12), LIVE),
        ("No machine", live(&none), (45, 16), LIVE),
        (
            "The last answer is some seconds old",
            Link::Reconnecting(&alert),
            (80, 24),
            LIVE,
        ),
        ("The hub is gone", gone(Problem::NotRunning), (80, 14), LIVE),
        (
            "There was never one",
            Link::Gone(Problem::NoHub, None),
            (45, 12),
            LIVE,
        ),
        ("It hangs", gone(Problem::NoAnswer), (45, 16), LIVE),
        (
            "Another version",
            gone(Problem::OtherVersion),
            (80, 16),
            LIVE,
        ),
        ("Names are hidden", live(&alert), (80, 24), hidden.clone()),
        ("Names are hidden", live(&alert), (120, 36), hidden),
        ("A program has left", live(&left), (120, 36), last),
        (
            "The color themes",
            live(&alert),
            (120, 40),
            themes(Scheme::FIRST),
        ),
        (
            "The color themes",
            live(&alert),
            (45, 24),
            themes(Scheme::FIRST.step(3)),
        ),
        (
            "The color themes",
            live(&alert),
            (38, 12),
            State {
                computer: "Example Workstation".into(),
                ..themes(Scheme::FIRST.step(11))
            },
        ),
        ("Explained", live(&alert), (120, 30), explained(0)),
        ("Explained", live(&alert), (80, 24), explained(0)),
        (
            "Explained, further down",
            live(&one),
            (45, 24),
            explained(20),
        ),
        ("A server needs somebody", live(&needy), (108, 31), LIVE),
        ("A server needs somebody", live(&needy), (47, 32), LIVE),
        ("Older agents", live(&agents), (83, 49), LIVE),
        ("Older agents", live(&agents), (47, 32), LIVE),
        ("An older hub", live(&hub), (80, 24), LIVE),
    ];
    let mut wrong = String::new();
    for (name, frozen, screens) in [
        (
            "wide",
            include_str!("../../../tests/fixtures/watch-wide.txt"),
            &wide[..],
        ),
        (
            "narrow",
            include_str!("../../../tests/fixtures/watch-narrow.txt"),
            &narrow,
        ),
        (
            "states",
            include_str!("../../../tests/fixtures/watch-states.txt"),
            &states,
        ),
    ] {
        let mut own =
            String::from("What `watch` shows of invented machines, without the colors.\n");
        for (title, link, size, state) in screens {
            own += &format!("\n# {title}, {} x {}\n", size.0, size.1);
            for line in shown(*link, *size, state).text().lines() {
                own += &format!("|{line}|\n");
            }
        }
        if own != frozen.replace("\r\n", "\n") {
            wrong += &format!("=== watch-{name}.txt\n{own}");
        }
    }
    assert!(wrong.is_empty(), "Now it is:\n{wrong}");
}

/// `put` stops at a text without room and at one that covers another one.
#[test]
fn each_window_and_each_fleet_has_a_picture() {
    let one = fleet(&[tight()], &[("memory_pressure", 0, 849)]);
    // A very small cost and a large one.
    let costs = [0.2, 41_400.0].map(|watts| {
        let mut one = studio();
        one["power"]["value"] = json!(watts);
        one["power"]["status"] = json!("estimated");
        named(one, &format!("Rack {watts}"))
    });
    let [small, great] = costs;
    let costs = fleet(
        &[
            small,
            great,
            laptop(),
            named(laptop(), "Attic"),
            named(desk(), "Garage"),
        ],
        &[],
    );
    let mut fleets = vec![
        costs,
        devices(FOUR),
        devices(HARD),
        fleet(&[], &[]),
        one,
        bad(),
        names(),
        fleet(&[large()], &[]),
    ];
    fleets.extend([alert(), six(), twelve()]);
    let heights = [
        8, 12, 13, 15, 17, 18, 20, 22, 24, 28, 30, 35, 36, 42, 50, 60,
    ];
    let fleets: Vec<_> = fleets.iter().map(|all| (all, past_of(all))).collect();
    let mut turn = 0;
    for columns in 30..=200 {
        for (all, past) in &fleets {
            let all = *all;
            let mut states = vec![LIVE, explained(0), explained(1_000)];
            states.push(State {
                scrolled: 1_000,
                ..LIVE
            });
            states.extend(all.devices.iter().take(4).map(|one| only(&one.id)));
            let live = LIVE;
            let states = states.iter().map(|state| (Link::Live(all), state));
            let more = [
                Link::Connecting,
                Link::Reconnecting(all),
                Link::Gone(Problem::NotRunning, Some(all)),
                Link::Gone(Problem::OtherVersion, Some(all)),
                Link::Gone(Problem::NoAnswer, None),
            ];
            for (link, state) in states.chain(more.into_iter().map(|link| (link, &live))) {
                // All of them take half a minute, and the next width has the others.
                turn += 1;
                if turn % 3 > 0 {
                    continue;
                }
                let size = (columns, heights[turn / 3 % heights.len()]);
                let grid = draw(link, past, at(NOW), size, state);
                assert_eq!((grid.columns, grid.rows), size);
            }
        }
    }
    for size in [(1, 1), (5, 60), (37, 12), (38, 11)] {
        let small = text(Link::Connecting, size, &LIVE);
        let small = small.lines().next().unwrap().trim_end_matches(['…', ' ']);
        assert!("Window too small".starts_with(small));
    }
}

/// Only the first lines, because a whole picture takes much longer.
fn head(link: Link, columns: usize) -> String {
    let mut grid = Grid::new((columns, head_rows(columns)), PAGE);
    let fleet = link.devices().map(shown::fleet);
    draw_head(&mut grid, link, fleet.as_ref(), at(NOW));
    lines(&mut grid).concat()
}

fn lines(grid: &mut Grid) -> Vec<String> {
    let (columns, rows) = (grid.columns, grid.rows);
    let mut line = |y| {
        let cells = grid.area(0, y, columns, 1);
        cells.map(|cell| cell.text().to_string()).collect()
    };
    (0..rows).map(&mut line).collect()
}

/// The text of the alert is the most important one of all.
#[test]
fn the_head_says_what_is_wrong_in_each_window() {
    for name in ["Studio", "Workshop", "Workshop-Upstair"] {
        for number in [1, 2, 12] {
            let names = (0..number).map(|index| match index {
                0 => name.to_string(),
                _ => format!("Rack {index}"),
            });
            let machines: Vec<_> = names.map(|name| named(studio(), &name)).collect();
            for kind in ["memory_pressure", "heat", "offline", "stale", "server_down"] {
                let alerts: Vec<_> = (0..number).map(|place| (kind, place, 849)).collect();
                let all = fleet(&machines, &alerts);
                // At least the beginning of the name.
                let start = words::alert(kind, "|");
                for columns in 38..=200 {
                    for link in [Link::Live(&all), Link::Reconnecting(&all)] {
                        let head = head(link, columns);
                        assert!(
                            head.contains(&words::count(number as f64, "alert")),
                            "{head}"
                        );
                        assert!(start.split('|').all(|words| head.contains(words)), "{head}");
                        assert!(head.contains(&name[..5]), "{head}");
                    }
                }
            }
        }
    }
    let two = fleet(
        &[named(tight(), "Workshop"), desk()],
        &[("memory_pressure", 0, 849), ("offline", 1, 849)],
    );
    for (columns, cost) in [(80, " $0.78 est. today "), (45, "")] {
        let head = head(Link::Live(&two), columns);
        let has_text = head.contains("▲ 2 alerts  Desk is offline, 1 more ");
        assert!(has_text && head.ends_with(cost), "{head}");
    }
}

/// The number of the loaded models has no room beside an alert. It comes and goes only with the window.
#[test]
fn the_narrow_head_says_how_many_models_are_loaded() {
    let calm = fleet(&[studio(), desk(), laptop()], &[]);
    let with = |all: &Devices, value, at_least| {
        let mut all = all.clone();
        let sum = &mut all.totals.servers.as_mut().unwrap().sum;
        sum.models = Some(Count { value, at_least });
        all
    };
    let texts = [
        (0, false, "no models loaded"),
        (1, false, "1 model loaded"),
        (9, false, "9 models loaded"),
        (10, false, "10 models loaded"),
        (32, true, "32+ models loaded"),
    ];
    for (value, at_least, text) in texts {
        let all = with(&calm, value, at_least);
        for columns in 38..76 {
            let head = head(Link::Live(&all), columns);
            assert_eq!(
                head.ends_with(&format!("  {text} ")),
                columns >= 44,
                "{head}"
            );
            assert_eq!(head.contains("model"), columns >= 44, "{head}");
        }
    }
    let alert = head(Link::Live(&with(&alert(), 3, false)), 75);
    assert!(!alert.contains("model"), "{alert}");
    // A white number, and a gray one if the answer is old.
    let (none, one) = (with(&calm, 0, false), with(&calm, 1, false));
    // The server of this model does not answer. On a machine that is silent it is not in the number.
    let silent = server("ollama", 11_434, "no_answer", Some(20), &["example-chat"]);
    let silent = serving(desk(), &[silent]);
    let old = fleet(&[studio(), silent.clone()], &[]);
    let new = server("ollama", 11_434, "up", Some(4), &["example-chat"]);
    let other = fleet(&[serving(studio(), &[new]), stale(silent)], &[]);
    for (link, text, color) in [
        (Link::Live(&one), "1 model", WHITE),
        (Link::Live(&old), "1 model", QUIET),
        (Link::Live(&other), "1+ model", WHITE),
        (Link::Reconnecting(&one), "1 model", QUIET),
        (Link::Live(&none), "no models", QUIET),
    ] {
        let screen = shown(link, (47, 24), &LIVE);
        assert_eq!(ink_of(&screen, text), code(color), "{text}");
    }
}

/// Someone who looks at a number finds it where it was.
#[test]
fn the_sums_stand_still() {
    let load = |watts: f64| {
        let mut one = studio();
        one["power"]["value"] = json!(watts);
        fleet(&[one, desk(), laptop()], &[])
    };
    let mut all: Vec<_> = [0.0, 5.0, 100.0, 186.4, 950.0, 12_000.0, 39_000.0]
        .map(load)
        .into();
    let of_two = |two: Json| fleet(&[studio(), desk(), two], &[]);
    all.push(of_two(stale(laptop())));
    all.push(of_two(away(laptop(), "offline", 3)));
    all.push(of_two(away(laptop(), "paused", 3)));
    all.push(of_two(bare()));
    all.push(fleet(
        &[
            away(studio(), "offline", 3),
            stale(desk()),
            away(laptop(), "paused", 3),
        ],
        &[],
    ));
    all.extend([
        six(),
        bad(),
        names(),
        twelve(),
        devices(FOUR),
        devices(HARD),
    ]);
    all.push(partly(fleet(&[studio(), desk(), laptop()], &[])));
    let sums: Vec<_> = all.iter().map(|all| shown::fleet(all).totals).collect();
    for columns in 38..=200 {
        for rows in [2, if columns >= 110 { 4 } else { 3 }] {
            let drawn = sums.iter().map(|sums| {
                let mut grid = Grid::new((columns, rows), PAGE);
                draw_sums(&mut grid, 0, rows, sums);
                lines(&mut grid)
            });
            let drawn: Vec<_> = drawn.collect();
            let head = &drawn[0][0];
            assert!(drawn.iter().all(|lines| lines[0] == *head), "{head}");
            let labels = ["POWER", "COST", "ENERGY TODAY", "ONLINE", "GPU"];
            let count = if is_wide(columns) { 5 } else { 3 };
            assert!(
                labels[..count].iter().all(|label| head.contains(label)),
                "{head}"
            );
            // What changes most is always there, with its unit.
            for lines in &drawn[..7] {
                assert!(
                    lines[1].contains(" W ") && lines[1].contains("/h "),
                    "{lines:?}"
                );
            }
        }
    }
}

/// With 2 lines there is none for the words below.
#[test]
fn a_cost_without_a_price_says_so() {
    for (columns, rows) in [(120, 24), (120, 40), (80, 24), (80, 40), (45, 24), (45, 42)] {
        let text = text(Link::Live(&bad()), (columns, rows), &LIVE);
        assert!(text.contains("no price"), "{text}");
    }
}

/// Where the frames stand, and on which line the name of each machine is.
fn frames(all: &Devices, size: (usize, usize)) -> Vec<(usize, String)> {
    let screen = shown(Link::Live(all), size, &LIVE);
    let at = screen.cells.iter().enumerate();
    let corners = at.filter(|(_, cell)| ["╭", "╮", "╰", "╯", "│"].contains(&&*cell.text));
    let mut all: Vec<_> = corners
        .map(|(place, cell)| (place, cell.text.clone()))
        .collect();
    for name in ["Studio", "Laptop"] {
        // The head can have the name of an alert.
        let is_there = |y: &usize| *y >= head_rows(size.0) && screen.line(*y).contains(name);
        let line = (0..size.1).find(is_there);
        all.push((
            line.unwrap_or_else(|| panic!("{name}\n{}", screen.text())),
            name.into(),
        ));
    }
    all
}

#[test]
fn nothing_jumps_when_a_machine_changes() {
    for size in [
        (120, 40),
        (120, 20),
        (100, 30),
        (80, 24),
        (76, 15),
        (45, 42),
        (45, 28),
        (45, 24),
        (38, 12),
    ] {
        let calm = frames(&fleet(&[studio(), desk(), laptop()], &[]), size);
        for (one, alerts) in [
            (tight(), &[("memory_pressure", 0, 849)][..]),
            (hot(), &[("heat", 0, 849), ("offline", 1, 849)]),
            (away(studio(), "offline", 3), &[("offline", 0, 851)]),
            (away(studio(), "offline", 3), &[]),
            (away(studio(), "paused", 3), &[]),
            (away(studio(), "stale", 1), &[]),
            (stale(studio()), &[]),
            (unfit(studio()), &[]),
        ] {
            let all = fleet(&[one.clone(), desk(), laptop()], alerts);
            assert_eq!(frames(&all, size), calm, "{size:?} {one}");
        }
    }
}

/// The words about the machines, without their numbers.
fn words_of_machines(all: &Devices, size: (usize, usize)) -> Vec<String> {
    let text = text(Link::Live(all), size, &LIVE);
    let sums = head_rows(size.0) + machines::plan(size, &shown::fleet(all).machines).sums;
    let text = text.split(" Programs ").next().unwrap();
    let words = text.lines().skip(sums).flat_map(str::split_whitespace);
    let words = words
        .map(|word| word.trim_matches(|sign: char| "<.,".contains(sign) || sign.is_ascii_digit()));
    let is_word =
        |word: &&str| word.contains(|sign: char| sign.is_alphabetic() || "°¢$%".contains(sign));
    words.filter(is_word).map(String::from).collect()
}

/// The watts change each second. A name or a cost that came and went with them would be hard to read.
#[test]
fn no_word_comes_or_goes_with_the_watts() {
    let with = |watts: f64| {
        let names = ["Example Studio", "Example PC", "Example Laptop"];
        let all = [studio(), desk(), laptop()].into_iter().zip(names);
        let all: Vec<_> = all
            .map(|(one, name)| {
                let mut one = named(one, name);
                one["power"]["value"] = json!(watts);
                one
            })
            .collect();
        fleet(&all, &[])
    };
    let all = [8.5, 13.6, 45.0, 99.9, 286.0, 612.0].map(with);
    let mut faults = Vec::new();
    for columns in 38..=200 {
        for rows in [12, 24, 30, 42] {
            let drawn = all
                .each_ref()
                .map(|all| words_of_machines(all, (columns, rows)));
            if let Some(other) = drawn.iter().find(|words| **words != drawn[0]) {
                faults.push(format!("{columns}x{rows}\n{:?}\n{other:?}", drawn[0]));
            }
        }
    }
    assert!(faults.is_empty(), "{}\n{}", faults.len(), faults.join("\n"));
}

/// A machine that sleeps looks like one, and not like a part that was not loaded.
#[test]
fn no_machine_leaves_a_hole() {
    for one in [
        away(laptop(), "offline", 3),
        away(desk(), "offline", 3),
        away(laptop(), "paused", 3),
        away(laptop(), "stale", 1),
    ] {
        for alerts in [&[][..], &[("offline", 2, 851)]] {
            let all = fleet(&[studio(), desk(), one.clone()], alerts);
            for columns in 38..76 {
                let text = text(Link::Live(&all), (columns, 24), &LIVE);
                let text = text.split(" Programs ").next().unwrap();
                let is_empty =
                    |line: &str| line.starts_with('│') && line.trim_matches(['│', ' ']).is_empty();
                assert!(!text.lines().any(is_empty), "{text}");
                let own = text.lines().skip(4).filter(|line| line.contains('—'));
                // In a very narrow one the sentences need both lines.
                assert!(own.count() >= usize::from(columns >= 45), "{text}");
            }
        }
    }
}

#[test]
fn a_name_is_whole_if_it_has_room() {
    let all = fleet(&[studio(), named(desk(), "Desk Upstairs"), laptop()], &[]);
    // Between them are widths at which the name is a little shorter for the watts or the cost.
    for columns in [39, 40, 45, 60] {
        for rows in [24, 30, 42] {
            let text = text(Link::Live(&all), (columns, rows), &LIVE);
            assert!(text.contains(" Desk Upstairs "), "{text}");
        }
    }
}

#[test]
fn a_size_has_its_unit_in_each_window() {
    let one = fleet(&[large()], &[]);
    let three = fleet(&["A", "B", "C"].map(|name| named(large(), name)), &[]);
    for columns in 38..=200 {
        // With fewer lines three machines have no frames of their own.
        let few = if is_wide(columns) { 24 } else { 42 };
        for (all, rows) in [(&one, 12), (&one, 24), (&one, 42), (&three, few)] {
            let text = text(Link::Live(all), (columns, rows), &LIVE);
            let expected = [" 1.0 of 1.0 TB", " 100 of 192 GB"];
            assert!(expected.iter().all(|size| text.contains(size)), "{text}");
        }
    }
}

/// The unit of the watts stands above them there, as that of the heat does in others.
#[test]
fn the_smallest_list_has_room_for_a_name_of_eleven_letters() {
    let names = [
        "Example Mac",
        "Example PC",
        "Example Laptop",
        "Example Desktop",
    ];
    let all = fleet(&names.map(|name| named(studio(), name)), &[]);
    for columns in [38, 39] {
        let text = text(Link::Live(&all), (columns, 12), &LIVE);
        assert!(text.contains(" Example Mac "), "{text}");
        assert!(text.contains(" Example PC "), "{text}");
        let head = text.lines().find(|line| line.contains("CPU")).unwrap();
        assert!(head.contains("RAM") && head.contains(" W "), "{text}");
    }
}

/// Many computers have names that begin alike.
#[test]
fn each_machine_has_a_name_of_its_own_in_each_window() {
    let own = ["Desk", "Studio", "Laptop"];
    let ids = own.map(|own| format!("Example-Computer-{own}"));
    let all = fleet(&ids.each_ref().map(|name| named(studio(), name)), &[]);
    let link = Link::Live(&all);
    for columns in 38..=200 {
        for rows in [12, 16, 24, 40] {
            let text = text(link, (columns, rows), &LIVE);
            assert!(own.iter().all(|own| text.contains(own)), "{text}");
        }
        for (id, own) in ids.iter().zip(own) {
            let text = super::tests::text(link, (columns, 12), &only(id));
            assert!(text.contains(own), "{text}");
        }
    }
}

/// Its numbers go before the word that says how old they are.
#[test]
fn a_stale_machine_says_so_in_each_window() {
    let one = stale(named(large(), "Example Tower"));
    for all in [
        fleet(std::slice::from_ref(&one), &[]),
        fleet(&[one, desk(), laptop()], &[]),
        six(),
    ] {
        for columns in 38..=200 {
            for rows in [12, 18, 24, 36] {
                let text = text(Link::Live(&all), (columns, rows), &LIVE);
                let word = [" stale ", " 22 s "].map(|word| text.contains(word));
                assert!(word != [false; 2], "{text}");
            }
        }
    }
}

fn is_list(all: &Devices, size: (usize, usize)) -> bool {
    plan(size, &shown::fleet(all).machines).form == machines::Form::List
}

/// A dash says that nobody knows something.
#[test]
fn a_list_says_what_is_known() {
    let mut one = hot();
    one["metrics"]["die_temperature"] = json!(null);
    one["metrics"]
        .as_object_mut()
        .unwrap()
        .remove("die_temperature");
    let all = fleet(&[one, named(bare(), "Desk"), laptop()], &[("heat", 0, 849)]);
    for size in [(120, 12), (80, 12), (45, 12), (40, 12)] {
        assert!(is_list(&all, size));
        let screen = shown(Link::Live(&all), size, &LIVE);
        let line = |name: &str| {
            (2..size.1)
                .map(|y| screen.line(y))
                .find(|line| line.contains(name))
                .unwrap()
        };
        assert!(line(" Studio ").contains(" hot "), "{}", screen.text());
        assert!(line(" Desk ").contains(" none "), "{}", screen.text());
    }
    // The watts of a Mac can be an estimate too.
    let mut chip = studio();
    chip["power"]["status"] = json!("estimated");
    for (one, expected) in [(chip, " power est. "), (desk(), " power of PCs est. ")] {
        let all = fleet(&[one, laptop(), named(laptop(), "Attic")], &[]);
        let text = text(Link::Live(&all), (45, 12), &LIVE);
        assert!(text.contains(expected), "{text}");
    }
}

/// The number is not orange yet, so only the word says it.
#[test]
fn a_raised_pressure_is_said_where_a_bar_has_room() {
    let raised = |used: f64| {
        let one = with(studio(), json!({"memory_used": used, "memory_pressure": 1}));
        fleet(&[one], &[])
    };
    for size in [(120, 24), (80, 24), (45, 24)] {
        for used in [4.0, 12.0, 24.0, 40.0] {
            let screen = shown(Link::Live(&raised(used)), size, &LIVE);
            assert!(
                screen.text().contains("pressure raised"),
                "{}",
                screen.text()
            );
        }
    }
    // Without its size there is no bar.
    let mut one = tight();
    one["metrics"]
        .as_object_mut()
        .unwrap()
        .remove("memory_total");
    for size in [(120, 24), (80, 24), (45, 24)] {
        let text = text(Link::Live(&fleet(&[one.clone()], &[])), size, &LIVE);
        assert!(text.contains("pressure high"), "{text}");
    }
}

/// The colors behind it. With two of them it stands on the full part of a bar and on the dots. None if it is not there.
fn grounds_of(screen: &Screen, word: &str) -> Option<Vec<String>> {
    let cells = screen.cells.chunks(screen.size.0);
    cells.into_iter().find_map(|row| {
        let place = (0..row.len()).find(|x| {
            let text: String = row[*x..].iter().map(|cell| &*cell.text).collect();
            text.starts_with(word)
        });
        let cells = row[place?..][..word.len()].iter();
        let mut grounds: Vec<_> = cells.map(|cell| cell.ground.clone()).collect();
        grounds.dedup();
        Some(grounds)
    })
}

/// Across the end of the bar a word looks like a fault.
#[test]
fn a_word_about_the_pressure_is_on_one_side_of_its_bar() {
    let raised = |used: f64| {
        let one = with(studio(), json!({"memory_used": used, "memory_pressure": 1}));
        fleet(&[one], &[])
    };
    let high = [fleet(&[tight()], &[]), alert(), six()];
    let mut count = 0;
    for columns in 38..=200 {
        for rows in [24, 30, 42] {
            for all in &high {
                // Name, number and frame are orange already, so it can stay away.
                let screen = shown(Link::Live(all), (columns, rows), &LIVE);
                if let Some(grounds) = grounds_of(&screen, "pressure high") {
                    assert_eq!(grounds, [code(EMBER)], "{}", screen.text());
                    count += 1;
                }
            }
            // A shorter bar has no room for it on one side.
            for used in [4.0, 44.0].into_iter().filter(|_| columns >= 45) {
                let screen = shown(Link::Live(&raised(used)), (columns, rows), &LIVE);
                let grounds = grounds_of(&screen, "pressure raised");
                let is_whole = grounds.is_none_or(|grounds| grounds.len() == 1);
                assert!(is_whole, "{used}\n{}", screen.text());
            }
        }
    }
    assert!(count > 100);
}

#[test]
fn a_hot_machine_says_so_wherever_its_heat_has_words() {
    let one = with(
        studio(),
        json!({"die_temperature": -101, "thermal_state": -3, "system_power": 1_535}),
    );
    let mut one = named(one, "Example Tower");
    one["power"]["value"] = json!(1_535);
    for all in [
        fleet(std::slice::from_ref(&one), &[("heat", 0, 849)]),
        fleet(&[one, desk(), laptop()], &[("heat", 0, 849)]),
    ] {
        for columns in 38..=200 {
            for rows in [12, 16, 24, 30, 40] {
                let text = text(Link::Live(&all), (columns, rows), &LIVE);
                let own = text.lines().skip(head_rows(columns));
                let mut own = own.map(|line| line.replace("°C", "°"));
                let is_there = own.any(|line| line.contains("° very hot"));
                // The list has only the number, in orange.
                assert!(is_there || is_list(&all, (columns, rows)), "{text}");
            }
        }
    }
}

#[test]
fn a_sentence_is_whole_or_not_there() {
    let all = fleet(&[unfit(studio())], &[]);
    for columns in 38..=200 {
        for rows in [12, 13, 16, 19, 24] {
            let text = text(Link::Live(&all), (columns, rows), &LIVE);
            assert!(text.contains("fit"), "{text}");
            assert_eq!(text.contains("Install"), text.contains("first."), "{text}");
        }
    }
    // What to do fits into two lines of a phone.
    let text = text(Link::Live(&bad()), (45, 27), &LIVE);
    assert!(text.contains("the hub first."), "{text}");
}

#[test]
fn each_state_of_the_hub_has_its_words() {
    let all = alert();
    let none = fleet(&[], &[]);
    for (link, expected, title) in [
        (Link::Connecting, "— Connecting", "Connecting"),
        (Link::Live(&all), "● Live", "Studio"),
        (Link::Live(&none), "● Live", "No machine yet"),
        (Link::Reconnecting(&all), "◐ Reconnecting", "Studio"),
        (
            Link::Gone(Problem::NoHub, None),
            "▲ Hub not running",
            "Hub not running",
        ),
        (
            Link::Gone(Problem::NotRunning, Some(&all)),
            "▲ Hub not running",
            "Hub not running",
        ),
        (
            Link::Gone(Problem::NoAnswer, None),
            "▲ Hub unreachable",
            "Hub unreachable",
        ),
        (
            Link::Gone(Problem::OtherVersion, None),
            "▲ Install the hub again",
            "Install the hub again",
        ),
    ] {
        for size in [(120, 40), (80, 24), (45, 24), (38, 12)] {
            let text = text(link, size, &LIVE);
            assert!(text.contains(expected), "{text}");
            assert!(
                text.lines()
                    .skip(1)
                    .any(|line| line.contains(&format!(" {title} "))),
                "{text}"
            );
            let is_gone = matches!(link, Link::Gone(..));
            let has_names = link.devices().is_some_and(|all| !all.devices.is_empty());
            // The names stay, and old numbers do not.
            assert_eq!(text.contains('%'), has_names && !is_gone, "{text}");
            if has_names && size.1 > 12 {
                assert!(text.contains("Laptop"), "{text}");
                assert_eq!(text.contains("not known"), is_gone, "{text}");
            }
            assert!(!is_gone || !text.contains('$'), "{text}");
        }
    }
}

/// The page says so too. The hub shows the last answer of a machine for up to a minute, also if its agent does not fit
/// any more.
#[test]
fn an_old_number_is_gray_without_an_alert() {
    let mut old = stale(with(laptop(), json!({"cpu_usage": -99})));
    old["gpus"][0]["metrics"]["active_residency"]["value"] = json!(37);
    let mut both = old.clone();
    both["problems"] = json!(["unsupported_version"]);
    let sizes = [
        (120, 40),
        (120, 20),
        (80, 24),
        (80, 14),
        (45, 42),
        (45, 24),
        (45, 18),
        (45, 12),
    ];
    for (one, alerts, expected) in [
        (&old, &[][..], QUIET),
        (&both, &[], QUIET),
        (&old, &[("stale", 2, 849)], EMBER),
    ] {
        let all = fleet(&[studio(), desk(), one.clone()], alerts);
        for size in sizes {
            for link in [Link::Live(&all), Link::Reconnecting(&all)] {
                let screen = shown(link, size, &LIVE);
                assert_eq!(
                    ink_of(&screen, "99%"),
                    code(expected),
                    "{size:?}\n{}",
                    screen.text()
                );
                // The other numbers of the same machine.
                assert_eq!(ink_of(&screen, "37%"), code(QUIET), "{size:?}");
            }
        }
    }
    // A new one that is high says so, until the hub is silent.
    let new = fleet(&[with(studio(), json!({"cpu_usage": -99}))], &[]);
    let ink = |link| ink_of(&shown(link, (80, 24), &LIVE), "99%");
    assert_eq!(ink(Link::Live(&new)), code(EMBER));
    assert_eq!(ink(Link::Reconnecting(&new)), code(QUIET));
    assert_eq!(
        ink_of(&shown(Link::Live(&new), (80, 24), &LIVE), "72%"),
        code(WHITE)
    );
}

/// Its last answer does not say when each machine has been there, and the clock has gone on.
#[test]
fn without_the_hub_each_machine_has_its_own_time() {
    let mut new = away(desk(), "offline", 0);
    new["last_seen_ms"] = json!(null);
    let all = fleet(
        &[
            named(new, "New"),
            away(named(desk(), "Paused"), "paused", 12),
            away(laptop(), "offline", 3),
            studio(),
        ],
        &[("offline", 2, 851)],
    );
    let link = Link::Gone(Problem::NotRunning, Some(&all));
    let grid = draw(
        link,
        &past_of(&all),
        at(NOW) + 24 * 3_600_000,
        (80, 24),
        &LIVE,
    );
    let mut screen = Screen::new((80, 24), true);
    screen.read(changes(None, &grid, Colors::All).as_bytes());
    let text = screen.text();
    let times = match cfg!(target_os = "macos") {
        true => [" Wed 14:02 ", " Wed 14:11 ", " Wed 14:14 "],
        false => [" "; 3],
    };
    for (name, seen) in ["Paused", "Laptop", "Studio"].iter().zip(times) {
        let expected = format!("— {name}  not known  Last seen{seen}");
        assert!(text.contains(&expected), "{expected}\n{text}");
    }
    assert!(text.contains("— New     not known  never seen "), "{text}");
}

#[test]
fn what_to_do_is_whole_in_each_window() {
    let none = fleet(&[], &[]);
    for columns in 38..=100 {
        for rows in 12..=24 {
            let text = text(Link::Live(&none), (columns, rows), &LIVE);
            let has = |words: &str| text.contains(words);
            assert!(has("t3th3r hub pair"), "{text}");
            assert_eq!(has("example"), has("100.64.0.1"), "{text}");
            let last = text.lines().rev().find(|line| line.contains('│')).unwrap();
            assert!(
                last.trim_end_matches(['│', ' ']).ends_with(['.', 'T']),
                "{text}"
            );
            assert!(has("prints"), "{text}");
            // The names of the machines have only what is left.
            let all = six();
            for (problem, last) in [
                (Problem::NotRunning, "goes on by itself."),
                (Problem::OtherVersion, "goes on by itself."),
                (Problem::NoAnswer, "again each second."),
            ] {
                let link = Link::Gone(problem, Some(&all));
                let much_later = at(NOW) + 100 * 24 * 3_600_000;
                let text = lines(&mut draw(
                    link,
                    &Past::default(),
                    much_later,
                    (columns, rows),
                    &LIVE,
                ))
                .concat();
                assert!(last.split(' ').all(|word| text.contains(word)), "{text}");
            }
        }
    }
}

/// Only the orange of an alert says something then.
#[test]
fn old_numbers_are_gray() {
    let all = fleet(
        &[tight(), desk(), stale(laptop())],
        &[("memory_pressure", 0, 849)],
    );
    let graphs = [CPU, GPU, POWER].map(|color| color.on(TILE, OF_GRAPH));
    let graphs = graphs.into_iter().chain([CPU.on(ALERT_TILE, OF_GRAPH)]);
    let colors = [CPU, GPU, MEMORY, HEAT, POWER, GREEN].into_iter();
    let colors: Vec<_> = colors.chain(graphs).map(code).collect();
    for size in [(120, 40), (120, 20), (80, 24), (45, 42), (45, 24), (45, 12)] {
        let screen = shown(Link::Reconnecting(&all), size, &LIVE);
        let cells = &screen.cells[size.0..size.0 * (size.1 - 1)];
        assert!(
            cells.iter().all(|cell| !colors.contains(&cell.ink)),
            "{size:?}"
        );
        // The letters of an alert and its signs are two roles.
        let orange = cells.iter().filter(|cell| cell.ink == code(EMBER));
        let orange: String = orange.map(|cell| &*cell.text).collect();
        assert!(orange.contains(char::is_alphabetic), "{size:?} {orange}");
        assert!(orange.contains(['│', '▲']), "{size:?} {orange}");
        let live = shown(Link::Live(&all), size, &LIVE);
        assert!(
            live.cells.iter().any(|cell| cell.ink == code(CPU)),
            "{size:?}"
        );
        // Of the machine that is silent itself, all is gray.
        let line = (2..size.1)
            .rfind(|y| live.line(*y).contains("Laptop"))
            .unwrap();
        let own = &live.cells[line * size.0..(line + 1) * size.0];
        assert!(
            own.iter().all(|cell| !colors.contains(&cell.ink)),
            "{size:?}"
        );
    }
}

/// The present colors do not show it, but in another theme these letters can be dark and the others not.
#[test]
fn a_letter_on_a_color_has_a_role_of_its_own() {
    let all = lists::running(alert());
    let state = lists::chosen_at(1, LIVE, &all);
    let mut grid = draw(Link::Live(&all), &past_of(&all), at(NOW), (120, 40), &state);
    for (ground, expected) in [(BADGE, ON), (CHOSEN_ROW, ON), (EMBER, ON_BAR)] {
        let own = grid
            .area(0, 0, 120, 40)
            .filter(|cell| cell.ground == ground);
        let mut inks: Vec<_> = own.map(|cell| cell.ink).collect();
        inks.dedup();
        assert_eq!(inks, [expected], "{ground:?}");
    }
}

/// The list of the themes with this one, on a computer with an invented name.
fn themes(scheme: Scheme) -> State {
    State {
        scheme: Some(scheme),
        old_scheme: Some(Scheme::FIRST),
        computer: "Studio".into(),
        ..LIVE
    }
}

/// Somebody chooses between them, so each row has the colors of its theme also while everything behind it is pale.
#[test]
fn a_silent_hub_changes_no_row_in_the_list_of_the_themes() {
    let all = alert();
    let [live, silent] = [Link::Live(&all), Link::Reconnecting(&all)].map(|link| {
        let mut grid = draw(
            link,
            &Past::default(),
            at(NOW),
            (45, 24),
            &themes(Scheme::FIRST),
        );
        let rows = grid.area(1, 10, 43, 12);
        rows.map(|cell| cell.clone()).collect::<Vec<_>>()
    });
    assert!(live == silent);
    for (cells, one) in live.chunks(43).zip(Scheme::all()) {
        assert!(cells.iter().all(|cell| cell.ground == TILE.of(one)));
        let bars = cells.iter().filter(|cell| cell.text() == "▄");
        let mut bars: Vec<_> = bars.map(|cell| cell.ink).collect();
        bars.dedup();
        let six = [CPU, GPU, MEMORY, HEAT, POWER, EMBER];
        assert_eq!(bars, six.map(|color| color.of(one)));
    }
}

/// All that stands in a cell of these pictures, in all twelve themes, in all colors and with 256 ones.
#[test]
fn each_sign_can_be_seen_in_each_theme() {
    let mut signs: Vec<(char, Color, Color)> = Vec::new();
    let mut away = running(fleet(
        &[tight(), away(desk(), "offline", 4), stale(laptop())],
        &[],
    ));
    away.alerts = running(alert()).alerts;
    // Words on a bar, and high values without an alert.
    let raised = with(
        studio(),
        json!({"memory_used": 24.0, "memory_pressure": 1, "cpu_usage": -99}),
    );
    let mut high = desk();
    high["gpus"][0]["metrics"]["vram_used"]["high"] = json!(true);
    let odd = [raised, high, large(), stale(named(large(), "Rack"))];
    let odd = fleet(&odd, &[]);
    for all in [
        running(alert()),
        running(six()),
        running(bad()),
        twelve(),
        away,
        odd,
    ] {
        let past = past_of(&all);
        let states = [
            LIVE,
            only("Studio"),
            chosen_at(1, LIVE, &all),
            explained(0),
            themes(Scheme::FIRST),
        ];
        let links = [
            Link::Live(&all),
            Link::Reconnecting(&all),
            Link::Connecting,
            Link::Gone(Problem::NoAnswer, Some(&all)),
        ];
        for size in [
            (170, 50),
            (120, 40),
            (120, 20),
            (80, 24),
            (80, 12),
            (45, 42),
            (45, 24),
            (38, 12),
        ] {
            for (link, state) in links
                .iter()
                .flat_map(|link| states.iter().map(move |state| (link, state)))
            {
                let mut grid = draw(*link, &past, at(NOW), size, state);
                for cell in grid.area(0, 0, size.0, size.1) {
                    let sign = cell.text().chars().next().unwrap_or(' ');
                    // All letters have one rule.
                    let sign = if is_drawing(sign) || sign == ' ' {
                        sign
                    } else {
                        'a'
                    };
                    let own = (sign, cell.ink, cell.ground);
                    if sign != ' ' && !signs.contains(&own) {
                        signs.push(own);
                    }
                }
            }
        }
    }
    let mut faults = Vec::new();
    for scheme in Scheme::all() {
        for (sign, ink, ground) in &signs {
            for is_indexed in [false, true] {
                if let Some(fault) = sight::fault(*sign, *ink, *ground, scheme, is_indexed) {
                    let form = if is_indexed { "256" } else { "all" };
                    let name = scheme.name();
                    faults.push(format!(
                        "{name} {form}: {sign} {ink:?} on {ground:?}: {fault}"
                    ));
                }
            }
        }
    }
    assert!(
        faults.is_empty(),
        "{} signs\n{}",
        signs.len(),
        faults.join("\n")
    );
}

/// They stand below each other.
#[test]
fn the_memory_of_a_card_is_not_as_blue_as_the_other_one() {
    let screen = shown(Link::Live(&alert()), (120, 40), &LIVE);
    for (text, color) in [("RAM  ██", MEMORY), ("VRAM ██", VRAM)] {
        assert_eq!(ink_of(&screen, text), code(color));
    }
}

#[test]
fn a_chosen_machine_stands_alone_until_the_hub_forgets_it() {
    let all = devices(FOUR);
    let names = |id: &str| {
        text(Link::Live(&all), (80, 24), &only(id))
            .matches("Example ")
            .count()
    };
    assert_eq!(names("gone"), names("another one"));
    assert!(names("gone") >= 4);
    let own = only(&all.devices[1].id);
    let one = text(Link::Live(&all), (80, 24), &own);
    assert!(
        one.contains("Example PC") && !one.contains("Example Laptop"),
        "{one}"
    );
    // What is in its watts, and what is wrong with it.
    let says = "Clock wrong by over a minute. The readings";
    for text in ["Graphics card", "Processor", says] {
        assert!(one.contains(text), "{one}");
    }
    let large = text(Link::Live(&all), (80, 40), &own);
    for text in ["Graphics card", "Processor", "Page file", says] {
        assert!(large.contains(text), "{large}");
    }
}

/// The first word of the last row, and which keys stand there.
fn keys(link: Link, size: (usize, usize), state: &State) -> String {
    let text = text(link, size, state);
    text.lines()
        .last()
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn the_last_row_has_only_the_keys_that_do_something() {
    let (one, three, twelve) = (fleet(&[studio()], &[]), alert(), twelve());
    let wide = (80, 24);
    let plain = State {
        scheme: None,
        ..LIVE
    };
    for (link, size, state, expected) in [
        (Link::Connecting, wide, LIVE, "q Quit t Theme ? Explain"),
        (Link::Live(&one), wide, LIVE, "q Quit t Theme ? Explain"),
        (
            Link::Live(&three),
            wide,
            LIVE,
            "q Quit m Machine h Hide names t Theme ? Explain",
        ),
        (
            Link::Gone(Problem::NoAnswer, Some(&three)),
            wide,
            LIVE,
            "q Quit t Theme ? Explain",
        ),
        (Link::Live(&three), (80, 60), explained(0), "q Quit ? Close"),
        (
            Link::Live(&three),
            (45, 12),
            explained(0),
            "q Quit ? Close ↑↓ More",
        ),
        (
            Link::Live(&twelve),
            (45, 24),
            LIVE,
            "q Quit m Machine t Theme ? Explain",
        ),
        (
            Link::Live(&twelve),
            (45, 12),
            LIVE,
            "q Quit m Machine t Theme ? Explain ↑↓ More",
        ),
        (
            Link::Live(&twelve),
            (38, 12),
            LIVE,
            "q Quit m Machine t Theme ? ↑↓",
        ),
        (
            Link::Live(&twelve),
            (45, 12),
            only("Rack 1"),
            "q Quit m Machine t Theme ? Explain",
        ),
        (
            Link::Live(&three),
            (38, 12),
            themes(Scheme::FIRST),
            "t Next ↑↓ Look Enter Keep Esc Back",
        ),
        // A terminal without colors has no themes.
        (
            Link::Live(&three),
            wide,
            plain,
            "q Quit m Machine h Hide names ? Explain",
        ),
    ] {
        assert_eq!(keys(link, size, &state), expected);
    }
}

#[test]
fn a_list_without_room_keeps_its_alerts_and_scrolls_to_each_machine() {
    let all = twelve();
    let link = Link::Live(&all);
    for size in [(38, 12), (80, 12)] {
        let last = last_scroll(link, size, &LIVE);
        assert!(last > 0);
        let at = |scrolled| text(link, size, &State { scrolled, ..LIVE });
        let mut seen = String::new();
        for start in 0..=last {
            let text = at(start);
            let machines = text.lines().skip(2).collect::<Vec<_>>().join("\n");
            assert!(machines.contains("Rack 11"), "{text}");
            seen += &machines;
        }
        for one in &all.devices {
            assert!(seen.contains(&format!("{} ", one.name)), "{}", one.name);
        }
        assert_ne!(at(last - 1), at(last));
        assert_eq!(at(last), at(last + 1));
    }
    // They cannot all stay.
    let names = (1..=12).map(|number| named(studio(), &format!("Rack {number}")));
    let alerts: Vec<_> = (0..12).map(|place| ("heat", place, 849)).collect();
    let hot = fleet(&names.collect::<Vec<_>>(), &alerts);
    let last = State {
        scrolled: 1_000,
        ..LIVE
    };
    let text = text(Link::Live(&hot), (80, 12), &last);
    assert!(text.contains("Rack 12 "), "{text}");
    assert_eq!(last_scroll(link, (80, 24), &LIVE), 0);
    assert_eq!(last_scroll(Link::Connecting, (80, 24), &LIVE), 0);
}

#[test]
fn the_explanation_scrolls_to_its_last_line() {
    let all = alert();
    for link in [Link::Connecting, Link::Live(&all)] {
        for size in [(45, 12), (80, 24)] {
            let last = last_scroll(link, size, &explained(0));
            assert!(last > 0);
            let at = |start| text(link, size, &explained(start));
            assert_ne!(at(last - 1), at(last));
            assert_eq!(at(last), at(last + 1));
        }
        assert_eq!(last_scroll(link, (45, 90), &explained(0)), 0);
    }
}

/// Those that a terminal says in another way are in the plan of this view.
#[test]
fn the_explanation_has_the_sentences_of_the_page() {
    use super::super::explain::{SIGNS, WORDS};
    const PAGE: &str = include_str!("../../../../../web/src/Explain.svelte");
    let own = SIGNS.iter().map(|(_, _, text)| text);
    let own = own.chain(WORDS.iter().map(|(_, text)| text));
    let other: Vec<_> = own.filter(|text| !PAGE.contains(**text)).collect();
    assert_eq!(other.len(), 11, "{other:?}");
    let starts = [
        "An old value: its machine",
        "At least so many",
        "The memory of the computer, and",
        "In °C.",
        "Watts and their",
        "The largest, not all.",
        "A program that runs AI",
        "A loaded model is in",
        "How fast the models",
        "The most text that",
        "The page has more",
    ];
    for (text, start) in other.iter().zip(starts) {
        assert!(text.starts_with(start), "{text}");
    }
}

/// The drawings have these heights: form, lines of the machines, lines of the programs.
#[test]
fn the_heights_are_those_of_the_drawings() {
    let machines = |count: usize| {
        let names = (0..count).map(|index| named(studio(), &format!("Rack {index}")));
        shown::fleet(&fleet(&names.collect::<Vec<_>>(), &[])).machines
    };
    for (size, count, expected) in [
        ((200, 50), 3, (Form::Normal, 21, 23)),
        ((120, 40), 3, (Form::Normal, 21, 13)),
        ((100, 30), 3, (Form::Normal, 18, 8)),
        ((80, 24), 3, (Form::Small, 12, 8)),
        ((45, 50), 3, (Form::Normal, 30, 14)),
        ((45, 42), 3, (Form::Normal, 30, 6)),
        ((45, 24), 3, (Form::Short, 11, 8)),
        ((40, 30), 3, (Form::Short, 14, 11)),
        ((120, 40), 6, (Form::Small, 24, 10)),
        ((45, 42), 6, (Form::Short, 26, 10)),
        ((120, 40), 1, (Form::Full, 21, 13)),
        ((80, 24), 1, (Form::Full, 12, 8)),
        ((45, 42), 1, (Form::Full, 23, 13)),
        ((45, 24), 1, (Form::Full, 11, 8)),
        // The large form would have a graph of the CPU here, and none of the GPU.
        ((45, 23), 1, (Form::Normal, 10, 8)),
        // Heat and power have no room beside the graphs of so few lines, but they have some at their right.
        ((80, 20), 1, (Form::Normal, 7, 9)),
        ((45, 22), 1, (Form::Normal, 10, 7)),
        ((45, 12), 1, (Form::Normal, 9, 0)),
        ((38, 12), 3, (Form::List, 6, 0)),
        ((80, 12), 3, (Form::List, 6, 0)),
        ((80, 13), 3, (Form::List, 6, 5)),
        ((45, 24), 12, (Form::List, 15, 0)),
        ((45, 25), 12, (Form::List, 15, 5)),
        ((38, 12), 12, (Form::List, 9, 0)),
        // Windows as somebody has them.
        ((108, 31), 1, (Form::Full, 16, 11)),
        ((108, 31), 2, (Form::Normal, 14, 13)),
        ((108, 31), 3, (Form::Normal, 18, 9)),
        ((108, 31), 4, (Form::Small, 16, 11)),
        ((108, 31), 5, (Form::List, 8, 19)),
        ((83, 49), 1, (Form::Full, 31, 13)),
        ((83, 49), 2, (Form::Normal, 14, 30)),
        ((83, 49), 3, (Form::Normal, 21, 23)),
        ((83, 49), 6, (Form::Normal, 36, 8)),
        ((47, 32), 1, (Form::Full, 18, 9)),
        ((47, 32), 2, (Form::Normal, 20, 7)),
        ((47, 32), 3, (Form::Short, 14, 13)),
        ((47, 32), 4, (Form::Short, 18, 9)),
        ((47, 32), 5, (Form::Short, 17, 10)),
    ] {
        let plan = plan(size, &machines(count));
        let own = (plan.form, plan.rows, plan.programs);
        assert_eq!(own, expected, "{count} in {size:?}");
    }
    for count in 1..=12 {
        let machines = machines(count);
        for (columns, rows) in (12..=70).flat_map(|rows| [(120, rows), (80, rows), (45, rows)]) {
            let plan = plan((columns, rows), &machines);
            let used = head_rows(columns) + plan.sums + plan.rows + plan.programs + 1;
            assert!(
                used <= rows && plan.rows >= 4,
                "{count} in {columns} x {rows}"
            );
            // The arrows scroll one of the two lists, so only one of them can have more than its room.
            let has_all = last_machine((columns, rows), &machines) == 0;
            assert!(
                plan.programs == 0 || has_all && plan.programs >= 5,
                "{count} in {columns} x {rows}"
            );
        }
    }
}

/// The first height with the models of all machines, and the first one with their graphs.
#[test]
fn the_models_come_before_the_graphs() {
    for (columns, expected) in [
        (80, [(20, 24), (24, 30), (28, 37), (32, 43), (37, 49)]),
        (45, [(23, 31), (27, 41), (31, 51), (35, 61), (40, 71)]),
    ] {
        for (count, expected) in (2..).zip(expected) {
            let names = (0..count).map(|index| named(studio(), &format!("Rack {index}")));
            let machines = shown::fleet(&fleet(&names.collect::<Vec<_>>(), &[])).machines;
            let first = |has: &dyn Fn(&Plan) -> bool| {
                let mut rows = 12..80;
                rows.find(|rows| has(&plan((columns, *rows), &machines)))
            };
            let models = first(&|plan| plan.has_models);
            let graphs = first(&|plan| plan.form == Form::Normal);
            let own = models.zip(graphs);
            assert_eq!(own, Some(expected), "{count} in {columns} columns");
        }
    }
}

/// The last line of the first graph with this name, and where its letters begin.
fn place_of_graph(screen: &Screen, name: &str) -> (usize, usize) {
    let start = format!("{name} ");
    let is_block =
        |text: &&str| !text.is_empty() && text.chars().all(|letter| ('▁'..='█').contains(&letter));
    let last = (0..screen.size.1).find_map(|y| {
        let line: Vec<_> = screen.line(y).chars().collect();
        let place = (0..line.len()).rev().find(|x| {
            let text: String = line[*x..].iter().collect();
            // A bar has dots or a number behind it.
            text.starts_with(&start)
                && text
                    .split_whitespace()
                    .skip(1)
                    .take(1)
                    .any(|word| is_block(&word))
        });
        place.map(|x| (y, x + width(&start)))
    });
    last.unwrap_or_else(|| panic!("no graph of {name} in\n{}", screen.text()))
}

/// The letters there.
fn graph(screen: &Screen, name: &str) -> String {
    let (last, x) = place_of_graph(screen, name);
    let line: String = screen.line(last).chars().skip(x).collect();
    line.trim_start().into()
}

#[test]
fn a_machine_has_its_graphs_where_they_have_room() {
    let all = alert();
    let live = Link::Live(&all);
    for (size, state, captions, scales) in [
        ((200, 50), LIVE, 3, 0),
        ((120, 40), LIVE, 3, 0),
        ((102, 30), LIVE, 3, 0),
        ((100, 30), LIVE, 0, 0),
        // Bars in pairs, with graphs beside them only in a wide window.
        ((120, 24), LIVE, 3, 0),
        ((109, 24), LIVE, 0, 0),
        ((80, 24), LIVE, 0, 0),
        ((45, 42), LIVE, 3, 0),
        ((45, 24), LIVE, 0, 0),
        ((120, 14), LIVE, 0, 0),
        // The scale of the watts needs a second line.
        ((120, 40), only("Desk"), 1, 1),
        ((80, 24), only("Desk"), 1, 1),
        ((45, 42), only("Desk"), 1, 1),
        ((45, 25), only("Studio"), 1, 0),
    ] {
        let text = text(live, size, &state);
        assert_eq!(
            text.matches(" last 5 minutes ─").count(),
            captions,
            "{size:?}\n{text}"
        );
        assert_eq!(text.matches("0–300 W").count(), scales, "{size:?}\n{text}");
        let mut parts = text.lines().filter_map(|line| line.split_once("Power   "));
        let power = parts.any(|(_, line)| BLOCKS.iter().any(|block| line.contains(block)));
        assert_eq!(power, state != LIVE, "{size:?}\n{text}");
    }
}

/// Its bars, words, parts and graphs share the lines of one frame, and `put` stops at two texts in one place.
#[test]
fn one_machine_has_a_picture_in_each_height() {
    let alerts = [("offline", 0, 851)];
    let mut fleets = [
        unfit(studio()),
        unfit(desk()),
        away(desk(), "offline", 3),
        away(laptop(), "paused", 2),
        away(laptop(), "stale", 1),
        stale(desk()),
        large(),
    ]
    .map(|one| fleet(&[one], &alerts));
    for all in &mut fleets[4..] {
        all.alerts.clear();
        all.devices[0].problems = vec!["wrong_clock".into()];
    }
    // Something else can answer in place of the hub.
    let nonsense = |history: &mut History| {
        for point in history
            .series
            .iter_mut()
            .flat_map(|one| &mut one.pieces)
            .flatten()
        {
            *point = Point::Sample([shown::number(point_at(point)), 1e300].map(Value::Real));
        }
    };
    for all in &fleets {
        for past in [past_of(all), past_with(all, nonsense)] {
            for columns in [38, 39, 45, 60, 75, 76, 80, 99, 100, 109, 110, 120, 200] {
                for rows in 12..=64 {
                    draw(Link::Live(all), &past, at(NOW), (columns, rows), &LIVE);
                }
            }
        }
    }
}

/// A name without its graph says nothing, and neither does a graph without its name.
#[test]
fn a_graph_and_its_name_have_the_color_of_the_bar() {
    let all = alert();
    for (size, state, ground) in [
        // The last one is that of "Laptop".
        ((120, 40), LIVE, TILE),
        ((45, 42), only("Studio"), ALERT_TILE),
        ((80, 24), only("Studio"), ALERT_TILE),
    ] {
        let screen = shown(Link::Live(&all), size, &state);
        let rows = screen.cells.chunks(size.0);
        for (name, color) in [("CPU", CPU), ("GPU", GPU)] {
            // The first line is that of the bar.
            let mut own = rows.clone().filter_map(|row| {
                let text: Vec<_> = row.iter().map(|cell| &*cell.text).collect();
                let x = (2..row.len() - 3)
                    .rev()
                    .find(|x| text[*x..].concat().starts_with(name))?;
                let blocks = row[x..].iter().filter(|cell| BLOCKS.contains(&&*cell.text));
                Some((
                    row[x].ink.clone(),
                    blocks.map(|cell| cell.ink.clone()).collect::<Vec<_>>(),
                ))
            });
            let (label, blocks) = own
                .next_back()
                .unwrap_or_else(|| panic!("no {name}\n{}", screen.text()));
            assert_eq!(label, code(color));
            let soft = code(color.on(ground, OF_GRAPH));
            assert!(
                blocks.len() > 9 && blocks.iter().all(|ink| *ink == soft),
                "{}",
                screen.text()
            );
        }
    }
    // Without colors the letters are the same.
    let past = past_of(&all);
    let size = (120, 40);
    let grid = draw(Link::Live(&all), &past, at(NOW), size, &LIVE);
    let texts = [Colors::All, Colors::Indexed, Colors::None].map(|colors| {
        let mut screen = Screen::new(size, true);
        screen.read(changes(None, &grid, colors).as_bytes());
        screen.text()
    });
    assert!(texts[0].contains("GPU  ▁") && texts.iter().all(|text| *text == texts[0]));
}

#[test]
fn a_hill_moves_by_one_place_and_keeps_its_form() {
    let all = fleet(&[laptop(), studio()], &[]);
    let past = past_of(&all);
    // 36 places, so one stands for a bit more than 8 seconds.
    let size = (45, 42);
    let at_ms = |ms| {
        let grid = draw(Link::Live(&all), &past, at(NOW) + ms, size, &LIVE);
        let mut screen = Screen::new(size, true);
        screen.read(changes(None, &grid, Colors::All).as_bytes());
        graph(&screen, "CPU").chars().take(36).collect::<Vec<_>>()
    };
    let first = at_ms(0);
    assert!(first.contains(&'▃') && !first.contains(&' '), "{first:?}");
    let moved = [1, 2, 5].map(|steps| (steps, at_ms(steps as u64 * 300_000 / 36)));
    for (steps, moved) in moved {
        // The last place of each picture has only begun.
        assert_eq!(first[steps..35], moved[..35 - steps], "{steps}");
    }
}

/// The page has the same sentence.
#[cfg(target_os = "macos")]
#[test]
fn a_gap_is_empty_and_a_short_one_is_said() {
    let all = fleet(&[studio(), desk(), laptop()], &[]);
    let live = Link::Live(&all);
    let gap = |from_ago: u64, seconds: u64, kind: &'static str| {
        past_with(&all, move |history| {
            let from = 300 - from_ago as usize;
            let is_in = |point: &Point| {
                let second = shown::number(point_at(point)) as usize;
                (from..from + seconds as usize).contains(&second)
            };
            for series in &mut history.series {
                let all = series.pieces.concat();
                let parts = all.split(is_in).filter(|part| !part.is_empty());
                series.pieces = parts.map(<[Point]>::to_vec).collect();
            }
            let from_ms = history.from_ms + from as u64 * 1_000;
            let ms = seconds * 1_000;
            history.breaks = vec![Break {
                kind: kind.into(),
                from_ms,
                to_ms: from_ms + ms,
                ms,
            }];
        })
    };
    let holes = |screen: &Screen| {
        let line = graph(screen, "CPU");
        line.trim_end()
            .trim_end_matches(['│', ' '])
            .matches(' ')
            .count()
    };
    let (long, short) = (gap(255, 40, "paused"), gap(255, 6, "missing"));
    let (said, said_short) = (
        "Gap at 14:09: paused, no data for 40 s.",
        "Gap at 14:09: no data for 6 s.",
    );
    let one = only("Desk");
    for (size, state) in [
        ((120, 40), &LIVE),
        ((120, 24), &LIVE),
        ((76, 40), &LIVE),
        ((45, 42), &LIVE),
        ((38, 42), &LIVE),
    ] {
        // One that leaves a hole is seen.
        let screen = shown_with(live, &long, size, state);
        assert!(holes(&screen) > 0, "{}", screen.text());
        assert!(!screen.text().contains("Gap at"), "{}", screen.text());
        let screen = shown_with(live, &short, size, state);
        assert_eq!(
            screen.text().matches(said_short).count(),
            3,
            "{}",
            screen.text()
        );
        // Without a graph it is about nothing.
        let mut refused = gap(255, 6, "missing");
        for one in &all.devices {
            refused.hear_history(&one.id, Ok(None));
        }
        let text = shown_with(live, &refused, size, state).text();
        assert_eq!(text.matches(" no graph ").count(), 3, "{text}");
        assert!(!text.contains("Gap at"), "{text}");
    }
    // One machine alone says it always. Only if there is one line for both, a hole that is seen is enough.
    for (size, has_line) in [
        ((120, 40), true),
        ((80, 24), true),
        ((45, 42), true),
        ((45, 24), false),
        ((38, 24), false),
    ] {
        for (past, text, is_seen) in [(&long, said, true), (&short, said_short, false)] {
            let screen = shown_with(live, past, size, &one).text();
            let is_said = width(text) + 6 <= size.0 && (has_line || !is_seen);
            assert_eq!(screen.contains(text), is_said, "{screen}");
            let has_both = has_line || !is_said;
            assert_eq!(screen.contains(" last 5 minutes "), has_both, "{screen}");
        }
        assert!(holes(&shown_with(live, &long, size, &one)) > 0);
    }
}

/// Its watts can go on without the other two, and somebody sees them only if there is one machine alone.
#[test]
fn the_words_below_the_graphs_are_about_those_that_stand_there() {
    let mut one = studio();
    for metrics in ["/metrics", "/gpus/0/metrics"] {
        let metrics = one.pointer_mut(metrics).unwrap().as_object_mut();
        metrics
            .unwrap()
            .retain(|name, _| !["cpu_usage", "active_residency"].contains(&&**name));
    }
    let all = fleet(&[one.clone(), named(one, "Attic")], &[]);
    let past = past_with(&all, |history| {
        for series in history
            .series
            .iter_mut()
            .filter(|one| one.metric != "power")
        {
            for piece in &mut series.pieces {
                piece.retain(|point| shown::number(point_at(point)) < 200.0);
            }
        }
    });
    for (state, live, ended) in [(LIVE, 0, 2), (only("Studio"), 1, 0)] {
        let text = shown_with(Link::Live(&all), &past, (120, 40), &state).text();
        assert_eq!(text.matches(" last 5 minutes ─").count(), live, "{text}");
        assert_eq!(text.matches("─ no data").count(), ended, "{text}");
    }
}

/// The graph of a machine that is gone stays in its colors until it has left, as on the page.
#[test]
fn a_silent_machine_has_a_graph_until_it_was_seen() {
    let has = |one: Json, size: (usize, usize)| {
        let all = fleet(&[named(one, "Rack")], &[]);
        let text = text(Link::Live(&all), size, &LIVE);
        let captions = ["last 5 minutes", "─ no data "].map(|caption| text.contains(caption));
        let blocks = text
            .chars()
            .filter(|letter| ('▁'..='▇').contains(letter))
            .count();
        (captions, blocks > 5)
    };
    let (caption, since) = ([true, false], [false, true]);
    for size in [(120, 40), (120, 20), (80, 24), (45, 42)] {
        assert_eq!(has(studio(), size), (caption, true), "{size:?}");
        assert_eq!(has(stale(studio()), size), (caption, true), "{size:?}");
        assert_eq!(
            has(away(studio(), "offline", 3), size),
            (since, true),
            "{size:?}"
        );
        assert_eq!(
            has(away(studio(), "paused", 2), size),
            (since, true),
            "{size:?}"
        );
        // The card says since when.
        assert_eq!(
            has(away(studio(), "paused", 12), size),
            ([false; 2], false),
            "{size:?}"
        );
        assert_eq!(has(unfit(studio()), size), ([false; 2], false), "{size:?}");
    }
}

/// Also before the first answer, and for a machine whose sources are too many for one.
#[test]
fn without_a_history_nothing_stands_elsewhere() {
    let all = alert();
    let mut refused = past_of(&all);
    for one in &all.devices {
        refused.hear_history(&one.id, Ok(None));
    }
    for (size, state) in [
        ((120, 40), LIVE),
        ((45, 42), LIVE),
        ((120, 40), only("Desk")),
        ((45, 42), only("Desk")),
    ] {
        let live = Link::Live(&all);
        let places = |past: &Past| {
            let screen = shown_with(live, past, size, &state);
            let cells = screen.cells.iter().enumerate();
            let sides = cells.filter(|(_, cell)| ["╭", "╮", "╰", "╯", "│"].contains(&&*cell.text));
            (
                sides.map(|(place, _)| place).collect::<Vec<_>>(),
                screen.text(),
            )
        };
        let (own, _) = places(&past_of(&all));
        let (without, text) = places(&Past::default());
        assert_eq!(own, without);
        assert!(
            !text.contains("5 minutes") && !text.contains("0–"),
            "{text}"
        );
        let (without, text) = places(&refused);
        assert_eq!(own, without);
        assert!(
            text.contains(" no graph ") && !text.contains("0–"),
            "{text}"
        );
    }
}
