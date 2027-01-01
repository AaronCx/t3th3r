//! The machines in `watch`, in the largest of several forms that has room for all of them.
//!
//! The heights depend only on the window and on the number of machines, never on what the machines send, so nothing
//! jumps.

use super::card::{DASH, Field, Kind, NONE};
use super::cells::{BLOCKS, Grid, Style, cut, cut_front, ink, width, wrap};
use super::colors::*;
use super::layout::is_wide;
use super::line::shape;
use super::models;
use super::past::{self, Past};
use super::shown::{Machine, Sign};
use super::words;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Form {
    /// Everything about one machine, and three large graphs.
    Full,
    /// Four bars, and beside or below them two graphs and the other values.
    Normal,
    /// Bars in pairs, only in a wide window.
    Small,
    /// All in one frame with bars in pairs, only in a narrow window. No graphs.
    Short,
    /// One line each.
    List,
}

pub struct Plan {
    /// How many lines the sums have.
    pub sums: usize,
    pub form: Form,
    /// How many lines all machines have together.
    pub rows: usize,
    /// Whether each machine has its models.
    pub has_models: bool,
    /// How many lines are left for the programs, or 0 if that is too few.
    pub programs: usize,
}

/// `machines` are those that are shown.
pub fn plan((columns, rows): (usize, usize), machines: &[Machine]) -> Plan {
    let is_wide = is_wide(columns);
    let sums = match rows {
        0..18 => 0,
        18..36 => 2,
        _ if columns >= 110 => 4,
        _ => 3,
    };
    let room = rows - if is_wide { 1 } else { 2 } - sums - 1;
    let count = machines.len();
    let plan = |form, rows, has_models| Plan {
        sums,
        form,
        rows,
        has_models,
        // The head, one line and the edges.
        programs: if room - rows >= 5 { room - rows } else { 0 },
    };
    // The models have a line of their own, or they stand in the lower edge.
    let mut forms = match is_wide {
        true => vec![
            (Form::Normal, 7 * count, true),
            (Form::Normal, 6 * count, true),
            (Form::Small, 4 * count, true),
        ],
        // The smallest window has room for its graphs, but not for its models too.
        false if count == 1 => vec![
            (Form::Normal, 10, true),
            (Form::Normal, 9, false),
            (Form::Short, 6, true),
        ],
        false => vec![
            (Form::Normal, 10 * count, true),
            (Form::Short, 4 * count + 2, true),
            (Form::Short, 3 * count + 2, false),
        ],
    };
    if count == 1 {
        // A machine sends ten programs at most, and more room goes to its graphs.
        let programs = room
            .saturating_sub(if is_wide { 16 } else { 18 })
            .clamp(8, 13);
        // CPU and GPU need a line each below the models.
        if room >= programs + if is_wide { 10 } else { 11 } {
            return plan(Form::Full, room - programs, true);
        }
    } else {
        forms.push((Form::List, count + 3, false));
    }
    for programs in [8, 5, 0] {
        let mut forms = forms.iter();
        // A narrow window keeps its graphs, so there the line of the models comes from the programs.
        let least = |form, has_models| match form {
            Form::Normal if !is_wide && has_models && programs == 8 => 8 - count.min(3),
            _ => programs,
        };
        if let Some((form, rows, has_models)) =
            forms.find(|(form, rows, has_models)| rows + least(*form, *has_models) <= room)
        {
            return plan(*form, *rows, *has_models);
        }
    }
    // The arrows scroll it, so there are no programs that they could scroll too.
    Plan {
        programs: 0,
        ..plan(Form::List, room.min(count + 3), false)
    }
}

/// How many machines the arrows can scroll away.
pub fn last_machine(size: (usize, usize), machines: &[Machine]) -> usize {
    match plan(size, machines) {
        Plan {
            form: Form::List,
            rows,
            ..
        } => machines.len().saturating_sub(rows - 3),
        _ => 0,
    }
}

/// Where the graphs come from.
pub struct Graphs<'a> {
    pub past: &'a Past,
    /// The time of day.
    pub now_ms: u64,
}

/// `machines` are those of the `fleet` that are shown.
pub fn draw(
    grid: &mut Grid,
    y: usize,
    plan: &Plan,
    fleet: &[Machine],
    machines: &[Machine],
    scrolled: usize,
    graphs: &Graphs,
) {
    match plan.form {
        Form::Short => return draw_short(grid, y, plan, fleet, machines),
        Form::List => return draw_list(grid, y, plan.rows, fleet, machines, scrolled),
        _ => {}
    }
    let is_wide = is_wide(grid.columns);
    let has_cost = match plan.form {
        Form::Small => grid.columns < 110,
        Form::Normal => !is_wide,
        _ => false,
    };
    let each = plan.rows / machines.len().max(1);
    for (index, one) in machines.iter().enumerate() {
        let y = y + index * each;
        draw_frame(grid, y, each, one, fleet, has_cost);
        match plan.form {
            Form::Full => draw_full(grid, y, each, one, graphs),
            Form::Normal if is_wide => draw_normal(grid, y, each, one, graphs),
            Form::Normal => draw_narrow(grid, y, plan.has_models, one, graphs),
            _ => draw_small(grid, y, one, graphs),
        }
    }
}

/// Its name in so much room. If another one is the same then, both have their ends.
pub fn name_of(one: &Machine, fleet: &[Machine], room: usize) -> String {
    let own = cut(&one.name, room);
    let mut others = fleet.iter().filter(|other| other.id != one.id);
    match others.any(|other| cut(&other.name, room) == own) {
        true => cut_front(&one.name, room),
        false => own,
    }
}

/// Which colors the numbers of a machine have.
#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    New,
    /// They are old, or there is none.
    Gray,
    /// The same, but a high one keeps the color of an alert. Only an alert does that.
    Alert,
}

