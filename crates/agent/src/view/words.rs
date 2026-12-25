//! How a terminal writes a number, a time and a name: exactly as the page (`web/src`). `shown.json` has the
//! cases, and `shown.rs` the test.

use t3th3r_proto::v2::clean_name;

/// A half goes up here, as in `toFixed` of a browser. Rust takes the even number.
fn fixed(value: f64, places: i32) -> String {
    let is_half = (value * 2_f64.powi(places + 1)) % 2.0 == 1.0;
    let value = if is_half { value.next_up() } else { value };
    format!("{value:.*}", places as usize)
}

/// Without decimals, and with a comma before each three digits.
fn whole(value: f64) -> String {
    let digits = format!("{:.0}", value.round());
    let mut text = String::new();
    for (index, digit) in digits.char_indices() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// With one decimal below 100. Something small is not 0.
pub fn watts(value: f64) -> String {
    match value {
        0.0 => "0".into(),
        ..0.05 => "<0.1".into(),
        ..99.95 => fixed(value, 1),
        _ => whole(value),
    }
}

/// The cents for so many watts in an hour, or for so many watt-hours. `price` is the one of a kilowatt-hour.
pub fn cost_of(value: f64, price: f64) -> f64 {
    value * price / 1_000.0
}

/// What an hour costs, and its unit. The rounded number decides the form, so that 99.96 is no "100.0".
pub fn an_hour(cents: f64) -> (String, &'static str) {
    let is_below = |limit: f64, places| {
        fixed(cents, places)
            .parse()
            .is_ok_and(|cents: f64| cents < limit)
    };
    if !is_below(100.0, 1) {
        return (dollars(cents), "/h");
    }
    let text = match cents {
        0.0 => "0".into(),
        ..0.005 => "<0.01".into(),
        _ => fixed(cents, if is_below(1.0, 2) { 2 } else { 1 }),
    };
    (text, "¢/h")
}

pub fn dollars(cents: f64) -> String {
    if cents > 0.0 && cents < 0.5 {
        return "<$0.01".into();
    }
    let cents = cents.round();
    format!("${}.{:02}", whole((cents / 100.0).floor()), cents % 100.0)
}

/// An age, without "ago".
pub fn old(ms: u64) -> String {
    let (seconds, minutes, hours) = (ms / 1_000, ms / 60_000, ms / 3_600_000);
    match () {
        () if seconds == 0 => "<1 s".into(),
        () if minutes == 0 => format!("{seconds} s"),
        () if hours == 0 => format!("{minutes} min"),
        () if hours < 24 => format!("{hours} h {} min", minutes % 60),
        () => format!("{} d {} h", hours / 24, hours % 24),
    }
}

/// Text of a machine or of the hub on one line, without the letters that nobody can see and without a code for
/// the terminal.
pub fn visible(raw: &str) -> String {
    let mut line = String::new();
    for letter in raw.chars() {
        if letter.is_whitespace() {
            if !line.ends_with(' ') {
                line.push(' ');
            }
        } else if clean_name(letter.encode_utf8(&mut [0; 4])).is_some() {
            line.push(letter);
        }
    }
    line
}

/// The name of a machine.
pub fn name(raw: &str) -> String {
    let line = visible(raw);
    // What the hub adds to the second machine with the same name, such as " (2)".
    let is_number = |text: &str| {
        let digits = text
            .strip_prefix(" (")
            .and_then(|text| text.strip_suffix(')'));
        digits.is_some_and(|digits| {
            (1..=4).contains(&digits.len()) && digits.bytes().all(|digit| digit.is_ascii_digit())
        })
    };
    match line.trim_end() {
        "" => "unnamed".into(),
        number if is_number(number) => format!("unnamed{number}"),
        name => name.trim_start().into(),
    }
}

/// What an alert says. `machine` is the name.
pub fn alert(kind: &str, machine: &str) -> String {
    match kind {
        "offline" => format!("{machine} is offline"),
        "heat" => format!("{machine} is hot"),
        "memory_pressure" => format!("Memory tight on {machine}"),
        "stale" => format!("{machine} does not answer"),
        _ => format!("{}: {machine}", visible(kind).trim()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hub takes no such name, but a terminal would obey these letters.
    #[test]
    fn no_name_and_no_word_is_a_code_for_the_terminal() {
        for (raw, expected) in [
            ("\u{1b}[31mDesk\u{1b}[0m", "[31mDesk[0m"),
            ("\u{1b}]0;title\u{7}Desk (2)", "]0;titleDesk (2)"),
            ("Desk\u{9b}31m\r\n(2)", "Desk31m (2)"),
            ("\u{1b}\u{8}", "unnamed"),
        ] {
            assert_eq!(name(raw), expected);
        }
        assert_eq!(alert("\u{1b}[2Jnew\n", "Desk"), "[2Jnew: Desk");
    }
}
