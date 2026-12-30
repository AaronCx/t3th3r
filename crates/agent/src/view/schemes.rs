//! The color themes: how each role of a color looks in each one. The page has the same ones in `web/src/page.css`, and
//! docs/themes.md says whose colors they are.

use super::colors::{OF_GRAPH, Role, Value, value};

/// One of them, by its place in the list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scheme(usize);

struct Theme {
    name: &'static str,
    is_light: bool,
    /// The colors of the roles in `BASE`.
    base: [u32; 12],
    /// So much of the color of a reading has a word in it, and the rest is that of the text.
    word: f64,
    /// What it does not mix.
    own: &'static [(Role, u32)],
}

/// Each theme has a color for these.
const BASE: [Role; 12] = [
    Role::Page,
    Role::Tile,
    Role::Text,
    Role::Quiet,
    Role::Accent,
    Role::Alert,
    Role::Cpu,
    Role::Gpu,
    Role::Memory,
    Role::Heat,
    Role::Power,
    Role::Where,
];

/// `base` has the grounds, the letters, the accent and the alert first, then the readings and the machine of a program.
#[rustfmt::skip]
const THEMES: [Theme; 12] = [
    Theme {
        name: "T3TH3R", is_light: false, word: 1.0,
        base: [
            0x0C0E12, 0x161A22, 0xF5F5F4, 0xA8A29E, 0x2F74E0, 0xF97316,
            0x70B445, 0xC39DEE, 0x408DEA, 0xD9629A, 0xF9D544, 0x7CC7D9,
        ],
        own: &[
            (Role::Alarm, 0x1C1A1D), (Role::Panel, 0x0F1218), (Role::Stripe, 0x1A1F28),
            (Role::Head, 0x2C3340), (Role::Chosen, 0x1D62C9), (Role::Foot, 0x222A35),
            (Role::Badge, 0x2B6CD6), (Role::On, 0xF5F5F4), (Role::Frame, 0x3A414D),
            (Role::Link, 0x6EA8F5), (Role::Online, 0x34C759), (Role::Key, 0xFF9A3D),
            (Role::By, 0x8FD062),
        ],
    },
    Theme {
        name: "Soft", is_light: false, word: 0.95,
        base: [
            0x101010, 0x161616, 0xB9B8B5, 0x8D8C89, 0x635DCB, 0xCF7429,
            0x6C9353, 0xBA94C9, 0x737BCA, 0xC2647D, 0xC2A862, 0x74A5AB,
        ],
        own: &[
            (Role::On, 0xEDEDEB), (Role::Badge, 0x4D48AF), (Role::Chosen, 0x4D48AF),
            (Role::Link, 0x9DA3DC),
        ],
    },
    Theme {
        name: "Dark Modern", is_light: false, word: 0.95,
        base: [
            0x181818, 0x1F1F1F, 0xCCCCCC, 0x9D9D9D, 0x0078D4, 0xE8912D,
            0x89D185, 0xC586C0, 0x4DAAFC, 0xD16969, 0xDCDCAA, 0x4EC9B0,
        ],
        own: &[(Role::On, 0xFFFFFF)],
    },
    Theme {
        name: "Dracula", is_light: false, word: 0.95,
        base: [
            0x21222C, 0x282A36, 0xF8F8F2, 0xA3ACC8, 0xBD93F9, 0xFF6E6E,
            0x50FA7B, 0xBD93F9, 0x8BE9FD, 0xFFB86C, 0xF1FA8C, 0xFF79C6,
        ],
        own: &[(Role::On, 0x21222C), (Role::Badge, 0xBD93F9), (Role::Chosen, 0xBD93F9)],
    },
    Theme {
        name: "Night Owl", is_light: false, word: 0.95,
        base: [
            0x01111D, 0x011627, 0xD6DEEB, 0x89A4BB, 0x7E57C2, 0xF78C6C,
            0xC5E478, 0xC792EA, 0x7FDBCA, 0xEF5350, 0xFFCB8B, 0x82AAFF,
        ],
        own: &[(Role::On, 0xFFFFFF), (Role::Online, 0x22DA6E), (Role::Link, 0x82AAFF)],
    },
    Theme {
        name: "One Dark", is_light: false, word: 0.85,
        base: [
            0x21252B, 0x282C34, 0xD7DAE0, 0x9DA5B4, 0x4D78CC, 0xFF8A3D,
            0x98C379, 0xC678DD, 0x56B6C2, 0xE06C75, 0xE5C07B, 0x61AFEF,
        ],
        own: &[(Role::On, 0xFFFFFF), (Role::Link, 0x61AFEF)],
    },
    Theme {
        name: "Tokyo Night", is_light: false, word: 0.95,
        base: [
            0x16161E, 0x1A1B26, 0xC0CAF5, 0x9AA5CE, 0x7AA2F7, 0xFF8243,
            0x9ECE6A, 0xBB9AF7, 0x7DCFFF, 0xF7768E, 0xE0AF68, 0x73DACA,
        ],
        own: &[
            (Role::On, 0xFFFFFF), (Role::Badge, 0x3D59A1), (Role::Chosen, 0x3D59A1),
            (Role::Link, 0x7AA2F7),
        ],
    },
    Theme {
        name: "Gruvbox Dark", is_light: false, word: 0.7,
        base: [
            0x1D2021, 0x282828, 0xEBDBB2, 0xA89984, 0x458588, 0xFE8019,
            0x8EC07C, 0xD3869B, 0x458588, 0xFB4934, 0xFABD2F, 0x83A598,
        ],
        own: &[
            (Role::On, 0xFBF1C7), (Role::Badge, 0x076678), (Role::Chosen, 0x076678),
            (Role::Online, 0xB8BB26), (Role::Link, 0x83A598), (Role::OnBar, 0x000000),
        ],
    },
    Theme {
        name: "Catppuccin Mocha", is_light: false, word: 0.95,
        base: [
            0x181825, 0x1E1E2E, 0xCDD6F4, 0xA6ADC8, 0xCBA6F7, 0xFF9A5C,
            0xA6E3A1, 0xF5C2E7, 0x89B4FA, 0xF38BA8, 0xF9E2AF, 0x94E2D5,
        ],
        own: &[(Role::On, 0x11111B), (Role::Badge, 0xCBA6F7), (Role::Chosen, 0xCBA6F7)],
    },
    Theme {
        name: "Lime", is_light: false, word: 0.82,
        base: [
            0x20211C, 0x292A24, 0xF4F3EC, 0xA9A794, 0xF0609A, 0xFF9234,
            0xA2DC3C, 0xF0609A, 0x66D3EA, 0xE45C48, 0xE8D870, 0x66D3EA,
        ],
        own: &[
            (Role::On, 0x1A1B16), (Role::Badge, 0xF0609A), (Role::Chosen, 0xF0609A),
            (Role::Link, 0x66D3EA),
        ],
    },
    Theme {
        name: "Light Modern", is_light: true, word: 0.95,
        base: [
            0xF8F8F8, 0xFFFFFF, 0x3B3B3B, 0x616161, 0x005FB8, 0xC72E0F,
            0x16825D, 0x652D90, 0x0070C1, 0xB5206B, 0x946800, 0x001080,
        ],
        own: &[(Role::On, 0xFFFFFF)],
    },
    Theme {
        name: "Flexoki Light", is_light: true, word: 0.75,
        base: [
            0xF2F0E5, 0xFFFCF0, 0x100F0F, 0x575653, 0x205EA6, 0xAF3029,
            0x66800B, 0x5E409D, 0x3171B2, 0xA02F6F, 0xAD8301, 0x1C6C66,
        ],
        own: &[(Role::On, 0xFFFCF0), (Role::Key, 0x9D4310)],
    },
];

