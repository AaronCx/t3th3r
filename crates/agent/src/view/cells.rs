//! The cells of a terminal: how many a text needs, what is left of it in less room, and a grid of them, which is one
//! picture. `changes` makes the codes out of it, and only here.

use super::colors::{Color, Colors, OF_GRAPH, WHITE};
use super::schemes::Scheme;
use super::words;
use unicode_width::UnicodeWidthChar;

/// Letter by letter. A terminal can draw two of them as one sign, such as an emoji and its skin tone. Then this is
/// too much, and the line only leaves some room. It is too little in tmux 3.6a for some rare and new marks.
pub fn width(text: &str) -> usize {
    text.chars().map(cells).sum()
}

fn cells(letter: char) -> usize {
    match letter {
        // Hands and people that are wider in tmux than in the table of Unicode.
        '\u{261d}' | '\u{26f9}' | '\u{270c}' | '\u{270d}' => 2,
        '\u{1f3cb}' | '\u{1f3cc}' | '\u{1f574}' | '\u{1f575}' | '\u{1f590}' => 2,
        _ => letter.width().unwrap_or(0),
    }
}

/// Cut by cells and not by letters. What the hub adds to a second machine with the same name stays.
pub fn cut(name: &str, room: usize) -> String {
    if width(name) <= room {
        return name.into();
    }
    let (text, number) = words::split(name);
    let mut left = room.saturating_sub(1 + width(number));
    // A letter without a width belongs to the one before it.
    let has_room = |letter: &char| {
        let is_in = cells(*letter) <= left;
        left = left.saturating_sub(cells(*letter));
        is_in
    };
    let shown: String = text.chars().take_while(has_room).collect();
    let of_flag = |letter: &char| is_of_flag(*letter);
    let is_half = text[shown.len()..].starts_with(is_of_flag)
        && shown.chars().rev().take_while(of_flag).count() % 2 == 1;
    let shown = &shown[..shown.len() - if is_half { 4 } else { 0 }];
    format!("{}…{number}", shown.trim_end())
}

/// The end of a name, for two that begin alike.
pub fn cut_front(name: &str, room: usize) -> String {
    if width(name) <= room {
        return name.into();
    }
    let signs = signs(name);
    let (mut from, mut left) = (signs.len(), room.saturating_sub(1));
    while let Some((_, size)) = signs[..from].last().filter(|(_, size)| *size <= left) {
        (from, left) = (from - 1, left - size);
    }
    let shown: String = signs[from..].iter().map(|(sign, _)| &**sign).collect();
    format!("…{}", shown.trim_start())
}

/// Breaks a text between its words. A word without room is cut.
pub fn wrap(text: &str, room: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let word = cut(word, room);
        match lines.last_mut() {
            Some(line) if width(line) + 1 + width(&word) <= room => *line += &format!(" {word}"),
            _ => lines.push(word),
        }
    }
    lines
}

/// Two of these letters are one flag. The first one alone would be another sign.
fn is_of_flag(letter: char) -> bool {
    ('\u{1f1e6}'..='\u{1f1ff}').contains(&letter)
}

/// Lines, blocks and signs such as ▲. All others are letters.
pub fn is_drawing(letter: char) -> bool {
    ('\u{2500}'..='\u{25ff}').contains(&letter)
}

/// The letters of a text with their marks, and how many cells each one needs.
fn signs(text: &str) -> Vec<(String, usize)> {
    let mut all: Vec<(String, usize)> = Vec::new();
    // No code can get into a cell, whatever somebody writes.
    let letters = text
        .chars()
        .filter(|letter| *letter == ' ' || words::is_visible(*letter));
    for letter in letters {
        match (all.last_mut(), cells(letter)) {
            (Some((sign, _)), 0) => sign.push(letter),
            // A mark without a letter.
            (None, 0) => {}
            (Some((sign, size @ 1)), _) if is_of_flag(letter) && sign.starts_with(is_of_flag) => {
                sign.push(letter);
                *size = 2;
            }
            (_, size) => all.push((letter.into(), size)),
        }
    }
    all
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    /// A letter with its marks. The second cell of a wide one has none.
    text: String,
    pub ink: Color,
    pub ground: Color,
    pub is_bold: bool,
    pub is_reversed: bool,
}

