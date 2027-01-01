//! `status --line`: the fleet in one line or in two, for a script, tmux or the status line of another program.
//! Everything here is a list of texts, and the first one that has room is printed.

use super::ask::Problem;
use super::cells::{cut, width};
use super::machines::name_of;
use super::models;
use super::shown::{self, Alert, Fleet, Machine, Reading, Sign, State, Sums};
use super::words;
use std::cmp::Reverse;
use std::num::NonZeroU16;
use t3th3r_proto::api::Devices;

// For each color of the page one of the 256, chosen by eye, because the nearest one often has another hue. A line has no
// large areas in which somebody could see the difference, and neither ssh nor tmux says for sure that a terminal has
// more.
const PAGE: u8 = 233;
/// The ground in tmux. A line brings its own, because the bar of tmux is green at first.
const BAR: u8 = 236;
const WHITE: u8 = 255;
const QUIET: u8 = 248;
const GREEN: u8 = 77;
const EMBER: u8 = 208;
const MEMORY: u8 = 68;
/// Of a bar: the full part and the dots.
const GPU: [u8; 2] = [183, 97];
const CPU: [u8; 2] = [71, 65];

/// A name has this room at most.
const NAME: usize = 16;
/// The least room that somebody can ask for.
const LEAST: i64 = 12;

/// What follows `status`.
#[derive(Debug, Default, PartialEq)]
pub struct Options {
    /// Two lines instead of one.
    pub has_two: bool,
    /// The name of a machine.
    pub machine: Option<String>,
    pub width: Option<i64>,
    pub is_tmux: bool,
}

impl Options {
    /// `columns` is what a program says about its terminal in `COLUMNS`. Claude Code needs four of them for itself.
    /// `terminal` is the width of the terminal that gets the line, and it can have all of it.
    fn room(&self, columns: Option<&str>, terminal: Option<usize>) -> usize {
        let columns = columns.and_then(|text| text.parse::<NonZeroU16>().ok());
        let own = columns.map(|columns| i64::from(columns.get()) - 4);
        let own = own.or(terminal.and_then(|columns| columns.try_into().ok()));
        let room = self.width.or(own).unwrap_or(100).max(LEAST);
        room.try_into().unwrap_or(usize::MAX)
    }
}

/// A text in one style.
#[derive(Clone)]
struct Part {
    text: String,
    /// None is the color of the terminal, which is right on a light one too.
    color: Option<u8>,
    is_bold: bool,
    /// Dark letters on orange.
    is_alarm: bool,
    /// How many places its number can still need. They count when a form is chosen, so that none comes and goes while
    /// the numbers change.
    spare: usize,
}

type Line = Vec<Part>;

fn part(text: impl Into<String>, color: Option<u8>, is_bold: bool) -> Part {
    Part {
        text: text.into(),
        color,
        is_bold,
        is_alarm: false,
        spare: 0,
    }
}

fn colored(text: impl Into<String>, color: u8) -> Part {
    part(text, Some(color), false)
}

fn quiet(text: impl Into<String>) -> Part {
    colored(text, QUIET)
}

fn bold(text: impl Into<String>) -> Part {
    part(text, None, true)
}

fn alarm(text: &str) -> Line {
    vec![Part {
        is_alarm: true,
        ..part(format!(" ▲ {text} "), Some(PAGE), true)
    }]
}

fn length(line: &Line) -> usize {
    line.iter().map(|part| width(&part.text) + part.spare).sum()
}

fn join(lines: impl IntoIterator<Item = Line>, between: &Part) -> Line {
    let mut all = Line::new();
    for line in lines.into_iter().filter(|line| !line.is_empty()) {
        if !all.is_empty() {
            all.push(between.clone());
        }
        all.extend(line);
    }
    all
}

fn gap() -> Part {
    part("  ", None, false)
}

fn edge() -> Part {
    quiet(" │ ")
}

/// The first one that fits. If none does, the last one counts, which is always the shortest.
fn first(lines: impl IntoIterator<Item = Line>, room: usize) -> Line {
    let mut last = Line::new();
    for line in lines.into_iter().filter(|line| !line.is_empty()) {
        if length(&line) <= room {
            return line;
        }
        last = line;
    }
    last
}

