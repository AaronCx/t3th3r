//! The list of the color themes behind `t`.

use super::cells::{Grid, cut, ink, width};
use super::colors::*;
use super::layout::is_wide;
use super::schemes::Scheme;

/// At the lower right, so that most of the machines stay there and show the colors. A low window has room for a part of
/// the list. `computer` is the one that keeps the choice, and over SSH that is not the one in front of somebody.
pub fn draw(grid: &mut Grid, top: usize, computer: &str) {
    let all: Vec<_> = Scheme::all().collect();
    let own = all.iter().position(|one| *one == grid.scheme).unwrap_or(0);
    let columns = if is_wide(grid.columns) {
        40
    } else {
        grid.columns
    };
    let edge = grid.rows - 2;
    let room = all.len().min(edge - top - 1);
    let first = own.saturating_sub(room / 2).min(all.len() - room);
    let (x, y, end) = (grid.columns - columns, edge - room - 1, grid.columns - 2);
    grid.clear(x, y, columns, room + 2, PANEL);
    grid.frame(x, y, columns, room + 2, BLUE, PANEL);
    grid.put(x + 2, y, " Color theme ", ink(LINK).bold());
    let mut free = x + 2;
    if room < all.len() {
        let text = format!(" {}–{} of {} ", first + 1, first + room, all.len());
        free = grid.put(free, edge, &text, ink(QUIET)) + 1;
    }
    let most = end - free - width(" Kept on  ");
    let text = format!(" Kept on {} ", cut(computer, most.min(16)));
    grid.right(end, edge, &text, ink(QUIET));

    let (block, step) = if columns < 40 {
        ("▄", 2)
    } else {
        ("▄▄", 3)
    };
    for (index, one) in all.into_iter().enumerate().skip(first).take(room) {
        let y = y + 1 + index - first;
        // Each row stands on its own ground.
        grid.fill(x + 1, y, columns - 2, 1, TILE.of(one));
        let look = ink(WHITE.of(one));
        match index == own {
            true => grid.put(x + 2, y, &format!("▶ {}", one.name()), look.bold()),
            false => grid.put(x + 4, y, one.name(), look),
        };
        let bars = [CPU, GPU, MEMORY, HEAT, POWER, EMBER];
        for (place, color) in bars.into_iter().rev().enumerate() {
            let x = x + columns - 1 - step * (place + 1);
            grid.put(x, y, block, ink(color.of(one)));
        }
    }
}