impl Cell {
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// How a text looks. `ink(WHITE).bold()` keeps the ground that is there.
#[derive(Clone, Copy)]
pub struct Style {
    ink: Color,
    ground: Option<Color>,
    is_bold: bool,
    is_reversed: bool,
    is_over: bool,
}

pub const fn ink(ink: Color) -> Style {
    Style {
        ink,
        ground: None,
        is_bold: false,
        is_reversed: false,
        is_over: false,
    }
}

impl Style {
    pub const fn on(self, ground: Color) -> Self {
        Self {
            ground: Some(ground),
            ..self
        }
    }

    pub const fn bold(self) -> Self {
        Self {
            is_bold: true,
            ..self
        }
    }

    /// Only a terminal without colors shows it. So it is for a text whose ground says something.
    pub const fn reversed(self) -> Self {
        Self {
            is_reversed: true,
            ..self
        }
    }

    /// The text can take the place of another one, such as a word on a bar.
    pub const fn over(self) -> Self {
        Self {
            is_over: true,
            ..self
        }
    }
}

/// What follows the full part of a bar.
#[derive(Clone, Copy)]
pub enum Behind {
    /// Dots, and before them a dark part for so many percent.
    Dots(f64),
    Nothing,
}

/// One picture. Places count from 0, first the column and then the row.
#[derive(Clone, Debug, PartialEq)]
pub struct Grid {
    pub columns: usize,
    pub rows: usize,
    pub scheme: Scheme,
    cells: Vec<Cell>,
}

impl Grid {
    pub fn new((columns, rows): (usize, usize), ground: Color) -> Self {
        Self {
            columns,
            rows,
            scheme: Scheme::FIRST,
            cells: vec![blank(ground); columns * rows],
        }
    }

    /// Writes a text and gives the place behind it. It is a mistake to write a code, or a text that leaves the grid
    /// or covers another one. Tests stop there. The real program leaves out what has no room in the
    /// grid, and writes over another text. A letter gets the word role of its color, so whoever looks for a color in
    /// the cells asks for its `word()` too.
    pub fn put(&mut self, x: usize, y: usize, text: &str, style: Style) -> usize {
        debug_assert!(
            text.chars()
                .all(|letter| letter == ' ' || words::is_visible(letter)),
            "{text:?} has a code"
        );
        let mut x = x;
        for (sign, size) in signs(text) {
            let has_room =
                y < self.rows && self.columns.checked_sub(size).is_some_and(|most| x <= most);
            debug_assert!(has_room, "{text:?} leaves the grid at {x},{y}");
            if !has_room {
                break;
            }
            let place = y * self.columns + x;
            // Half of a wide letter is no letter.
            if self.cells[place].text.is_empty() {
                self.cells[place - 1].text = " ".into();
            }
            if x + size < self.columns && self.cells[place + size].text.is_empty() {
                self.cells[place + size].text = " ".into();
            }
            // Both cells of a wide letter have the ground of the first one, as on a terminal.
            let ground = style.ground.unwrap_or(self.cells[place].ground);
            let ink = match sign.starts_with(is_drawing) {
                true => style.ink,
                false => style.ink.word(),
            };
            for (index, cell) in self.cells[place..place + size].iter_mut().enumerate() {
                debug_assert!(
                    style.is_over || matches!(&*cell.text, " " | "─"),
                    "{text:?} covers {:?} at {x},{y}",
                    cell.text
                );
                *cell = Cell {
                    text: if index == 0 {
                        sign.clone()
                    } else {
                        String::new()
                    },
                    ink,
                    ground,
                    is_bold: style.is_bold,
                    is_reversed: style.is_reversed,
                };
            }
            x += size;
        }
        x
    }

    /// The same, but `x` is the first place behind the text. Gives the place where it begins.
    pub fn right(&mut self, x: usize, y: usize, text: &str, style: Style) -> usize {
        let start = x.wrapping_sub(width(text));
        self.put(start, y, text, style);
        start
    }

    /// All cells of an area, to change how they look.
    pub fn area(
        &mut self,
        x: usize,
        y: usize,
        columns: usize,
        rows: usize,
    ) -> impl Iterator<Item = &mut Cell> {
        let all = self.cells.chunks_mut(self.columns).skip(y).take(rows);
        all.flat_map(move |row| row.iter_mut().skip(x).take(columns))
    }

    /// Gives an area another ground. The texts stay.
    pub fn fill(&mut self, x: usize, y: usize, columns: usize, rows: usize, ground: Color) {
        self.area(x, y, columns, rows)
            .for_each(|cell| cell.ground = ground);
    }