pub fn tone(one: &Machine) -> Tone {
    match one.card.is_silent || one.card.is_old {
        false => Tone::New,
        true if one.has_alert => Tone::Alert,
        true => Tone::Gray,
    }
}

fn ink_of_state(one: &Machine) -> Color {
    match one.state.sign {
        Sign::Online => GREEN,
        Sign::Look => EMBER,
        _ => QUIET,
    }
}

/// The name, in the color that says how the machine is.
fn look_of_name(one: &Machine) -> Style {
    let is_old = one.card.is_old && !one.card.is_silent;
    ink(match one.has_alert {
        true => EMBER,
        false if is_old => QUIET,
        false => WHITE,
    })
    .bold()
}

fn is_high(field: &Field, tone: Tone) -> bool {
    field.is_high && tone != Tone::Gray
}

fn color_of(field: &Field, tone: Tone) -> Color {
    match field.kind {
        _ if is_high(field, tone) => EMBER,
        Kind::Cost | Kind::Fan => QUIET,
        _ if tone != Tone::New => QUIET,
        Kind::Cpu => CPU,
        Kind::Gpu => GPU,
        Kind::Ram | Kind::PageFile => MEMORY,
        Kind::Vram => VRAM,
        Kind::Heat => HEAT,
        Kind::Power => POWER,
    }
}

/// The color of a number, and that of its unit.
fn inks(field: &Field, tone: Tone) -> (Style, Style) {
    match () {
        () if is_high(field, tone) => (ink(EMBER).bold(), ink(EMBER)),
        () if tone != Tone::New || field.value == NONE => (ink(QUIET).bold(), ink(QUIET)),
        () => (ink(WHITE).bold(), ink(QUIET)),
    }
}

fn unit_of(field: &Field) -> String {
    match field.is_estimated {
        true => format!("{} est.", field.unit).trim_start().into(),
        false => field.unit.clone(),
    }
}

/// The frame with the name, the hardware if it is wide, the state, and between them the time since the start or the
/// cost.
/// "99.9" and "0.34": the longest number that watts and a cost usually have.
const LONGEST: usize = 4;

/// How many places its number can still need. What has room is chosen with them, so that nothing comes and goes while
/// the watts change.
fn spare(field: &Field) -> usize {
    match field.kind {
        Kind::Power | Kind::Cost if field.has_number() => {
            LONGEST.saturating_sub(width(&field.value))
        }
        _ => 0,
    }
}

fn draw_frame(
    grid: &mut Grid,
    y: usize,
    rows: usize,
    one: &Machine,
    fleet: &[Machine],
    has_cost: bool,
) {
    let columns = grid.columns;
    let (color, ground) = match one.has_alert {
        true => (EMBER, ALERT_TILE),
        false => (FRAME, TILE),
    };
    grid.frame(0, y, columns, rows, color, ground);
    let own = ink_of_state(one);
    let word = ink(if own == GREEN { WHITE } else { QUIET });
    let x = grid.right(
        columns - 2,
        y,
        &format!("{} ", cut(&one.state.text(), 16)),
        word,
    );
    let mut right = grid.right(x, y, &format!(" {} ", shape(one.state.sign)), ink(own));
    let sign = if one.has_alert { "▲ " } else { "" };
    let name = name_of(one, fleet, 16.min(right - 6 - width(sign)));
    let left = grid.put(2, y, &format!(" {sign}{name} "), look_of_name(one));

    let number = ink(match tone(one) {
        Tone::New => WHITE,
        _ => QUIET,
    });
    let cost = &one.card.cost;
    let foot = match &one.card.up {
        _ if has_cost && cost.value != DASH => vec![
            (format!(" {}", cost.value), number.bold()),
            (format!(" {} ", unit_of(cost)), ink(QUIET)),
        ],
        Some(up) if !has_cost => vec![(" Up ".into(), ink(QUIET)), (format!("{up} "), number)],
        _ => vec![],
    };
    let size: usize = foot.iter().map(|(text, _)| width(text)).sum();
    let spare = if has_cost { spare(cost) } else { 0 };
    if size > 0 && right >= left + size + spare + 2 {
        right -= size + 1;
        foot.iter()
            .fold(right, |x, (text, look)| grid.put(x, y, text, *look));
    }
    if !is_wide(columns) {
        return;
    }
    let all = &one.card.hardware;
    // Without the parts in the middle.
    let short = match &**all {
        [first, _, .., last] => format!("{first}, {last}"),
        _ => String::new(),
    };
    let has_room = |text: &&str| !text.is_empty() && left + width(text) + spare + 4 <= right;
    if let Some(text) = [&*all.join(", "), &short].into_iter().find(has_room) {
        grid.put(left + 1, y, &format!(" {text} "), ink(QUIET));
    }
}

/// The place of the graphs of a machine.
struct Area {
    x: usize,
    y: usize,
    columns: usize,
    rows: usize,
    /// The lower edge of the frame, which says how long the graphs are.
    edge: usize,
    /// Its first free place for words that warn, for a gap that nobody sees, and for "last 5 minutes".
    free: [usize; 3],
}