/// All others, unless a theme has its own: so much of the first color on the second one, in a dark theme and in a light
/// one.
const MIXES: [(Role, Role, Role, [f64; 2]); 14] = [
    (Role::Panel, Role::Page, Role::Tile, [0.6, 0.6]),
    (Role::Alarm, Role::Alert, Role::Tile, [0.04, 0.05]),
    (Role::Stripe, Role::Text, Role::Tile, [0.03, 0.04]),
    (Role::Head, Role::Text, Role::Tile, [0.11, 0.14]),
    (Role::Foot, Role::Text, Role::Tile, [0.06, 0.09]),
    (Role::Badge, Role::Accent, Role::Page, [0.93, 1.0]),
    (Role::Chosen, Role::Accent, Role::Page, [0.85, 1.0]),
    (Role::Link, Role::Memory, Role::Text, [0.75, 0.75]),
    (Role::Online, Role::Cpu, Role::Cpu, [1.0, 1.0]),
    (Role::Key, Role::Alert, Role::Power, [0.5, 0.5]),
    (Role::By, Role::Cpu, Role::Text, [0.78, 0.7]),
    // The page does not have these.
    (Role::OnBar, Role::Page, Role::Tile, [1.0, 0.0]),
    (Role::Frame, Role::Text, Role::Tile, [0.18, 0.18]),
    (Role::Vram, Role::Memory, Role::Text, [0.78, 0.78]),
];