    pub fn clear(&mut self, x: usize, y: usize, columns: usize, rows: usize, ground: Color) {
        // `put` knows what to do with a wide letter at the edge.
        let space = " ".repeat(columns);
        for y in y..y + rows {
            self.put(x, y, &space, ink(WHITE).on(ground).over());
        }
    }

    /// At least two columns and two rows.
    pub fn frame(
        &mut self,
        x: usize,
        y: usize,
        columns: usize,
        rows: usize,
        color: Color,
        ground: Color,
    ) {
        self.fill(x, y, columns, rows, ground);
        let line = "─".repeat(columns - 2);
        let (right, bottom) = (x + columns - 1, y + rows - 1);
        self.put(x, y, &format!("╭{line}╮"), ink(color));
        for y in y + 1..bottom {
            self.put(x, y, "│", ink(color));
            self.put(right, y, "│", ink(color));
        }
        self.put(x, bottom, &format!("╰{line}╯"), ink(color));
    }

    /// The full part in eighths of a cell, then dots.
    pub fn bar(&mut self, x: usize, y: usize, columns: usize, percent: f64, color: Color) {
        self.bar_with(x, y, columns, percent, color, Behind::Dots(0.0));
    }

    /// The cell at the end is only a little brighter than the ground, so that it does not look like a third part.
    pub fn bar_with(
        &mut self,
        x: usize,
        y: usize,
        columns: usize,
        percent: f64,
        color: Color,
        behind: Behind,
    ) {
        // Without room there is no bar.
        let Some(ground) = self.area(x, y, columns, 1).next().map(|cell| cell.ground) else {
            return;
        };
        let part_of = |percent: f64, all: usize| percent.clamp(0.0, 100.0) / 100.0 * all as f64;
        let eighths = part_of(percent, columns * 8).round_ties_even() as usize;
        // Something small is not 0.
        let eighths = eighths.max((percent > 0.0).into());
        let (full, part) = (eighths / 8, eighths % 8);
        let (rest, has_dots) = match behind {
            Behind::Dots(rest) => (rest, true),
            Behind::Nothing => (0.0, false),
        };
        let other = match rest > 0.0 {
            true => part_of(percent + rest, columns).round() as usize,
            false => 0,
        };
        let dark = color.on(ground, 0.55);
        let mut end = self.put(x, y, &"█".repeat(full), ink(color));
        if part > 0 {
            let sign = ["▏", "▎", "▍", "▌", "▋", "▊", "▉"][part - 1];
            let below = match () {
                () if full < other => dark,
                () if has_dots => color.on(ground, 0.15),
                () => ground,
            };
            end = self.put(end, y, sign, ink(color).on(below));
        }
        // In one color it is a full block, and without colors it is still another sign.
        let rest = "▒".repeat((x + other).saturating_sub(end));
        end = self.put(end, y, &rest, ink(dark).on(dark));
        if has_dots {
            let dots = "░".repeat(x + columns - end);
            self.put(end, y, &dots, ink(color.on(ground, 0.6)));
        }
    }

    /// One column for each value from 0 to 1. The first eighth of the highest line is always free, so that two graphs
    /// never touch, and a value of 0 is not empty.
    pub fn graph(&mut self, x: usize, y: usize, rows: usize, values: &[Option<f64>], color: Color) {
        let Some(ground) = self.area(x, y, 1, 1).next().map(|cell| cell.ground) else {
            return;
        };
        let look = ink(color.on(ground, OF_GRAPH));
        for (index, value) in values.iter().enumerate() {
            let Some(value) = value else { continue };
            let eighths = (value.clamp(0.0, 1.0) * (rows * 8 - 1) as f64).round() as usize;
            for (above, y) in (y..y + rows).rev().enumerate() {
                match eighths.max(1).saturating_sub(above * 8) {
                    0 => break,
                    part => self.put(x + index, y, BLOCKS[part.min(8) - 1], look),
                };
            }
        }
    }
}

/// From the bottom of a cell.
pub const BLOCKS: [&str; 8] = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];

fn blank(ground: Color) -> Cell {
    Cell {
        text: " ".into(),
        ink: WHITE,
        ground,
        is_bold: false,
        is_reversed: false,
    }
}

