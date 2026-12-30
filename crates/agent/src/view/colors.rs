//! The colors of the page, and the three forms in which a terminal can have them.

/// Red, green and blue.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Value([u8; 3]);

const fn value(number: u32) -> Value {
    let [_, red, green, blue] = number.to_be_bytes();
    Value([red, green, blue])
}

/// What a color is for. A picture knows only this, because two roles can look the same. `LOOKS` says how they look.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Role {
    Page,
    Tile,
    Alarm,
    Panel,
    Stripe,
    Head,
    Chosen,
    Foot,
    Badge,
    Text,
    Quiet,
    On,
    OnBar,
    Frame,
    Accent,
    Link,
    Online,
    Key,
    Where,
    By,
    Alert,
    Cpu,
    Gpu,
    Memory,
    Vram,
    Heat,
    Power,
    OnlineWord,
    AlertWord,
    CpuWord,
    GpuWord,
    MemoryWord,
    VramWord,
    HeatWord,
    PowerWord,
}

/// How each role looks: its value, and its number of the 256 colors. The value is that of the page (`web/src/page.css`)
/// if the page has the role. The nearest number often looks wrong, so each was chosen by eye.
const LOOKS: [(Role, u32, u8); 35] = [
    (Role::Page, 0x0C0E12, 233),
    (Role::Tile, 0x161A22, 234),
    (Role::Alarm, 0x1C1A1D, 234),
    (Role::Panel, 0x0F1218, 233),
    (Role::Stripe, 0x1A1F28, 235),
    (Role::Head, 0x2C3340, 237),
    (Role::Chosen, 0x1D62C9, 26),
    (Role::Foot, 0x222A35, 236),
    (Role::Badge, 0x2B6CD6, 26),
    (Role::Text, 0xF5F5F4, 255),
    (Role::Quiet, 0xA8A29E, 248),
    (Role::On, 0xF5F5F4, 255),
    (Role::OnBar, 0x0C0E12, 233),
    (Role::Frame, 0x3A414D, 240),
    (Role::Accent, 0x2F74E0, 32),
    (Role::Link, 0x6EA8F5, 75),
    (Role::Online, 0x34C759, 77),
    (Role::Key, 0xFF9A3D, 209),
    (Role::Where, 0x7CC7D9, 116),
    (Role::By, 0x8FD062, 114),
    (Role::Alert, 0xF97316, 208),
    (Role::Cpu, 0x70B445, 71),
    (Role::Gpu, 0xC39DEE, 183),
    (Role::Memory, 0x408DEA, 68),
    (Role::Vram, 0x68A4EC, 75),
    (Role::Heat, 0xD9629A, 168),
    (Role::Power, 0xF9D544, 221),
    (Role::OnlineWord, 0x34C759, 77),
    (Role::AlertWord, 0xF97316, 208),
    (Role::CpuWord, 0x70B445, 71),
    (Role::GpuWord, 0xC39DEE, 183),
    (Role::MemoryWord, 0x408DEA, 68),
    (Role::VramWord, 0x68A4EC, 75),
    (Role::HeatWord, 0xD9629A, 168),
    (Role::PowerWord, 0xF9D544, 221),
];

/// How much a graph has of the color of its bar. The rest is the ground.
pub const OF_GRAPH: f64 = 0.8;

/// A role, or so much of it on the ground of another one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    role: Role,
    ground: Role,
    part: f64,
}

const fn whole(role: Role) -> Color {
    Color {
        role,
        ground: role,
        part: 1.0,
    }
}

// Some have the name of a color of the first look. In another one, `WHITE` can be dark.

// The grounds.
pub const PAGE: Color = whole(Role::Page);
pub const TILE: Color = whole(Role::Tile);
/// Of a machine with an alert.
pub const ALERT_TILE: Color = whole(Role::Alarm);
pub const PANEL: Color = whole(Role::Panel);
/// Each second row of a list, and its head.
pub const STRIPE: Color = whole(Role::Stripe);
pub const HEAD: Color = whole(Role::Head);
/// The row that somebody has chosen.
pub const CHOSEN_ROW: Color = whole(Role::Chosen);
/// The first and the last row.
pub const BAR: Color = whole(Role::Foot);
pub const BADGE: Color = whole(Role::Badge);

