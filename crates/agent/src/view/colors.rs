//! The colors of the page, and the three forms in which a terminal can have them.

/// Red, green and blue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color([u8; 3]);

const fn color(number: u32) -> Color {
    let [_, red, green, blue] = number.to_be_bytes();
    Color([red, green, blue])
}

// The grounds.
pub const PAGE: Color = color(0x0C0E12);
pub const TILE: Color = color(0x161A22);
/// Of a machine with an alert.
pub const ALERT_TILE: Color = color(0x1C1A1D);
pub const PANEL: Color = color(0x0F1218);
/// Each second row of a list, and its head.
pub const STRIPE: Color = color(0x1A1F28);
pub const HEAD: Color = color(0x2C3340);
/// The row that somebody has chosen.
pub const CHOSEN_ROW: Color = color(0x1D62C9);
/// The first and the last row.
pub const BAR: Color = color(0x222A35);
pub const BADGE: Color = color(0x2B6CD6);

// The letters and the lines.
pub const WHITE: Color = color(0xF5F5F4);
pub const QUIET: Color = color(0xA8A29E);
pub const FRAME: Color = color(0x3A414D);
pub const BLUE: Color = color(0x2F74E0);
pub const LINK: Color = color(0x6EA8F5);
pub const GREEN: Color = color(0x34C759);
pub const KEY: Color = color(0xFF9A3D);
pub const EMBER: Color = color(0xF97316);
/// The machine of a program.
pub const CYAN: Color = color(0x7CC7D9);
/// The column that says the order of a list.
pub const SORTED: Color = color(0x8FD062);

// The readings.
pub const CPU: Color = color(0x70B445);
pub const GPU: Color = color(0xC39DEE);
pub const MEMORY: Color = color(0x408DEA);
pub const HEAT: Color = color(0xD9629A);
pub const POWER: Color = color(0xF9D544);

/// How much a graph has of the color of its bar. The rest is the ground.
pub const OF_GRAPH: f64 = 0.8;

/// For these the nearest of the 256 colors looks wrong, so this one was chosen by eye.
const CHOSEN: [(Color, u8); 24] = [
    (PAGE, 233),
    (TILE, 234),
    (ALERT_TILE, 234),
    (PANEL, 233),
    (STRIPE, 235),
    (HEAD, 237),
    (CHOSEN_ROW, 26),
    (BAR, 236),
    (BADGE, 26),
    (WHITE, 255),
    (QUIET, 248),
    (FRAME, 240),
    (BLUE, 32),
    (LINK, 75),
    (GREEN, 77),
    (KEY, 209),
    (EMBER, 208),
    (CYAN, 116),
    (SORTED, 114),
    (CPU, 71),
    (GPU, 183),
    (MEMORY, 68),
    (HEAT, 168),
    (POWER, 221),
];

impl Color {
    /// `part` of this color, from 0 to 1, and the rest of the ground.
    pub fn on(self, ground: Self, part: f64) -> Self {
        let mix = |index: usize| {
            let [own, below] = [self, ground].map(|color| f64::from(color.0[index]));
            (own * part + below * (1.0 - part)).round_ties_even() as u8
        };
        Self([mix(0), mix(1), mix(2)])
    }

    /// The number of the most similar one of 240 colors. The first 16 are different in each terminal.
    fn indexed(self) -> u8 {
        let is_own = |color: Self| {
            let of_graph = |ground| self == color.on(ground, OF_GRAPH);
            self == color || [TILE, ALERT_TILE, PANEL].into_iter().any(of_graph)
        };
        if let Some((_, number)) = CHOSEN.iter().find(|(color, _)| is_own(*color)) {
            return *number;
        }
        let range = |Self(parts): Self| {
            let most = parts.into_iter().max().unwrap_or(0);
            (most, most - parts.into_iter().min().unwrap_or(0))
        };
        let (most, own) = range(self);
        // Nobody sees the hue of these.
        let is_gray = own < 24 || most < 100;
        let far = |number: u8| {
            let other = of_number(number);
            if !is_gray && range(other).1 == 0 {
                return f64::INFINITY;
            }
            let parts = self.0.into_iter().zip(other.0);
            let squares = parts.map(|(own, other)| f64::from(own.abs_diff(other)).powi(2));
            // Without this, a color often becomes a gray, and a dark blue becomes violet.
            let turn = (self.hue() - other.hue()).abs();
            let turn = if is_gray { 0.0 } else { turn.min(1.0 - turn) };
            squares.sum::<f64>() + (turn * 900.0).powi(2)
        };
        let nearest = (16..=255).min_by(|one, other| far(*one).total_cmp(&far(*other)));
        nearest.unwrap_or(16)
    }

