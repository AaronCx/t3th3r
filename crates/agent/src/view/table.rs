//! The programs in `watch`: the list below the machines, and in a wide window the details of one at its right.

use super::card;
use super::cells::{Behind, Grid, cut, ink, width, wrap};
use super::colors::*;
use super::machines::{Graphs, draw_parts, name_of, tone};
use super::past;
use super::programs::{self, Choice, Details, List, Row, Sort};
use super::shown::Machine;
use super::words;
use t3th3r_proto::api::Devices;

/// What stands below the machines.
pub struct Table<'a> {
    pub all: &'a Devices,
    /// Those of `all`.
    pub fleet: &'a [Machine],
    pub list: &'a List,
    pub is_hidden: bool,
    /// How many rows stand above the first one that is visible.
    pub scrolled: usize,
    /// The machine says already what is in its watts.
    pub has_power: bool,
}

/// How many programs are visible, between the head and the lower edge.
pub fn room(rows: usize) -> usize {
    rows.saturating_sub(3)
}

/// Whether the details have room beside the list.
pub fn has_details(columns: usize, rows: usize, list: &List) -> bool {
    columns >= 117 && rows >= 10 && !list.rows.is_empty()
}

impl Table<'_> {
    pub fn draw(&self, grid: &mut Grid, y: usize, rows: usize, graphs: &Graphs) {
        let columns = grid.columns;
        let has_details = has_details(columns, rows, self.list);
        // Longer rows are harder to read, so a very wide window gives the rest to the details.
        let beside = if has_details {
            columns.saturating_sub(120).max(40)
        } else {
            0
        };
        self.draw_list(grid, y, columns - beside, rows, has_details);
        let choice = self.list.program.as_ref().filter(|_| has_details);
        if let Some(choice) = choice {
            self.draw_details(grid, columns - beside, y, rows, choice, graphs);
        }
    }

    /// The name of a machine in so much room.
    fn name(&self, id: &str, room: usize) -> String {
        let one = self.fleet.iter().find(|one| one.id == id);
        one.map_or(String::new(), |one| name_of(one, self.fleet, room))
    }

    /// All and each machine with a list. The numbers go first, then the names of the others. Gives the end.
    fn draw_tabs(&self, grid: &mut Grid, x: usize, y: usize, end: usize) -> usize {
        let List {
            tab, tabs, count, ..
        } = self.list;
        if tabs.is_empty() {
            return x;
        }
        // 0 is the place of all.
        let own = tabs.iter().position(|(id, _)| tab.as_ref() == Some(id));
        let own = own.map_or(0, |place| place + 1);
        let all = [("All".to_string(), Some(*count))].into_iter();
        let all: Vec<_> = all
            .chain(tabs.iter().map(|(id, count)| (self.name(id, 16), *count)))
            .collect();
        let long = |(name, count): &(String, Option<usize>)| match count.filter(|count| *count > 0)
        {
            Some(count) => format!(" {name} {count} "),
            None => format!(" {name} "),
        };
        let alone = match own {
            0 => long(&all[0]),
            own => format!(" {}, {own} of {} ", all[own].0, tabs.len()),
        };
        let numbered = all.iter().map(long).enumerate().collect();
        let short = all.iter().map(|(name, _)| format!(" {name} ")).enumerate();
        let forms: [Vec<_>; 3] = [numbered, short.collect(), vec![(own, alone)]];
        let has_room = |form: &&Vec<(usize, String)>| {
            x + 1 + form.iter().map(|(_, text)| width(text)).sum::<usize>() <= end
        };
        let Some(form) = forms.iter().find(has_room) else {
            return x;
        };
        form.iter().fold(x + 1, |x, (index, text)| {
            let look = match *index == own {
                true => ink(WHITE).on(HEAD).bold().reversed(),
                false => ink(QUIET),
            };
            grid.put(x, y, text, look)
        })
    }

    fn draw_list(&self, grid: &mut Grid, y: usize, columns: usize, rows: usize, is_marked: bool) {
        let list = self.list;
        let (end, edge) = (columns - 2, y + rows - 1);
        grid.frame(0, y, columns, rows, BLUE, PANEL);
        let left = grid.put(2, y, " Programs ", ink(LINK).bold());
        let left = self.draw_tabs(grid, left, y, end);
        let name = |id: &str| self.name(id, 16);
        if list.rows.is_empty() {
            let mut line = y + 1;
            for note in &list.notes {
                let lines = wrap(&note.text(name), columns - 4);
                if line + lines.len() <= edge {
                    for text in lines {
                        grid.put(2, line, &text, ink(QUIET));
                        line += 1;
                    }
                }
            }
            return;
        }
        let largest = " the largest, not all ";
        if left + width(largest) <= end {
            grid.right(end, y, largest, ink(QUIET));
        }
        // Longer rows are harder to read.
        let at = ListColumns::new(columns.min(120), self);
        grid.fill(1, y + 1, columns - 2, 1, HEAD);
        at.draw_head(grid, y + 1, list.sort);
        let room = room(rows);
        let last = list.rows.len().saturating_sub(room);
        let first = self.scrolled.min(last);
        for (index, row) in list.rows.iter().enumerate().skip(first).take(room) {
            let is_chosen = is_marked && list.is_there && index == list.place;
            let ground = match (index - first) % 2 {
                _ if is_chosen => CHOSEN_ROW,
                0 => PANEL,
                _ => STRIPE,
            };
            self.draw_row(grid, y + 2 + index - first, columns, &at, row, ground);
        }
        let mut free = end;
        if last > 0 {
            let text = format!(" {}–{} of {} ", first + 1, first + room, list.rows.len());
            free = grid.right(end, edge, &text, ink(QUIET)) - 1;
        }
        if !at.is_wide {
            return;
        }
        // A machine that sends nothing says so itself.
        let notes: Vec<_> = list.notes.iter().filter(|note| !note.is_silent).collect();
        let long: Vec<_> = notes.iter().map(|note| note.text(name)).collect();
        let short: Vec<_> = notes.iter().map(|note| note.short(name)).collect();
        let mut texts = vec![long.join(" "), short.join(" ─ ")];
        texts.extend(short);
        let has_room = |text: &&String| !text.is_empty() && 2 + width(text) + 4 <= free;
        if let Some(text) = texts.iter().find(has_room) {
            grid.put(2, edge, &format!(" {text} "), ink(QUIET));
        }
    }

    fn draw_row(
        &self,
        grid: &mut Grid,
        y: usize,
        columns: usize,
        at: &ListColumns,
        row: &Row,
        ground: Color,
    ) {
        let is_chosen = ground == CHOSEN_ROW;
        let look = |color: Color| match () {
            () if is_chosen => ink(WHITE).on(ground).bold().reversed(),
            () if row.is_old => ink(QUIET),
            () => ink(color),
        };
        grid.fill(1, y, columns - 2, 1, ground);
        if is_chosen {
            grid.put(1, y, &" ".repeat(columns - 2), look(WHITE));
        }
        let sign = if is_chosen { "▶ " } else { "" };
        let label = cut(&row.label, at.machine - 3 - width(sign));
        let color = if self.is_hidden { QUIET } else { WHITE };
        grid.put(2, y, &format!("{sign}{label}"), look(color));
        if at.name > 0 {
            let name = self.name(&row.program.device, at.name);
            grid.put(at.machine, y, &name, look(CYAN));
        }
        let bars = [(at.cpu - 5, CPU), (at.memory - 9, MEMORY)];
        for ((end, color), percent) in bars.into_iter().zip(row.bars) {
            let color = match () {
                () if is_chosen => WHITE,
                () if row.is_old => QUIET,
                () => color,
            };
            grid.bar_with(end - at.bar, y, at.bar, percent, color, Behind::Nothing);
        }
        grid.right(at.cpu, y, &row.cpu, look(WHITE));
        let (value, unit) = &row.size;
        let unit = spaced(unit);
        let quiet = if is_chosen {
            ink(WHITE).on(ground).reversed()
        } else {
            ink(QUIET)
        };
        let x = grid.right(at.memory, y, &unit, quiet);
        // An agent can say a size that no computer has.
        grid.right(x, y, &cut(value, 8 - width(&unit)), look(WHITE));
    }

    fn draw_details(
        &self,
        grid: &mut Grid,
        x: usize,
        y: usize,
        rows: usize,
        choice: &Choice,
        graphs: &Graphs,
    ) {
        let both = self.all.devices.iter().zip(self.fleet);
        let Some((device, one)) = both.into_iter().find(|(one, _)| one.id == choice.device) else {
            return;
        };
        let lines = graphs.past.of(&one.id);
        let Details {
            label,
            cpu,
            ram,
            texts,
        } = programs::details(
            choice,
            device,
            one,
            lines,
            self.all,
            graphs.now_ms,
            self.is_hidden || self.list.is_secret(&one.id),
        );
        let columns = grid.columns - x;
        let (left, end, edge) = (x + 2, x + columns - 2, y + rows - 1);
        let room = columns - 4;
        grid.frame(x, y, columns, rows, BLUE, PANEL);
        grid.put(
            left,
            y,
            &format!(" {} ", cut(&label, room - 2)),
            ink(LINK).bold(),
        );
        let color_of = |color| if one.card.is_old { QUIET } else { color };
        let strong = ink(color_of(WHITE)).bold();
        grid.put(left, y + 1, &name_of(one, self.fleet, room), strong);
        for (line, name, color, part) in [(y + 2, "CPU", CPU, cpu), (y + 3, "RAM", MEMORY, ram)] {
            let color = color_of(color);
            grid.put(left, line, name, ink(color).bold());
            // "99.9 of 99.9 GB" and a gap.
            let bar = columns - 25;
            grid.bar_with(
                left + 5,
                line,
                bar,
                part.percent,
                color,
                Behind::Dots(part.rest),
            );
            let unit = spaced(&part.unit);
            let has_room = width(&part.value) + width(&unit) <= 15;
            let unit = if has_room { &unit } else { "" };
            let x = grid.right(end, line, unit, ink(QUIET));
            grid.right(x, line, &cut(&part.value, 15), strong);
        }

        let watts = &one.card.power;
        let whole = card::whole_mac(device);
        let parts = if one.card.is_mac {
            &whole
        } else {
            &one.card.parts
        };
        let parts: Vec<_> = parts.iter().collect();
        let is_refused = lines.is_some_and(|lines| lines.is_refused);
        let pieces = lines.filter(|_| !is_refused);
        let pieces = pieces.map_or(&[][..], |lines| &lines.kinds[2]);
        let highest = past::highest(pieces);
        let values = past::averages(pieces, graphs.now_ms, room);
        let values: Vec<_> = values
            .iter()
            .map(|value| Some((*value)? / highest))
            .collect();
        let has_graph = values.iter().any(Option::is_some);
        let gap = lines.filter(|_| has_graph);
        let gap = gap.and_then(|lines| lines.gap(graphs.now_ms));
        // A line between them, the parts, and at least two lines for the graph.
        let power = 1 + parts.len() + usize::from(gap.is_some()) + 2;
        let mut free = rows - 5;
        let has_power = !self.has_power && watts.has_number() && rows >= 14 && power < free;
        free -= if has_power { power } else { 0 };
        let mut line = y + 4;
        // One without room makes place for a shorter one.
        for text in texts {
            let lines = wrap(&text, room);
            if lines.len() <= free {
                free -= lines.len();
                for text in lines {
                    grid.put(left, line, &text, ink(QUIET));
                    line += 1;
                }
            }
        }
        if !has_power {
            return;
        }
        line += usize::from(free > 2 && rows > 20);
        let across = format!("├{}┤", "─".repeat(columns - 2));
        grid.put(x, line, &across, ink(BLUE).over());
        let est = if watts.is_estimated { " est." } else { "" };
        let title = format!(
            " {}, power {} {}{est} ",
            name_of(one, self.fleet, 12),
            watts.value,
            watts.unit
        );
        grid.put(left, line, &cut(&title, room), strong);
        draw_parts(grid, left, line + 1, room, &parts, tone(one));
        line += 1 + parts.len();
        if is_refused {
            grid.right(end, edge, " no graph ", ink(QUIET));
        }
        let Some(newest) = past::newest(pieces).filter(|_| has_graph) else {
            return;
        };
        if let Some((_, text)) = &gap {
            grid.put(left, edge - 1, &cut(text, room), ink(QUIET));
        }
        let high = edge - line - usize::from(gap.is_some());
        grid.graph(left, line, high, &values, POWER);
        let title = cut(&format!(" Power, 0–{} W ", words::whole(highest)), room);
        let free = grid.put(left, edge, &title, ink(POWER));
        let caption = format!(" {} ", past::caption(newest, one.seen_ms, graphs.now_ms));
        if free + width(&caption) < end {
            grid.right(end, edge, &caption, ink(QUIET));
        }
    }
}

