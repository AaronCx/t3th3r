//! The picture of `watch`: from what is known now to a grid. It has no clock and no terminal of its own.

use super::ask::Problem;
use super::card::{self, DASH};
use super::cells::{Grid, Style, cut, ink, width, wrap};
use super::colors::*;
use super::explain;
use super::machines::{self, Form, Graphs, Plan, last_machine, plan};
use super::models;
use super::past::Past;
use super::programs::{self, List, ORDER_MS, Sort, View};
use super::schemes::Scheme;
use super::shown::{self, Alert, Fleet, Machine};
use super::table::{self, Table};
use super::themes;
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
#[derive(Clone, Default, PartialEq)]
pub struct State {
    /// The id of the only machine that is shown. The hub can forget it, and then all are shown.
    pub machine: Option<String>,
    /// The first line of the explanation, if it is open.
    pub explained: Option<usize>,
    /// How many rows stand above the visible ones, in the list that the arrows scroll.
    pub scrolled: usize,
    pub sort: Sort,
    /// Whether the names of the programs and models are hidden.
    pub is_hidden: bool,
    /// An arrow has chosen the program, so its row stays visible. After `s` the list begins with its first row.
    pub is_followed: bool,
    /// The clock of the hub when somebody went through the programs. For some seconds they keep their places.
    pub moved_ms: Option<u64>,
    /// The programs after the last answer or key. The next list follows this one, so that no row runs away.
    pub list: Option<List>,
    /// The color theme. None in a terminal without colors, because there it would change nothing.
    pub scheme: Option<Scheme>,
    /// The theme from before the list of them, while that is open.
    pub old_scheme: Option<Scheme>,
    /// The name of this computer, which keeps the theme.
    pub computer: String,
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

/// The programs as they are now. None if the hub is gone.
pub fn list(link: Link, state: &State) -> Option<List> {
    let all = link.devices().filter(|_| link.is_known())?;
    Some(list_of(all, &shown::fleet(all).machines, state))
}

fn list_of(all: &Devices, machines: &[Machine], state: &State) -> List {
    let is_soon = |then: u64| all.now_ms.abs_diff(then) <= ORDER_MS;
    let view = View {
        sort: state.sort,
        tab: state.machine.as_deref(),
        is_hidden: state.is_hidden,
        is_held: state.moved_ms.is_some_and(is_soon),
    };
    programs::list(state.list.as_ref(), all, machines, &view)
}

/// What the arrows do. Only one list can have more rows than room, because the machines take the room of the programs
/// first. With a number they scroll so many lines at most.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Arrows {
    Nothing,
    Machines(usize),
    Programs(usize),
    /// The next program, whose details stand beside the list. So many of them are visible.
    Choice(usize),
    Explanation(usize),
}

/// The machines that are shown, and the programs below them.
struct Body<'a> {
    machines: &'a [Machine],
    plan: Plan,
    list: List,
    arrows: Arrows,
}

impl<'a> Body<'a> {
    /// None if there is no number to show.
    fn new(
        link: Link,
        fleet: Option<&'a Fleet>,
        size: (usize, usize),
        state: &State,
    ) -> Option<Self> {
        let machines = chosen(link, fleet, state);
        let (all, fleet) = link.devices().zip(fleet)?;
        if machines.is_empty() {
            return None;
        }
        let plan = plan(size, machines);
        let list = list_of(all, &fleet.machines, state);
        let further = list.rows.len().saturating_sub(table::room(plan.programs));
        let arrows = match last_machine(size, machines) {
            0 if plan.programs == 0 => Arrows::Nothing,
            0 if table::has_details(size.0, plan.programs, &list) => {
                Arrows::Choice(table::room(plan.programs))
            }
            0 if further > 0 => Arrows::Programs(further),
            0 => Arrows::Nothing,
            last => Arrows::Machines(last),
        };
        Some(Self {
            machines,
            plan,
            list,
            arrows,
        })
    }
}