/// All that the command prints. `columns` and `has_colors` come from the variables of the caller.
pub fn text(
    answer: Result<Devices, Problem>,
    options: &Options,
    columns: Option<&str>,
    terminal: Option<usize>,
    has_colors: bool,
) -> String {
    let lines = lines(answer, options, options.room(columns, terminal));
    let lines = lines.iter().map(|line| match options.is_tmux {
        true => for_tmux(line, has_colors),
        false => for_terminal(line, has_colors),
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// The codes of the terminal.
fn for_terminal(line: &Line, has_colors: bool) -> String {
    let mut text = String::new();
    for part in line {
        text += "\u{1b}[0";
        text += if part.is_bold { ";1" } else { "" };
        if let Some(color) = part.color.filter(|_| has_colors) {
            text += &format!(";38;5;{color}");
        }
        match part.is_alarm {
            true if has_colors => text += &format!(";48;5;{EMBER}"),
            true => text += ";7",
            false => {}
        }
        text += &format!("m{}", part.text);
    }
    text + "\u{1b}[0m"
}

/// tmux has its own form. It would also read one in a name, so each # of a text stands twice.
fn for_tmux(line: &Line, has_colors: bool) -> String {
    let mut text = String::new();
    for part in line {
        text += "#[default";
        text += if part.is_bold { ",bold" } else { "" };
        if has_colors {
            let ground = if part.is_alarm { EMBER } else { BAR };
            let color = part.color.unwrap_or(WHITE);
            text += &format!(",fg=colour{color},bg=colour{ground}");
        } else if part.is_alarm {
            text += ",reverse";
        }
        text += &format!("]{}", part.text.replace('#', "##"));
    }
    text + "#[default]"
}

/// Two lines are always two, so that nothing around them moves. Only an error is one.
fn lines(answer: Result<Devices, Problem>, options: &Options, room: usize) -> Vec<Line> {
    let all = match answer {
        Ok(all) => all,
        Err(problem) => return vec![of_problem(problem, room)],
    };
    let fleet = shown::fleet(&all);
    if fleet.machines.is_empty() {
        return vec![vec![quiet("No machine yet")]];
    }
    let one = options.machine.as_deref().map(|exact| {
        let name = words::name(exact);
        // Two machines can look the same, and then only the name that the hub has says which one is meant.
        let place = all.devices.iter().position(|one| one.name == exact);
        let place = place.or_else(|| fleet.machines.iter().position(|one| one.name == name));
        place.map(|place| &fleet.machines[place]).ok_or_else(|| {
            let unknown = |room| vec![quiet(format!("No machine \"{}\"", cut(&name, room)))];
            first([NAME, 9].map(unknown), room)
        })
    });
    let mut lines = Vec::new();
    if options.has_two {
        lines.push(first(heads(&fleet), room));
    }
    lines.push(match one {
        Some(Err(unknown)) => return vec![unknown],
        Some(Ok(one)) => of_one(one, &fleet, room, options.has_two),
        None if options.has_two => of_all(&fleet, room),
        None => of_fleet(&fleet, room),
    });
    lines
}

fn of_problem(problem: Problem, room: usize) -> Line {
    let long = problem.text();
    let short = match problem {
        Problem::NoHub => "No hub here",
        Problem::OtherVersion => "Install hub again",
        Problem::NotRunning => return vec![part(format!("▲ {long}"), Some(EMBER), true)],
        Problem::NoAnswer => long,
    };
    first([long, short].map(|text| vec![quiet(text)]), room)
}

/// The sums and what matters most, the longest text first.
fn heads(fleet: &Fleet) -> Vec<Line> {
    let signs = signs(fleet);
    let with = |sign: &Line, much| join([sign.clone(), sums(&fleet.sums, much)], &gap());
    let mut all: Vec<_> = [3, 2, 1].map(|much| with(&signs[0], much)).into();
    all.extend(signs.iter().cloned());
    for much in [2, 1] {
        all.extend(signs[1..].iter().map(|sign| with(sign, much)));
    }
    all.sort_by_key(|line| Reverse(length(line)));
    let short = &signs[signs.len() - 1];
    let counted = [(&signs[0], 3), (short, 2), (short, 1)].into_iter();
    let counted = counted.filter_map(|(sign, much)| Some(with(&with_models(fleet, sign)?, much)));
    counted.chain(all).collect()
}

/// `sign` with the number of the loaded models. None if an alert is more important, or if no machine has a model server.
/// It always takes the room of "100+ models", also if nobody knows the number, so that nothing behind it comes or goes
/// when a server loads or forgets a model.
fn with_models(fleet: &Fleet, sign: &Line) -> Option<Line> {
    const ROOM: usize = 11;
    let loaded = fleet.loaded.as_ref().filter(|_| fleet.alerts.is_empty())?;
    let mut sign = sign.clone();
    if loaded.is_empty() {
        sign.last_mut()?.spare = ROOM + 2;
        return Some(sign);
    }
    let text = models::count(loaded);
    let mut number = match &**loaded {
        "no" => vec![quiet(&*text)],
        _ => vec![bold(loaded.clone()), quiet(&text[loaded.len()..])],
    };
    number[0].spare = ROOM.saturating_sub(text.len());
    Some(join([sign, number], &gap()))
}

/// An alert, or who is away, or how many are online. The same from long to short.
fn signs(fleet: &Fleet) -> Vec<Line> {
    if let Some(alert) = fleet.alerts.first() {
        let more = match fleet.alerts.len() - 1 {
            0 => String::new(),
            more => format!(", {more} more"),
        };
        let brief = brief(alert, NAME);
        return vec![
            alarm(&(alert.text() + &more)),
            alarm(&format!("{brief}{more}")),
            alarm(&brief),
            briefest(alert),
        ];
    }
    let number = fleet.machines.len();
    let away: Vec<_> = fleet
        .machines
        .iter()
        .filter(|one| !one.is_online())
        .collect();
    let Some(one) = away.first() else {
        let online = |word| vec![colored("● ", GREEN), bold(number.to_string()), quiet(word)];
        return vec![
            online(format!(" of {number} online")),
            online(format!(" of {number}")),
        ];
    };
    let State { sign, word, .. } = &one.state;
    let away_with = |sign, text| vec![quiet(format!("{} ", shape(sign))), bold(text)];
    if away.len() == 1 {
        let name = cut(&one.name, NAME);
        return vec![
            away_with(*sign, format!("{name} {}", one.state.text())),
            away_with(*sign, format!("{name} {word}")),
            away_with(*sign, format!("{} {}", cut(&one.name, 8), short_word(word))),
        ];
    }
    let is_same_sign = away.iter().all(|other| other.state.sign == *sign);
    let sign = if is_same_sign { *sign } else { Sign::Offline };
    let is_same_word = away.iter().all(|other| other.state.word == *word);
    let word = if is_same_word {
        short_word(word)
    } else {
        "not online".into()
    };
    vec![away_with(sign, format!("{} {word}", away.len()))]
}

/// An alert in a few words.
fn brief(alert: &Alert, room: usize) -> String {
    words::short_alert(&alert.kind, &cut(&alert.name, room), alert.value.as_deref())
}

/// The same with the shortest name, so that it fits into 24 columns.
fn briefest(alert: &Alert) -> Line {
    // "models down" is longer than the words of the others.
    let room = if alert.kind == "server_down" { 8 } else { 9 };
    alarm(&brief(alert, room))
}

/// The state of a machine. No word of the page is cut, because the longest one is "update needed".
fn short_word(word: &str) -> String {
    cut(word, 13)
}

pub fn shape(sign: Sign) -> &'static str {
    match sign {
        Sign::Online => "●",
        Sign::Stale => "◐",
        Sign::Paused => "║",
        Sign::Offline => "○",
        Sign::Look => "▲",
        Sign::Unknown => "—",
    }
}

/// Watts, the cost of an hour and the one of today, or only the first ones. "est." stands once, at the end.
fn sums(sums: &Sums, much: usize) -> Line {
    let watts = sums.watts.as_ref().map(|watts| (watts, "W"));
    let an_hour = sums.an_hour.as_ref().map(|(cost, unit)| (cost, *unit));
    let today = sums.today.as_ref().map(|cost| (cost, "today"));
    let all = [watts, an_hour, today].into_iter().flatten();
    let all: Vec<_> = all.take(much).collect();
    let est = match (all.len(), sums.is_estimated) {
        (0, _) => return Line::new(),
        (1, false) if watts.is_some() => "",
        (1, _) => " est.",
        (_, true) => ", all est.",
        (_, false) => ", cost est.",
    };
    let all = all
        .into_iter()
        .map(|(text, unit)| number(text, unit, false));
    let mut line = join(all, &gap());
    if !est.is_empty() {
        line.push(quiet(est));
    }
    line
}

fn number(text: &str, unit: &str, is_high: bool) -> Line {
    let (color, of_unit) = if is_high {
        (Some(EMBER), EMBER)
    } else {
        (None, QUIET)
    };
    let mut line = vec![part(text, color, true)];
    if !unit.is_empty() {
        // "99.9" and "0.34" are the longest that watts, a cost and a size usually have. Heat has two places.
        let longest = if unit.starts_with("°C") { 2 } else { 4_usize };
        line[0].spare = longest.saturating_sub(width(text));
        line.push(colored(format!(" {unit}"), of_unit));
    }
    line
}

/// "GPU ■■■■■■■··· 72%". The percent has the same width up to 99%, so that nothing moves. 100% needs one place more,
/// because a free place for it would cost a value at all other times. A bar has at least six places: with four of
/// them, 9 and 41% would look the same.
fn percent(label: &str, colors: [u8; 2], reading: Option<Reading>, cells: usize) -> Line {
    let Some(Reading { value, is_high }) = reading else {
        return vec![quiet(format!("{label} ")), bold("—")];
    };
    // All of it only at 100%, and none only at 0.
    let full = (value / 100.0 * cells as f64) as usize;
    let full = full.max((value > 0.0).into()).min(cells);
    let mut line = vec![colored(format!("{label} "), colors[0])];
    if cells > 0 {
        line.push(colored("■".repeat(full), colors[0]));
        line.push(colored("·".repeat(cells - full) + " ", colors[1]));
    }
    line.extend(number(
        &format!("{:>3}", words::percent(value)),
        "",
        is_high,
    ));
    line
}

/// The first `much` of these: GPU, CPU, RAM, watts, heat, cost of an hour. `cells` is the length of a bar, or 0 for
/// none.
fn machine(one: &Machine, much: usize, cells: usize, is_alone: bool) -> Line {
    let between = if is_alone {
        gap()
    } else {
        part(" ", None, false)
    };
    if !one.is_online() {
        return join(
            [name(one, NAME, is_alone), vec![quiet(one.state.text())]],
            &between,
        );
    }
    let own = &one.readings;
    let mut values = Vec::new();
    if own.gpu.is_some() {
        values.push(percent("GPU", GPU, own.gpu, cells));
    }
    values.push(percent("CPU", CPU, own.cpu, cells));
    if let Some(ram) = &own.ram {
        let mut value = vec![colored("RAM ", if ram.is_high { EMBER } else { MEMORY })];
        value.extend(match much > 4 {
            true => number(&ram.used, &ram.of, ram.is_high),
            false => number(&format!("{:>3}", ram.percent), "", ram.is_high),
        });
        values.push(value);
    }
    if let Some(watts) = &own.watts {
        let unit = if own.is_estimated { "W est." } else { "W" };
        values.push(number(watts, unit, false));
    }
    if let Some(heat) = &own.heat {
        let word = heat.word.as_deref().unwrap_or_default();
        values.push(match &heat.degrees {
            Some(degrees) => number(degrees, format!("°C {word}").trim_end(), heat.is_high),
            None => number(word, "", heat.is_high),
        });
    }
    if let Some((cost, unit)) = &own.an_hour {
        values.push(number(cost, &format!("{unit} est."), false));
    }
    let values = values.into_iter().take(much);
    join(
        [name(one, NAME, is_alone)].into_iter().chain(values),
        &between,
    )
}

/// Orange if the machine has an alert. The sign is only for a machine that is alone in its line.
fn name(one: &Machine, room: usize, has_sign: bool) -> Line {
    let ink = one.has_alert.then_some(EMBER);
    let mut line = vec![part(cut(&one.name, room), ink, true)];
    if has_sign {
        let (sign, color) = match one.state.sign {
            _ if one.has_alert => ("▲", EMBER),
            Sign::Online => ("●", GREEN),
            sign => (shape(sign), QUIET),
        };
        line.insert(0, colored(format!("{sign} "), color));
    }
    line
}

/// Whether the values of a line show what this alert is about. They are orange then.
fn has_reason(line: &Line, alert: &Alert) -> bool {
    let word = match &*alert.kind {
        "heat" => "hot",
        "memory_pressure" => "RAM",
        _ => return false,
    };
    // The first two parts are the sign and the name.
    let mut values = line[2..].iter();
    values.any(|part| part.color == Some(EMBER) && part.text.contains(word))
}

/// Only this machine. If others have an alert, that stands before it. `has_head` says that there is a line above.
fn of_one(one: &Machine, fleet: &Fleet, room: usize, has_head: bool) -> Line {
    let (own, others): (Vec<_>, Vec<_>) = fleet
        .alerts
        .iter()
        .partition(|alert| alert.device == one.id);
    let before = match others.len() {
        0 => Line::new(),
        1 => alarm("1 alert"),
        number => alarm(&format!("{number} alerts")),
    };
    let mut lines = Vec::new();
    if one.is_online() {
        const FORMS: [(usize, usize); 10] = [
            (6, 10),
            (5, 10),
            (5, 6),
            (4, 8),
            (4, 6),
            (4, 0),
            (3, 0),
            (2, 0),
            (1, 0),
            (0, 0),
        ];
        lines.extend(FORMS.map(|(much, cells)| machine(one, much, cells, true)));
        // The line above has only the first alert of all.
        let is_said = has_head
            && fleet
                .alerts
                .first()
                .is_some_and(|first| first.device == one.id);
        if let Some(alert) = own.first().filter(|_| !is_said) {
            for line in lines.iter_mut().filter(|line| !has_reason(line, alert)) {
                line.splice(..2, alarm(&brief(alert, NAME)));
            }
            lines.push(briefest(alert));
        }
    } else {
        let state = &one.state;
        let since = state.silent.as_deref().unwrap_or_default();
        let with = |room, text| {
            join(
                [name(one, room, true), vec![quiet(text)]],
                &part(" ", None, false),
            )
        };
        lines.extend([
            with(NAME, state.text() + since),
            with(NAME, state.text()),
            with(NAME, state.word.clone()),
            with(8, short_word(&state.word)),
        ]);
    }
    let last = if own.is_empty() {
        Some(before.clone())
    } else {
        lines.last().cloned()
    };
    let lines = lines
        .into_iter()
        .map(|line| join([before.clone(), line], &gap()));
    first(lines.chain(last), room)
}

/// Each machine says the same.
fn list(fleet: &Fleet, much: usize, cells: usize) -> Line {
    let machines = fleet.machines.iter();
    join(
        machines.map(|one| machine(one, much, cells, false)),
        &edge(),
    )
}

/// All machines, for the second line.
fn of_all(fleet: &Fleet, room: usize) -> Line {
    let forms = [
        (3, 8),
        (3, 6),
        (2, 8),
        (2, 6),
        (3, 0),
        (2, 0),
        (1, 6),
        (1, 0),
    ];
    let lists = forms.map(|(much, cells)| list(fleet, much, cells));
    first(lists.into_iter().chain([gpus(fleet, room)]), room)
}

/// The shortest form of all: "GPU" only once, and as many machines as fit. Their names get shorter before one leaves.
fn gpus(fleet: &Fleet, room: usize) -> Line {
    let all = &fleet.machines;
    let with = |(count, room): (usize, usize)| {
        let machines = all[..count].iter().map(|one| {
            let text = match one.readings.gpu {
                _ if !one.is_online() => one.state.text(),
                Some(gpu) => words::percent(gpu.value),
                None => "—".into(),
            };
            let ink = one.has_alert.then_some(EMBER);
            let name = name_of(one, all, room);
            vec![part(name + " ", ink, false), bold(text)]
        });
        let rest = match all.len() - count {
            0 => Line::new(),
            rest => vec![quiet(format!("{rest} more"))],
        };
        let label = vec![colored("GPU", GPU[0])];
        join([label].into_iter().chain(machines).chain([rest]), &gap())
    };
    let number = match all.len() {
        1 => "1 machine".into(),
        number => format!("{number} machines"),
    };
    let forms = (1..=all.len())
        .rev()
        .flat_map(|count| [(count, NAME), (count, 9)]);
    first(forms.map(with).chain([vec![quiet(number)]]), room)
}

/// All of it in one line: what matters most, the machines, the sums. Without room for the machines there is more
/// of the sums.
fn of_fleet(fleet: &Fleet, room: usize) -> Line {
    let (all, online) = (
        fleet.machines.len(),
        fleet.machines.iter().filter(|one| one.is_online()).count(),
    );
    let signs = if fleet.alerts.is_empty() && online < all {
        // The machines behind it say who is away.
        let number = |word| {
            vec![
                quiet("○ "),
                bold(online.to_string()),
                quiet(format!(" of {all}{word}")),
            ]
        };
        [" online", ""].map(number).into()
    } else {
        signs(fleet)
    };
    let forms = [
        (3, 8, 2),
        (3, 6, 2),
        (2, 8, 2),
        (2, 6, 2),
        (2, 0, 2),
        (2, 0, 1),
        (1, 6, 1),
        (1, 0, 2),
        (1, 0, 1),
    ];
    // The number of the models leaves before a machine, and after the bars, the CPU and the cost.
    let sign = with_models(fleet, &signs[signs.len().min(2) - 1]);
    let counted = sign.into_iter().flat_map(|sign| {
        forms.map(|(much, cells, sum)| {
            let end = [list(fleet, much, cells), sums(&fleet.sums, sum)];
            join([sign.clone()].into_iter().chain(end), &edge())
        })
    });
    let lines = forms.into_iter().flat_map(|(much, cells, sum)| {
        let end = [list(fleet, much, cells), sums(&fleet.sums, sum)];
        let with = move |sign: &Line| join([sign.clone()].into_iter().chain(end.clone()), &edge());
        signs.iter().take(2).map(with).collect::<Vec<_>>()
    });
    first(counted.chain(lines).chain(heads(fleet)), room)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value as Json, json};

    const DEVICES: &str = include_str!("../../../hub/tests/fixtures/devices.json");
    const HARD: &str = include_str!("../../../hub/tests/fixtures/devices-hard.json");
    /// Made from the drawings of this line, before the first line of its code.
    const DRAWN: &str = include_str!("../../tests/fixtures/status-line.txt");

    /// The values are GPU, CPU, RAM in use, all RAM, watts and heat.
    fn device(name: &str, platform: &str, values: [f64; 6]) -> Json {
        let [gpu, cpu, used, total, watts, heat] = values;
        let metric = |value: Json, unit: &str| {
            let source = "macos_smc";
            json!({"status": "measured", "value": value, "unit": unit, "source": source, "age_ms": 600})
        };
        let bytes = |gb: f64| metric(json!((gb * 1_073_741_824.0).ceil() as u64), "bytes");
        let mut metrics = json!({
            "cpu_usage": metric(json!(cpu), "percent"), "memory_used": bytes(used), "memory_total": bytes(total),
        });
        let mut of_gpu = json!({});
        let is_mac = platform == "macos";
        let usage = if is_mac {
            "active_residency"
        } else {
            "busiest_engine_usage"
        };
        of_gpu[usage] = metric(json!(gpu), "percent");
        let heat = metric(json!(heat), "celsius");
        if is_mac {
            metrics["die_temperature"] = heat;
            for level in ["thermal_state", "memory_pressure"] {
                metrics[level] = metric(json!(0), "level");
            }
        } else {
            of_gpu["temperature"] = heat;
        }
        let status = if is_mac { "measured" } else { "estimated" };
        json!({
            "id": name, "name": name, "state": "online", "last_seen_ms": 1_800_000_000_000_u64, "problems": [],
            "agent_version": null, "platform": platform,
            "facts": {"os_version": null, "model": null, "cpu_name": null, "form_factor": null},
            "metrics": metrics, "gpus": [{"key": "one", "name": null, "metrics": of_gpu}], "main_gpu": "one",
            "power": {
                "value": watts, "unit": "watts", "status": status, "age_ms": 600, "sources": [], "scope": "machine",
            },
            "energy_today": null, "programs": null,
        })
    }

    fn studio() -> Json {
        device("Studio", "macos", [72.0, 41.0, 31.2, 48.0, 58.0, 68.0])
    }

    fn desk() -> Json {
        device("Desk", "windows", [96.0, 34.0, 19.4, 32.0, 286.0, 64.0])
    }

    fn laptop() -> Json {
        device("Laptop", "macos", [9.0, 17.0, 9.6, 16.0, 13.6, 46.0])
    }

    /// Too little memory is free.
    fn tight(mut device: Json) -> Json {
        let total = device["metrics"]["memory_total"]["value"].as_f64().unwrap();
        device["metrics"]["memory_used"]["value"] = json!((total * 0.9313) as u64);
        device["metrics"]["memory_used"]["high"] = json!(true);
        device
    }

    fn hot() -> Json {
        let mut device = device("Studio", "macos", [99.0, 88.0, 31.2, 48.0, 96.0, 97.0]);
        device["metrics"]["die_temperature"]["high"] = json!(true);
        device["metrics"]["thermal_state"] = device["metrics"]["memory_pressure"].clone();
        device["metrics"]["thermal_state"]["value"] = json!(2);
        device["metrics"]["thermal_state"]["high"] = json!(true);
        device
    }

    /// Without readings, and nobody has ever heard it.
    fn away(mut device: Json, state: &str) -> Json {
        device["state"] = json!(state);
        device["metrics"] = json!({});
        device["gpus"] = json!([]);
        device["power"] = json!(null);
        device["last_seen_ms"] = json!(null);
        device
    }

    fn named(mut device: Json, name: &str) -> Json {
        device["name"] = json!(name);
        device["id"] = json!(name);
        device
    }

    /// The hub says this about these machines, with a price of 25 cents. An alert is a kind and the place of a machine.
    fn fleet(devices: &[Json], alerts: &[(&str, usize)]) -> Devices {
        let power: Vec<_> = devices
            .iter()
            .filter(|one| one["state"] == "online")
            .collect();
        let power: Vec<_> = power.iter().map(|one| &one["power"]).collect();
        let watts: f64 = power
            .iter()
            .filter_map(|power| power["value"].as_f64())
            .sum();
        let is_estimated = power.iter().any(|power| power["status"] == "estimated");
        let total = |value: f64, unit: &str| {
            let status = if is_estimated {
                "estimated"
            } else {
                "measured"
            };
            json!({"value": value, "unit": unit, "status": status, "sources": [], "machines": 1})
        };
        let alert = |(kind, place): &(&str, usize)| json!({"kind": kind, "device": devices[*place]["id"], "since_ms": null});
        let count = |state: &str| devices.iter().filter(|one| one["state"] == state).count();
        let all = json!({
            "now_ms": 1_800_000_000_600_u64, "hub_version": "0.1.0", "price": {"cents_per_kwh": 25.0, "from": "2026-01-01"},
            "machines": {"online": count("online"), "stale": count("stale"), "offline": count("offline"),
                "paused": count("paused")},
            "totals": {
                "power": if watts > 0.0 { total(watts, "watts") } else { json!(null) },
                "energy_today": total(3_110.0, "watt_hours"), "cpu_cores": null, "apple_gpu_cores": null,
                "other_gpus": null, "vram": null, "memory": null,
            },
            "alerts": alerts.iter().map(alert).collect::<Vec<_>>(), "devices": devices,
        });
        serde_json::from_value(all).unwrap()
    }

    fn options(has_two: bool, machine: Option<&str>) -> Options {
        Options {
            has_two,
            machine: machine.map(String::from),
            ..Options::default()
        }
    }

    fn plain(line: &Line) -> String {
        line.iter().map(|part| &*part.text).collect()
    }

    /// The lines without the colors.
    fn said(all: &Devices, has_two: bool, machine: Option<&str>, room: usize) -> Vec<String> {
        let lines = lines(Ok(all.clone()), &options(has_two, machine), room);
        lines.iter().map(plain).collect()
    }

    /// Each machine has a server, and `machines` of them say that together they have so many models.
    fn serving(mut all: Devices, models: &Json, machines: usize) -> Devices {
        let sum = json!({"work": "unknown", "streams": null, "models": models, "on_disk": null,
            "silent": 0, "silent_kinds": []});
        let one =
            json!({"kind": "ollama", "port": 11_434, "state": "up", "streams": null, "models": []});
        let servers = json!({"status": "measured", "sum": sum, "list": [one]});
        for device in &mut all.devices {
            device.servers = serde_json::from_value(servers.clone()).unwrap();
        }
        let total = json!({"machines": machines, "sum": sum});
        all.totals.servers = serde_json::from_value(total).unwrap();
        all
    }

    #[test]
    fn a_model_that_comes_or_goes_moves_nothing() {
        let three = || fleet(&[studio(), desk(), laptop()], &[]);
        for room in 12..=200 {
            // Without the number all of them are the same line.
            let rests = [
                (json!(null), 3, ""),
                (json!({"value": 0}), 3, "no models"),
                // The third machine does not say it.
                (json!({"value": 0}), 2, ""),
                (json!({"value": 1}), 3, "1 model"),
                (json!({"value": 9}), 3, "9 models"),
                (json!({"value": 10}), 3, "10 models"),
                (json!({"value": 3}), 2, "3+ models"),
                (json!({"value": 32, "at_least": true}), 3, "32+ models"),
                (json!({"value": 100}), 2, "100+ models"),
            ]
            .map(|(models, machines, number)| {
                let all = serving(three(), &models, machines);
                let line = said(&all, false, None, room).remove(0);
                let has_number = !number.is_empty() && line.contains(number);
                let end = if has_number {
                    format!("  {number}")
                } else {
                    String::new()
                };
                line.replacen(&end, "", 1)
            });
            assert!(
                rests.iter().all(|rest| *rest == rests[0]),
                "{room}: {rests:#?}"
            );
        }
    }

    #[test]
    fn the_number_of_the_models_says_what_it_leaves_out() {
        let three = json!({"value": 3});
        let line = |all: &Devices| said(all, false, None, 60).remove(0);
        let off = |state: &str| fleet(&[studio(), desk(), away(laptop(), state)], &[]);
        for state in ["offline", "paused"] {
            assert!(line(&serving(off(state), &three, 2)).contains("  3 models"));
        }
        // The sum has nothing of this machine, and the screen still has its models.
        assert!(line(&serving(off("stale"), &three, 2)).contains("  3+ models"));
        assert!(!line(&serving(off("stale"), &json!({"value": 0}), 2)).contains("model"));
        // An alert needs the room.
        let alert = fleet(&[tight(studio()), desk()], &[("memory_pressure", 0)]);
        assert_eq!(line(&serving(alert.clone(), &three, 2)), line(&alert));
        // A port without a name is no server.
        let mut port = serving(off("offline"), &json!(null), 2);
        for servers in port.devices.iter_mut().flat_map(|one| &mut one.servers) {
            servers.list[0].kind = "unknown".into();
        }
        assert_eq!(line(&port), line(&off("offline")));
        let one = serving(fleet(&[studio(), desk()], &[]), &three, 2);
        assert!(!said(&one, false, Some("Desk"), 60)[0].contains("model"));
        let two = said(&one, true, None, 60);
        assert!(two[0].contains("  3 models") && !two[1].contains("model"));
        // " online" leaves before a sum.
        let two = said(&one, true, None, 49).remove(0);
        assert_eq!(two, "● 2 of 2  3 models  344 W  8.6 ¢/h, all est.");
    }

    /// More than "100+ models" need would push out something else. Only a number is bright.
    #[test]
    fn the_number_of_the_models_keeps_no_room_for_nothing() {
        for (count, machines, bright) in [(100, 2, "100+"), (0, 3, "no")] {
            let all = fleet(&[studio(), desk(), laptop()], &[]);
            let all = serving(all, &json!({"value": count}), machines);
            let first = |text: &str| {
                let mut rooms = 12..100;
                rooms.find(|room| said(&all, false, None, *room)[0].contains(text))
            };
            let without = first("3 of 3  358 W").unwrap();
            let room = without + width("  100+ models");
            assert_eq!(first(" model"), Some(room));
            let line = lines(Ok(all.clone()), &Options::default(), room).remove(0);
            let is_bright = line.iter().any(|part| part.is_bold && part.text == bright);
            assert_eq!(is_bright, count > 0);
        }
    }

    #[test]
    fn three_machines_say_what_was_drawn() {
        let calm = fleet(&[studio(), desk(), laptop()], &[]);
        let alert = fleet(
            &[tight(studio()), desk(), laptop()],
            &[("memory_pressure", 0)],
        );
        let hot = fleet(&[hot(), desk(), laptop()], &[("heat", 0)]);
        let off = fleet(&[studio(), desk(), away(laptop(), "offline")], &[]);
        let few = [(studio(), 20.1), (desk(), 48.0), (laptop(), 7.6)].map(|(mut device, watts)| {
            device["power"]["value"] = json!(watts);
            device
        });
        let few = fleet(&few, &[]);
        let loaded = |models, machines| serving(calm.clone(), &json!({"value": models}), machines);
        let (one, some, none) = (loaded(1, 3), loaded(3, 2), loaded(0, 3));
        let mut text = DRAWN.lines().next().unwrap().to_string() + "\n";
        for (title, all, has_two, machine) in [
            ("All is well", &calm, false, None),
            ("All is well, with less than 100 W", &few, false, None),
            ("An alert", &alert, false, None),
            ("A machine is hot", &hot, false, None),
            ("One machine is offline", &off, false, None),
            ("Only Studio", &calm, false, Some("Studio")),
            (
                "Only Desk, and Studio has an alert",
                &alert,
                false,
                Some("Desk"),
            ),
            ("All is well, two lines", &calm, true, None),
            (
                "Two lines, the second only for Desk",
                &calm,
                true,
                Some("Desk"),
            ),
            ("An alert, two lines", &alert, true, None),
            (
                "An alert, two lines, the second only for Studio",
                &alert,
                true,
                Some("Studio"),
            ),
            ("One machine is offline, two lines", &off, true, None),
            ("One model on one machine", &one, false, None),
            ("Not each machine says it", &some, false, None),
            ("No model is loaded", &none, false, None),
        ] {
            text += &format!("\n# {title}\n");
            let rooms = if has_two {
                &[98, 41][..]
            } else if title.contains("less") {
                // What a phone has beside the names of the windows of tmux.
                &[21][..]
            } else {
                &[135, 98, 75, 41, 35, 25, 20]
            };
            for room in rooms {
                let mut before = room.to_string();
                for line in said(all, has_two, machine, *room) {
                    text += &format!("{before:>4} |{line}|\n");
                    before.clear();
                }
            }
        }
        // Git can give the file other line ends on Windows.
        assert!(text == DRAWN.replace("\r\n", "\n"), "Now it is:\n{text}");
    }

    /// What a terminal or tmux makes of the text. Half a code is a failure.
    fn read(text: &str, is_tmux: bool) -> String {
        let (mut shown, mut rest) = (String::new(), text);
        let (sign, end) = if is_tmux { ('#', ']') } else { ('\u{1b}', 'm') };
        while let Some((before, code)) = rest.split_once(sign) {
            shown += before;
            rest = match code.strip_prefix('#') {
                Some(after) if is_tmux => {
                    shown.push('#');
                    after
                }
                _ => {
                    let (code, after) = code.strip_prefix('[').unwrap().split_once(end).unwrap();
                    let is_known =
                        |letter: char| letter.is_ascii_alphanumeric() || ",=;".contains(letter);
                    assert!(code.chars().all(is_known), "{code}");
                    after
                }
            };
        }
        shown + rest
    }

    /// Fleets that make trouble, and the word that has to stay in each line about all of them.
    fn hard_fleets() -> Vec<(Devices, &'static str)> {
        let (desk, laptop, studio) = (desk(), laptop(), studio());
        let garage = || named(away(desk.clone(), "offline"), "Garage");
        let paused = || named(away(laptop.clone(), "paused"), "Attic");
        let six = |number: &str| {
            let again = |one: Json| {
                let name = one["name"].as_str().unwrap().to_string() + number;
                named(one, &name)
            };
            [
                tight(studio.clone()),
                desk.clone(),
                laptop.clone(),
                garage(),
                paused(),
                hot(),
            ]
            .map(again)
        };
        let mut bare = named(desk.clone(), "DESKTOP-EXAMPLE");
        bare["gpus"] = json!([]);
        bare["power"] = json!(null);
        let mut update = named(away(studio.clone(), "offline"), "Example Workstation");
        update["problems"] = json!(["unsupported_version"]);
        let large = device(
            "Large",
            "windows",
            [100.0, 100.0, 1_001.5, 1_024.0, 1_250.0, 101.0],
        );
        let long = "Example Workstation in the Hall (2)";
        let wide = "書斎のノートパソコン";
        let foreign = "\u{202e}#[fg=red]#(date)#{client_width}\u{1b}[31m";
        vec![
            (fleet(std::slice::from_ref(&studio), &[]), "● 1 of 1"),
            (
                fleet(&[studio.clone(), desk.clone(), laptop.clone()], &[]),
                "● 3 of 3",
            ),
            (
                fleet(
                    &[tight(studio.clone()), desk.clone()],
                    &[("memory_pressure", 0)],
                ),
                "Studio",
            ),
            (
                fleet(
                    &[hot(), desk.clone()],
                    &[("memory_pressure", 0), ("heat", 0)],
                ),
                "Studio",
            ),
            (
                fleet(&[studio.clone(), garage()], &[("offline", 1)]),
                "Garage",
            ),
            (fleet(&[studio.clone(), garage()], &[]), "Garage offline"),
            (
                fleet(&six(""), &[("memory_pressure", 0), ("offline", 3)]),
                "Garage",
            ),
            (fleet(&[six(""), six(" (2)")].concat(), &[]), "○ "),
            (
                fleet(&[bare, away(laptop.clone(), "stale"), update.clone()], &[]),
                "○ ",
            ),
            (fleet(&[update.clone()], &[]), "Example"),
            (fleet(&[large], &[]), "● 1 of 1"),
            (
                fleet(
                    &[named(desk.clone(), long), named(studio.clone(), wide)],
                    &[],
                ),
                "● 2 of 2",
            ),
            (fleet(&[named(hot(), long)], &[("heat", 0)]), "Exam"),
            (
                fleet(&[named(studio.clone(), long)], &[("server_down", 0)]),
                "Exa",
            ),
            (
                fleet(
                    &[named(tight(studio.clone()), wide)],
                    &[("memory_pressure", 0)],
                ),
                "書斎",
            ),
            (fleet(&[named(garage(), wide), desk.clone()], &[]), "書斎"),
            (
                fleet(
                    &[named(garage(), &"漢".repeat(64))],
                    &[("a long new kind", 0)],
                ),
                "漢",
            ),
            (
                fleet(&[away(laptop.clone(), "a long new state")], &[]),
                "Laptop",
            ),
            (fleet(&[named(garage(), foreign)], &[]), "#[fg="),
            (fleet(&[named(hot(), foreign)], &[("heat", 0)]), "#[fg="),
            (serde_json::from_str(DEVICES).unwrap(), "Exam"),
            (serde_json::from_str(HARD).unwrap(), "Rack"),
        ]
    }

    #[test]
    fn each_line_fits_and_never_loses_an_alert_or_who_is_away() {
        let rooms: Vec<usize> = (10..=200).collect();
        let (mut wrong, mut count) = (Vec::new(), 0);
        for (all, word) in hard_fleets() {
            let names: Vec<_> = all
                .devices
                .iter()
                .map(|one| words::name(&one.name))
                .collect();
            let has_alert = !all.alerts.is_empty();
            let is_well = !has_alert && all.devices.iter().all(|one| one.state == "online");
            let only = names.iter().take(4).map(|name| Some(&**name));
            for (room, machine, has_two) in rooms
                .iter()
                .flat_map(|room| {
                    [None]
                        .into_iter()
                        .chain(only.clone())
                        .map(move |one| (*room, one))
                })
                .flat_map(|(room, machine)| [false, true].map(|has_two| (room, machine, has_two)))
            {
                count += 1;
                let own = lines(Ok(all.clone()), &options(has_two, machine), room);
                let mut is_good = own.len() == 1 + usize::from(has_two);
                for line in &own {
                    let text = plain(line);
                    is_good &= !text.trim().is_empty() && width(&text) <= room.max(24);
                    is_good &= !text.contains(['\n', '\u{1b}', '\u{202e}']);
                    for has_colors in [false, true] {
                        is_good &= read(&for_terminal(line, has_colors), false) == text;
                        is_good &= read(&for_tmux(line, has_colors), true) == text;
                    }
                }
                let text = plain(&own[0]);
                is_good &= match (machine, has_two) {
                    // A script looks for this sign.
                    (None, _) | (_, true) => {
                        text.contains(word)
                            && text.contains('●') == is_well
                            && text.contains('▲') >= has_alert
                    }
                    (Some(name), false) => {
                        let begin: String = name.chars().take(2).collect();
                        text.contains(&begin) || has_alert && text.contains("▲")
                    }
                };
                if !is_good {
                    wrong.push(format!(
                        "{room} {machine:?} {has_two}: {:?}",
                        own.iter().map(plain).collect::<Vec<_>>()
                    ));
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{} of {count}:\n{}",
            wrong.len(),
            wrong[..wrong.len().min(20)].join("\n")
        );
    }

    /// The first of two lines for an answer after a change. It has all the room that it wants.
    fn head(answer: &str, change: impl FnOnce(&mut Json)) -> String {
        let mut all: Json = serde_json::from_str(answer).unwrap();
        change(&mut all);
        let mut lines = lines(
            Ok(serde_json::from_value(all).unwrap()),
            &options(true, None),
            200,
        );
        plain(&lines.remove(0))
    }

    /// Without the alerts. The machines have these states.
    fn with_states(states: &[&str]) -> String {
        head(DEVICES, |all| {
            all["alerts"] = json!([]);
            all["totals"]["servers"] = json!(null);
            let devices = all["devices"].as_array_mut().unwrap();
            devices.truncate(states.len());
            for (device, state) in devices.iter_mut().zip(states) {
                device["state"] = json!(state);
            }
        })
    }

    #[test]
    fn the_first_thing_is_an_alert_or_who_is_away_or_how_many_are_online() {
        let sums = "  204 W  4.1 ¢/h  $0.11 today, all est.";
        let frozen = head(DEVICES, |_| ());
        assert_eq!(frozen, format!(" ▲ Example Mac is hot, 1 more {sums}"));
        // The frozen answer with the hard cases has no watts and no price.
        assert_eq!(head(HARD, |_| ()), " ▲ Rack does not answer ");
        let calm = |all: &mut Json| all["alerts"] = json!([]);
        assert_eq!(head(HARD, calm), "○ 3 not online  1+ models");
        // An older hub knows nothing about them.
        let calm = |all: &mut Json| {
            calm(all);
            all["totals"]["servers"] = json!(null);
        };
        for (away, expected) in [
            (0, "● 1 of 1 online"),
            (1, "◐ Studio waiting"),
            (2, "▲ Laptop update needed"),
            (3, "◐ Rack stale 22 s"),
        ] {
            let text = head(HARD, |all| {
                calm(all);
                let devices = all["devices"].as_array_mut().unwrap();
                devices.swap(0, away);
                devices.truncate(1);
            });
            assert_eq!(text, expected);
        }
        for (states, expected) in [
            (&["online"; 4][..], "● 4 of 4 online"),
            (&["online", "online", "offline"], "○ Example Laptop offline"),
            (&["online", "paused"], "║ Example PC paused"),
            (&["online", "asleep"], "— Example PC asleep"),
            (&["offline", "online", "offline"], "○ 2 offline"),
            (&["paused", "paused", "paused"], "║ 3 paused"),
            (&["offline", "online", "paused"], "○ 2 not online"),
        ] {
            assert_eq!(with_states(states), format!("{expected}{sums}"));
        }
    }

    #[test]
    fn a_sum_that_nobody_knows_is_left_out_and_est_stands_once() {
        let with = |change: &dyn Fn(&mut Json)| {
            let line = head(DEVICES, |all| {
                all["alerts"] = json!([]);
                all["totals"]["servers"] = json!(null);
                all["devices"].as_array_mut().unwrap().truncate(1);
                change(all);
            });
            let rest = line.strip_prefix("● 1 of 1 online").unwrap();
            rest.to_string()
        };
        let none = |all: &mut Json, names: &[&str]| {
            for name in names {
                *all.pointer_mut(name).unwrap() = Json::Null;
            }
        };
        const POWER: &str = "/totals/power";
        const TODAY: &str = "/totals/energy_today";
        let measured = |all: &mut Json| all["totals"]["power"]["status"] = json!("measured");
        assert_eq!(with(&measured), "  204 W  4.1 ¢/h  $0.11 today, cost est.");
        assert_eq!(with(&|all| none(all, &["/price"])), "  204 W est.");
        let text = with(&|all| {
            measured(all);
            none(all, &["/price"]);
        });
        assert_eq!(text, "  204 W");
        assert_eq!(with(&|all| none(all, &[POWER])), "  $0.11 today est.");
        assert_eq!(
            with(&|all| none(all, &[TODAY])),
            "  204 W  4.1 ¢/h, all est."
        );
        assert_eq!(with(&|all| none(all, &[POWER, TODAY])), "");
        let much = with(&|all| all["totals"]["power"]["value"] = json!(5000));
        assert_eq!(much, "  5,000 W  $1.00 /h  $0.11 today, all est.");
    }

    #[test]
    fn a_value_that_a_machine_does_not_have_is_left_out() {
        let second =
            |device: Json, machine| said(&fleet(&[device], &[]), true, machine, 200).remove(1);
        let without = |mut device: Json, names: &[&str]| {
            for name in names {
                let (place, name) = name.rsplit_once('/').unwrap();
                device
                    .pointer_mut(place)
                    .unwrap()
                    .as_object_mut()
                    .unwrap()
                    .remove(name);
            }
            device
        };
        assert_eq!(
            second(desk(), None),
            "Desk GPU ■■■■■■■· 96% CPU ■■······ 34% RAM 60%"
        );
        let mut bare = without(
            desk(),
            &["/metrics/memory_used", "/gpus/0/metrics/temperature"],
        );
        bare["main_gpu"] = json!(null);
        bare["power"] = json!(null);
        assert_eq!(second(bare.clone(), None), "Desk CPU ■■······ 34%");
        assert_eq!(
            second(bare.clone(), Some("Desk")),
            "● Desk  CPU ■■■······· 34%"
        );
        // The place stays, because an agent that has just started has no value for a second.
        let nothing = without(bare, &["/metrics/cpu_usage"]);
        assert_eq!(second(nothing, None), "Desk CPU —");
        // A Mac without this sensor.
        let warm = without(hot(), &["/metrics/die_temperature"]);
        let text = second(warm, Some("Studio"));
        assert!(text.ends_with("  96.0 W  hot  2.4 ¢/h est."), "{text}");
        let calm = without(studio(), &["/metrics/die_temperature"]);
        let text = second(calm, Some("Studio"));
        assert!(text.ends_with("  58.0 W  1.4 ¢/h est."), "{text}");
    }

    #[test]
    fn a_percent_moves_nothing_and_a_bar_is_full_only_at_100() {
        for (value, expected) in [
            (0.0, "GPU ······  0%"),
            (0.4, "GPU ■····· <1%"),
            (9.0, "GPU ■·····  9%"),
            (41.0, "GPU ■■···· 41%"),
            (99.9, "GPU ■■■■■· 99%"),
            (100.0, "GPU ■■■■■■ 100%"),
            (103.0, "GPU ■■■■■■ 103%"),
        ] {
            let reading = Reading {
                value,
                is_high: false,
            };
            assert_eq!(plain(&percent("GPU", GPU, Some(reading), 6)), expected);
        }
    }

    /// The words and signs of a line, without its numbers and bars.
    fn words_of(lines: &[String]) -> Vec<String> {
        let words = lines.iter().flat_map(|line| line.split_whitespace());
        let words = words.map(|word| {
            word.trim_matches(|sign: char| "<.,%".contains(sign) || sign.is_ascii_digit())
        });
        words
            .filter(|word| !word.is_empty())
            .map(String::from)
            .collect()
    }

    /// They change each second, and what came and went with them would be hard to read.
    #[test]
    fn no_word_comes_or_goes_with_the_watts() {
        let with = |watts: f64| {
            let all = [studio(), desk(), laptop()].map(|mut one| {
                one["power"]["value"] = json!(watts);
                one
            });
            fleet(&all, &[])
        };
        let all = [8.5, 13.6, 45.0, 99.9, 286.0].map(with);
        let mut faults = Vec::new();
        for room in 24..=220 {
            for (has_two, machine) in [
                (false, None),
                (true, None),
                (false, Some("Studio")),
                (true, Some("Desk")),
            ] {
                let drawn = all.each_ref().map(|all| said(all, has_two, machine, room));
                let words = drawn.each_ref().map(|lines| words_of(lines));
                if let Some(at) = words.iter().position(|other| *other != words[0]) {
                    faults.push(format!(
                        "{room} {has_two} {machine:?}\n{:?}\n{:?}",
                        drawn[0], drawn[at]
                    ));
                }
            }
        }
        assert!(faults.is_empty(), "{}\n{}", faults.len(), faults.join("\n"));
    }

    #[test]
    fn one_machine_keeps_its_own_alert_and_counts_the_others() {
        let all = fleet(
            &[hot(), tight(desk()), away(laptop(), "offline")],
            &[("heat", 0), ("memory_pressure", 1)],
        );
        let one = |name, room| said(&all, false, Some(name), room).remove(0);
        let more = "GPU ■■■■■■■■■· 99%  CPU ■■■■■■■■·· 88%  RAM 31.2 of 48 GB  96.0 W  97 °C hot  2.4 ¢/h est.";
        assert_eq!(one("Studio", 200), format!(" ▲ 1 alert   ▲ Studio  {more}"));
        assert_eq!(one("Studio", 37), " ▲ 1 alert    ▲ Studio 97 °C hot ");
        assert_eq!(one("Studio", 32), " ▲ Studio 97 °C hot ");
        assert_eq!(one("Desk", 20), " ▲ Desk RAM 93% ");
        // The line above has only the first alert.
        let second = |name, room| said(&all, true, Some(name), room).remove(1);
        assert_eq!(second("Studio", 24), " ▲ 1 alert   ▲ Studio");
        assert_eq!(second("Desk", 20), " ▲ Desk RAM 93% ");
        assert_eq!(
            one("Laptop", 60),
            " ▲ 2 alerts   ○ Laptop offline, never seen"
        );
        assert_eq!(one("Laptop", 40), " ▲ 2 alerts   ○ Laptop offline");
        assert_eq!(one("Laptop", 20), " ▲ 2 alerts ");
    }

    #[test]
    fn a_machine_with_an_alert_says_what_is_wrong_in_each_room() {
        let (hot, calm) = (hot(), studio());
        let (tight, both) = (tight(calm.clone()), tight(hot.clone()));
        let photos = named(hot.clone(), "Photos");
        let with = |studio: &Json, alerts| {
            let devices = [studio.clone(), desk(), away(laptop(), "offline")];
            fleet(&devices, alerts)
        };
        let heat = &["97 °C hot"][..];
        let memory = &["RAM 93%", "RAM 44.7 of 48 GB"];
        let mut wrong = Vec::new();
        for (studio, alerts, has_two, reasons) in [
            (&hot, &[("heat", 0)][..], false, heat),
            (&tight, &[("memory_pressure", 0)], false, memory),
            // No value is about this one.
            (&tight, &[("fan", 0)], false, &["fan: Studio"]),
            (
                &tight,
                &[("server_down", 0)],
                false,
                &["Studio models down"],
            ),
            // Orange can also be something else, or nothing if an alert lasts longer than its reason.
            (&both, &[("heat", 0), ("memory_pressure", 0)], false, heat),
            (
                &calm,
                &[("memory_pressure", 0)],
                false,
                &["▲ Studio RAM 65%"],
            ),
            // This name has the word "hot" in it.
            (&photos, &[("heat", 0)], false, heat),
            // The alert of another machine comes first.
            (&hot, &[("offline", 2), ("heat", 0)], false, heat),
            (&hot, &[("offline", 2), ("heat", 0)], true, heat),
            (
                &tight,
                &[("offline", 2), ("memory_pressure", 0)],
                true,
                memory,
            ),
        ] {
            let all = with(studio, alerts);
            for room in 12..=200 {
                let line = said(&all, has_two, studio["name"].as_str(), room).pop();
                let line = line.unwrap();
                if !reasons.iter().any(|reason| line.contains(reason)) {
                    wrong.push(format!("{room} {alerts:?} {has_two}: {line}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
        // The name comes back as soon as its value has room.
        let hot = with(&hot, &[("heat", 0)]);
        let tight = with(&tight, &[("memory_pressure", 0)]);
        for (all, room, expected) in [
            (
                &hot,
                78,
                "▲ Studio  GPU ■■■■■· 99%  CPU ■■■■■· 88%  RAM 31.2 of 48 GB  96.0 W  97 °C hot",
            ),
            (
                &hot,
                60,
                " ▲ Studio 97 °C hot   GPU 99%  CPU 88%  RAM 65%  96.0 W",
            ),
            (&tight, 35, "▲ Studio  GPU 72%  CPU 41%  RAM 93%"),
            (&tight, 34, " ▲ Studio RAM 93%   GPU 72%"),
        ] {
            assert_eq!(said(all, false, Some("Studio"), room), [expected]);
        }
    }

    #[test]
    fn two_machines_that_look_the_same_are_still_two() {
        let twin = named(away(desk(), "offline"), "Desk\u{200b}");
        let all = [desk(), twin];
        let one = |all: &[Json], place, name| {
            let all = fleet(all, &[("offline", place)]);
            said(&all, false, Some(name), 41).remove(0)
        };
        let online = " ▲ 1 alert   ● Desk  GPU 96%  CPU 34%";
        assert_eq!(one(&all, 1, "Desk"), online);
        assert_eq!(one(&all, 1, "Desk\u{200b}"), "▲ Desk offline, never seen");
        let [desk, twin] = all;
        let all = [twin, desk];
        assert_eq!(one(&all, 0, "Desk"), online);
        // Nobody has this name exactly.
        assert_eq!(one(&all, 0, " Desk"), "▲ Desk offline, never seen");
    }

    #[test]
    fn a_name_is_found_as_it_is_shown() {
        let names = ["\u{202e}Desk (2)", "Desk", ""];
        let all = names.map(|name| named(away(desk(), "paused"), name));
        let one = |name| said(&fleet(&all, &[]), false, Some(name), 100).remove(0);
        assert_eq!(one("Desk"), "║ Desk paused");
        assert_eq!(one("Desk (2)"), "║ Desk (2) paused");
        assert_eq!(one(" Desk\u{200b} (2)"), "║ Desk (2) paused");
        assert_eq!(one("unnamed"), "║ unnamed paused");
        assert_eq!(one("desk"), "No machine \"desk\"");
        assert_eq!(one("\u{1b}[31mdesk"), "No machine \"[31mdesk\"");
        let unknown = |room| said(&fleet(&all, &[]), true, Some("Example Workstation"), room);
        assert_eq!(unknown(100), ["No machine \"Example Worksta…\""]);
        assert_eq!(unknown(24), ["No machine \"Example…\""]);
    }

    #[test]
    fn many_machines_still_have_their_gpus() {
        let away = away(laptop(), "offline");
        let mut bare = desk();
        bare["main_gpu"] = json!(null);
        let all = [
            studio(),
            desk(),
            away,
            named(bare, "Rack"),
            named(laptop(), "Attic"),
        ];
        let all = fleet(&all, &[("memory_pressure", 1)]);
        let second = |room| said(&all, true, None, room).remove(1);
        assert_eq!(
            second(66),
            "GPU  Studio 72%  Desk 96%  Laptop offline  Rack —  Attic 9%"
        );
        assert_eq!(
            second(50),
            "GPU  Studio 72%  Desk 96%  Laptop offline  2 more"
        );
        assert_eq!(second(24), "GPU  Studio 72%  4 more");
        assert_eq!(second(20), "5 machines");
        let one = fleet(&[named(studio(), "Example Workstation")], &[]);
        assert_eq!(said(&one, true, None, 23)[1], "GPU  Example… 72%");
        assert_eq!(said(&one, true, None, 16)[1], "1 machine");
    }

    #[test]
    fn long_names_get_shorter_before_a_machine_leaves() {
        let all = [
            named(studio(), "Example Workstation"),
            named(desk(), "Upstairs Computer"),
            laptop(),
        ];
        let second = |room| said(&fleet(&all, &[]), true, None, room).remove(1);
        assert_eq!(
            second(58),
            "GPU  Example Worksta… 72%  Upstairs Comput… 96%  Laptop 9%"
        );
        assert_eq!(second(45), "GPU  Example… 72%  Upstairs… 96%  Laptop 9%");
        // Two that begin alike show their ends.
        let all = [
            named(studio(), "Example Studio"),
            named(laptop(), "Example Laptop"),
        ];
        let second = |room| said(&fleet(&all, &[]), true, None, room).remove(1);
        assert_eq!(second(32), "GPU  …e Studio 72%  …e Laptop 9%");
    }

    #[test]
    fn an_error_is_one_line_that_a_phone_has_room_for() {
        for (problem, long, short) in [
            (Problem::NoHub, "No hub on this computer", "No hub here"),
            (
                Problem::NotRunning,
                "▲ Hub not running",
                "▲ Hub not running",
            ),
            (
                Problem::NoAnswer,
                "Hub does not answer",
                "Hub does not answer",
            ),
            (
                Problem::OtherVersion,
                "Install the hub again",
                "Install hub again",
            ),
        ] {
            for (room, expected) in [(100, long), (24, long), (20, short), (12, short)] {
                let own = lines(Err(problem), &options(true, None), room);
                assert_eq!(own.iter().map(plain).collect::<Vec<_>>(), [expected]);
            }
        }
        assert_eq!(
            said(&fleet(&[], &[]), true, Some("Desk"), 12),
            ["No machine yet"]
        );
    }

    #[test]
    fn the_room_comes_from_the_option_or_the_terminal() {
        let room = |width, columns| {
            let options = Options {
                width,
                ..Options::default()
            };
            options.room(columns, None)
        };
        for (columns, expected) in [
            (None, 100),
            (Some("104"), 100),
            (Some("80"), 76),
            (Some("16"), 12),
            (Some("3"), 12),
            (Some("0"), 100),
            (Some(""), 100),
            (Some("wide"), 100),
        ] {
            assert_eq!(room(None, columns), expected, "{columns:?}");
        }
        for (width, expected) in [
            (135, 135),
            (12, 12),
            (11, 12),
            (0, 12),
            (-20, 12),
            (i64::MIN, 12),
        ] {
            assert_eq!(room(Some(width), Some("80")), expected);
        }
        // Whoever sets a variable or an option means it.
        for (width, columns, expected) in [
            (None, None, 45),
            (None, Some("0"), 45),
            (None, Some("80"), 76),
            (Some(60), None, 60),
        ] {
            let options = Options {
                width,
                ..Options::default()
            };
            assert_eq!(options.room(columns, Some(45)), expected);
        }
    }

    #[test]
    fn each_part_has_its_codes_and_nothing_stays_behind_the_line() {
        let all = fleet(
            &[named(tight(studio()), "Desk #1")],
            &[("memory_pressure", 0)],
        );
        let with = |is_tmux, has_colors| {
            let options = Options {
                width: Some(35),
                is_tmux,
                ..Options::default()
            };
            text(Ok(all.clone()), &options, Some("200"), None, has_colors)
        };
        assert_eq!(
            with(false, true),
            "\u{1b}[0;1;38;5;233;48;5;208m ▲ Memory tight on Desk #1 \u{1b}[0m  \
             \u{1b}[0;1m58.0\u{1b}[0;38;5;248m W\u{1b}[0m"
        );
        assert_eq!(
            with(false, false),
            "\u{1b}[0;1;7m ▲ Memory tight on Desk #1 \u{1b}[0m  \u{1b}[0;1m58.0\u{1b}[0m W\u{1b}[0m"
        );
        assert_eq!(
            with(true, true),
            "#[default,bold,fg=colour233,bg=colour208] ▲ Memory tight on Desk ##1 \
             #[default,fg=colour255,bg=colour236]  #[default,bold,fg=colour255,bg=colour236]58.0\
             #[default,fg=colour248,bg=colour236] W#[default]"
        );
        assert_eq!(
            with(true, false),
            "#[default,bold,reverse] ▲ Memory tight on Desk ##1 #[default]  #[default,bold]58.0#[default] W#[default]"
        );
        let two = Options {
            has_two: true,
            ..Options::default()
        };
        let two = text(Ok(all), &two, None, None, true);
        let two: Vec<_> = two.split('\n').collect();
        assert_eq!(two.len(), 2);
        assert!(
            two.iter()
                .all(|line| line.starts_with("\u{1b}[0") && line.ends_with("\u{1b}[0m"))
        );
        let orange = "\u{1b}[0;1;38;5;208m▲ Hub not running\u{1b}[0m";
        assert_eq!(
            text(
                Err(Problem::NotRunning),
                &Options::default(),
                None,
                None,
                true
            ),
            orange
        );
    }

    /// The color stands before each part, and an exclamation mark says that it is bold.
    fn painted(line: &Line) -> String {
        let part = |part: &Part| {
            let color = part.color.map(|color| color.to_string());
            let ground = if part.is_alarm { " on orange" } else { "" };
            let bold = if part.is_bold { "!" } else { "" };
            format!("[{}{ground}{bold}]{}", color.unwrap_or_default(), part.text)
        };
        line.iter().map(part).collect()
    }

    #[test]
    fn orange_is_only_what_somebody_should_look_at() {
        let calm = fleet(&[studio(), desk()], &[]);
        let alert = fleet(&[tight(studio()), desk()], &[("memory_pressure", 0)]);
        let hot = fleet(&[hot(), desk()], &[("heat", 0)]);
        let off = fleet(&[studio(), away(desk(), "offline")], &[]);
        for (all, has_two, machine, room, expected) in [
            (
                &calm,
                false,
                None,
                43,
                &["[77]● [!]2[248] of 2 online[]  [!]344[248] W[]  [!]8.6[248] ¢/h[248], all est."]
                    [..],
            ),
            (
                &alert,
                true,
                None,
                62,
                &[
                    "[233 on orange!] ▲ Memory tight on Studio []  [!]344[248] W[]  [!]8.6[248] ¢/h[248], all est.",
                    "[208!]Studio[] [183]GPU [!]72%[] [71]CPU [!]41%[] [208]RAM [208!]93%[248] │ \
                     [!]Desk[] [183]GPU [!]96%[] [71]CPU [!]34%[] [68]RAM [!]60%",
                ],
            ),
            (
                &alert,
                true,
                None,
                28,
                &[
                    "[233 on orange!] ▲ Memory tight on Studio ",
                    "[183]GPU[]  [208]Studio [!]72%[]  []Desk [!]96%",
                ],
            ),
            (
                &off,
                true,
                None,
                30,
                &[
                    "[248]○ [!]Desk offline[]  [!]58.0[248] W",
                    "[!]Studio[] [183]GPU [!]72%[248] │ [!]Desk[] [248]offline",
                ],
            ),
            (
                &calm,
                false,
                Some("Studio"),
                75,
                &[
                    "[77]● [!]Studio[]  [183]GPU [183]■■■■[97]·· [!]72%[]  [71]CPU [71]■■[65]···· [!]41%[]  \
                   [68]RAM [!]31.2[248] of 48 GB[]  [!]58.0[248] W[]  [!]68[248] °C",
                ],
            ),
            (
                &hot,
                false,
                Some("Studio"),
                80,
                &[
                    "[208]▲ [208!]Studio[]  [183]GPU [183]■■■■■[97]· [!]99%[]  [71]CPU [71]■■■■■[65]· [!]88%[]  \
                   [68]RAM [!]31.2[248] of 48 GB[]  [!]96.0[248] W[]  [208!]97[208] °C hot",
                ],
            ),
            (
                &off,
                false,
                Some("Desk"),
                30,
                &["[248]○ [!]Desk[] [248]offline, never seen"],
            ),
        ] {
            let lines = lines(Ok(all.clone()), &options(has_two, machine), room);
            assert_eq!(lines.iter().map(painted).collect::<Vec<_>>(), expected);
        }
    }

    #[test]
    fn each_color_was_chosen_for_one_of_the_page() {
        use super::super::colors::first_theme;
        for (number, value) in [
            (PAGE, "\n  --page: #0C0E12;"),
            (WHITE, "\n  --text: #F5F5F4;"),
            (QUIET, "\n  --quiet: #A8A29E;"),
            (GREEN, "\n  --online: #34C759;"),
            (EMBER, "\n  --alert: #F97316;"),
            (MEMORY, "\n  --memory: #408DEA;"),
            (CPU[0], "\n  --cpu: #70B445;"),
            (GPU[0], "\n  --gpu: #C39DEE;"),
        ] {
            assert!(first_theme().contains(value), "{number} was for:{value}");
        }
    }

    #[test]
    fn a_hostile_name_or_word_gives_no_code() {
        let text = head(HARD, |all| {
            all["alerts"] = json!([]);
            let devices = all["devices"].as_array_mut().unwrap();
            devices.truncate(1);
            devices[0]["name"] = json!("\u{1b}[2JDesk\u{202e}\r\n");
            devices[0]["state"] = json!("\u{1b}]0;gone\u{7}");
        });
        assert_eq!(text, "— [2JDesk ]0;gone  1+ models");
        let alert = head(HARD, |all| {
            all["devices"][3]["name"] = json!("\u{1b}cRack");
            all["alerts"][0]["kind"] = json!("\u{1b}cnew");
        });
        assert_eq!(alert, " ▲ cnew: cRack ");
    }
}