/// A unit behind its number, if there is one.
fn spaced(unit: &str) -> String {
    match unit {
        "" => String::new(),
        _ => format!(" {unit}"),
    }
}

/// Where the columns of the list end, or where a name begins.
struct ListColumns {
    /// With bars.
    is_wide: bool,
    machine: usize,
    /// The room for the name of a machine. 0 if there is no such column.
    name: usize,
    cpu: usize,
    memory: usize,
    /// How long a bar is.
    bar: usize,
}

impl ListColumns {
    fn new(columns: usize, table: &Table) -> Self {
        let is_wide = columns >= 70;
        let has_machine = table.list.tab.is_none() && table.fleet.len() > 1;
        // Also those without a list, so that nothing moves when one goes away.
        let widest = table.fleet.iter().map(|one| width(&one.name)).max();
        let most = if is_wide { 16 } else { 10 };
        // The word "Machine" needs 7, and there is a gap behind a name.
        let name = if has_machine {
            widest.unwrap_or(0).clamp(7, most) + 2
        } else {
            0
        };
        let bar = if is_wide {
            ((columns - 44 - name) / 2).clamp(8, 40)
        } else {
            0
        };
        let memory = columns - 2;
        let cpu = if is_wide {
            memory - 9 - bar - 2
        } else {
            memory - 10
        };
        let end = cpu - 5 - bar;
        let machine = (end - name).max(13);
        Self {
            is_wide,
            machine,
            name: if has_machine { end - machine - 2 } else { 0 },
            cpu,
            memory,
            bar,
        }
    }

    fn draw_head(&self, grid: &mut Grid, y: usize, sort: Sort) {
        let head = |own: Sort, text: &str| match own == sort {
            true if own == Sort::Name => (format!("▲ {text}"), ink(SORTED).bold()),
            true => (format!("▼ {text}"), ink(SORTED).bold()),
            false => (text.to_string(), ink(WHITE).bold()),
        };
        let (text, look) = head(Sort::Name, "Program");
        grid.put(2, y, &text, look);
        if self.name > 0 {
            grid.put(self.machine, y, "Machine", ink(WHITE).bold());
        }
        let columns = [
            (self.cpu, Sort::Cpu, "CPU"),
            (self.memory, Sort::Memory, "Memory"),
        ];
        for (end, own, text) in columns {
            let (text, look) = head(own, text);
            grid.right(end, y, &text, look);
        }
    }
}
