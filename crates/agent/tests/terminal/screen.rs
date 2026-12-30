//! A small terminal for tests: it reads the codes that `watch` writes and knows what stands in each cell. It panics at
//! a code that it does not know. After a letter that is not ASCII it does not know where it is until somebody says so,
//! because real terminals do not agree about the width of such a letter.

use std::{mem, str};
use unicode_width::UnicodeWidthChar;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    /// A letter with its marks. The second cell of a wide one has none.
    pub text: String,
    /// What the code says behind 38 and behind 48, such as "5;71".
    pub ink: String,
    pub ground: String,
    pub is_bold: bool,
    pub is_reversed: bool,
}

pub struct Screen {
    pub size: (usize, usize),
    pub cells: Vec<Shown>,
    /// Whether this is the second screen. Of the first one, which belongs to the shell, it reads nothing.
    pub is_second: bool,
    pub has_cursor: bool,
    /// Whether a picture has begun and not ended.
    pub is_open: bool,
    /// How many have ended.
    pub pictures: usize,
    /// Whether it draws some letters as a part of the one before, without a cell of their own. tmux 3.6a does that.
    pub joins: bool,
    /// Whether what comes is still for the window from before a change. A whole picture wipes all of that first.
    is_old: bool,
    /// Whether also a whole picture can still be for that window. The first one that fits ends it.
    is_new: bool,
    row: usize,
    column: Option<usize>,
    /// The last letter, for the marks on it.
    last: Option<usize>,
    pen: Shown,
    /// A code or a letter of which the rest is still to come.
    rest: Vec<u8>,
}

/// What stands in a cell in which nobody has written yet.
pub const UNKNOWN: &str = "\u{fffd}";

fn unknown() -> Shown {
    Shown {
        text: UNKNOWN.into(),
        ..Shown::default()
    }
}

/// A skin tone, and two vowels of Hindi.
fn is_joined(letter: char) -> bool {
    matches!(letter, '\u{1f3fb}'..='\u{1f3ff}' | '\u{93e}' | '\u{93f}')
}

fn is_of_flag(letter: char) -> bool {
    ('\u{1f1e6}'..='\u{1f1ff}').contains(&letter)
}

impl Screen {
    pub fn new(size: (usize, usize), is_second: bool) -> Self {
        Self {
            size,
            cells: vec![unknown(); size.0 * size.1],
            is_second,
            has_cursor: true,
            is_open: false,
            pictures: 0,
            joins: false,
            is_old: false,
            is_new: false,
            row: 0,
            column: None,
            last: None,
            pen: Shown::default(),
            rest: Vec::new(),
        }
    }

    pub fn resize(&mut self, size: (usize, usize)) {
        self.size = size;
        self.cells = vec![unknown(); size.0 * size.1];
        (self.is_old, self.is_new) = (true, true);
        self.column = None;
        self.last = None;
    }

    pub fn line(&self, y: usize) -> String {
        let cells = self.cells.iter().skip(y * self.size.0).take(self.size.0);
        cells.map(|cell| &*cell.text).collect()
    }

    /// All lines.
    pub fn text(&self) -> String {
        let lines = (0..self.size.1).map(|y| self.line(y) + "\n");
        lines.collect()
    }

    pub fn read(&mut self, bytes: &[u8]) {
        self.rest.extend(bytes);
        let bytes = mem::take(&mut self.rest);
        let mut left = &*bytes;
        while !left.is_empty() {
            let size = if left[0] == 0x1b {
                self.read_code(left)
            } else {
                self.read_text(left)
            };
            let Some(size) = size else { break };
            left = &left[size..];
        }
        self.rest = left.into();
    }

    /// Gives how many bytes it has read, or none if there is more to come.
    fn read_text(&mut self, bytes: &[u8]) -> Option<usize> {
        let end = bytes.iter().position(|byte| *byte == 0x1b);
        let bytes = &bytes[..end.unwrap_or(bytes.len())];
        let text = match str::from_utf8(bytes) {
            Ok(text) => text,
            // A letter can come in two pieces.
            Err(error) if error.error_len().is_none() && error.valid_up_to() > 0 => {
                str::from_utf8(&bytes[..error.valid_up_to()]).unwrap()
            }
            Err(error) if error.error_len().is_none() && end.is_none() => return None,
            // The end of the program can come in the middle of a letter.
            Err(error) if error.error_len().is_none() => return end,
            Err(error) => panic!("{error} in {bytes:?}"),
        };
        if self.is_second {
            text.chars().for_each(|letter| self.write(letter));
        }
        Some(text.len())
    }

