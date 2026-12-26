//! The picture of `watch`: from what is known now to a grid. It has no clock and no terminal of its own.

use super::ask::Problem;
use super::card::{self, DASH};
use super::cells::{Grid, Style, cut, ink, width, wrap};
use super::colors::*;
use super::explain;
use super::machines::{self, last_machine, plan};
use super::shown::{self, Alert, Fleet, Machine};
use super::totals::Sum;
use super::words;
use t3th3r_proto::api::Devices;

/// A smaller window shows only that it is too small.
const LEAST: (usize, usize) = (38, 12);

/// A narrow window, such as that of a phone, has another form.
pub fn is_wide(columns: usize) -> bool {
    columns >= 76
}

/// What is known of the hub, always with its last answer.
#[derive(Clone, Copy, Debug)]
pub enum Link<'a> {
    /// Since less than a second.
    Connecting,
    Live(&'a Devices),
    /// The last answer is some seconds old.
    Reconnecting(&'a Devices),
    /// The last answer is too old to show its numbers, or there was never one.
    Gone(Problem, Option<&'a Devices>),
}

impl<'a> Link<'a> {
    pub fn devices(self) -> Option<&'a Devices> {
        match self {
            Self::Connecting => None,
            Self::Live(devices) | Self::Reconnecting(devices) => Some(devices),
            Self::Gone(_, devices) => devices,
        }
    }

    /// Whether the numbers can be shown.
    pub fn is_known(self) -> bool {
        matches!(self, Self::Live(_) | Self::Reconnecting(_))
    }
}

/// What the keys have changed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// The id of the only machine that is shown. The hub can forget it, and then all are shown.
    pub machine: Option<String>,
    /// The first line of the explanation, if it is open.
    pub explained: Option<usize>,
    /// How many machines stand above a list that has no room for all.
    pub scrolled: usize,
}

/// All machines, or the only one that is shown. Without numbers there is none.
fn chosen<'a>(link: Link, fleet: Option<&'a Fleet>, state: &State) -> &'a [Machine] {
    let all = match fleet {
        Some(fleet) if link.is_known() => &*fleet.machines,
        _ => return &[],
    };
    let one = all
        .iter()
        .find(|one| state.machine.as_ref() == Some(&one.id));
    one.map_or(all, std::slice::from_ref)
}

/// The keys that do something while nothing covers the machines.
fn usable(
    link: Link,
    fleet: Option<&Fleet>,
    size: (usize, usize),
    state: &State,
) -> Vec<&'static str> {
    let has_many = fleet.is_some_and(|fleet| fleet.machines.len() > 1);
    let last = last_machine(size, chosen(link, fleet, state));
    let keys = [
        ("q", true),
        ("m", link.is_known() && has_many),
        ("?", true),
        ("↑↓", last > 0),
    ];
    keys.into_iter()
        .filter(|(_, does)| *does)
        .map(|(key, _)| key)
        .collect()
}

/// The largest number of lines that the arrows can scroll away. 0 if everything has room.
pub fn last_scroll(link: Link, size: (usize, usize), state: &State) -> usize {
    let (columns, rows) = size;
    if columns < LEAST.0 || rows < LEAST.1 {
        return 0;
    }
    let fleet = link.devices().map(shown::fleet);
    if state.explained.is_none() {
        return last_machine(size, chosen(link, fleet.as_ref(), state));
    }
    let keys = usable(link, fleet.as_ref(), size, state);
    explain::last_line(columns, rows - 1 - head_rows(columns), &keys)
}

/// How many lines an arrow scrolls: one machine, or half of what is visible of the explanation.
pub fn step((columns, rows): (usize, usize), state: &State) -> usize {
    let visible = rows.saturating_sub(1 + head_rows(columns) + 2);
    state.explained.map_or(1, |_| (visible / 2).max(1))
}