/// CPU, GPU and with `is_full` the power, as far as there is something. Each has its name before its last line, and there
/// is never one without the other. `has_gap` is whether the sentence about the last gap stands somewhere already. Gives
/// the first place of the lower edge that is taken.
fn draw_graphs(
    grid: &mut Grid,
    graphs: &Graphs,
    one: &Machine,
    area: Area,
    is_full: bool,
    has_gap: bool,
) -> usize {
    let corner = grid.columns - 1;
    let Some(lines) = graphs.past.of(&one.id) else {
        return corner;
    };
    let needs_update = one.card.is_silent && one.state.sign == Sign::Look;
    if needs_update || area.columns < 12 || area.rows == 0 {
        return corner;
    }
    let highest = past::highest(&lines.kinds[2]);
    // No computer needs more than "0–9,500 W".
    let scale = cut(&format!("0–{} W", words::whole(highest)), 10);
    let label = if is_full { 8.max(width(&scale) + 1) } else { 5 };
    let places = area.columns - label;
    let kinds = [
        ("CPU", CPU, 100.0),
        ("GPU", GPU, 100.0),
        ("Power", POWER, highest),
    ];
    let shown = if is_full && area.rows > 2 { 3 } else { 2 };
    let mut all: Vec<_> = lines.kinds.iter().zip(kinds).take(shown).collect();
    all.retain(|_| !lines.is_refused);
    let mut all: Vec<_> = all
        .into_iter()
        .map(|(pieces, kind)| (past::averages(pieces, graphs.now_ms, places), kind))
        .filter(|(values, _)| values.iter().any(Option::is_some))
        .collect();
    all.truncate(area.rows);
    let mut y = area.y;
    for (index, (values, (name, color, highest))) in all.iter().enumerate() {
        let rows = area.rows / all.len() + usize::from(index < area.rows % all.len());
        let values: Vec<_> = values
            .iter()
            .map(|value| Some((*value)? / highest))
            .collect();
        grid.graph(area.x + label, y, rows, &values, *color);
        y += rows;
        grid.put(area.x, y - 1, name, ink(*color));
        if *name == "Power" && rows > 1 {
            grid.put(area.x, y - 2, &scale, ink(QUIET));
        }
    }

    let own = lines.kinds.iter().take(shown);
    let end = own.filter_map(|pieces| past::newest(pieces)).max();
    let caption = match end {
        _ if lines.is_refused => "no graph".into(),
        Some(end) if !all.is_empty() => past::caption(end, one.seen_ms, graphs.now_ms),
        _ => return corner,
    };
    let end_of_area = area.x + area.columns;
    // One that leaves a hole is seen.
    let is_seen = |ms: u64| ms >= past::step_ms(places);
    let gap = lines.gap(graphs.now_ms);
    let gap = gap.filter(|(ms, _)| !has_gap && (is_full || !is_seen(*ms)));
    let [warns, noted, calm] = area.free;
    let own = if caption == past::LIVE { calm } else { warns };
    let texts = match gap {
        // Only the calm caption can go, and only for one that nobody sees.
        Some((ms, gap)) if caption == past::LIVE && !is_seen(ms) => {
            vec![
                (calm, vec![caption, gap.clone()]),
                (noted, vec![gap]),
                (calm, vec![past::LIVE.into()]),
            ]
        }
        Some((_, gap)) if !lines.is_refused => {
            vec![
                (own.max(noted), vec![caption.clone(), gap]),
                (own, vec![caption]),
            ]
        }
        _ => vec![(own, vec![caption])],
    };
    let size = |texts: &Vec<String>| texts.iter().map(|text| width(text) + 3).sum::<usize>() - 1;
    let has_room = |(from, texts): &&(usize, Vec<String>)| from + size(texts) <= end_of_area;
    let Some((_, texts)) = texts.iter().find(has_room) else {
        return corner;
    };
    let end = texts.iter().fold(end_of_area, |x, text| {
        grid.right(x, area.edge, &format!(" {text} "), ink(QUIET)) - 1
    });
    end + 1
}

/// "of 128 GB", with "est." behind it if there is room.
fn unit_of_size(columns: usize) -> usize {
    if columns >= 100 { 15 } else { 10 }
}

/// The places of a bar with its name and its number.
struct Places {
    bar: usize,
    /// From the bar to the end of the number.
    number: usize,
    /// For the unit.
    unit: usize,
}

/// Name, bar, number and unit. Why there is no value takes the place of the bar.
fn draw_field(grid: &mut Grid, x: usize, y: usize, field: &Field, tone: Tone, places: &Places) {
    let color = color_of(field, tone);
    let (strong, quiet) = inks(field, tone);
    let end = grid.put(x, y, &field.label, ink(color).bold());
    let bar = x + 5;
    let end_of_number = bar + places.bar + places.number;
    match field.bar {
        Some(percent) if field.has_number() => {
            let ground = grid.area(bar, y, places.bar, 1).next();
            let ground = ground.map_or(TILE, |cell| cell.ground);
            grid.bar(bar, y, places.bar, percent, color);
            // Only bars that stand alone have room for a word, on the full part or on the dots.
            let full = places.bar as f64 * percent.clamp(0.0, 100.0) / 100.0;
            let (full, dots) = (full as usize, full.ceil() as usize);
            let size = field.note.len();
            let place = match () {
                () if size + 2 <= full => Some((1, size)),
                // The name, the number and the frame have the color of an alert already.
                () if field.is_high || size + 2 > places.bar => None,
                () if dots + size + 2 <= places.bar => Some((dots + 1, 0)),
                // Nothing else says that the pressure is raised, so then it stands on both.
                () => Some((1, full.saturating_sub(1))),
            };
            if let Some((x, on_it)) = place {
                let (on_it, behind) = field.note.split_at(on_it);
                let word = ink(ON_BAR).on(color).reversed();
                let x = grid.put(bar + x, y, on_it, word.bold().over());
                grid.put(x, y, behind, ink(color).on(ground).bold().over());
            }
        }
        _ if !field.note.is_empty() => {
            let from = bar.max(end + 1);
            let room = end_of_number - width(&field.value) - 1 - from;
            let look = if field.has_number() { color } else { QUIET };
            grid.put(from, y, &cut(&field.note, room), ink(look));
        }
        Some(percent) => grid.bar(bar, y, places.bar, percent, color),
        None => {}
    }
    grid.right(end_of_number, y, &field.value, strong);
    let units = [unit_of(field), field.unit.clone()];
    let unit = units
        .iter()
        .find(|unit| !unit.is_empty() && width(unit) < places.unit);
    if let Some(unit) = unit {
        grid.put(end_of_number + 1, y, unit, quiet);
    }
}