/// A color that is strong enough for a bar can be too weak for small letters. So these have a second role.
const WORDS: [(Role, Role); 8] = [
    (Role::Online, Role::OnlineWord),
    (Role::Alert, Role::AlertWord),
    (Role::Cpu, Role::CpuWord),
    (Role::Gpu, Role::GpuWord),
    (Role::Memory, Role::MemoryWord),
    (Role::Vram, Role::VramWord),
    (Role::Heat, Role::HeatWord),
    (Role::Power, Role::PowerWord),
];

/// The number of the 256 colors, one column for each theme. The nearest one often looks wrong, and all dark grounds
/// are grays there. A test has the rules for them.
#[rustfmt::skip]
const NUMBERS: [(Role, [u8; 12]); 35] = [
    // T3TH3R, Soft, Dark Modern, Dracula, Night Owl, One Dark, Tokyo Night, Gruvbox Dark, Catppuccin Mocha, Lime,
    // Light Modern, Flexoki Light
    (Role::Page,       [233, 232, 233, 234, 232, 235, 233, 234, 233, 234, 255, 255]),
    (Role::Tile,       [234, 233, 234, 235, 233, 236, 234, 235, 234, 235, 231, 231]),
    (Role::Alarm,      [234, 233, 234, 235, 233, 236, 234, 235, 234, 235, 231, 231]),
    (Role::Panel,      [233, 232, 233, 234, 232, 235, 233, 234, 233, 234, 255, 255]),
    (Role::Stripe,     [235, 234, 235, 236, 234, 237, 235, 236, 235, 236, 255, 255]),
    (Role::Head,       [237, 236, 237, 238, 236, 239, 237, 238, 237, 238, 253, 253]),
    (Role::Chosen,     [ 26,  61,  25, 141,  61,  25,  25,  24, 183, 205,  25,  25]),
    (Role::Foot,       [236, 235, 236, 237, 235, 238, 236, 237, 236, 237, 254, 254]),
    (Role::Badge,      [ 26,  61,  25, 141,  98,  26,  25,  24, 183, 205,  25,  25]),
    (Role::Text,       [255, 251, 252, 231, 253, 255, 189, 222, 189, 255, 237, 233]),
    (Role::Quiet,      [248, 246, 247, 146, 109, 249, 110, 248, 146, 248, 241, 240]),
    (Role::On,         [255, 255, 231, 235, 231, 231, 231, 230, 233, 234, 231, 231]),
    (Role::OnBar,      [233, 232, 233, 234, 232, 235, 233,  16, 233, 234, 231, 231]),
    (Role::Frame,      [240, 238, 239, 240, 238, 241, 239, 240, 239, 240, 250, 250]),
    (Role::Accent,     [ 32,  62,  32, 141,  98,  68, 111,  66, 183, 205,  25,  25]),
    (Role::Link,       [ 75, 146,  75, 159, 111,  75, 111, 109, 111,  45,  25,  24]),
    (Role::Online,     [ 77,  65, 114,  84,  41, 150, 149, 142, 114, 148,  29,  64]),
    (Role::Key,        [209, 172, 179, 215, 216, 215, 208, 214, 222, 214, 124, 124]),
    (Role::Where,      [116,  73,  43, 212, 111,  75,  79, 109,  80, 152,  18,  23]),
    (Role::By,         [114, 107, 114,  84, 150, 150, 150, 150, 114, 149,  23,  58]),
    (Role::Alert,      [208, 166, 172, 203, 209, 208, 209, 208, 208, 208, 160, 124]),
    (Role::Cpu,        [ 71,  65, 114,  84, 149, 150, 149, 107, 114, 148,  29,  64]),
    (Role::Gpu,        [183, 139, 176, 141, 177, 177, 141, 175, 225, 205,  54,  55]),
    (Role::Memory,     [ 68,  68,  75, 117, 116,  73, 117,  66, 111,  81,  25,  25]),
    (Role::Vram,       [ 75, 104,  75, 159, 116, 109, 117,  73, 111, 116,  25,  25]),
    (Role::Heat,       [168, 168, 167, 215, 167, 167, 204, 196, 211, 167, 125, 125]),
    (Role::Power,      [221, 179, 187, 228, 223, 179, 179, 221, 222, 186,  94,  94]),
    (Role::OnlineWord, [ 77,  65, 114,  84,  41, 150, 149, 142, 114, 148,  22,  58]),
    (Role::AlertWord,  [208, 173, 172, 210, 209, 216, 209, 208, 208, 208, 124, 124]),
    (Role::CpuWord,    [ 71,  71, 114,  84, 149, 150, 149, 107, 114, 148,  22,  58]),
    (Role::GpuWord,    [183, 139, 176, 141, 177, 177, 141, 175, 225, 205,  54,  55]),
    (Role::MemoryWord, [ 68,  68,  75, 117, 116,  74, 117,  73, 111,  81,  25,  25]),
    (Role::VramWord,   [ 75, 104,  75, 159, 116, 109, 117,  73, 111, 116,  25,  25]),
    (Role::HeatWord,   [168, 168, 167, 215, 167, 174, 204, 203, 211, 203, 125, 125]),
    (Role::PowerWord,  [221, 179, 187, 228, 223, 179, 179, 221, 222, 186,  94,  94]),
];

