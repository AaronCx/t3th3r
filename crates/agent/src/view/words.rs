//! How a terminal writes a number, a time and a name: exactly as the page (`web/src`). `shown.json` has the
//! cases, and `shown.rs` the test.

use super::cells::cut;
use t3th3r_proto::v2::clean_name;

/// A half goes up here, as in `toFixed` of a browser. Rust takes the even number.
pub fn fixed(value: f64, places: i32) -> String {
    let is_half = (value * 2_f64.powi(places + 1)) % 2.0 == 1.0;
    let value = if is_half { value.next_up() } else { value };
    format!("{value:.*}", places as usize)
}

/// Without decimals, and with a comma before each three digits.
pub fn whole(value: f64) -> String {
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

/// Watts, GB and TB: with one decimal below 100. Something small is not 0.
pub fn short(value: f64) -> String {
    match value {
        0.0 => "0".into(),
        ..0.05 => "<0.1".into(),
        ..99.95 => fixed(value, 1),
        _ => whole(value),
    }
}

/// Cut, so that 89.99% is below the limit of 90%, and 100% is really full.
pub fn percent(value: f64) -> String {
    match value {
        value if value > 0.0 && value < 1.0 => "<1%".into(),
        _ => format!("{}%", value.floor()),
    }
}

const GB: f64 = (1_u64 << 30) as f64;
/// So many GB would be "1,000 GB".
const LARGE: f64 = 999.5;

pub fn size(bytes: f64) -> (String, &'static str) {
    match bytes / GB {
        gb if gb < LARGE => (short(gb), "GB"),
        gb => (short(gb / 1_024.0), "TB"),
    }
}

/// All the memory that is built in. Whole from 4 GB on, because a system keeps a little of it for itself: 15.99 GB
/// are "16 GB".
pub fn installed(bytes: f64) -> String {
    match bytes / GB {
        gb if (4.0..LARGE).contains(&gb) => format!("{} GB", whole(gb)),
        _ => {
            let (value, unit) = size(bytes);
            format!("{value} {unit}")
        }
    }
}

/// A part of the memory, and all of it: "14.9" and "of 16 GB".
pub fn memory(bytes: f64, total: f64) -> (String, String) {
    let (part, all) = (bytes / GB, total / GB);
    let shown = if all < 4.0 { all } else { all.round() };
    // Without this, 31.2 of 31.2 GB would be "31.2 of 31 GB".
    let part = if part <= all { part.min(shown) } else { part };
    let part = if all < LARGE { part } else { part / 1_024.0 };
    (short(part), format!("of {}", installed(total)))
}

/// A part of something that is no hardware, in the unit of that: "5.2" and "of 16.5 GB".
pub fn part(bytes: f64, all: f64) -> (String, String) {
    let (value, unit) = size(all);
    let one = if unit == "TB" { GB * 1_024.0 } else { GB };
    (short(bytes / one), format!("of {value} {unit}"))
}

/// Watt-hours or kilowatt-hours.
pub fn energy(watt_hours: f64) -> (String, &'static str) {
    match watt_hours {
        0.0 => ("0".into(), "Wh"),
        ..0.5 => ("<1".into(), "Wh"),
        ..99.5 => (whole(watt_hours), "Wh"),
        _ => {
            // `toLocaleString` rounds the digits that it would show, and not the exact number like `toFixed`.
            let tenths = (watt_hours / 100.0).round();
            let text = format!("{}.{}", whole((tenths / 10.0).floor()), tenths % 10.0);
            (text, "kWh")
        }
    }
}

/// How long a machine runs.
pub fn duration(seconds: f64) -> String {
    match (seconds / 60.0) as u64 {
        0 => "0 min".into(),
        minutes => old(minutes * 60_000),
    }
}

/// "1 GPU" or "2 GPUs".
pub fn count(number: f64, one: &str) -> String {
    let end = if number == 1.0 { "" } else { "s" };
    format!("{} {one}{end}", whole(number))
}

/// Those that say something, in one line.
pub fn list<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    let parts = parts.into_iter().filter(|part| !part.is_empty());
    parts.collect::<Vec<_>>().join(", ")
}

/// "Desk, Rack and Studio"
pub fn with_and(names: &[String]) -> String {
    match names.split_last() {
        Some((last, others)) if !others.is_empty() => format!("{} and {last}", others.join(", ")),
        _ => names.concat(),
    }
}