/// Such as "Heat  68 °C normal". A word about the value needs room, but "hot" always stays. Gives the end.
fn draw_value(
    grid: &mut Grid,
    x: usize,
    y: usize,
    field: &Field,
    tone: Tone,
    name: usize,
    room: usize,
) -> usize {
    let (strong, quiet) = inks(field, tone);
    let name = name.max(width(&field.label) + 1);
    grid.put(x, y, &field.label, ink(color_of(field, tone)));
    let is_long = name + width_of(field) > room;
    let field = if is_long { &shorter(field) } else { field };
    let mut end = grid.put(x + name, y, &field.value, strong);
    if !field.unit.is_empty() {
        end = grid.put(end + 1, y, &unit_of(field), quiet);
    }
    if !field.note.is_empty() {
        end = grid.put(end + 1, y, &field.note, quiet);
    }
    end
}

/// Value, unit and note beside each other.
fn width_of(field: &Field) -> usize {
    let texts = [&*field.value, &unit_of(field), &field.note];
    let texts = texts.iter().filter(|text| !text.is_empty());
    texts.map(|text| width(text) + 1).sum::<usize>() - 1
}

/// Without its note, or "97° very hot" for "97 °C very hot".
fn shorter(field: &Field) -> Field {
    match is_hot(field) && !field.unit.is_empty() {
        true => Field {
            value: format!("{}°", field.value),
            unit: String::new(),
            ..field.clone()
        },
        false => Field {
            note: String::new(),
            ..field.clone()
        },
    }
}

fn is_hot(field: &Field) -> bool {
    field.is_high && field.note.ends_with("hot")
}

/// Heat, power, cost and fan. What the watts contain stands only where a machine has all the room.
fn values(one: &Machine, is_full: bool) -> impl Iterator<Item = Field> {
    let card = &one.card;
    let has_scope = is_full || card.power.value == DASH;
    let power = Field {
        note: if has_scope {
            card.power.note.clone()
        } else {
            String::new()
        },
        ..card.power.clone()
    };
    [
        Some(card.heat.clone()),
        Some(power),
        Some(card.cost.clone()),
        card.fan.clone(),
    ]
    .into_iter()
    .flatten()
}

/// What a machine says that sends nothing now, in whole sentences.
fn silence(one: &Machine, room: usize, lines: usize) -> Vec<(String, Style)> {
    if one.state.sign == Sign::Look {
        let first = words::UNFIT.split_inclusive('.').next().unwrap_or("");
        // The name stands right before the short ones.
        let short = |text: &str| text.replace("Its agent does", "Does");
        let texts = [
            words::UNFIT.into(),
            short(words::UNFIT),
            first.into(),
            short(first),
        ];
        let texts = texts.map(|text| wrap(&text, room));
        let text = texts.into_iter().find(|text| text.len() <= lines);
        return text
            .unwrap_or_default()
            .into_iter()
            .map(|line| (line, ink(WHITE)))
            .collect();
    }
    let mut all = Vec::new();
    for (index, (text, is_high)) in one.card.foot.iter().enumerate() {
        let color = match index {
            _ if *is_high => EMBER,
            0 => WHITE,
            _ => QUIET,
        };
        let text = wrap(text, room);
        if all.len() + text.len() <= lines {
            all.extend(text.into_iter().map(|line| (line, ink(color))));
        }
    }
    all
}

/// With fewer lines the only machine of a narrow window has one line about its models, as beside other machines.
const SHORT: usize = 15;