// The letters and the lines.
pub const WHITE: Color = whole(Role::Text);
pub const QUIET: Color = whole(Role::Quiet);
/// On the badge and in the chosen row.
pub const ON: Color = whole(Role::On);
/// On a bar and on the line of an alert.
pub const ON_BAR: Color = whole(Role::OnBar);
pub const FRAME: Color = whole(Role::Frame);
pub const BLUE: Color = whole(Role::Accent);
pub const LINK: Color = whole(Role::Link);
pub const GREEN: Color = whole(Role::Online);
pub const KEY: Color = whole(Role::Key);
pub const EMBER: Color = whole(Role::Alert);
/// The machine of a program.
pub const CYAN: Color = whole(Role::Where);
/// The column that says the order of a list.
pub const SORTED: Color = whole(Role::By);

// The readings.
pub const CPU: Color = whole(Role::Cpu);
pub const GPU: Color = whole(Role::Gpu);
pub const MEMORY: Color = whole(Role::Memory);
pub const VRAM: Color = whole(Role::Vram);
pub const HEAT: Color = whole(Role::Heat);
pub const POWER: Color = whole(Role::Power);

impl Color {
    /// `part` of this role, from 0 to 1, and the rest of the ground.
    pub fn on(self, ground: Self, part: f64) -> Self {
        debug_assert!(self.part == 1.0 && ground.part == 1.0, "a mix of a mix");
        Self {
            ground: ground.role,
            part,
            ..self
        }
    }

    /// For letters. Small ones are harder to see than a bar or a dot, so some colors have a second role for them.
    pub fn word(self) -> Self {
        let role = match self.role {
            Role::Online => Role::OnlineWord,
            Role::Alert => Role::AlertWord,
            Role::Cpu => Role::CpuWord,
            Role::Gpu => Role::GpuWord,
            Role::Memory => Role::MemoryWord,
            Role::Vram => Role::VramWord,
            Role::Heat => Role::HeatWord,
            Role::Power => Role::PowerWord,
            other => other,
        };
        Self { role, ..self }
    }

    /// Two roles can look the same, and then a terminal has nothing to change.
    pub fn looks_like(self, other: Self) -> bool {
        self == other || self.look() == other.look()
    }

    /// Its value, and its number of the 256 if somebody has chosen one. A graph has that of its bar.
    fn look(self) -> (Value, Option<u8>) {
        let [(_, own, number), (_, below, _)] =
            [self.role, self.ground].map(|role| LOOKS[role as usize]);
        let is_chosen = self.part == 1.0 || self.part == OF_GRAPH;
        (
            value(own).on(value(below), self.part),
            is_chosen.then_some(number),
        )
    }
}

impl Value {
    fn on(self, ground: Self, part: f64) -> Self {
        let mix = |index: usize| {
            let [own, below] = [self, ground].map(|value| f64::from(value.0[index]));
            (own * part + below * (1.0 - part)).round_ties_even() as u8
        };
        Self([mix(0), mix(1), mix(2)])
    }

