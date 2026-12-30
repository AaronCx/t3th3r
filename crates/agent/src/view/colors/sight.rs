//! How well somebody can read a color on another one, and tell two of them apart. Only for the tests of the themes.

use super::super::cells::is_drawing;
use super::super::schemes::Scheme;
use super::*;

/// Without the curve of a screen, from 0 to 1.
fn light(Value(parts): Value) -> [f64; 3] {
    parts.map(|part| match f64::from(part) / 255.0 {
        dark if dark <= 0.04045 => dark / 12.92,
        part => ((part + 0.055) / 1.055).powf(2.4),
    })
}

fn sum(parts: [f64; 3], weights: [f64; 3]) -> f64 {
    let all = parts.into_iter().zip(weights);
    all.map(|(part, weight)| part * weight).sum()
}

/// The contrast of WCAG, from 1 to 21. Small letters need 4.5.
pub fn contrast(one: Value, other: Value) -> f64 {
    let of = |own| sum(light(own), [0.2126, 0.7152, 0.0722]) + 0.05;
    let (one, other) = (of(one), of(other));
    one.max(other) / one.min(other)
}

/// How different two colors look: the distance in OKLab, times 100.
pub fn distance(one: Value, other: Value) -> f64 {
    between(light(one), light(other))
}

/// The same for somebody who cannot tell red from green, in the worse one of the two forms (Machado and others, 2009).
pub fn distance_without_red_and_green(one: Value, other: Value) -> f64 {
    const FORMS: [[[f64; 3]; 3]; 2] = [
        [
            [0.152286, 1.052583, -0.204868],
            [0.114503, 0.786281, 0.099216],
            [-0.003882, -0.048116, 1.051998],
        ],
        [
            [0.367322, 0.860646, -0.227968],
            [0.280085, 0.672501, 0.047413],
            [-0.011820, 0.042940, 0.968881],
        ],
    ];
    let seen = |form: [[f64; 3]; 3], own| {
        let own = light(own);
        form.map(|weights| sum(own, weights).clamp(0.0, 1.0))
    };
    let [one, other] = FORMS.map(|form| between(seen(form, one), seen(form, other)));
    one.min(other)
}

fn between(one: [f64; 3], other: [f64; 3]) -> f64 {
    let [one, other] = [one, other].map(lab);
    let parts = one.into_iter().zip(other);
    100.0
        * parts
            .map(|(one, other)| (one - other).powi(2))
            .sum::<f64>()
            .sqrt()
}

fn lab(light: [f64; 3]) -> [f64; 3] {
    let cones = [
        [0.4122214708, 0.5363325363, 0.0514459929],
        [0.2119034982, 0.6806995451, 0.1073969566],
        [0.0883024619, 0.2817188376, 0.6299787005],
    ];
    let cones = cones.map(|weights| sum(light, weights).cbrt());
    [
        [0.2104542553, 0.7936177850, -0.0040720468],
        [1.9779984951, -2.4285922050, 0.4505937099],
        [0.0259040371, 0.7827717662, -0.8086757660],
    ]
    .map(|weights| sum(cones, weights))
}

/// What a terminal shows of a color, with all of them or with 256.
pub fn seen(color: Color, scheme: Scheme, is_indexed: bool) -> Value {
    let (value, number) = color.look(scheme);
    match is_indexed {
        true => of_number(number.unwrap_or_else(|| value.nearest())),
        false => value,
    }
}

/// How far the number of a role is from its color.
pub fn distance_of_number(role: Role, scheme: Scheme) -> f64 {
    let [own, number] = [false, true].map(|is_indexed| seen(whole(role), scheme, is_indexed));
    distance(own, number)
}

/// What is wrong with this sign in a theme.
pub fn fault(
    sign: char,
    ink: Color,
    ground: Color,
    scheme: Scheme,
    is_indexed: bool,
) -> Option<String> {
    let of = |color| seen(color, scheme, is_indexed);
    let (is_old, is_part) = (ink.role == Role::Quiet, |color: Color| color.part < 1.0);
    // The dark part of a bar is ink and ground at once, and stands on this one.
    let below = match sign {
        '▒' => whole(if is_old { Role::Tile } else { ink.ground }),
        _ => ground,
    };
    let own = contrast(of(ink), of(below));
    let least = match sign {
        '▒' | '░' if is_part(ink) && !is_old => {
            let from_bar = distance(of(ink), of(whole(ink.role)));
            let least = if sign == '▒' { 8.0 } else { 0.1 };
            if from_bar < least {
                return Some(format!("{from_bar:.2} from the bar"));
            }
            1.25
        }
        // The last cell of a bar, before the dark part or before the dots. It must not look like a third part.
        '▉'..='▏' if ground.part == 0.15 => {
            let [full, rest] = [ink, ground].map(|own| contrast(of(own), of(whole(ground.ground))));
            return (rest > full * 0.7).then(|| format!("a third part, {rest:.2} and {full:.2}"));
        }
        '▉'..='▏' if is_part(ground) => return None,
        _ if is_part(ink) && is_old => {
            let Value([red, green, blue]) = of(ink);
            // The bars of a silent hub.
            if is_indexed && ink.ground == Role::Page && [green, blue] != [red; 2] {
                return Some("no gray".into());
            }
            1.25
        }
        // Only a line around something.
        '─'..='╿' if ink == FRAME => 1.1,
        // The watts of Flexoki Light. A bar has all of its color.
        _ if ink.part == OF_GRAPH => 2.4,
        _ if is_drawing(sign) => 3.0,
        // Only while the hub is silent, on the head of a table and on a bar.
        _ if ground.part < 1.0 || (is_old && ground.role == Role::Head) => 3.9,
        // The first theme had this from the beginning.
        _ if is_indexed && scheme == Scheme::FIRST && ink.role == Role::MemoryWord => 4.2,
        _ => 4.5,
    };
    (own < least).then(|| format!("{own:.2} < {least}"))
}

#[test]
fn the_formulas_give_the_known_numbers() {
    let [black, white, alert, green] = [0x000000, 0xFFFFFF, 0xF97316, 0x70B445].map(value);
    let near = |own: f64, expected: f64| assert!((own - expected).abs() < 0.05, "{own}");
    near(contrast(white, black), 21.0);
    near(contrast(value(0x777777), white), 4.48);
    near(distance(black, white), 100.0);
    near(distance(alert, alert), 0.0);
    // The two are close only for somebody who cannot tell red from green.
    near(distance(alert, green), 24.1);
    near(distance_without_red_and_green(alert, green), 4.5);
}