fn draw_full(grid: &mut Grid, y: usize, rows: usize, one: &Machine, graphs: &Graphs) {
    let (columns, card) = (grid.columns, &one.card);
    let (is_wide, tone) = (is_wide(columns), tone(one));
    let (room, edge) = (columns - 4, y + rows - 1);
    // In a wide window the graphs stand at the right, else below.
    let left = if is_wide { room * 11 / 20 } else { room };
    let unit = unit_of_size(columns);
    let places = Places {
        bar: left - 11 - unit,
        number: 6,
        unit,
    };
    for (index, field) in card.bars.iter().enumerate() {
        draw_field(grid, 2, y + 1 + index, field, tone, &places);
    }
    let mut line = y + 5 + usize::from(is_wide && rows >= 14);
    if card.is_silent {
        for (text, look) in silence(one, left, 4) {
            grid.put(2, line, &text, look);
            line += 1;
        }
    } else if is_wide {
        for field in values(one, true) {
            draw_value(grid, 2, line, &field, tone, 8, left);
            line += 1;
        }
    } else {
        draw_pair(grid, line, one);
        let cost = &card.cost;
        if cost.has_number() {
            let text = format!("{} {}", cost.value, unit_of(cost));
            grid.right(columns - 2, line + 1, &text, ink(QUIET));
        }
        if let Some(fan) = &card.fan {
            draw_value(grid, 2, line + 1, fan, tone, 5, room);
        }
        line += 2;
        // The same room for each machine, so that nothing below moves with the models.
        if rows < SHORT {
            models::draw_short(grid, 2, line, one);
            line += 1;
        } else {
            models::draw_list(grid, 2, line, room, one);
            line += models::LINES;
        }
    }
    // In a wide window the models stand below the values if all of them have room there, else above the graphs.
    let (below, above_graphs) = match is_wide {
        false => (0, 0),
        true if rows >= 20 => (models::LINES, 0),
        true => (0, models::LINES + usize::from(rows >= 16)),
    };
    let problem = match card.is_silent && one.state.sign == Sign::Look {
        true => "",
        false => &*card.problem,
    };
    let first = problem.split_inclusive('.').next().unwrap_or("");
    // One line about the models has no room for a server that needs somebody, and nothing else would say it.
    let wrong = models::wrong(one, &[String::new()], columns - 6);
    let from = put_edge(grid, edge, wrong.filter(|_| rows < SHORT && !is_wide));
    let has_room = |text: &&str| !text.is_empty() && from + width(text) + 2 <= columns - 2;
    let from = match [problem, first].into_iter().find(has_room) {
        Some(text) => grid.put(from, edge, &format!(" {text} "), ink(QUIET)) + 1,
        None => from,
    };

    // A line for the last gap, and in a narrow window three for the graphs.
    let gap = usize::from(rows >= if is_wide { 14 } else { 16 });
    let free = (edge - line).saturating_sub(if is_wide { below } else { gap + 3 });
    let above = usize::from(is_wide && rows >= 16);
    let mut parts: Vec<_> = card.parts.iter().collect();
    // It stands there already, or there is no room.
    if card.bars[3].kind == Kind::PageFile || above + parts.len() > free {
        parts.retain(|part| part.kind != Kind::PageFile);
    }
    // All of the watts or nothing.
    if !parts.is_empty() && above + parts.len() <= free {
        line += above;
        draw_parts(grid, 2, line, left, &parts, tone);
        line += parts.len();
    }
    let said = graphs
        .past
        .of(&one.id)
        .and_then(|lines| lines.gap(graphs.now_ms));
    let has_room =
        |(_, text): &(u64, String)| gap > 0 && line < edge - below && width(text) <= left;
    let said = said.filter(has_room);
    if let Some((_, text)) = &said {
        grid.put(2, line, text, ink(QUIET));
    }
    if below > 0 {
        line += usize::from(line < edge - below);
        models::draw_list(grid, 2, line, left, one);
    }
    let x = 2 + left + 2;
    if above_graphs > 0 {
        models::draw_list(grid, x, y + 1, room - left - 2, one);
    }
    let area = match is_wide {
        true => Area {
            x,
            y: y + 1 + above_graphs,
            columns: room - left - 2,
            rows: rows - 2 - above_graphs,
            edge,
            free: [from; 3],
        },
        false => Area {
            x: 2,
            y: line + gap,
            columns: room,
            rows: edge - line - gap,
            edge,
            free: [from; 3],
        },
    };
    draw_graphs(grid, graphs, one, area, true, said.is_some());
}

/// What is in the watts of a PC.
pub fn draw_parts(grid: &mut Grid, x: usize, y: usize, room: usize, parts: &[&Field], tone: Tone) {
    // "Graphics card (2)" and "1,185 W" beside each other.
    let widest = parts.iter().map(|part| width(&part.label)).max();
    let number = x + (widest.unwrap_or(0) + 8).clamp(22, 25);
    for (y, part) in (y..).zip(parts) {
        let look = ink(color_of(part, tone)).bold();
        let text = format!("{} {}", part.value, part.unit);
        let left = grid.right(number, y, text.trim_end(), look);
        grid.put(x, y, &cut(&part.label, left - x - 1), ink(QUIET));
        let note = cut(&part.note, x + room - number - 1);
        grid.put(number + 1, y, &note, ink(QUIET));
    }
}

/// The values stand at the right.
fn draw_right(grid: &mut Grid, y: usize, lines: usize, one: &Machine) {
    let room = right_of(grid.columns);
    let x = grid.columns - 2 - room;
    if one.card.is_silent {
        for (index, (text, look)) in silence(one, room, lines).iter().enumerate() {
            grid.put(x, y + index, text, *look);
        }
        return;
    }
    for (index, field) in values(one, false).take(lines).enumerate() {
        draw_value(grid, x, y + index, &field, tone(one), 6, room);
    }
}

fn right_of(columns: usize) -> usize {
    if columns >= 110 { 27 } else { 19 }
}

fn draw_normal(grid: &mut Grid, y: usize, rows: usize, one: &Machine, graphs: &Graphs) {
    let columns = grid.columns;
    let (unit, right) = (unit_of_size(columns), right_of(columns));
    // Name and number, the unit, a gap on each side of the graphs, and the values.
    let bar = (columns - 4 - 11 - unit - 4 - right) * 11 / 20;
    let places = Places {
        bar,
        number: 6,
        unit,
    };
    for (index, field) in one.card.bars.iter().enumerate() {
        draw_field(grid, 2, y + 1 + index, field, tone(one), &places);
    }
    let x = 2 + 11 + bar + unit + 2;
    let area = Area {
        x,
        y: y + 1,
        columns: columns - 2 - right - 2 - x,
        rows: 4,
        edge: y + rows - 1,
        // With 7 rows the models have a line of their own.
        free: if rows == 7 { [2; 3] } else { models::free(one) },
    };
    let end = draw_graphs(grid, graphs, one, area, false, false);
    match rows {
        7 => models::draw_line(grid, y + 5, one, 2 + 5 + bar + 6, x),
        _ => models::draw_edge(grid, y + 5, one, end),
    }
    draw_right(grid, y + 1, 4, one);
}