    /// The number of the most similar one of 240 colors. The first 16 are different in each terminal.
    fn nearest(self) -> u8 {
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
fn of_number(number: u8) -> Value {
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    match number.checked_sub(232) {
        Some(gray) => Value([8 + 10 * gray; 3]),
        None => {
            let place = usize::from(number - 16);
            Value([place / 36, place / 6 % 6, place % 6].map(|step| STEPS[step]))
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
        let (value, number) = color.look();
        let Value([red, green, blue]) = value;
        match self {
            Self::All => Some(format!("{layer};2;{red};{green};{blue}")),
            Self::Indexed => {
                let number = number.unwrap_or_else(|| value.nearest());
                Some(format!("{layer};5;{number}"))
            }
            Self::None => None,
        }
    }
}

/// The part of the style of the page with the colors of its first theme. The other ones have the same names.
#[cfg(test)]
pub fn first_theme() -> &'static str {
    let (_, rest) = include_str!("../../../../web/src/page.css")
        .split_once("\nhtml,\n.first {")
        .expect("the first theme");
    rest.split_once('}').expect("its end").0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whoever changes the first look does it here too.
    #[test]
    fn each_role_keeps_its_value_and_its_number() {
        // The page has no name for some of them.
        let looks = [
            (PAGE, "page", 0x0C0E12, 233),
            (TILE, "tile", 0x161A22, 234),
            (ALERT_TILE, "alarm", 0x1C1A1D, 234),
            (PANEL, "panel", 0x0F1218, 233),
            (STRIPE, "stripe", 0x1A1F28, 235),
            (HEAD, "head", 0x2C3340, 237),
            (CHOSEN_ROW, "chosen", 0x1D62C9, 26),
            (BAR, "foot", 0x222A35, 236),
            (BADGE, "badge", 0x2B6CD6, 26),
            (WHITE, "text", 0xF5F5F4, 255),
            (QUIET, "quiet", 0xA8A29E, 248),
            (ON, "on", 0xF5F5F4, 255),
            (ON_BAR, "", 0x0C0E12, 233),
            (FRAME, "", 0x3A414D, 240),
            (BLUE, "accent", 0x2F74E0, 32),
            (LINK, "link", 0x6EA8F5, 75),
            (GREEN, "online", 0x34C759, 77),
            (KEY, "key", 0xFF9A3D, 209),
            (CYAN, "where", 0x7CC7D9, 116),
            (SORTED, "by", 0x8FD062, 114),
            (EMBER, "alert", 0xF97316, 208),
            (CPU, "cpu", 0x70B445, 71),
            (GPU, "gpu", 0xC39DEE, 183),
            (MEMORY, "memory", 0x408DEA, 68),
            (VRAM, "", 0x68A4EC, 75),
            (HEAT, "heat", 0xD9629A, 168),
            (POWER, "power", 0xF9D544, 221),
            (GREEN.word(), "", 0x34C759, 77),
            (EMBER.word(), "", 0xF97316, 208),
            (CPU.word(), "", 0x70B445, 71),
            (GPU.word(), "", 0xC39DEE, 183),
            (MEMORY.word(), "", 0x408DEA, 68),
            (VRAM.word(), "", 0x68A4EC, 75),
            (HEAT.word(), "", 0xD9629A, 168),
            (POWER.word(), "", 0xF9D544, 221),
        ];
        for (place, (own, name, number, indexed)) in looks.into_iter().enumerate() {
            assert_eq!(own.look(), (value(number), Some(indexed)), "{own:?}");
            // `look` finds a role by its place, and here is each one of them once.
            assert_eq!((own.role as usize, LOOKS[place].0), (place, own.role));
            let line = format!("\n  --{name}: #{number:06X};");
            assert!(name.is_empty() || first_theme().contains(&line), "{line}");
        }
        assert_eq!(looks.len(), LOOKS.len());
    }

    /// Of all mixes that a picture has. The numbers are those of the drawings.
    #[test]
    fn a_mix_gets_the_most_similar_one_of_240_colors_and_never_gray_for_a_color() {
        let number = |color: Color| {
            let (value, number) = color.look();
            number.unwrap_or(value.nearest())
        };
        // In a bar: the cell at the end, so dark that nobody sees a color, and the dots.
        for (own, ground, expected) in [
            (CPU, TILE, [235, 65]),
            (CPU, ALERT_TILE, [235, 65]),
            (CPU, STRIPE, [236, 65]),
            (CPU, PANEL, [235, 65]),
            (GPU, TILE, [236, 97]),
            (GPU, ALERT_TILE, [236, 97]),
            (GPU, STRIPE, [237, 97]),
            (MEMORY, TILE, [236, 25]),
            (MEMORY, ALERT_TILE, [236, 25]),
            (MEMORY, STRIPE, [236, 25]),
            (MEMORY, PANEL, [235, 25]),
            (VRAM, TILE, [236, 67]),
            (VRAM, ALERT_TILE, [236, 67]),
            (EMBER, TILE, [235, 130]),
            (EMBER, ALERT_TILE, [235, 130]),
            (EMBER, STRIPE, [236, 130]),
            (QUIET, TILE, [236, 242]),
            (QUIET, ALERT_TILE, [236, 242]),
            (QUIET, STRIPE, [236, 242]),
            (QUIET, PANEL, [235, 242]),
        ] {
            let numbers = [0.15, 0.6].map(|part| number(own.on(ground, part)));
            assert_eq!(numbers, expected, "{own:?} {ground:?}");
        }
        for (own, expected) in [
            // The rest of the machine behind a program.
            (CPU.on(PANEL, 0.55), 65),
            (MEMORY.on(PANEL, 0.55), 25),
            // A silent hub.
            (QUIET.on(PAGE, 0.42), 239),
            (QUIET.on(PAGE, 0.32), 237),
            (QUIET.on(PAGE, 0.22), 236),
        ] {
            assert_eq!(number(own), expected, "{own:?}");
        }
        assert_eq!(CPU.on(TILE, 0.6).look().0, value(0x4C7637));
        // A graph has the color of its bar.
        for (own, expected) in [(CPU, 71), (GPU, 183), (POWER, 221)] {
            for ground in [TILE, ALERT_TILE, PANEL] {
                assert_eq!(number(own.on(ground, OF_GRAPH)), expected, "{own:?}");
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
