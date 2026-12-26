use super::super::cells::changes;
use super::super::screen::{Screen, Shown};
use super::*;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

/// Four machines and two alerts.
const FOUR: &str = include_str!("../../../../hub/tests/fixtures/devices.json");
/// Values that are missing, and states that are rare.
const HARD: &str = include_str!("../../../../hub/tests/fixtures/devices-hard.json");
const LIVE: State = State {
    machine: None,
    explained: None,
    scrolled: 0,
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
    machine(
        "Studio",
        true,
        metrics,
        json!({"active_residency": 72, "cores": 20}),
    )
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
    machine("Desk", false, metrics, of_gpu)
}

fn laptop() -> Json {
    let metrics = json!({
        "cpu_usage": 17, "cpu_physical_cores": 8, "gpu_count": 1, "die_temperature": 46, "thermal_state": 0,
        "memory_total": 16, "memory_used": 9.6, "memory_pressure": 0, "swap_used": 0, "system_power": 13.6,
        "uptime": 34_560,
    });
    machine(
        "Laptop",
        true,
        metrics,
        json!({"active_residency": 9, "cores": 8}),
    )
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
    machine("DESKTOP-EXAMPLE", false, metrics, json!({}))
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
    let all = json!({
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

fn shown(link: Link, size: (usize, usize), state: &State) -> Screen {
    let grid = draw(link, at(NOW), size, state);
    let mut screen = Screen::new(size, true);
    screen.read(changes(None, &grid, Colors::All).as_bytes());
    screen
}

fn text(link: Link, size: (usize, usize), state: &State) -> String {
    shown(link, size, state).text()
}

/// The code of a color, as the cells of a `Screen` have it.
fn code(color: Color) -> String {
    let code = Colors::All.code(38, color).unwrap();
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
    let (alert, six, bad, twelve) = (alert(), six(), bad(), twelve());
    let (names, large) = (names(), fleet(&[large()], &[]));
    let away = fleet(&[studio(), desk(), away(laptop(), "offline", 4)], &[]);
    let hot = fleet(&[hot(), desk(), laptop()], &[("heat", 0, 14 * 60 + 12)]);
    let none = fleet(&[], &[]);
    let one = fleet(&[studio()], &[]);
    let live = Link::Live;
    let wide = [
        ("Three machines", live(&alert), (120, 40), LIVE),
        ("What can be missing", live(&bad), (120, 28), LIVE),
        ("One of three", live(&alert), (120, 18), only("Desk")),
        ("Six", live(&six), (120, 36), LIVE),
        ("Three", live(&alert), (80, 24), LIVE),
        ("One is offline", live(&away), (80, 24), LIVE),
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
    ];
    let narrow = [
        ("Three machines", live(&alert), (45, 42), LIVE),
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
        ("Explained", live(&alert), (120, 30), explained(0)),
        ("Explained", live(&alert), (80, 24), explained(0)),
        (
            "Explained, further down",
            live(&one),
            (45, 24),
            explained(20),
        ),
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
            for line in text(*link, *size, state).lines() {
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
    let mut turn = 0;
    for columns in 30..=200 {
        for all in &fleets {
            let mut states = vec![LIVE, explained(0), explained(1_000)];
            states.push(State {
                scrolled: 1_000,
                ..LIVE
            });
            states.extend(all.devices.iter().take(4).map(|one| only(&one.id)));
            let states = states.iter().map(|state| (Link::Live(all), state));
            let more = [
                Link::Connecting,
                Link::Reconnecting(all),
                Link::Gone(Problem::NotRunning, Some(all)),
                Link::Gone(Problem::OtherVersion, Some(all)),
                Link::Gone(Problem::NoAnswer, None),
            ];
            for (link, state) in states.chain(more.into_iter().map(|link| (link, &LIVE))) {
                // All of them take half a minute, and the next width has the others.
                turn += 1;
                if turn % 3 > 0 {
                    continue;
                }
                let size = (columns, heights[turn / 3 % heights.len()]);
                let grid = draw(link, at(NOW), size, state);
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
            for kind in ["memory_pressure", "heat", "offline", "stale"] {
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
                let is_empty =
                    |line: &str| line.starts_with('│') && line.trim_matches(['│', ' ']).is_empty();
                assert!(!text.lines().any(is_empty), "{text}");
                let own = text.lines().skip(4).filter(|line| line.contains('—'));
                assert!(own.count() >= 2, "{text}");
            }
        }
    }
}

#[test]
fn a_name_is_whole_if_it_has_room() {
    let all = fleet(&[studio(), named(desk(), "Desk Upstairs"), laptop()], &[]);
    // Between them are widths at which the name is a little shorter for the cost.
    for columns in [38, 40, 45, 60] {
        for rows in [18, 24, 42] {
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
        // Three machines have no room for frames of their own there.
        let few = if is_wide(columns) { 16 } else { 24 };
        for (all, rows) in [(&one, 12), (&one, 13), (&one, 24), (&three, few)] {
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
    let text = text(Link::Live(&bad()), (45, 19), &LIVE);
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
    let grid = draw(link, at(NOW) + 24 * 3_600_000, (80, 24), &LIVE);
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
                let text = lines(&mut draw(link, much_later, (columns, rows), &LIVE)).concat();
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
    let colors = [CPU, GPU, MEMORY, HEAT, POWER, GREEN].map(code);
    for size in [(120, 40), (120, 20), (80, 24), (45, 42), (45, 24), (45, 12)] {
        let screen = shown(Link::Reconnecting(&all), size, &LIVE);
        let cells = &screen.cells[size.0..size.0 * (size.1 - 1)];
        assert!(
            cells.iter().all(|cell| !colors.contains(&cell.ink)),
            "{size:?}"
        );
        assert!(cells.iter().any(|cell| cell.ink == code(EMBER)), "{size:?}");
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
    let one = text(Link::Live(&all), (80, 24), &only(&all.devices[1].id));
    assert!(
        one.contains("Example PC") && !one.contains("Example Laptop"),
        "{one}"
    );
    // What is in its watts, and what is wrong with it.
    for text in [
        "Graphics card",
        "Processor",
        "Page file",
        "Clock wrong by over a minute. The readings",
    ] {
        assert!(one.contains(text), "{one}");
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
    for (link, size, state, expected) in [
        (Link::Connecting, wide, LIVE, "q Quit ? Explain"),
        (Link::Live(&one), wide, LIVE, "q Quit ? Explain"),
        (Link::Live(&three), wide, LIVE, "q Quit m Machine ? Explain"),
        (
            Link::Gone(Problem::NoAnswer, Some(&three)),
            wide,
            LIVE,
            "q Quit ? Explain",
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
            "q Quit m Machine ? Explain",
        ),
        (
            Link::Live(&twelve),
            (45, 12),
            LIVE,
            "q Quit m Machine ? Explain ↑↓ More",
        ),
        (
            Link::Live(&twelve),
            (38, 12),
            LIVE,
            "q Quit m Machine ? Explain ↑↓ More",
        ),
        (
            Link::Live(&twelve),
            (45, 12),
            only("Rack 1"),
            "q Quit m Machine ? Explain",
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
        assert_eq!(last_scroll(link, (45, 70), &explained(0)), 0);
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
    assert_eq!(other.len(), 4, "{other:?}");
    let starts = [
        "The memory of the computer, and",
        "In °C.",
        "Watts and their",
        "The page has more",
    ];
    for (text, start) in other.iter().zip(starts) {
        assert!(text.starts_with(start), "{text}");
    }
}