fn draw_small(grid: &mut Grid, y: usize, one: &Machine, graphs: &Graphs) {
    let columns = grid.columns;
    let right = right_of(columns);
    // With a gap.
    let graph = if columns >= 110 { 24 } else { 0 };
    // Name, bar and number twice, with a unit behind the second one, and a gap behind each.
    let bar = (columns - 4 - 12 - 23 - graph - right) / 2;
    let [first, second] = [(5, 0), (6, 10)].map(|(number, unit)| Places { bar, number, unit });
    for (index, field) in one.card.bars.iter().enumerate() {
        let (x, places) = match index {
            0 | 1 => (2, &first),
            _ => (2 + bar + 12, &second),
        };
        draw_field(grid, x, y + 1 + index % 2, field, tone(one), places);
    }
    let mut end = columns - 1;
    if graph > 0 {
        let area = Area {
            x: columns - 2 - right - graph,
            y: y + 1,
            columns: graph - 2,
            rows: 2,
            edge: y + 3,
            free: models::free(one),
        };
        end = draw_graphs(grid, graphs, one, area, false, false);
    }
    models::draw_edge(grid, y + 3, one, end);
    draw_right(grid, y + 1, 2, one);
}

fn draw_narrow(grid: &mut Grid, y: usize, has_models: bool, one: &Machine, graphs: &Graphs) {
    let room = grid.columns - 4;
    let places = Places {
        bar: room - 21,
        number: 6,
        unit: 10,
    };
    for (index, field) in one.card.bars.iter().enumerate() {
        draw_field(grid, 2, y + 1 + index, field, tone(one), &places);
    }
    if one.card.is_silent {
        for (index, (text, look)) in silence(one, room, 3).iter().enumerate() {
            grid.put(2, y + 5 + index, text, *look);
        }
        return;
    }
    draw_pair(grid, y + 5, one);
    let edge = y + 8 + usize::from(has_models);
    let mut from = 2;
    if has_models {
        models::draw_short(grid, 2, y + 6, one);
        from = put_edge(grid, edge, models::wrong(one, &[String::new()], room - 2));
    }
    let area = Area {
        x: 2,
        y: edge - 2,
        columns: room,
        rows: 2,
        edge,
        free: [from; 3],
    };
    draw_graphs(grid, graphs, one, area, false, false);
}

/// What the lower edge of a narrow window says about the models, and whether it is white. Gives the first place behind
/// it.
fn put_edge(grid: &mut Grid, edge: usize, text: Option<(String, bool)>) -> usize {
    text.map_or(2, |(text, is_bright)| {
        let look = ink(if is_bright { WHITE } else { QUIET });
        grid.put(2, edge, &format!(" {text} "), look) + 1
    })
}

/// Heat and power in one line of a narrow window.
fn draw_pair(grid: &mut Grid, y: usize, one: &Machine) {
    let (room, tone) = (grid.columns - 4, tone(one));
    let mut both = values(one, false).take(2).collect::<Vec<_>>();
    // First "normal" or "graphics card" goes, and then why there are no watts.
    for index in [0, 1] {
        if 5 + width_of(&both[0]) + 2 + 6 + width_of(&both[1]) + spare(&both[1]) > room {
            both[index] = shorter(&both[index]);
        }
    }
    let end = draw_value(grid, 2, y, &both[0], tone, 5, room);
    draw_value(grid, end + 2, y, &both[1], tone, 6, room);
}

fn draw_short(grid: &mut Grid, y: usize, plan: &Plan, fleet: &[Machine], machines: &[Machine]) {
    let columns = grid.columns;
    grid.frame(0, y, columns, plan.rows, FRAME, TILE);
    grid.put(2, y, " Machines ", ink(WHITE).bold());
    let each = if plan.has_models { 4 } else { 3 };
    if plan.has_models {
        put_edge(
            grid,
            y + plan.rows - 1,
            models::below(fleet, machines, columns - 6),
        );
    }
    for (y, one) in (y + 1..).step_by(each).zip(machines) {
        draw_sign(grid, y, each, one, TILE);
        if one.card.is_silent {
            draw_silence(grid, y, each - 1, one, fleet);
            continue;
        }
        draw_line(grid, y, one, fleet);
        for (index, field) in one.card.bars.iter().enumerate() {
            draw_half(grid, index, y + 1 + index / 2, field, tone(one));
        }
        if plan.has_models {
            models::draw_short(grid, 4, y + 3, one);
        }
    }
}

/// Name, state and as much as there is room for on the first line, and the rest below.
fn draw_silence(grid: &mut Grid, y: usize, lines: usize, one: &Machine, fleet: &[Machine]) {
    let end = grid.columns - 2;
    let x = grid.put(4, y, &name_of(one, fleet, 16), look_of_name(one));
    let x = grid.put(x + 1, y, &one.state.text(), ink(QUIET));
    let mut texts = silence(one, grid.columns - 6, lines);
    let first = texts.first().map_or(0, |(text, _)| width(text));
    if one.state.sign != Sign::Look && x + 2 + first <= end && !texts.is_empty() {
        let (text, look) = texts.remove(0);
        grid.right(end, y, &text, look);
    }
    // Bars without a value take the lines that are left.
    let bars = match one.state.sign {
        Sign::Look => 0,
        _ => 2 * 2.min(lines - texts.len()),
    };
    for (index, field) in one.card.bars.iter().take(bars).enumerate() {
        draw_half(grid, index, y + 1 + index / 2, field, tone(one));
    }
    for (y, (text, look)) in (y + 1 + bars / 2..).zip(texts) {
        grid.put(4, y, &text, look);
    }
}