/// The codes that turn `old` into `new` on a terminal, or none if nothing is new. Without an old picture, or with one
/// of another size or in another theme, they draw all of it.
pub fn changes(old: Option<&Grid>, new: &Grid, colors: Colors) -> String {
    let columns = new.columns;
    let form = |grid: &Grid| (grid.columns, grid.rows, grid.scheme);
    let old = old.filter(|old| form(old) == form(new));
    let is_old = |place: usize| old.is_some_and(|old| old.cells[place] == new.cells[place]);
    let mut codes = String::new();
    if old.is_none() {
        codes += "\u{1b}[0m\u{1b}[2J";
    }
    // Where the last letter stands, and where the next one would stand without an address.
    let (mut row, mut cursor) = (None, None);
    let mut last: Option<&Cell> = None;
    for (place, cell) in new.cells.iter().enumerate() {
        let (x, y) = (place % columns, place / columns);
        // A wide letter fills both of its cells.
        if cell.text.is_empty() || is_old(place) {
            continue;
        }
        if cursor != Some(place) {
            codes += &match row == Some(y) {
                true => format!("\u{1b}[{}G", x + 1),
                false => format!("\u{1b}[{};{}H", y + 1, x + 1),
            };
        }
        codes += &style_codes(last, cell, colors, new.scheme);
        if !cell.text.starts_with(is_sure) {
            // A terminal can draw it as a part of the letter before it, such as a skin tone. Then its cells would keep
            // what they had.
            let size = width(&cell.text);
            codes += &format!("{}\u{1b}[{}G", " ".repeat(size), x + 1);
        }
        codes += &cell.text;
        // A terminal can have another idea of the width of a letter, and at the right edge of where it stands then.
        cursor = (cell.text.is_ascii() && x + 1 < columns).then_some(place + 1);
        (row, last) = (Some(y), Some(cell));
    }
    if last.is_some() {
        codes += "\u{1b}[0m";
    }
    codes
}

/// Whether this letter has a cell of its own in each terminal: those of Europe, and the signs of this program.
fn is_sure(letter: char) -> bool {
    matches!(letter, '\0'..'\u{300}' | '\u{2010}'..='\u{25ff}')
}

/// The codes for the look of a cell, without what it has in common with the one before.
fn style_codes(before: Option<&Cell>, cell: &Cell, colors: Colors, scheme: Scheme) -> String {
    let mut all = Vec::new();
    if before.is_some_and(|before| before.is_bold) != cell.is_bold {
        all.push(if cell.is_bold { "1" } else { "22" }.into());
    }
    if colors == Colors::None && before.is_some_and(|before| before.is_reversed) != cell.is_reversed
    {
        all.push(if cell.is_reversed { "7" } else { "27" }.into());
    }
    if before.is_none_or(|before| !before.ink.looks_like(cell.ink, scheme)) {
        all.extend(colors.code(38, cell.ink, scheme));
    }
    if before.is_none_or(|before| !before.ground.looks_like(cell.ground, scheme)) {
        all.extend(colors.code(48, cell.ground, scheme));
    }
    if all.is_empty() {
        return String::new();
    }
    format!("\u{1b}[{}m", all.join(";"))
}

#[cfg(test)]
mod tests {
    use super::super::colors::{ALERT_TILE, BAR, CPU, EMBER, MEMORY, ON, PAGE, PANEL, QUIET, TILE};
    use super::super::screen::{Screen, Shown};
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    #[test]
    fn a_text_needs_as_many_cells_as_in_a_terminal() {
        // tmux 3.6a gives the same number for each of them.
        for (text, expected) in [
            ("", 0),
            ("Desk (2)", 8),
            ("書斎", 4),
            ("ｱ", 1),
            // Marks on a letter, and letters that grow together.
            ("Bu\u{308}ro", 4),
            ("שָׁ", 1),
            ("\u{1112}\u{1161}\u{11ab}", 2),
            ("لا", 2),
            ("กำ", 2),
            // Emoji. The joiners between the three people go with the invisible letters.
            ("\u{1f468}\u{1f469}\u{1f467}", 6),
            ("\u{1f1e9}\u{1f1ea}", 2),
            ("1\u{20e3}", 1),
            ("\u{261d}\u{26f9}\u{270c}\u{270d}", 8),
            ("\u{1f3cb}\u{1f3cc}\u{1f574}\u{1f575}\u{1f590}", 10),
            // All the signs of a line.
            ("●◐○║—▲│■·…°¢", 12),
        ] {
            assert_eq!(width(text), expected, "{text}");
        }
        // These two are 2 there.
        assert_eq!(width("\u{1f44d}\u{1f3fd}"), 4);
        assert_eq!(width("क्षि"), 3);
    }