/// `now_ms` is the time of day. The colors are always the same, and `changes` makes those of the terminal.
pub fn draw(link: Link, now_ms: u64, size: (usize, usize), state: &State) -> Grid {
    let mut grid = Grid::new(size, PAGE);
    let (columns, rows) = size;
    if columns < LEAST.0 || rows < LEAST.1 {
        grid.put(0, 0, &cut("Window too small", columns), ink(QUIET));
        return grid;
    }
    let mut fleet = link.devices().map(shown::fleet);
    if let (Link::Reconnecting(_), Some(fleet)) = (link, &mut fleet) {
        // Nobody knows about any of them now.
        for one in &mut fleet.machines {
            one.card.is_old = true;
        }
    }
    let fleet = fleet.as_ref();
    let shown = chosen(link, fleet, state);
    draw_head(&mut grid, link, fleet.filter(|_| !shown.is_empty()), now_ms);
    let top = head_rows(columns);
    if let Some(fleet) = fleet.filter(|_| !shown.is_empty()) {
        let plan = plan(size, shown);
        draw_sums(&mut grid, top, plan.sums, &fleet.totals);
        let y = top + plan.sums;
        machines::draw(&mut grid, y, &plan, &fleet.machines, shown, state.scrolled);
    } else {
        draw_box(&mut grid, top, link, fleet, now_ms);
    }
    if matches!(link, Link::Reconnecting(_)) {
        dim(&mut grid, top);
    }
    let mut keys = usable(link, fleet, size, state);
    if let Some(start) = state.explained {
        let last = explain::draw(&mut grid, top, &keys, start);
        keys = if last > 0 {
            vec!["q", "?", "↑↓"]
        } else {
            vec!["q", "?"]
        };
    }
    draw_keys(&mut grid, &keys, state.explained.is_some());
    grid
}

fn head_rows(columns: usize) -> usize {
    if is_wide(columns) { 1 } else { 2 }
}

type Parts<'a> = Vec<(&'a str, Style)>;

fn size_of(parts: &Parts) -> usize {
    parts.iter().map(|(text, _)| width(text)).sum()
}

fn put_all(grid: &mut Grid, x: usize, y: usize, parts: &Parts) -> usize {
    parts
        .iter()
        .fold(x, |x, (text, style)| grid.put(x, y, text, *style))
}