/// Name, heat, watts and cost.
fn draw_line(grid: &mut Grid, y: usize, one: &Machine, fleet: &[Machine]) {
    let end = grid.columns - 2;
    let mut texts = Vec::new();
    for field in values(one, false)
        .take(3)
        .filter(|field| field.value != DASH)
    {
        let hot = if is_hot(&field) { &*field.note } else { "" };
        let text = format!("{} {} {hot}", field.value, unit_of(&field));
        let (strong, quiet) = inks(&field, tone(one));
        let look = if field.kind == Kind::Cost {
            quiet
        } else {
            strong
        };
        let text = text.trim_end().to_string();
        texts.push((width(&text) + spare(&field), text, look));
    }
    let is_stale = one.state.sign == Sign::Stale;
    if is_stale {
        texts.truncate(2);
        let text = one.state.text();
        texts.push((width(&text), text, ink(QUIET)));
    }
    // A name of 10 letters goes before a text does.
    let whole = name_of(one, fleet, 16);
    let name = loop {
        let size: usize = texts.iter().map(|(room, ..)| room + 2).sum();
        let room = end.saturating_sub(4 + size);
        // Without a text there is room for the name.
        if texts.is_empty() || room >= width(&whole).min(10) {
            break name_of(one, fleet, room.clamp(10, 16));
        }
        // The word "stale" goes last.
        texts.remove(texts.len() - if is_stale && texts.len() > 1 { 2 } else { 1 });
    };
    grid.put(4, y, &name, look_of_name(one));
    texts.iter().rev().fold(end, |x, (room, text, look)| {
        grid.right(x, y, text, *look);
        x - room - 2
    });
}

/// One of two beside each other. There is no room for a size, so it is a percent.
fn draw_half(grid: &mut Grid, index: usize, y: usize, field: &Field, tone: Tone) {
    let half = (grid.columns - 6) / 2;
    let x = 4 + index % 2 * (half + 1);
    if field.bar.is_some() || !field.has_number() && !field.note.is_empty() {
        let value = match field.bar.filter(|_| field.has_number()) {
            Some(percent) => words::percent(percent),
            None => field.value.clone(),
        };
        let field = Field {
            value,
            ..field.clone()
        };
        let places = Places {
            bar: half - 11,
            number: 5,
            unit: 0,
        };
        draw_field(grid, x, y, &field, tone, &places);
        return;
    }
    let from = grid.put(x, y, &field.label, ink(color_of(field, tone)).bold()) + 1;
    let from = from.max(x + 5);
    let text = format!("{} {}", field.value, field.unit);
    let text = cut(text.trim_end(), x + half - from);
    grid.put(from, y, &text, inks(field, tone).0);
}

/// The sign before a name, and the ground of its lines.
fn draw_sign(grid: &mut Grid, y: usize, rows: usize, one: &Machine, ground: Color) {
    let ground = if one.has_alert && rows > 1 {
        ALERT_TILE
    } else {
        ground
    };
    grid.fill(1, y, grid.columns - 2, rows, ground);
    match one.has_alert {
        true => grid.put(2, y, "▲", ink(EMBER)),
        false => grid.put(2, y, shape(one.state.sign), ink(ink_of_state(one))),
    };
}

/// Where the columns of a list end.
struct Columns {
    is_wide: bool,
    /// A very narrow one has the unit of the watts above them, so that a name has more room.
    is_small: bool,
    /// The room for a name.
    name: usize,
    /// How long a bar is. 0 if there is none.
    bar: usize,
    /// CPU, GPU and RAM.
    percents: [usize; 3],
    heat: Option<usize>,
    power: usize,
    /// In a narrow window it is the same as that of the power, and there is no cost.
    end: usize,
}

impl Columns {
    /// `widest` is the longest name.
    fn new(columns: usize, widest: usize) -> Self {
        let end = columns - 2;
        if !is_wide(columns) {
            let is_small = columns < 45;
            let (room, step) = if is_small { (6, 5) } else { (8, 6) };
            let heat = (columns >= 40).then_some(end - room);
            let last = end - room - if heat.is_some() { 4 } else { 0 };
            let first = last - 2 * step;
            return Self {
                is_wide: false,
                is_small,
                name: widest
                    .min(if is_small { 16 } else { 10 })
                    .min(first - step - if is_small { 4 } else { 5 }),
                bar: 0,
                percents: [first, last - step, last],
                heat,
                power: end,
                end,
            };
        }
        // "0.34 ¢/h est." and "1,535 W est.", each with a gap before it.
        let power = end - 14;
        let heat = power - 13;
        let last = heat - 5;
        let widest = widest.min(if columns >= 110 { 16 } else { 10 });
        // Three bars with their numbers.
        let bar = ((last - 4 - widest - 2 - 21) / 3 + 1).min(20);
        let bar = if bar >= 4 { bar } else { 0 };
        let step = bar + 7;
        let first = last - 2 * step;
        Self {
            is_wide: true,
            is_small: false,
            name: widest.min(first - 10 - bar),
            bar,
            percents: [first, last - step, last],
            heat: Some(heat),
            power,
            end,
        }
    }
}

/// If there is no room for all, those with an alert stay as far as they can, and the arrows scroll the others.
fn in_view(machines: &[Machine], room: usize, scrolled: usize) -> Vec<&Machine> {
    let alerts = machines.iter().filter(|one| one.has_alert).count();
    let fixed = if alerts < room { alerts } else { 0 };
    let first = scrolled.min(machines.len().saturating_sub(room));
    let mut others = 0;
    let is_shown = |one: &&Machine| {
        let is_fixed = fixed > 0 && one.has_alert;
        others += usize::from(!is_fixed);
        is_fixed || (first + 1..=first + room - fixed).contains(&others)
    };
    machines.iter().filter(is_shown).collect()
}