    #[test]
    fn a_name_is_cut_by_cells_and_keeps_its_number() {
        let long = "Example Workstation";
        for (name, room, expected) in [
            ("Studio", 6, "Studio"),
            ("Studio", 5, "Stud…"),
            (long, 16, "Example Worksta…"),
            // No space before the sign.
            (long, 9, "Example…"),
            (&format!("{long} (2)"), 16, "Example Wor… (2)"),
            (&format!("{long} (12)"), 16, "Example Wo… (12)"),
            (&format!("{long} (2)"), 9, "Exam… (2)"),
            (&format!("{long} (9999)"), 8, "… (9999)"),
            ("Desk (upstairs)", 9, "Desk (up…"),
            // Half of a wide letter is no letter.
            ("書斎のノートパソコン", 16, "書斎のノートパ…"),
            ("書斎のノートパソコン", 9, "書斎のノ…"),
            ("書斎のノートパソコン", 8, "書斎の…"),
            (&"漢".repeat(64), 16, "漢漢漢漢漢漢漢…"),
            // A mark stays with its letter.
            (&"e\u{301}".repeat(9), 5, &("e\u{301}".repeat(4) + "…")),
            ("Example \u{1f1e9}\u{1f1ea} Desk", 10, "Example…"),
            (
                "Exampl \u{1f1e9}\u{1f1ea} Desk",
                10,
                "Exampl \u{1f1e9}\u{1f1ea}…",
            ),
        ] {
            let text = cut(name, room);
            assert_eq!(text, expected, "{name}");
            assert!(width(&text) <= room);
        }
    }

    #[test]
    fn the_end_of_a_name_can_stand_for_it() {
        for (name, room, expected) in [
            ("Studio", 6, "Studio"),
            ("Example-Studio", 8, "…-Studio"),
            // No space behind the sign.
            ("Example Laptop", 8, "…Laptop"),
            // Half of a wide letter is no letter.
            ("書斎のノート", 6, "…ート"),
            ("Exam\u{1f1e9}\u{1f1ea} Desk", 7, "…Desk"),
            ("Example e\u{301}e\u{301}", 2, "…e\u{301}"),
        ] {
            assert_eq!(cut_front(name, room), expected);
        }
    }

    #[test]
    fn a_text_breaks_between_its_words() {
        for (text, room, expected) in [
            ("", 9, &[][..]),
            ("Laptops may sleep", 17, &["Laptops may sleep"]),
            ("Laptops may sleep", 16, &["Laptops may", "sleep"]),
            ("Laptops may sleep", 6, &["Lapto…", "may", "sleep"]),
            ("書斎 書斎", 8, &["書斎", "書斎"]),
        ] {
            assert_eq!(wrap(text, room), expected);
        }
    }

    fn lines(grid: &Grid) -> Vec<String> {
        let lines = grid.cells.chunks(grid.columns);
        lines
            .map(|cells| cells.iter().map(|cell| &*cell.text).collect())
            .collect()
    }

    #[test]
    fn a_text_stands_where_it_was_put_and_keeps_the_ground() {
        let mut grid = Grid::new((12, 2), PAGE);
        grid.fill(0, 1, 12, 1, TILE);
        assert_eq!(grid.put(1, 0, "Desk", ink(WHITE).bold()), 5);
        assert_eq!(grid.right(12, 0, "9%", ink(QUIET)), 10);
        // Marks stand on their letter. One without a letter has no place.
        assert_eq!(grid.put(0, 1, "\u{301}Bu\u{308}書", ink(EMBER)), 4);
        let flag = "\u{1f1e9}\u{1f1ea}";
        assert_eq!(grid.put(5, 1, flag, ink(PAGE).on(EMBER).reversed()), 7);
        let second = format!("Bu\u{308}書 {flag}     ");
        assert_eq!(lines(&grid), [" Desk     9%", &second]);
        let look = |grid: &Grid, place: usize| {
            let cell = &grid.cells[place];
            (cell.ink, cell.ground, cell.is_bold, cell.is_reversed)
        };
        assert_eq!(look(&grid, 4), (WHITE, PAGE, true, false));
        assert_eq!(look(&grid, 11), (QUIET, PAGE, false, false));
        // Both cells of a wide letter look the same.
        for (place, expected) in [
            (14, (EMBER.word(), TILE, false, false)),
            (17, (PAGE, EMBER, false, true)),
        ] {
            assert_eq!(
                (look(&grid, place), look(&grid, place + 1)),
                (expected, expected)
            );
        }
        // A title stands in its frame, and a word can stand on a bar.
        let mut grid = Grid::new((12, 2), PAGE);
        grid.frame(0, 0, 12, 2, QUIET, BAR);
        grid.put(2, 1, " Up ", ink(WHITE));
        grid.put(3, 1, "abc", ink(WHITE).over());
        assert_eq!(lines(&grid), ["╭──────────╮", "╰─ abc─────╯"]);
        assert_eq!(look(&grid, 7), (QUIET, BAR, false, false));
        grid.clear(1, 0, 10, 2, PAGE);
        assert_eq!(lines(&grid), ["╭          ╮", "╰          ╯"]);
        assert_eq!(look(&grid, 7), (WHITE, PAGE, false, false));
    }