/// Name, connection, alert, cost of today. In a narrow window the second line has the alert, or that there is none.
/// `fleet` has at least one machine.
fn draw_head(grid: &mut Grid, link: Link, fleet: Option<&Fleet>, now_ms: u64) {
    let since = |word: &str, ms| match words::clock(ms, now_ms) {
        Some(time) => format!("{word} {time}"),
        None => word.into(),
    };
    let (sign, color, text) = match link {
        Link::Connecting => ("—", QUIET, "Connecting".into()),
        Link::Live(_) => ("●", GREEN, since("Live", now_ms)),
        Link::Reconnecting(devices) => {
            let text = since("Reconnecting, last values", devices.now_ms);
            ("◐", QUIET, text)
        }
        Link::Gone(problem, _) => ("▲", EMBER, title_of(problem).into()),
    };
    let columns = grid.columns;
    grid.fill(0, 0, columns, 1, BAR);
    let badge = ink(WHITE).on(BADGE).bold().reversed();
    let x = if columns >= 110 {
        let x = grid.put(0, 0, " Fleet Monitor ", badge);
        grid.put(x + 2, 0, "T3TH3R", ink(WHITE).bold())
    } else {
        grid.put(0, 0, " T3TH3R ", badge)
    };
    let x = x + if columns >= 45 { 2 } else { 1 };
    let texts = alert_texts(fleet.map_or(&[], |fleet| &fleet.alerts));
    let has_alert = !texts.is_empty();
    // An alert has its own line in a narrow window.
    let least = match &*texts {
        [.., (number, text), _] if is_wide(columns) => width(number) + width(text) + 2,
        _ => 0,
    };
    let has_room = x + 2 + width(&text) + least < columns - 1;
    let text = match text.split_once(',') {
        Some((short, _)) if !has_room => short,
        _ => &text,
    };
    let x = grid.put(x, 0, sign, ink(color)) + 1;
    let x = grid.put(x, 0, text, ink(WHITE)) + 2;

    // Without a price nothing stands here. The sums say "no price", if there are any.
    let today = fleet.and_then(|fleet| fleet.sums.today.as_ref());
    let is_old = matches!(link, Link::Reconnecting(_));
    let amount = ink(if is_old { QUIET } else { WHITE }).bold();
    let tail = |end| today.map_or(vec![], |today| vec![(&**today, amount), (end, ink(QUIET))]);
    let tails = [tail(" est. today"), tail(" est."), vec![]];
    let alert = ink(PAGE).on(EMBER).reversed();
    let end = columns - 1;
    if !is_wide(columns) {
        let tail = tails.iter().find(|tail| x + size_of(tail) <= end);
        if let Some(tail) = tail {
            put_all(grid, end - size_of(tail), 0, tail);
        }
        let Some(fleet) = fleet else { return };
        grid.fill(0, 1, columns, 1, if has_alert { EMBER } else { BAR });
        let has_room =
            |(number, text): &&(String, String)| width(number) + width(text.trim_end()) <= columns;
        if let Some((number, text)) = texts.iter().find(has_room) {
            let x = grid.put(0, 1, number, alert.bold());
            let x = grid.put(x, 1, text.trim_end(), alert);
            grid.put(x, 1, &" ".repeat(columns - x), alert);
        } else {
            let on = fleet.machines.iter().filter(|one| one.is_online()).count();
            let x = grid.put(1, 1, &on.to_string(), ink(WHITE).bold());
            let text = format!(" of {} online, 0 alerts", fleet.machines.len());
            grid.put(x, 1, &text, ink(QUIET));
        }
        return;
    }
    // What does not fit leaves in this order: "since", "today", the other alerts, the end of the name, the cost, the
    // text of the alert.
    let texts = match fleet {
        Some(_) if texts.is_empty() => vec![("0 alerts".to_string(), String::new())],
        _ => texts,
    };
    let style = |style: Style| if has_alert { style } else { ink(QUIET) };
    let (whole, number) = texts.split_at(texts.len().saturating_sub(1));
    for (texts, tails) in [
        (whole, &tails[..2]),
        (whole, &tails[2..]),
        (number, &tails[..]),
    ] {
        for ((number, text), tail) in texts
            .iter()
            .flat_map(|text| tails.iter().map(move |tail| (text, tail)))
        {
            if x + width(number) + width(text) + 1 + size_of(tail) <= end {
                put_all(grid, end - size_of(tail), 0, tail);
                let x = grid.put(x, 0, number, style(alert.bold()));
                grid.put(x, 0, text, style(alert));
                return;
            }
        }
    }
}

/// The number of the alerts and the text of the first one, the longest first. The number stays, and the last one has no
/// text. The number says already that there are more.
fn alert_texts(alerts: &[Alert]) -> Vec<(String, String)> {
    let Some(first) = alerts.first() else {
        return vec![];
    };
    let number = format!(" ▲ {} ", words::count(alerts.len() as f64, "alert"));
    let more = match alerts.len() - 1 {
        0 => String::new(),
        more => format!(", {more} more"),
    };
    // The name is as short as in its frame, and shorter before the text goes.
    let [long, short, least] =
        [16, 9, 6].map(|room| words::alert(&first.kind, &cut(&first.name, room)));
    let mut texts = vec![
        format!(" {long}{more} "),
        format!(" {short}{more} "),
        format!(" {long} "),
        format!(" {short} "),
        format!(" {least} "),
        String::new(),
    ];
    if first.since.starts_with("since") {
        texts.insert(0, format!(" {long} {}{more} ", first.since));
    }
    texts
        .into_iter()
        .map(|text| (number.clone(), text))
        .collect()
}