/// So much of a role gets the most similar number. These would look wrong: the gray bars of a silent hub violet.
const PARTS: [(&str, Role, f64, u8); 1] = [("Tokyo Night", Role::Quiet, 0.42, 240)];

impl Role {
    /// The one for letters.
    pub fn word(self) -> Self {
        let word = WORDS.iter().find(|(role, _)| *role == self);
        word.map_or(self, |(_, word)| *word)
    }
}

impl Scheme {
    /// Until somebody chooses.
    pub const FIRST: Self = Self(0);

    /// In the order of the list.
    pub fn all() -> impl Iterator<Item = Self> {
        (0..THEMES.len()).map(Self)
    }

    pub fn name(self) -> &'static str {
        THEMES[self.0].name
    }

    /// Its name for a file and a command, such as "night-owl".
    pub fn id(self) -> String {
        self.name().to_ascii_lowercase().replace(' ', "-")
    }

    pub fn of_id(id: &str) -> Option<Self> {
        Self::all().find(|one| one.id() == id)
    }

    /// The one that is so many places further down. The first and the last one are the ends.
    pub fn step(self, places: isize) -> Self {
        Self(self.0.saturating_add_signed(places).min(THEMES.len() - 1))
    }

    /// After the last one comes the first one.
    pub fn next(self) -> Self {
        Self((self.0 + 1) % THEMES.len())
    }

    /// The number of so much of a role, if somebody has chosen one. A graph has that of its bar.
    pub fn number(self, role: Role, part: f64) -> Option<u8> {
        if part == 1.0 || part == OF_GRAPH {
            return Some(NUMBERS[role as usize].1[self.0]);
        }
        let own = (self.name(), role, part);
        let mut parts = PARTS.iter();
        parts.find_map(|(name, role, part, number)| {
            ((*name, *role, *part) == own).then_some(*number)
        })
    }

    pub fn value(self, role: Role) -> Value {
        let theme = &THEMES[self.0];
        let base = BASE.iter().zip(theme.base);
        let mut own = base.chain(theme.own.iter().map(|(role, own)| (role, *own)));
        if let Some((_, own)) = own.find(|(own, _)| **own == role) {
            return value(own);
        }
        let of = |own: Role, ground: Role, part| self.value(own).on(self.value(ground), part);
        if let Some((own, _)) = WORDS.iter().find(|(_, word)| *word == role) {
            return of(*own, Role::Text, theme.word);
        }
        let mix = MIXES.iter().find(|(mixed, ..)| *mixed == role);
        let (_, own, ground, parts) = mix.expect("each role has a color");
        of(*own, *ground, parts[usize::from(theme.is_light)])
    }
}