    #[test]
    fn a_reading_has_one_role_for_its_bar_and_one_for_its_letters() {
        let mut grid = Grid::new((9, 1), TILE);
        grid.put(0, 0, "▲█░ 9%書", ink(CPU));
        assert_ne!(CPU, CPU.word());
        for (place, cell) in grid.cells[..8].iter().enumerate() {
            let expected = if place < 3 { CPU } else { CPU.word() };
            assert_eq!(cell.ink, expected, "{cell:?}");
        }
        grid.put(8, 0, "—", ink(QUIET));
        assert_eq!(grid.cells[8].ink, QUIET);
    }

    #[test]
    fn half_of_a_wide_letter_is_no_letter() {
        for (x, text, expected) in [(0, "a", "a c"), (1, "a", " ac"), (1, "書", " 書")] {
            let mut grid = Grid::new((3, 1), PAGE);
            grid.put(0, 0, "書c", ink(WHITE));
            grid.put(x, 0, text, ink(WHITE).over());
            assert_eq!(lines(&grid), [expected]);
        }
        // At both edges of an area for something else, such as a list.
        let mut grid = Grid::new((7, 1), PAGE);
        grid.put(0, 0, "a書書書", ink(WHITE));
        grid.clear(2, 0, 4, 1, PANEL);
        assert_eq!(lines(&grid), ["a      "]);
    }

    /// Whoever draws something wrong sees it in the tests. The real program only leaves it out.
    #[test]
    fn a_grid_refuses_a_code_and_a_text_without_room() {
        let mut grid = Grid::new((8, 2), PAGE);
        grid.put(0, 0, "Desk", ink(WHITE));
        for (x, y, text) in [
            (0, 1, "\u{1b}[31m"),
            (0, 1, "a\nb"),
            (0, 1, "a\u{202e}b"),
            (0, 1, "\u{9b}2J"),
            (5, 1, "Desk"),
            (7, 1, "書"),
            (0, 2, "a"),
            (8, 0, "a"),
            (3, 0, "a"),
            (usize::MAX, 0, "a"),
        ] {
            let mut own = grid.clone();
            let put = || own.put(x, y, text, ink(WHITE));
            assert!(
                catch_unwind(AssertUnwindSafe(put)).is_err(),
                "{x} {y} {text:?}"
            );
        }
        // A space covers nothing.
        assert_eq!(grid.put(4, 0, " a", ink(WHITE)), 6);
        // Also without this check no code gets into a cell.
        let letters = signs("a\u{1b}[\nb\u{202e}\u{9b}c");
        let letters: String = letters.into_iter().map(|(letter, _)| letter).collect();
        assert_eq!(letters, "a[bc");
    }

    #[test]
    fn a_graph_grows_by_eighths_and_leaves_a_gap_empty() {
        let mut grid = Grid::new((12, 4), TILE);
        let values = [0.0, 0.01, 0.5, 0.99, 1.0, 7.0, -1.0];
        let values: Vec<_> = values
            .into_iter()
            .map(Some)
            .chain([None, Some(0.24)])
            .collect();
        grid.graph(1, 0, 2, &values, CPU);
        grid.graph(1, 2, 1, &values, QUIET);
        let expected = [
            "    ▇▇▇     ",
            " ▁▁████▁ ▄  ",
            " ▁▁▄▇▇▇▁ ▂  ",
            "            ",
        ];
        assert_eq!(lines(&grid), expected);
        assert_eq!(grid.cells[4].ink, CPU.on(TILE, OF_GRAPH));
        assert_eq!(grid.cells[4].ground, TILE);
    }