/// The places depend only on the window, so that a number stays where it is while it changes. What a window has no room
/// for leaves from the right place: hardware first, because it never changes. The lines below say what a sum is made of,
/// or only what is missing in it.
fn draw_sums(grid: &mut Grid, y: usize, lines: usize, all: &[Sum; 7]) {
    /// Hardware leaves in this order.
    const SETS: [&[usize]; 4] = [
        &[0, 1, 2, 3, 4, 5, 6],
        &[0, 2, 3, 4, 5, 6],
        &[0, 3, 4, 5, 6],
        &[0, 4, 5, 6],
    ];
    /// The head of a narrow window says already how many are online.
    const NARROW: &[usize] = &[4, 5, 6];
    // Below the energy can stand "2 of 3 machines, partly measured" in two lines, or the first half of that in one.
    let energy = [12, 15, 16][lines.saturating_sub(2)];
    // For each sum the room for its label, for almost each value, and for what usually stands below.
    let (gap, plans) = match lines {
        0 => return,
        4 => (
            2,
            SETS.map(|set| (set, [9, 9, 19, 12, 21, 16, energy]))
                .to_vec(),
        ),
        _ if is_wide(grid.columns) => (
            2,
            SETS.map(|set| (set, [7, 9, 8, 6, 11, 13, energy])).to_vec(),
        ),
        // The cost can go without "est.".
        _ => (
            1,
            [13, 8]
                .map(|cost| (NARROW, [0, 0, 0, 0, 11, cost, energy]))
                .to_vec(),
        ),
    };
    let size = |(set, sizes): &(&[usize], [usize; 7])| -> usize {
        set.iter().map(|index| sizes[*index]).sum()
    };
    let has_room =
        |plan: &&(&[usize], _)| size(plan) + gap * (plan.0.len() - 1) <= grid.columns - 2;
    let Some(plan) = plans.iter().find(has_room) else {
        return;
    };
    let (free, gaps) = (grid.columns - 2 - size(plan), plan.0.len() - 1);
    let (mut places, mut before) = (vec![], 0);
    for (index, sum) in plan.0.iter().enumerate() {
        places.push(1 + before + (index * free * 2 + gaps) / (gaps * 2));
        before += plan.1[*sum];
    }

    for (index, x) in places.iter().enumerate() {
        let sum = &all[plan.0[index]];
        grid.put(*x, y, sum.label, ink(QUIET));
        let end = grid.put(*x, y + 1, &sum.value, ink(WHITE).bold());
        let room = places.get(index + 1).map_or(grid.columns, |next| next - 1) - end;
        // With two lines the reason has no line of its own.
        let unit = match lines {
            2 if sum.value == DASH => &sum.missing,
            _ => &sum.unit,
        };
        let units = [unit, unit.trim_end_matches(" est.")];
        if let Some(unit) = units.into_iter().find(|unit| width(unit) < room) {
            grid.put(end + 1, y + 1, unit, ink(QUIET));
        }
    }
    // From the right, because a text can go on below a sum that has none.
    let mut end = grid.columns;
    for (index, x) in places.iter().enumerate().rev() {
        let texts = below(all, plan.0[index], lines, end - 1 - x);
        for (line, text) in texts.iter().enumerate() {
            grid.put(*x, y + 2 + line, text, ink(QUIET));
        }
        if !texts.is_empty() {
            end = *x;
        }
    }
}

/// What stands below a sum, in so much room. If that is too little it is less, or nothing.
fn below(all: &[Sum; 7], index: usize, lines: usize, room: usize) -> Vec<String> {
    let sum = &all[index];
    // The cost has the machines of the watts, which stand beside it.
    let missing = match index {
        5 if sum.missing == all[4].missing => "",
        _ => &*sum.missing,
    };
    let first = missing.split(',').next().unwrap_or("");
    let texts = match lines {
        4 => &[&*sum.below, missing, first][..],
        3 => &[missing, first],
        _ => &[],
    };
    let texts = texts.iter().map(|text| wrap_list(text, room));
    texts
        .into_iter()
        .find(|text| text.len() <= lines - 2)
        .unwrap_or_default()
}