/// The thermal state of a Mac.
pub fn heat(level: f64) -> String {
    match level {
        0.0 => "normal".into(),
        1.0 => "warm".into(),
        2.0 => "hot".into(),
        3.0 => "very hot".into(),
        _ => format!("level {level}"),
    }
}

/// How short of memory a Mac is. Nothing for a normal one.
pub fn pressure(level: f64) -> String {
    match level {
        0.0 => String::new(),
        1.0 => "pressure raised".into(),
        2.0 => "pressure high".into(),
        _ => format!("pressure level {level}"),
    }
}

/// Why there is no value. Without a reason the machine does not send it at all.
pub fn reason(word: Option<&str>) -> String {
    match word {
        None => "not measured".into(),
        Some("no_window") => "in a moment".into(),
        Some("not_present") => "none here".into(),
        Some("no_driver") => "no driver".into(),
        Some("access_denied") => "not allowed".into(),
        Some("out_of_range") => "wrong value".into(),
        Some("read_failed") => "read failed".into(),
        Some("system_default") => "not set, so macOS decides".into(),
        Some(word) => visible(word),
    }
}

/// Why nobody measured a machine for some time. Nothing if nobody knows it.
pub fn gap(word: &str) -> String {
    match word {
        "missing" => String::new(),
        "stopped" => "agent stopped".into(),
        "asleep" => "slept".into(),
        _ => visible(word),
    }
}

/// What the watts contain, with one or several GPUs.
pub fn scope(word: &str, has_many: bool) -> String {
    let gpu = if has_many { "GPUs" } else { "GPU" };
    match word {
        "machine" => "whole machine".into(),
        "chip" => "chip only".into(),
        "processor_and_gpus" => format!("CPU and {gpu}"),
        "processor" => "CPU only".into(),
        "gpus" => format!("{gpu} only"),
        _ => visible(word),
    }
}

pub const UNFIT: &str =
    "Its agent does not fit this hub. Install the same build on both, the hub first.";