    fn write(&mut self, letter: char) {
        assert!(!letter.is_control(), "{letter:?} is a code");
        if self.is_old {
            return;
        }
        let columns = self.size.0;
        let mut size = letter.width().unwrap();
        if let Some(last) = self.last {
            let before = &mut self.cells[last].text;
            if size == 0 {
                return before.push(letter);
            }
            if is_of_flag(letter) && before.chars().count() == 1 && before.starts_with(is_of_flag) {
                // It takes the next cell too.
                self.last = None;
                self.column = Some(last % self.size.0 + 1);
                self.write(' ');
                self.cells[last].text.push(letter);
                self.cells[last + 1].text.clear();
                self.column = None;
                return;
            }
        }
        let Some(x) = self.column else {
            assert!(self.is_new, "nobody knows where {letter:?} is");
            // The lines of the old window were longer.
            self.is_old = true;
            return;
        };
        size = size.min(columns - x);
        let place = self.row * columns + x;
        if self.joins && is_joined(letter) {
            // A wide letter has two cells.
            let is_wide = self.cells[place - 1].text.is_empty();
            let before = place - 1 - usize::from(is_wide);
            return self.cells[before].text.push(letter);
        }
        // Half of a wide letter is no letter. Terminals do not agree about what is left of it.
        if self.cells[place].text.is_empty() {
            self.cells[place - 1] = unknown();
        }
        let behind = place + size;
        if behind < (self.row + 1) * columns && self.cells[behind].text.is_empty() {
            self.cells[behind] = unknown();
        }
        for cell in &mut self.cells[place..behind] {
            *cell = self.pen.clone();
        }
        self.cells[place].text = letter.into();
        self.last = Some(place);
        self.column = (letter.is_ascii() && x + 1 < columns).then_some(x + 1);
    }

    fn read_code(&mut self, bytes: &[u8]) -> Option<usize> {
        let end = bytes
            .iter()
            .skip(2)
            .position(|byte| (0x40..=0x7e).contains(byte) || *byte == 0x1b)?
            + 2;
        // So can it in the middle of a code. A terminal forgets that one.
        if bytes[end] == 0x1b {
            return Some(end);
        }
        let code = str::from_utf8(&bytes[1..=end]).unwrap();
        self.obey(code);
        Some(end + 1)
    }

    fn obey(&mut self, code: &str) {
        self.last = None;
        match code {
            "[?1049h" => {
                *self = Self {
                    has_cursor: self.has_cursor,
                    pictures: self.pictures,
                    joins: self.joins,
                    ..Self::new(self.size, true)
                }
            }
            "[?1049l" => self.is_second = false,
            "[?25h" => self.has_cursor = true,
            "[?25l" => self.has_cursor = false,
            // Whether it marks a text that somebody pastes. `Pty::rest` looks for the end of it.
            "[?2004h" | "[?2004l" => {}
            "[?2026h" => self.is_open = true,
            "[?2026l" => {
                self.pictures += usize::from(self.is_open);
                self.is_open = false;
                // A whole picture has a letter for each cell. One for a smaller window has not.
                self.is_new &= self.is_old || self.cells.iter().any(|cell| cell.text == UNKNOWN);
            }
            _ if !self.is_second => {}
            "[2J" => {
                let text = if self.is_new { UNKNOWN } else { " " };
                self.cells.fill(Shown {
                    text: text.into(),
                    ..self.pen.clone()
                });
                self.is_old = false;
            }
            _ => {
                let (numbers, name) = code[1..].split_at(code.len() - 2);
                let numbers: Vec<usize> = numbers
                    .split(';')
                    .map(|number| {
                        number
                            .parse()
                            .unwrap_or_else(|_| panic!("unknown code {code:?}"))
                    })
                    .collect();
                let (columns, rows) = self.size;
                match (name, &*numbers) {
                    ("H", [y, x]) => {
                        self.row = (y - 1).min(rows - 1);
                        self.column = Some((x - 1).min(columns - 1));
                    }
                    ("G", [x]) => self.column = Some((x - 1).min(columns - 1)),
                    ("m", numbers) => self.style(numbers),
                    _ => panic!("unknown code {code:?}"),
                }
            }
        }
    }

    fn style(&mut self, mut numbers: &[usize]) {
        while let [number, rest @ ..] = numbers {
            numbers = rest;
            match number {
                0 => self.pen = Shown::default(),
                1 => self.pen.is_bold = true,
                22 => self.pen.is_bold = false,
                7 => self.pen.is_reversed = true,
                27 => self.pen.is_reversed = false,
                38 | 48 => {
                    let size = if numbers[0] == 2 { 4 } else { 2 };
                    let (color, rest) = numbers.split_at(size);
                    let color: Vec<_> = color.iter().map(ToString::to_string).collect();
                    let color = color.join(";");
                    match number {
                        38 => self.pen.ink = color,
                        _ => self.pen.ground = color,
                    }
                    numbers = rest;
                }
                _ => panic!("unknown style {number}"),
            }
        }
    }
}