    #[test]
    fn a_bar_grows_by_eighths_and_the_rest_has_dots() {
        let bar = |percent| {
            let mut grid = Grid::new((4, 1), ALERT_TILE);
            grid.bar(0, 0, 4, percent, CPU);
            grid
        };
        for (percent, expected) in [
            (0.0, "░░░░"),
            // Something small is not 0.
            (0.01, "▏░░░"),
            (25.0, "█░░░"),
            (50.0, "██░░"),
            (59.4, "██▍░"),
            (96.0, "███▉"),
            (100.0, "████"),
            // Nobody should send these.
            (250.0, "████"),
            (-5.0, "░░░░"),
            (f64::NAN, "░░░░"),
        ] {
            assert_eq!(lines(&bar(percent)), [expected], "{percent}");
        }
        // With something else behind it, and without dots.
        for (percent, behind, expected) in [
            (25.0, Behind::Dots(25.0), "█▒░░"),
            (30.0, Behind::Dots(20.0), "█▎░░"),
            (30.0, Behind::Dots(60.0), "█▎▒▒"),
            (0.0, Behind::Dots(50.0), "▒▒░░"),
            (75.0, Behind::Dots(90.0), "███▒"),
            (50.0, Behind::Dots(0.0), "██░░"),
            (59.4, Behind::Nothing, "██▍ "),
            (0.0, Behind::Nothing, "    "),
        ] {
            let mut grid = Grid::new((4, 1), PANEL);
            grid.bar_with(0, 0, 4, percent, CPU, behind);
            assert_eq!(lines(&grid), [expected], "{percent}");
            let dark = CPU.on(PANEL, 0.55);
            for cell in &grid.cells {
                // One color, so that it looks like a block.
                assert_eq!(cell.text == "▒", (cell.ink, cell.ground) == (dark, dark));
            }
        }
        let mut grid = Grid::new((4, 1), PAGE);
        grid.bar(1, 0, 0, 50.0, CPU);
        assert_eq!(lines(&grid), ["    "]);
        let grid = bar(59.4);
        let look = |x: usize| (grid.cells[x].ink, grid.cells[x].ground);
        assert_eq!(look(0), (CPU, ALERT_TILE));
        assert_eq!(look(2), (CPU, CPU.on(ALERT_TILE, 0.15)));
        assert_eq!(look(3), (CPU.on(ALERT_TILE, 0.6), ALERT_TILE));
    }

    /// The same numbers at each start.
    struct Random(u64);

    impl Random {
        fn below(&mut self, end: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % end as u64) as usize
        }

        fn one<T: Copy>(&mut self, all: &[T]) -> T {
            all[self.below(all.len())]
        }

