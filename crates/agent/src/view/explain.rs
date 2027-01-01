//! The explanation behind `?`. Its sentences are those of the page (`web/src/Explain.svelte`), as far as a terminal has
//! the same things.

use super::cells::{Grid, Style, ink, width, wrap};
use super::colors::*;
use super::layout::{Key, is_wide};

pub const SIGNS: [(&str, Color, &str); 13] = [
    ("● online", GREEN, "Sends readings"),
    ("◐ waiting", QUIET, "No reading since the hub started"),
    ("◐ stale", QUIET, "Silent for over 5 s"),
    ("○ offline", QUIET, "Silent for over a minute"),
    ("║ paused", QUIET, "Its agent is paused"),
    ("— not known", QUIET, "The hub does not answer"),
    (
        "▲ alert",
        EMBER,
        "Something to look at. A frame in this color: an alert",
    ),
    (
        "pale",
        QUIET,
        "An old value: its machine, its server or the hub is silent",
    ),
    ("— dash", WHITE, "No value, and never a 0"),
    ("est.", QUIET, "The real one can differ"),
    ("3+", WHITE, "At least so many. The rest is not known"),
    ("███░░ bar", CPU, "Full part: this value. Dots: the rest"),
    ("▃▃  ▃ gap", CPU, "No reading for over 5 s"),
];
pub const WORDS: [(&str, &str); 14] = [
    (
        "CPU, GPU",
        "The processor, and the chip for graphics and AI: how busy they are.",
    ),
    (
        "RAM, VRAM",
        "The memory of the computer, and the separate memory of a graphics card. The RAM of a Mac is always an estimate.",
    ),
    (
        "Swap, page file",
        "What a Mac or Windows has moved from the RAM to the disk.",
    ),
    (
        "Heat",
        "In °C. For a Mac also how hot it is, as macOS says it: normal, warm, hot or very hot.",
    ),
    (
        "Memory pressure",
        "How short of memory a Mac is, as macOS says it: normal, raised or high.",
    ),
    (
        "W, kWh",
        "Watts are what is used now, and kWh add up: 100 W for 10 hours are 1 kWh.",
    ),
    (
        "Sums",
        "Watts and their cost are those of the machines that are online and measure them.",
    ),
    (
        "Programs",
        "The largest, not all. On a Mac only those of one account.",
    ),
    (
        "Model server",
        "A program that runs AI models, such as Ollama or LM Studio. With LM Link, LM Studio also lists models of linked computers.",
    ),
    (
        "Loaded, on disk",
        "A loaded model is in the memory and can answer at once. On disk are all that are stored, also the loaded ones.",
    ),
    (
        "Decode",
        "How fast the models write, in tokens a second (tok/s). A token is a piece of a word.",
    ),
    (
        "up to 32.8K",
        "The most text that a model can take into account at once, in tokens. 32.8K are about 32,800.",
    ),
    (
        "Alert",
        "A desktop is silent, a Mac is hot or short of memory, or a model server that you added does not answer. It ends when that is over.",
    ),
    (
        "More",
        "The page has more: where each number comes from and how old it is.",
    ),
];

type Line = Vec<(String, Style)>;

/// A title and its rows. With `indent` each name has its text beside it, else below.
fn part(title: &str, room: usize, indent: usize, rows: &[(&str, Style, &str, Style)]) -> Vec<Line> {
    let mut lines = vec![vec![(title.to_string(), ink(WHITE).bold())]];
    let left = if indent == 0 { 2 } else { indent };
    for (name, look, text, style) in rows {
        let mut name = name.to_string();
        if indent == 0 {
            lines.push(vec![(std::mem::take(&mut name), *look)]);
        }
        for text in wrap(text, room - left) {
            let name = std::mem::take(&mut name);
            let space = " ".repeat(left - width(&name));
            lines.push(vec![(name, *look), (space + &text, *style)]);
        }
    }
    lines
}

/// Two columns, or everything below each other with the words first. `keys` are those that do something.
fn columns(columns: usize, keys: &[Key]) -> Vec<Vec<Line>> {
    let is_wide = is_wide(columns);
    let room = if is_wide {
        (columns - 6) / 2
    } else {
        columns - 4
    };
    let own: Vec<_> = keys
        .iter()
        .map(|(key, _, text)| (*key, ink(KEY).bold(), *text, ink(WHITE)))
        .collect();
    let signs = SIGNS.map(|(sign, color, text)| {
        let look = if color == WHITE {
            ink(color).bold()
        } else {
            ink(color)
        };
        (sign, look, text, ink(QUIET))
    });
    let words = WORDS.map(|(word, text)| (word, ink(WHITE).bold(), text, ink(QUIET)));
    let keys = part("Keys", room, 3, &own);
    let signs = part("Signs and colors", room, 13, &signs);
    let words = part("Words", room, if room >= 56 { 17 } else { 0 }, &words);
    let join = |parts: Vec<Vec<Line>>| parts.join(&vec![]);
    if is_wide {
        vec![join(vec![keys, signs]), words]
    } else {
        vec![join(vec![words, signs, keys])]
    }
}

/// How many lines the arrows can scroll away, with `rows` for all of it.
pub fn last_line(width: usize, rows: usize, keys: &[Key]) -> usize {
    let most = columns(width, keys).iter().map(Vec::len).max();
    most.unwrap_or(0).saturating_sub(rows - 2)
}

/// Covers everything below the head. Gives the same as `last_line`.
pub fn draw(grid: &mut Grid, top: usize, keys: &[Key], start: usize) -> usize {
    let (width, rows) = (grid.columns, grid.rows - 1 - top);
    let columns = columns(width, keys);
    let last = last_line(width, rows, keys);
    let start = start.min(last);
    grid.clear(0, top, width, rows, PANEL);
    grid.frame(0, top, width, rows, BLUE, PANEL);
    grid.put(2, top, " Explain ", ink(LINK).bold());
    for (index, lines) in columns.iter().enumerate() {
        for (line, parts) in lines.iter().skip(start).take(rows - 2).enumerate() {
            let mut x = 2 + index * ((width - 6) / 2 + 2);
            for (text, style) in parts {
                x = grid.put(x, top + 1 + line, text, *style);
            }
        }
    }
    if last > 0 {
        let end = start + rows - 2;
        let text = format!(" {}–{end} of {}, ↑↓ ", start + 1, last + rows - 2);
        grid.right(width - 2, grid.rows - 2, &text, ink(QUIET));
    }
    last
}