    /// The place on the wheel of colors, from 0 to 1. A gray has 0.
    fn hue(self) -> f64 {
        let [red, green, blue] = self.0.map(f64::from);
        let most = red.max(green).max(blue);
        let range = most - red.min(green).min(blue);
        let place = match most {
            _ if range == 0.0 => 0.0,
            _ if most == red => (green - blue) / range,
            _ if most == green => 2.0 + (blue - red) / range,
            _ => 4.0 + (red - green) / range,
        };
        (place / 6.0).rem_euclid(1.0)
    }
}

/// What xterm shows for a number from 16 on: a cube of 6 steps, then 24 grays.
fn of_number(number: u8) -> Color {
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    match number.checked_sub(232) {
        Some(gray) => Color([8 + 10 * gray; 3]),
        None => {
            let place = usize::from(number - 16);
            Color([place / 36, place / 6 % 6, place % 6].map(|step| STEPS[step]))
        }
    }
}

/// What the terminal can show. The colors of a picture are always the same, and only the codes for them differ.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Colors {
    All,
    Indexed,
    /// Only bold and reversed letters.
    None,
}

impl Colors {
    /// `layer` is 38 for the letters and 48 for the ground.
    pub fn code(self, layer: u8, color: Color) -> Option<String> {
        let [red, green, blue] = color.0;
        match self {
            Self::All => Some(format!("{layer};2;{red};{green};{blue}")),
            Self::Indexed => Some(format!("{layer};5;{}", color.indexed())),
            Self::None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_colors_are_those_of_the_page() {
        const PAGE_STYLE: &str = include_str!("../../../../web/src/page.css");
        for (own, rule) in [
            (PAGE, "\nhtml {\n  background: "),
            (TILE, "\n  border-radius: 14px;\n  background: "),
            (
                ALERT_TILE,
                "\n.card.alert {\n  border-color: #F97316;\n  background: ",
            ),
            (WHITE, "\n.row b {\n  color: var(--color, "),
            (QUIET, "\n.sign {\n  flex: none;\n  color: "),
            (GREEN, "\n.sign.online {\n  color: "),
            (EMBER, "\n.sign.look {\n  color: "),
            (MEMORY, "\n.m {\n  --color: "),
            (CPU, "\n.m.cpu,\n:is(.chart, .cap) .cpu {\n  --color: "),
            (
                GPU,
                "\n.m.gpu,\n:is(.chart, .cap) .gpu,\n.more {\n  --color: ",
            ),
            (HEAT, "\n.m.heat {\n  --color: "),
            (
                POWER,
                "\n.m.power,\n:is(.chart, .cap) .power {\n  --color: ",
            ),
            (PANEL, "  background: "),
            (STRIPE, "  background: "),
            (HEAD, "  background: "),
            (BAR, "  background: "),
            (BADGE, "  background: "),
            (CHOSEN_ROW, "\n.tr.sel {\n  background: "),
            (CYAN, "\n.where {\n  color: "),
            (SORTED, "\n.th button.by {\n  color: "),
            (BLUE, "  color: "),
            (LINK, "  color: "),
            (KEY, "  color: "),
        ] {
            let [red, green, blue] = own.0;
            let rule = format!("{rule}#{red:02X}{green:02X}{blue:02X}");
            assert!(PAGE_STYLE.contains(&rule), "{rule}");
        }
    }

    /// The numbers are those of the drawings.
    #[test]
    fn one_of_240_colors_is_similar_and_never_gray_for_a_color() {
        for (own, expected) in [
            (GREEN, 77),
            // The dots of a bar.
            (CPU.on(TILE, 0.6), 65),
            (GPU.on(TILE, 0.6), 97),
            (MEMORY.on(TILE, 0.6), 25),
            (EMBER.on(ALERT_TILE, 0.6), 130),
            (MEMORY.on(WHITE, 0.78), 75),
            // So dark that nobody sees a color.
            (CPU.on(TILE, 0.15), 235),
            (GPU.on(TILE, 0.15), 236),
            (QUIET.on(PAGE, 0.42), 239),
            (QUIET.on(TILE, 0.6), 242),
        ] {
            assert_eq!(own.indexed(), expected, "{own:?}");
        }
        assert_eq!(CPU.on(TILE, 0.6), color(0x4C7637));
        // A graph has the color of its bar.
        for (own, expected) in [(CPU, 71), (GPU, 183), (POWER, 221)] {
            for ground in [TILE, ALERT_TILE, PANEL] {
                assert_eq!(own.on(ground, OF_GRAPH).indexed(), expected, "{own:?}");
            }
        }
    }

    #[test]
    fn each_form_has_its_code() {
        for (colors, expected) in [
            (Colors::All, Some("38;2;249;115;22")),
            (Colors::Indexed, Some("38;5;208")),
            (Colors::None, None),
        ] {
            assert_eq!(colors.code(38, EMBER).as_deref(), expected);
        }
        assert_eq!(Colors::Indexed.code(48, BAR).unwrap(), "48;5;236");
    }
}