/// A key that does something, with its word in the last row and its sentence in the explanation.
pub type Key = (&'static str, &'static str, &'static str);

/// The keys that do something while nothing covers the machines.
fn usable(fleet: Option<&Fleet>, body: Option<&Body>, state: &State) -> Vec<Key> {
    let has_many = fleet.is_some_and(|fleet| fleet.machines.len() > 1);
    let has_programs =
        body.is_some_and(|body| body.plan.programs > 0 && !body.list.rows.is_empty());
    let has_models = body.is_some_and(|body| {
        let mut models = body.machines.iter().filter_map(|one| one.models.as_ref());
        body.plan.has_models && models.any(|models| !models.names.is_empty())
    });
    let (names, sort) = match state.is_hidden {
        true => ("Show names", "Sort by CPU or memory"),
        false => ("Hide names", "Sort by CPU, memory, name"),
    };
    let (word, sentence) = match body.map(|body| body.arrows) {
        Some(Arrows::Choice(_)) => ("Program", "Choose a program"),
        Some(Arrows::Programs(_)) => ("More", "See more programs"),
        Some(Arrows::Machines(_)) => ("More", "See more machines"),
        _ => ("", ""),
    };
    let keys = [
        (true, ("q", "Quit", "Quit. Ctrl+C does the same")),
        (has_programs, ("s", "Sort", sort)),
        (
            has_many && body.is_some(),
            ("m", "Machine", "All machines, or one of them"),
        ),
        (
            has_programs || has_models,
            ("h", names, "Hide or show the names of programs and models"),
        ),
        (
            state.scheme.is_some(),
            ("t", "Theme", "Other colors for this view"),
        ),
        (true, ("?", "Explain", "Open and close this")),
        (!word.is_empty(), ("↑↓", word, sentence)),
    ];
    let keys = keys.into_iter().filter(|(does, _)| *does);
    keys.map(|(_, key)| key).collect()
}

/// What the keys do now.
pub struct Uses {
    /// Whether there are programs that they can sort.
    pub can_sort: bool,
    /// Whether there are names of programs or models that they can hide.
    pub can_hide: bool,
    pub arrows: Arrows,
}

pub fn uses(link: Link, size: (usize, usize), state: &State) -> Uses {
    let of_arrows = |arrows| Uses {
        can_sort: false,
        can_hide: false,
        arrows,
    };
    let (columns, rows) = size;
    if columns < LEAST.0 || rows < LEAST.1 {
        return of_arrows(Arrows::Nothing);
    }
    let fleet = link.devices().map(shown::fleet);
    let body = Body::new(link, fleet.as_ref(), size, state);
    let keys = usable(fleet.as_ref(), body.as_ref(), state);
    if state.explained.is_some() {
        let last = explain::last_line(columns, rows - 1 - head_rows(columns), &keys);
        return of_arrows(Arrows::Explanation(last));
    }
    let has = |own: &str| keys.iter().any(|(key, ..)| *key == own);
    Uses {
        can_sort: has("s"),
        can_hide: has("h"),
        arrows: body.map_or(Arrows::Nothing, |body| body.arrows),
    }
}

/// How many lines an arrow scrolls in the explanation: half of what is visible.
pub fn step((columns, rows): (usize, usize)) -> usize {
    (rows.saturating_sub(1 + head_rows(columns) + 2) / 2).max(1)
}

/// `now_ms` is the time of day. The roles of the colors are always the same, and `changes` makes what the theme and the
/// terminal have for them.
pub fn draw(link: Link, past: &Past, now_ms: u64, size: (usize, usize), state: &State) -> Grid {
    let mut grid = Grid::new(size, PAGE);
    grid.scheme = state.scheme.unwrap_or(Scheme::FIRST);
    let (columns, rows) = size;
    if columns < LEAST.0 || rows < LEAST.1 {
        grid.put(0, 0, &cut("Window too small", columns), ink(QUIET));
        return grid;
    }
    let mut fleet = link.devices().map(shown::fleet);
    for one in fleet.iter_mut().flat_map(|fleet| &mut fleet.machines) {
        // Without the hub nobody knows about any of them now.
        one.card.is_old |= matches!(link, Link::Reconnecting(_));
        if let Some(models) = one.models.as_mut().filter(|_| state.is_hidden) {
            models.hide();
        }
    }
    let fleet = fleet.as_ref();
    let body = Body::new(link, fleet, size, state);
    draw_head(&mut grid, link, fleet.filter(|_| body.is_some()), now_ms);
    let top = head_rows(columns);
    if let Some((body, (all, fleet))) = body.as_ref().zip(link.devices().zip(fleet)) {
        let plan = &body.plan;
        draw_sums(&mut grid, top, plan.sums, &fleet.totals);
        let y = top + plan.sums;
        let graphs = Graphs { past, now_ms };
        let scrolled = state.scrolled;
        machines::draw(
            &mut grid,
            y,
            plan,
            &fleet.machines,
            body.machines,
            scrolled,
            &graphs,
        );
        if plan.programs > 0 {
            let table = Table {
                all,
                fleet: &fleet.machines,
                list: &body.list,
                is_hidden: state.is_hidden,
                scrolled,
                has_power: plan.form == Form::Full,
            };
            table.draw(&mut grid, y + plan.rows, plan.programs, &graphs);
        }
    } else {
        draw_box(&mut grid, top, link, fleet, now_ms);
    }
    if matches!(link, Link::Reconnecting(_)) {
        dim(&mut grid, top);
    }
    let mut keys = usable(fleet, body.as_ref(), state);
    if let Some(start) = state.explained {
        let last = explain::draw(&mut grid, top, &keys, start);
        keys = vec![("q", "Quit", ""), ("?", "Close", "")];
        if last > 0 {
            keys.push(("↑↓", "More", ""));
        }
    }
    if state.old_scheme.is_some() {
        themes::draw(&mut grid, top, &state.computer);
        keys = [
            ("t", "Next", ""),
            ("↑↓", "Look", ""),
            ("Enter", "Keep", ""),
            ("Esc", "Back", ""),
        ]
        .into();
    }
    draw_keys(&mut grid, &keys);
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
    let badge = ink(ON).on(BADGE).bold().reversed();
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
    let alert = ink(ON_BAR).on(EMBER).reversed();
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
            let x = grid.put(x, 1, &text, ink(QUIET));
            // With the room of "32+ models loaded", so that it does not come and go with the number.
            let loaded = fleet.loaded.as_ref().filter(|text| !text.is_empty());
            if let Some(loaded) = loaded.filter(|_| x + 2 + 17 <= end) {
                let text = &models::count(loaded)[loaded.len()..];
                let x = grid.right(end, 1, &format!("{text} loaded"), ink(QUIET));
                // As on the page it is old as soon as one of its names is.
                let on = fleet.machines.iter().filter(|one| one.is_online());
                let mut names = on
                    .filter_map(|one| one.models.as_ref())
                    .flat_map(|one| &one.names);
                let is_gray = loaded == "no" || names.any(|name| name.is_old);
                grid.right(x, 1, loaded, if is_gray { ink(QUIET) } else { amount });
            }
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

/// The hub is silent: all colors go, also those of the bars and of the chosen row. The letters and frames of an alert
/// stay.
fn dim(grid: &mut Grid, top: usize) {
    let [bar, dots, rest] = [0.42, 0.32, 0.22].map(|part| QUIET.on(PAGE, part));
    let (columns, rows) = (grid.columns, grid.rows);
    for cell in grid.area(0, top, columns, rows - 1 - top) {
        if cell.ground == CHOSEN_ROW {
            (cell.ground, cell.is_reversed) = (STRIPE, false);
        }
        if cell.text() == "▒" {
            (cell.ink, cell.ground) = (rest, rest);
        } else if !GROUNDS.contains(&cell.ground) {
            // A word on a bar.
            (cell.ink, cell.ground) = match cell.text() {
                text if text.starts_with(is_block) => (bar, TILE),
                _ => (WHITE, bar),
            };
        } else if cell.text() == "░" {
            cell.ink = dots;
        } else if cell.text().starts_with(is_block) {
            cell.ink = bar;
        } else if cell.ink == BLUE {
            cell.ink = FRAME;
        } else if ![EMBER, EMBER.word(), FRAME].contains(&cell.ink) {
            cell.ink = QUIET;
        }
    }
}

const GROUNDS: [Color; 6] = [PAGE, TILE, ALERT_TILE, PANEL, STRIPE, HEAD];

fn is_block(letter: char) -> bool {
    ('▁'..='▏').contains(&letter)
}

/// Only keys that change something now. In a narrow window some lose their word.
fn draw_keys(grid: &mut Grid, keys: &[Key]) {
    let y = grid.rows - 1;
    let room = grid.columns - 2;
    grid.fill(0, y, grid.columns, 1, BAR);
    let mut keys: Vec<_> = keys.iter().map(|(key, word, _)| (*key, *word)).collect();
    let size = |keys: &[(&str, &str)]| -> usize {
        let one = |(key, word): &(&str, &str)| {
            width(key) + if word.is_empty() { 0 } else { 1 + width(word) }
        };
        keys.iter().map(one).sum()
    };
    // "Hide" for "Hide names" is the first one.
    for (short, words) in [("h", 1), ("↑↓", 0), ("h", 0), ("?", 0), ("m", 0)] {
        if size(&keys) + keys.len() - 1 > room {
            let own = keys.iter_mut().filter(|(key, _)| *key == short);
            own.for_each(|(_, word)| {
                *word = word.split(' ').next().filter(|_| words > 0).unwrap_or("")
            });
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