pub fn problem(word: &str) -> String {
    match word {
        "unsupported_version" => UNFIT.into(),
        "wrong_clock" => "Clock wrong by over a minute. The readings are right.".into(),
        _ => visible(word),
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

/// What 30 days cost if nothing changes. `cents` is the cost of an hour.
pub fn a_month(cents: f64) -> String {
    match cents * 720.0 {
        0.0 => "$0".into(),
        cents if cents.round() < 1_000.0 => dollars(cents),
        cents => format!("${}", whole(cents / 100.0)),
    }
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

/// A time in the zone of this computer, which is the one of the hub. None if it cannot be read. So far only a Mac
/// can say it.
#[cfg(not(target_os = "macos"))]
pub fn clock(_: u64, _: u64) -> Option<String> {
    None
}

#[cfg(target_os = "macos")]
pub fn clock(ms: u64, now_ms: u64) -> Option<String> {
    let local = |ms: u64| {
        let seconds = libc::time_t::try_from(ms / 1_000).ok()?;
        // SAFETY: zeros are a valid `tm`.
        let mut time = unsafe { std::mem::zeroed::<libc::tm>() };
        // SAFETY: both point to values that live until the end of the call.
        let is_read = unsafe { !libc::localtime_r(&seconds, &mut time).is_null() };
        let day = seconds.checked_add(time.tm_gmtoff)?.div_euclid(24 * 3_600);
        is_read.then_some((time, day))
    };
    let ((at, day), (now, today)) = (local(ms)?, local(now_ms)?);
    let days = day.abs_diff(today);
    if days > 6 {
        let year = match at.tm_year == now.tm_year {
            true => String::new(),
            false => format!(" {}", 1_900 + at.tm_year),
        };
        let month = MONTHS.get(usize::try_from(at.tm_mon).ok()?)?;
        return Some(format!("{} {month}{year}", at.tm_mday));
    }
    let time = format!("{:02}:{:02}", at.tm_hour, at.tm_min);
    if days == 0 {
        return Some(time);
    }
    let weekday = WEEKDAYS.get(usize::try_from(at.tm_wday).ok()?)?;
    Some(format!("{weekday} {time}"))
}

/// The time in the zone of the computer that runs a test: year, month, day, hour and minute.
#[cfg(all(test, target_os = "macos"))]
pub fn time_here([year, month, day, hour, minute]: [i32; 5]) -> u64 {
    // SAFETY: zeros are a valid `tm`.
    let mut time = unsafe { std::mem::zeroed::<libc::tm>() };
    (time.tm_year, time.tm_mon, time.tm_mday) = (year - 1_900, month - 1, day);
    (time.tm_hour, time.tm_min, time.tm_isdst) = (hour, minute, -1);
    // SAFETY: it points to a value that lives until the end of the call.
    u64::try_from(unsafe { libc::mktime(&mut time) }).unwrap() * 1_000
}

#[cfg(target_os = "macos")]
const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
#[cfg(target_os = "macos")]
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Text of a machine or of the hub on one line, without the letters that nobody can see and without a code for
/// the terminal.
pub fn visible(raw: &str) -> String {
    let mut line = String::new();
    for letter in raw.chars() {
        if letter.is_whitespace() {
            if !line.ends_with(' ') {
                line.push(' ');
            }
        } else if is_visible(letter) {
            line.push(letter);
        }
    }
    line
}

/// Whether it is no space, no hidden letter and no part of a code for the terminal.
pub fn is_visible(letter: char) -> bool {
    letter.is_ascii_graphic() || clean_name(letter.encode_utf8(&mut [0; 4])).is_some()
}

/// The name of a machine.
pub fn name(raw: &str) -> String {
    let line = visible(raw);
    match split(line.trim_end()) {
        ("", number) => format!("unnamed{number}"),
        (text, number) => format!("{}{number}", text.trim_start()),
    }
}

/// A name, and what the hub adds to the second machine with the same one, such as " (2)".
pub fn split(name: &str) -> (&str, &str) {
    let is_number = |text: &str| {
        let digits = text
            .strip_prefix(" (")
            .and_then(|text| text.strip_suffix(')'));
        digits.is_some_and(|digits| {
            (1..=4).contains(&digits.len()) && digits.bytes().all(|digit| digit.is_ascii_digit())
        })
    };
    match name.rfind(" (") {
        Some(place) if is_number(&name[place..]) => name.split_at(place),
        _ => (name, ""),
    }
}

/// What an alert says. `machine` is the name.
pub fn alert(kind: &str, machine: &str) -> String {
    match kind {
        "offline" => format!("{machine} is offline"),
        "heat" => format!("{machine} is hot"),
        "memory_pressure" => format!("Memory tight on {machine}"),
        "stale" => format!("{machine} does not answer"),
        "server_down" => format!("Models down on {machine}"),
        _ => format!("{}: {machine}", visible(kind).trim()),
    }
}

/// The same in a few words, for a line. `machine` is cut already. `value` is the heat or the part of the memory in
/// use, if the alert is about that and the machine says it.
pub fn short_alert(kind: &str, machine: &str, value: Option<&str>) -> String {
    match (kind, value) {
        ("heat", Some(degrees)) => format!("{machine} {degrees} °C hot"),
        ("heat", None) => format!("{machine} hot"),
        ("memory_pressure", Some(percent)) => format!("{machine} RAM {percent}"),
        ("memory_pressure", None) => format!("{machine} RAM tight"),
        ("offline" | "stale", _) => format!("{machine} {kind}"),
        ("server_down", _) => format!("{machine} models down"),
        _ => format!("{}: {machine}", cut(visible(kind).trim(), 9)),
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

    /// The page has only the long words, so `shown.json` does not have these.
    #[test]
    fn an_alert_in_a_few_words() {
        for (kind, value, expected) in [
            ("offline", None, "Desk offline"),
            ("stale", None, "Desk stale"),
            ("heat", Some("97"), "Desk 97 °C hot"),
            ("heat", None, "Desk hot"),
            ("memory_pressure", Some("93%"), "Desk RAM 93%"),
            ("memory_pressure", None, "Desk RAM tight"),
            // "Desk down" would be the machine.
            ("server_down", None, "Desk models down"),
            ("fan", None, "fan: Desk"),
            ("\u{1b}[2Jdisk almost full\n", None, "[2Jdisk…: Desk"),
        ] {
            assert_eq!(short_alert(kind, "Desk", value), expected);
        }
    }
}