/// Breaks behind a comma, so that "1 offline" stays together, and only without room for that also between words.
fn wrap_list(text: &str, room: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for part in text.split_inclusive(", ") {
        match lines.last_mut() {
            Some(line) if width(line) + width(part.trim_end()) <= room => *line += part,
            _ => lines.push(part.into()),
        }
    }
    if lines.iter().any(|line| width(line.trim_end()) > room) {
        return wrap(text, room);
    }
    lines
        .iter()
        .map(|line| line.trim_end().to_string())
        .collect()
}

fn title_of(problem: Problem) -> &'static str {
    match problem {
        Problem::NoHub | Problem::NotRunning => "Hub not running",
        Problem::NoAnswer => "Hub unreachable",
        Problem::OtherVersion => "Install the hub again",
    }
}

/// What to do while there is no number: the hub is off or silent, has no machine, or has not answered yet.
fn draw_box(grid: &mut Grid, top: usize, link: Link, fleet: Option<&Fleet>, now_ms: u64) {
    let last = link.devices().map(|all| all.now_ms);
    let silent = match last.and_then(|last| words::clock(last, now_ms)) {
        Some(time) => format!("No answer from the hub since {time}."),
        None if last.is_some() => "No answer from the hub.".into(),
        None => "No answer from the hub yet.".into(),
    };
    let (says, does, hints) = (ink(WHITE), ink(LINK).bold(), ink(QUIET));
    let install = [
        ("t3th3r hub install", does),
        ("This view then goes on by itself.", hints),
    ];
    // The first ones that have room. Whatever stands there is whole.
    let (title, choices) = match link {
        Link::Connecting => {
            let text = "Waiting for the first readings of the hub.";
            ("Connecting", vec![vec![(text, says)]])
        }
        Link::Live(_) | Link::Reconnecting(_) => {
            const LONG: &str = "2. On the machine that you want to see here, run the line that it prints, for example:";
            const SHORT: &str =
                "2. On the machine that you want to see here, run the line that it prints.";
            let first = "1. On the computer with the hub, run this command. It prints a code.";
            let first = [(first, says), ("t3th3r hub pair", does)];
            let example = ("t3th3r agent pair http://100.64.0.1:7433 WDJB-MJHT", does);
            let last = ("The machine then appears here by itself.", hints);
            let choices = [
                &[(LONG, says), example, last][..],
                &[(SHORT, says), last],
                &[(SHORT, says)],
            ];
            let choices = choices.map(|texts| [&first, texts].concat());
            ("No machine yet", choices.into())
        }
        Link::Gone(problem, _) => {
            let texts = match problem {
                Problem::NoAnswer => vec![
                    (&*silent, says),
                    (
                        "It runs, but it does not answer. This view tries again each second.",
                        hints,
                    ),
                ],
                Problem::OtherVersion => {
                    let text =
                        "This command does not fit the hub that runs. Run this on this computer:";
                    [(text, says)].into_iter().chain(install).collect()
                }
                Problem::NoHub | Problem::NotRunning => {
                    let text = "To start it in the background, run this on this computer:";
                    [(&*silent, says), (text, says)]
                        .into_iter()
                        .chain(install)
                        .collect()
                }
            };
            (title_of(problem), vec![texts])
        }
    };
    let (columns, rows) = (grid.columns, grid.rows);
    let mut y = top + usize::from(is_wide(columns) && rows >= 24);
    let (frame, name) = match link {
        Link::Gone(..) => (EMBER, EMBER),
        _ => (BLUE, LINK),
    };
    let wrapped = |texts: &Vec<(&str, Style)>| -> Vec<_> {
        let lines = texts.iter().flat_map(|(text, style)| {
            let lines = wrap(text, columns - 4).into_iter();
            lines.map(move |line| (line, *style))
        });
        lines.collect()
    };
    let most = rows - 1 - y - 2;
    let mut choices = choices.iter().map(wrapped);
    let lines = choices
        .find(|lines| lines.len() <= most)
        .unwrap_or_default();
    grid.frame(0, y, columns, lines.len() + 2, frame, PANEL);
    grid.put(2, y, &format!(" {title} "), ink(name).bold());
    for (index, (line, style)) in lines.iter().enumerate() {
        grid.put(2, y + 1 + index, line, *style);
    }
    y += lines.len() + 2;

    // The names stay, and old numbers do not.
    let machines = fleet.map_or(&[][..], |fleet| &fleet.machines);
    let room = (rows - 1 - y).saturating_sub(2).min(machines.len());
    if room == 0 {
        return;
    }
    grid.frame(0, y, columns, room + 2, FRAME, TILE);
    grid.put(2, y, " Machines ", ink(WHITE).bold());
    if room < machines.len() {
        let more = format!(" {} more ", machines.len() - room);
        grid.right(columns - 2, y + room + 1, &more, ink(QUIET));
    }
    let name = |one| machines::name_of(one, machines, 16);
    let names: Vec<_> = machines.iter().map(name).collect();
    let widest = names.iter().map(|name| width(name)).max().unwrap_or(0);
    let devices = link.devices().map_or(&[][..], |all| &all.devices);
    for (index, (one, name)) in devices.iter().zip(&names).take(room).enumerate() {
        let y = y + 1 + index;
        grid.put(2, y, "—", ink(QUIET));
        grid.put(4, y, name, ink(WHITE).bold());
        let x = grid.put(4 + widest + 2, y, "not known", ink(QUIET)) + 2;
        // The clock has gone on since the last answer.
        let seen = card::seen(one, now_ms);
        if x + width(&seen) <= columns - 2 {
            grid.put(x, y, &seen, ink(QUIET));
        }
    }
}