        /// Changes some cells of a grid.
        fn scribble(&mut self, grid: &mut Grid) {
            const TEXTS: [&str; 9] = [
                "a",
                "  ",
                "Desk",
                "書斎",
                "─e\u{301}─",
                "██▍░░",
                "● on",
                "x\u{1f1e9}\u{1f1ea}\u{1f1eb}\u{1f1f7}y",
                "\u{1112}\u{1161}\u{11ab}",
            ];
            const COLORS: [Color; 5] = [WHITE, QUIET, EMBER, MEMORY, CPU];
            for _ in 0..self.below(12) {
                let text = self.one(&TEXTS);
                let Some(free) = grid.columns.checked_sub(width(text)) else {
                    continue;
                };
                let (x, y) = (self.below(free + 1), self.below(grid.rows));
                let mut style = ink(self.one(&COLORS)).over();
                if self.below(2) == 0 {
                    style = style.on(self.one(&[PAGE, TILE, EMBER]));
                }
                if self.below(4) == 0 {
                    // A row in the list of the themes.
                    let color = TILE.of(Scheme::FIRST.step(self.below(12) as isize));
                    style = style.on(color);
                }
                if self.below(3) == 0 {
                    style = style.bold();
                }
                if self.below(3) == 0 {
                    style = style.reversed();
                }
                grid.put(x, y, text, style);
            }
        }
    }

    /// What a terminal must show for a grid.
    fn shown(grid: &Grid, colors: Colors) -> Vec<Shown> {
        let of = |layer: u8, color| {
            let code = colors.code(layer, color, grid.scheme).unwrap_or_default();
            code.split_once(';').map_or("", |(_, color)| color).into()
        };
        let cells = grid.cells.iter().map(|cell| Shown {
            text: cell.text.clone(),
            ink: of(38, cell.ink),
            ground: of(48, cell.ground),
            is_bold: cell.is_bold,
            is_reversed: cell.is_reversed && colors == Colors::None,
        });
        cells.collect()
    }

    /// Says only where the first difference is, because a picture is long.
    fn compare(screen: &Screen, grid: &Grid, colors: Colors) {
        let both = screen.cells.iter().zip(shown(grid, colors));
        for (place, (is, should)) in both.enumerate() {
            assert!(
                *is == should,
                "{colors:?}, cell {place}: {is:?} instead of {should:?}"
            );
        }
    }

    #[test]
    fn the_changes_make_exactly_the_new_picture() {
        let mut random = Random(0x7433);
        let schemes: Vec<_> = Scheme::all().collect();
        for colors in [Colors::All, Colors::Indexed, Colors::None] {
            for _ in 0..150 {
                let size = (1 + random.below(24), 1 + random.below(6));
                let mut old = Grid::new(size, PAGE);
                random.scribble(&mut old);
                // What another program has left there.
                let mut screen = Screen::new(size, true);
                screen.read(b"\x1b[1;7m");
                screen.read(changes(None, &old, colors).as_bytes());
                compare(&screen, &old, colors);
                for _ in 0..8 {
                    let mut new = old.clone();
                    random.scribble(&mut new);
                    // Somebody chooses another theme.
                    if random.below(4) == 0 {
                        new.scheme = random.one(&schemes);
                    }
                    screen.read(changes(Some(&old), &new, colors).as_bytes());
                    compare(&screen, &new, colors);
                    old = new;
                }
            }
        }
    }

    /// Such as a name that moves when an alert begins.
    #[test]
    fn a_letter_without_its_cells_leaves_nothing_of_the_old_picture() {
        let picture = |text: &str| {
            let mut grid = Grid::new((20, 1), TILE);
            grid.put(1, 0, text, ink(WHITE).bold());
            grid
        };
        for name in ["Zoe \u{1f44d}\u{1f3fd} Mac", "अमित का Mac"] {
            let (calm, alert) = (picture(name), picture(&format!("▲ {name}")));
            for (old, new) in [(&calm, &alert), (&alert, &calm)] {
                let [changed, whole] = [Some(old), None].map(|from| {
                    let mut screen = Screen::new((20, 1), true);
                    screen.joins = true;
                    screen.read(changes(None, old, Colors::All).as_bytes());
                    screen.read(changes(from, new, Colors::All).as_bytes());
                    screen
                });
                assert_eq!(changed.text(), whole.text());
                // Not the ground of the terminal, which can be white.
                let ground = &whole.cells[0].ground;
                assert!(!ground.is_empty());
                assert!(whole.cells.iter().all(|cell| cell.ground == *ground));
            }
        }
    }

    #[test]
    fn only_what_is_new_is_written() {
        let mut old = Grid::new((40, 3), PAGE);
        old.put(1, 1, "CPU 41%  書斎 ─┤", ink(WHITE));
        assert_eq!(changes(Some(&old), &old.clone(), Colors::All), "");
        let with = |x, text, style| {
            let mut new = old.clone();
            new.put(x, 1, text, ink(WHITE).over());
            new.put(30, 1, "a", style);
            changes(Some(&old), &new, Colors::Indexed)
        };
        let start = "\u{1b}[2;6H\u{1b}[38;5;255;48;5;233m";
        let end = "\u{1b}[0m";
        // Two cells between them stay, and so does the row.
        assert_eq!(
            with(5, "72", ink(WHITE)),
            format!("{}72\u{1b}[31Ga{end}", start)
        );
        // Two roles that look the same need no code between them.
        assert_eq!(with(5, "72", ink(ON)), with(5, "72", ink(WHITE)));
        // Only what differs in the look is said again.
        assert_eq!(
            with(5, "2", ink(EMBER).bold()),
            format!("{}2\u{1b}[31G\u{1b}[1;38;5;208ma{end}", start)
        );
        // Behind a letter that is not ASCII, the next one has its own address.
        assert_eq!(
            with(5, "─é", ink(QUIET)),
            format!("{}─\u{1b}[7Gé\u{1b}[31G\u{1b}[38;5;248ma{end}", start)
        );
        // One that can be a part of the letter before clears its cells first.
        assert_eq!(
            with(5, "書", ink(WHITE)),
            format!("{start}  \u{1b}[6G書\u{1b}[31Ga{end}")
        );
        // Another size draws all of it.
        let small = Grid::new((2, 1), PAGE);
        assert_eq!(
            changes(Some(&old), &small, Colors::None),
            "\u{1b}[0m\u{1b}[2J\u{1b}[1;1H  \u{1b}[0m"
        );
    }
}