#[cfg(test)]
mod tests {
    use super::super::colors::sight::*;
    use super::super::colors::*;
    use super::*;

    const PAGE_STYLE: &str = include_str!("../../../../web/src/page.css");

    #[test]
    fn the_themes_have_the_names_and_the_order_of_the_page() {
        let page = include_str!("../../../../web/src/schemes.ts");
        let rows = page.lines().filter_map(|line| line.strip_prefix("  ['"));
        let rows: Vec<_> = rows.collect();
        let own: Vec<_> = Scheme::all()
            .map(|one| {
                // The page has no class for the first one.
                let id = (one != Scheme::FIRST).then_some(one.id());
                format!("{}', '{}'],", id.unwrap_or_default(), one.name())
            })
            .collect();
        assert_eq!(own, rows);
        for one in Scheme::all() {
            assert_eq!(Scheme::of_id(&one.id()), Some(one));
        }
        for id in ["", "Dracula", "drac", "dracula soft"] {
            assert_eq!(Scheme::of_id(id), None);
        }
    }

    /// The rule of the style that begins with these selectors.
    fn rule(selectors: &str) -> &'static str {
        let (_, rest) = PAGE_STYLE.split_once(selectors).expect(selectors);
        rest.split_once('}').expect("its end").0
    }

    /// The color of a name in these rules. The first one that has it counts.
    fn of_page(rules: &[&str], name: &str) -> Option<Value> {
        let start = format!("\n  --{name}: ");
        let line = rules.iter().find_map(|rule| rule.split_once(&start))?.1;
        let text = line.split_once(';')?.0;
        if let Some(number) = text.strip_prefix('#') {
            return u32::from_str_radix(number, 16).ok().map(value);
        }
        let Some(mix) = text.strip_prefix("color-mix(in srgb, var(--") else {
            let name = text.strip_prefix("var(--")?;
            return of_page(rules, name.trim_end_matches(')'));
        };
        let (own, rest) = mix.split_once(") ")?;
        let (part, ground) = rest.split_once("%, var(--")?;
        let ground = of_page(rules, ground.trim_end_matches(')'))?;
        let part: f64 = part.parse().ok()?;
        Some(of_page(rules, own)?.on(ground, part / 100.0))
    }

    #[test]
    fn each_theme_has_the_colors_of_the_page() {
        let mut count = 0;
        for (one, theme) in Scheme::all().zip(&THEMES) {
            let own = match one {
                Scheme::FIRST => "\nhtml,\n.first {".into(),
                _ => format!("\n}}\n\n.{} {{", one.id()),
            };
            let own = rule(&own);
            let light = rule("}\n\n.light-modern,\n.flexoki-light {");
            let light = if theme.is_light { light } else { "" };
            let all = match one {
                Scheme::FIRST => "",
                _ => rule(".lime,\n.light-modern,\n.flexoki-light {"),
            };
            let rules = [own, light, all];
            for (role, _) in NUMBERS {
                let name = format!("{role:?}").to_lowercase();
                if let Some(expected) = of_page(&rules, &name) {
                    assert_eq!(one.value(role), expected, "{name} in {}", one.name());
                    count += 1;
                }
            }
            let word = rules.iter().find_map(|rule| rule.split_once("--word: "));
            let word = word.map(|(_, rest)| rest.split_once('%').unwrap().0);
            let word = word.map_or(100.0, |word| word.parse().unwrap());
            assert_eq!(theme.word, word / 100.0, "{}", one.name());
        }
        // Only the letters on a bar, the frame, the VRAM and the words are not there.
        assert_eq!(count, 12 * (NUMBERS.len() - 11));
        let words = ".light-modern, .flexoki-light) :is(";
        let words = rule(words);
        assert!(words.contains("var(--color, var(--text)) var(--word), var(--text))"));
    }

    #[test]
    fn each_role_has_its_row_in_the_table_of_the_numbers() {
        for (place, (role, _)) in NUMBERS.into_iter().enumerate() {
            assert_eq!(role as usize, place, "{role:?}");
        }
    }

    /// The other rules are about contrast. For them a link could also be orange.
    #[test]
    fn each_number_is_near_its_color() {
        let mut faults = Vec::new();
        for one in Scheme::all() {
            for (role, _) in NUMBERS {
                let own = distance_of_number(role, one);
                if own > 13.0 {
                    faults.push(format!("{} {role:?}: {own:.1}", one.name()));
                }
            }
        }
        assert!(faults.is_empty(), "{}", faults.join("\n"));
    }

    /// In all colors and with 256 ones. That words and bars can be read is a test of the pictures.
    #[test]
    fn nobody_takes_one_reading_for_another_one_or_for_an_alert() {
        let six = [CPU, GPU, MEMORY, HEAT, POWER, EMBER];
        let mut faults = Vec::new();
        for (one, is_indexed) in Scheme::all().flat_map(|one| [(one, false), (one, true)]) {
            let of = |color| seen(color, one, is_indexed);
            let mut say = |own: f64, least: f64, what: &str, colors: [Color; 2]| {
                if own < least {
                    let form = if is_indexed { "256" } else { "all" };
                    let name = one.name();
                    faults.push(format!(
                        "{name} {form}: {what} {own:.2} < {least}, {colors:?}"
                    ));
                }
            };
            for (index, first) in six.into_iter().enumerate() {
                for second in six.into_iter().skip(index + 1) {
                    let pair = [first, second];
                    say(distance(of(first), of(second)), 10.0, "colors", pair);
                    let own = distance_without_red_and_green(of(first), of(second));
                    // The first theme had this between CPU and alert from the beginning.
                    let least = if second == EMBER { 4.49 } else { 6.0 };
                    if index < 3 && ![HEAT, POWER].contains(&second) {
                        say(own, least, "without red and green", pair);
                    }
                }
                let words = [first, EMBER].map(Color::word);
                if first != EMBER {
                    say(distance(of(words[0]), of(words[1])), 8.0, "words", words);
                }
            }
            say(
                distance(of(GREEN), of(EMBER)),
                15.0,
                "online",
                [GREEN, EMBER],
            );
            if !is_indexed {
                // Of 256 colors some themes have only one for both.
                let pair = [MEMORY, VRAM];
                say(distance(of(MEMORY), of(VRAM)), 1.0, "memories", pair);
            }
            for (letters, ground) in [(ON, BADGE), (ON, CHOSEN_ROW), (ON_BAR, EMBER)] {
                let own = contrast(of(letters), of(ground));
                say(own, 4.5, "letters", [letters, ground]);
            }
        }
        assert!(faults.is_empty(), "{}", faults.join("\n"));
    }
}