fn draw_list(
    grid: &mut Grid,
    y: usize,
    rows: usize,
    fleet: &[Machine],
    machines: &[Machine],
    scrolled: usize,
) {
    let (columns, room) = (grid.columns, rows - 3);
    grid.frame(0, y, columns, rows, FRAME, TILE);
    grid.put(2, y, " Machines ", ink(WHITE).bold());
    grid.fill(1, y + 1, columns - 2, 1, HEAD);
    let hidden = machines.len().saturating_sub(room);
    if hidden > 0 {
        let text = format!(" {hidden} more, ↑↓ ");
        grid.right(columns - 2, y + rows - 1, &text, ink(QUIET));
    }

    let widest = machines.iter().map(|one| width(&one.name)).max();
    let at = Columns::new(columns, widest.unwrap_or(0));
    let strong = ink(WHITE).bold();
    for (end, label) in at.percents.iter().zip(["CPU", "GPU", "RAM"]) {
        grid.right(*end, y + 1, label, strong);
    }
    if let Some(heat) = at.heat {
        grid.right(heat, y + 1, if at.is_wide { "Heat" } else { "°C" }, strong);
    }
    let label = if at.is_small { "W" } else { "Power" };
    grid.right(at.power, y + 1, label, strong);
    let shown = in_view(machines, room, scrolled);
    let mut guesses = shown.iter().filter(|one| one.card.power.is_estimated);
    if at.is_wide {
        grid.right(at.end, y + 1, "Cost", strong);
    } else if guesses.clone().any(|one| one.card.is_mac) {
        grid.right(at.end, y, " power est. ", ink(QUIET));
    } else if guesses.next().is_some() {
        grid.right(at.end, y, " power of PCs est. ", ink(QUIET));
    }
    for (index, one) in shown.into_iter().enumerate() {
        let y = y + 2 + index;
        draw_sign(grid, y, 1, one, if index % 2 == 0 { TILE } else { STRIPE });
        draw_row(grid, y, one, fleet, &at);
    }
}

fn draw_row(grid: &mut Grid, y: usize, one: &Machine, fleet: &[Machine], at: &Columns) {
    let (card, tone, end) = (&one.card, tone(one), at.end);
    let look = match card.is_silent && !one.has_alert {
        true => ink(QUIET).bold(),
        false => look_of_name(one),
    };
    grid.put(4, y, &name_of(one, fleet, at.name), look);
    if card.is_silent {
        let word = [(one.state.text(), ink(QUIET))].into_iter();
        let foot = card.foot.iter().map(|(text, is_high)| {
            let color = if *is_high { EMBER } else { QUIET };
            (text.clone(), ink(color))
        });
        word.chain(foot).fold(4 + at.name + 2, |x, (text, look)| {
            match x + width(&text) <= end {
                true => grid.put(x, y, &text, look) + 2,
                false => x,
            }
        });
        return;
    }
    for (end, field) in at.percents.iter().zip(&card.bars) {
        let (mut look, _) = inks(field, tone);
        let Some(percent) = field.bar.filter(|_| field.has_number()) else {
            let word = if field.value == NONE { NONE } else { DASH };
            grid.right(*end, y, word, look);
            continue;
        };
        let color = color_of(field, tone);
        if at.bar > 0 {
            grid.bar(end - 5 - at.bar, y, at.bar, percent, color);
        } else if !at.is_wide && !at.is_small {
            // One small block, and the number in the color of its bar.
            let level = (percent / 100.0 * 8.0).clamp(0.0, 7.0) as usize;
            let block = BLOCKS[level];
            grid.put(end - 5, y, block, ink(color));
            look = ink(color).bold();
        }
        grid.right(*end, y, &words::percent(percent), look);
    }
    let is_stale = one.state.sign == Sign::Stale;
    if is_stale && !at.is_wide {
        // The word goes before the age.
        let age = one.state.age.clone().unwrap_or_default();
        let texts = [one.state.text(), age];
        let has_room = |text: &&String| at.percents[2] + 1 + width(text) <= end;
        if let Some(text) = texts.iter().find(has_room) {
            grid.right(end, y, text, ink(QUIET));
        }
        return;
    }
    if let Some(heat) = at.heat {
        let (look, quiet) = inks(&card.heat, tone);
        let has_sign = at.is_wide && card.heat.unit == "°C";
        let x = grid.right(heat, y, if has_sign { "°" } else { "" }, quiet);
        // A Mac can have only a word. "hot" always has room, also for "very hot", and "normal" never.
        let word = match card.heat.value.ends_with("hot") {
            true => "hot",
            false => &card.heat.value,
        };
        let has_room = width(word) < heat - at.percents[2];
        grid.right(x, y, if has_room { word } else { DASH }, look);
    }
    if is_stale {
        let text = one.state.text();
        let has_room = width(&text) < at.power - at.heat.unwrap_or(0);
        let end = if has_room { at.power } else { end };
        grid.right(end, y, &text, ink(QUIET));
        return;
    }
    let left = at.heat.unwrap_or(at.percents[2]);
    draw_number(grid, y, &card.power, tone, left, at.power, at);
    if at.is_wide {
        draw_number(grid, y, &card.cost, tone, at.power, end, at);
    }
}

/// The watts or the cost, between the end of the column before and that of its own. The unit goes before it would
/// touch another number.
fn draw_number(
    grid: &mut Grid,
    y: usize,
    field: &Field,
    tone: Tone,
    from: usize,
    end: usize,
    at: &Columns,
) {
    let (look, quiet) = inks(field, tone);
    let unit = match field.kind {
        // The numbers stand below each other.
        Kind::Power if at.is_wide => format!(" {:<6}", unit_of(field)),
        _ if at.is_wide => format!(" {}", unit_of(field)),
        _ if at.is_small => String::new(),
        _ => format!(" {}", field.unit),
    };
    let units = [unit, format!(" {}", field.unit), String::new()];
    let has_room = |unit: &&String| from + width(&field.value) + width(unit) < end;
    let unit = units.iter().find(has_room);
    let unit = unit.filter(|_| field.has_number());
    let x = grid.right(end, y, unit.map_or("", |unit| unit), quiet);
    grid.right(x, y, &field.value, look);
}
