//! The machines in `watch`, in the largest of several forms that has room for all of them.
//!
//! The heights depend only on the window and on the number of machines, never on what the machines send, so nothing
//! jumps.

use super::card::{DASH, Field, Kind, NONE};
use super::cells::{Grid, Style, cut, cut_front, ink, width, wrap};
use super::colors::*;
use super::layout::is_wide;
use super::line::shape;
use super::shown::{Machine, Sign};
use super::words;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Form {
    /// Everything on lines of its own. Only for one machine, because the numbers of more stand better beside each
    /// other.
    Full,
    /// Four bars, and the other values beside them or in one line below.
    Normal,
    /// Bars in pairs, only in a wide window.
    Small,
    /// All in one frame, only in a narrow window. With five lines each bar has its own, with three they stand in pairs.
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
    let mut forms = if is_wide {
        vec![
            (Form::Full, 11),
            (Form::Normal, 6 * count),
            (Form::Small, 4 * count),
        ]
    } else {
        // A PC alone also has room for what is in its watts.
        let is_pc = matches!(machines, [one] if !one.card.is_mac);
        vec![
            (Form::Full, if is_pc { 14 } else { 10 }),
            (Form::Full, 10),
            (Form::Normal, 7 * count),
            (Form::Short, 5 * count + 2),
            (Form::Short, 3 * count + 2),
        ]
    };
    forms.retain(|(form, _)| *form != Form::Full || count == 1);
    let has_room = |(_, rows): &(Form, usize)| *rows <= room;
    let (form, rows) = forms
        .into_iter()
        .find(has_room)
        .unwrap_or((Form::List, room.min(count + 3)));
    Plan { sums, form, rows }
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

/// `machines` are those of the `fleet` that are shown.
pub fn draw(
    grid: &mut Grid,
    y: usize,
    plan: &Plan,
    fleet: &[Machine],
    machines: &[Machine],
    scrolled: usize,
) {
    match plan.form {
        Form::Short => return draw_short(grid, y, plan.rows, fleet, machines),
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
            Form::Full => draw_full(grid, y, each, one),
            Form::Normal if is_wide => draw_normal(grid, y, one),
            Form::Normal => draw_narrow(grid, y, one),
            _ => draw_small(grid, y, one),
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
enum Tone {
    New,
    /// They are old, or there is none.
    Gray,
    /// The same, but a high one stays orange. Only an alert does that.
    Alert,
}

fn tone(one: &Machine) -> Tone {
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
        Kind::Vram => MEMORY.on(WHITE, 0.78),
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
    if size > 0 && right >= left + size + 2 {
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
    let has_room = |text: &&str| !text.is_empty() && left + width(text) + 4 <= right;
    if let Some(text) = [&*all.join(", "), &short].into_iter().find(has_room) {
        grid.put(left + 1, y, &format!(" {text} "), ink(QUIET));
    }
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
            // Only bars that stand alone have room for a word.
            if width(&field.note) + 2 <= places.bar {
                let full = (places.bar as f64 * percent.clamp(0.0, 100.0) / 100.0) as usize;
                let on_it = full.saturating_sub(1).min(field.note.len());
                let (on_it, behind) = field.note.split_at(on_it);
                let word = ink(PAGE).on(color).reversed();
                let x = grid.put(bar + 1, y, on_it, word.bold().over());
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

fn draw_full(grid: &mut Grid, y: usize, rows: usize, one: &Machine) {
    let (columns, card) = (grid.columns, &one.card);
    let (is_wide, tone) = (is_wide(columns), tone(one));
    let room = columns - 4;
    let unit = unit_of_size(columns);
    let places = Places {
        bar: room - 11 - unit,
        number: 6,
        unit,
    };
    for (index, field) in card.bars.iter().enumerate() {
        draw_field(grid, 2, y + 1 + index, field, tone, &places);
    }
    let line = y + 5 + usize::from(is_wide);
    if card.is_silent {
        for (index, (text, look)) in silence(one, room, 4).iter().enumerate() {
            grid.put(2, line + index, text, *look);
        }
    } else {
        for (index, field) in values(one, true).enumerate() {
            draw_value(
                grid,
                2,
                line + index,
                &field,
                tone,
                8,
                if is_wide { 34 } else { room },
            );
        }
    }
    let mut parts: Vec<_> = card.parts.iter().collect();
    // It stands there already, or there is no room.
    if card.bars[3].kind == Kind::PageFile || parts.len() > 4 {
        parts.retain(|part| part.kind != Kind::PageFile);
    }
    // All of the watts or nothing.
    let has_room = is_wide || rows > 10;
    if has_room && parts.len() <= 4 {
        let (x, line) = match is_wide {
            true => (38, line),
            false => (2, y + rows - 1 - parts.len()),
        };
        // "Graphics card (2)" and "1,185 W" beside each other.
        let widest = parts.iter().map(|part| width(&part.label)).max();
        let end = x + (widest.unwrap_or(0) + 8).clamp(22, 25);
        for (index, part) in parts.into_iter().enumerate() {
            let line = line + index;
            let look = ink(color_of(part, tone)).bold();
            let number = format!("{} {}", part.value, part.unit);
            let left = grid.right(end, line, number.trim_end(), look);
            grid.put(x, line, &cut(&part.label, left - 1 - x), ink(QUIET));
            grid.put(
                end + 1,
                line,
                &cut(&part.note, columns - 2 - end - 1),
                ink(QUIET),
            );
        }
    }
    if one.state.sign != Sign::Look || !card.is_silent {
        let first = card.problem.split_inclusive('.').next().unwrap_or("");
        let has_room = |text: &&str| !text.is_empty() && width(text) + 2 <= room;
        if let Some(text) = [&*card.problem, first].into_iter().find(has_room) {
            grid.put(2, y + rows - 1, &format!(" {text} "), ink(QUIET));
        }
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

fn draw_normal(grid: &mut Grid, y: usize, one: &Machine) {
    let columns = grid.columns;
    let unit = unit_of_size(columns);
    let places = Places {
        bar: columns - 4 - 11 - unit - 2 - right_of(columns),
        number: 6,
        unit,
    };
    for (index, field) in one.card.bars.iter().enumerate() {
        draw_field(grid, 2, y + 1 + index, field, tone(one), &places);
    }
    draw_right(grid, y + 1, 4, one);
}

fn draw_small(grid: &mut Grid, y: usize, one: &Machine) {
    let columns = grid.columns;
    // Name, bar and number twice, with a unit behind the second one, and a gap behind each.
    let bar = (columns - 4 - 12 - 23 - right_of(columns)) / 2;
    let [first, second] = [(5, 0), (6, 10)].map(|(number, unit)| Places { bar, number, unit });
    for (index, field) in one.card.bars.iter().enumerate() {
        let (x, places) = match index {
            0 | 1 => (2, &first),
            _ => (2 + bar + 12, &second),
        };
        draw_field(grid, x, y + 1 + index % 2, field, tone(one), places);
    }
    draw_right(grid, y + 1, 2, one);
}

fn draw_narrow(grid: &mut Grid, y: usize, one: &Machine) {
    let (columns, tone) = (grid.columns, tone(one));
    let room = columns - 4;
    let places = Places {
        bar: room - 21,
        number: 6,
        unit: 10,
    };
    for (index, field) in one.card.bars.iter().enumerate() {
        draw_field(grid, 2, y + 1 + index, field, tone, &places);
    }
    let line = y + 5;
    if one.card.is_silent {
        let mut x = 2;
        // All in one line, as far as there is room.
        let lines = if one.state.sign == Sign::Look { 1 } else { 4 };
        for (text, look) in silence(one, room, lines) {
            if x + width(&text) <= columns - 2 {
                x = grid.put(x, line, &text, look) + 2;
            }
        }
        return;
    }
    let mut both = values(one, false).take(2).collect::<Vec<_>>();
    // First "normal" or "graphics card" goes, and then why there are no watts.
    for index in [0, 1] {
        if 5 + width_of(&both[0]) + 2 + 6 + width_of(&both[1]) > room {
            both[index] = shorter(&both[index]);
        }
    }
    let end = draw_value(grid, 2, line, &both[0], tone, 5, room);
    draw_value(grid, end + 2, line, &both[1], tone, 6, room);
}

fn draw_short(grid: &mut Grid, y: usize, rows: usize, fleet: &[Machine], machines: &[Machine]) {
    let columns = grid.columns;
    grid.frame(0, y, columns, rows, FRAME, TILE);
    grid.put(2, y, " Machines ", ink(WHITE).bold());
    let each = (rows - 2) / machines.len();
    let places = Places {
        bar: columns - 27,
        number: 6,
        unit: 10,
    };
    for (index, one) in machines.iter().enumerate() {
        let (y, tone) = (y + 1 + each * index, tone(one));
        draw_sign(grid, y, each, one, TILE);
        let texts = match one.card.is_silent {
            true => draw_silence(grid, y, one, fleet),
            false => {
                draw_line(grid, y, one, fleet);
                vec![]
            }
        };
        // What has no room beside the name takes the place of the last bars.
        let bars = match one.state.sign {
            Sign::Look if one.card.is_silent => 0,
            _ if each == 5 => 4 - texts.len(),
            _ if one.card.is_silent => 0,
            _ => 4,
        };
        for (line, (text, look)) in texts.iter().enumerate() {
            let above = if each == 5 { bars } else { 0 };
            grid.put(4, y + 1 + above + line, text, *look);
        }
        for (index, field) in one.card.bars.iter().take(bars).enumerate() {
            match each {
                5 => draw_field(grid, 4, y + 1 + index, field, tone, &places),
                _ => draw_half(grid, index, y + 1 + index / 2, field, tone),
            }
        }
    }
}

/// Name, state and as much as there is room for on the first line. Gives the rest.
fn draw_silence(
    grid: &mut Grid,
    y: usize,
    one: &Machine,
    fleet: &[Machine],
) -> Vec<(String, Style)> {
    let end = grid.columns - 2;
    let x = grid.put(4, y, &name_of(one, fleet, 16), look_of_name(one));
    let x = grid.put(x + 1, y, &one.state.text(), ink(QUIET));
    let mut texts = silence(one, grid.columns - 6, 2);
    let first = texts.first().map_or(0, |(text, _)| width(text));
    if one.state.sign != Sign::Look && x + 2 + first <= end && !texts.is_empty() {
        let (text, look) = texts.remove(0);
        grid.right(end, y, &text, look);
    }
    texts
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
        texts.push((text.trim_end().to_string(), look));
    }
    let is_stale = one.state.sign == Sign::Stale;
    if is_stale {
        texts.truncate(2);
        texts.push((one.state.text(), ink(QUIET)));
    }
    let names = [16, 10].map(|room| name_of(one, fleet, room));
    let name = loop {
        let size: usize = texts.iter().map(|(text, _)| width(text) + 2).sum();
        let has_room = |name: &&String| 4 + width(name) + size <= end;
        // Without a text there is room for the name.
        match names.iter().find(has_room) {
            Some(name) => break name,
            None if texts.is_empty() => break &names[1],
            // The word "stale" goes last.
            None => texts.remove(texts.len() - if is_stale && texts.len() > 1 { 2 } else { 1 }),
        };
    };
    grid.put(4, y, name, look_of_name(one));
    texts
        .iter()
        .rev()
        .fold(end, |x, (text, look)| grid.right(x, y, text, *look) - 2);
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
            let block = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"][level];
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