/// The hub is silent: all colors go, also those of the bars. The orange letters and frames of an alert stay.
fn dim(grid: &mut Grid, top: usize) {
    let [bar, dots] = [0.42, 0.32].map(|part| QUIET.on(PAGE, part));
    let (columns, rows) = (grid.columns, grid.rows);
    for cell in grid.area(0, top, columns, rows - 1 - top) {
        // A word on a bar.
        if !GROUNDS.contains(&cell.ground) {
            (cell.ink, cell.ground) = match cell.text() {
                text if text.starts_with(is_block) => (bar, TILE),
                _ => (WHITE, bar),
            };
        } else if cell.text() == "░" {
            cell.ink = dots;
        } else if cell.text().starts_with(is_block) {
            cell.ink = bar;
        } else if ![EMBER, FRAME].contains(&cell.ink) {
            cell.ink = QUIET;
        }
    }
}

const GROUNDS: [Color; 6] = [PAGE, TILE, ALERT_TILE, PANEL, STRIPE, HEAD];

fn is_block(letter: char) -> bool {
    ('▁'..='▏').contains(&letter)
}

/// Only keys that change something now. In a narrow window some lose their word.
fn draw_keys(grid: &mut Grid, keys: &[&'static str], is_explained: bool) {
    let y = grid.rows - 1;
    let room = grid.columns - 2;
    grid.fill(0, y, grid.columns, 1, BAR);
    let word = |key: &str| match key {
        "q" => "Quit",
        "m" => "Machine",
        "?" if is_explained => "Close",
        "?" => "Explain",
        _ => "More",
    };
    let mut keys: Vec<_> = keys.iter().map(|key| (*key, word(key))).collect();
    let size = |keys: &[(&str, &str)]| -> usize {
        let one = |(key, word): &(&str, &str)| {
            width(key) + if word.is_empty() { 0 } else { 1 + width(word) }
        };
        keys.iter().map(one).sum()
    };
    for short in ["↑↓", "?", "m"] {
        if size(&keys) + keys.len() - 1 > room {
            keys.iter_mut()
                .filter(|(key, _)| *key == short)
                .for_each(|(_, word)| *word = "");
        }
    }
    let gap = ((room - size(&keys)) / (keys.len() - 1)).min(4);
    let mut x = 1;
    for (key, word) in keys {
        x = grid.put(x, y, key, ink(KEY).bold());
        if !word.is_empty() {
            x = grid.put(x + 1, y, word, ink(WHITE));
        }
        x += gap;
    }
}

#[cfg(test)]
mod tests;
