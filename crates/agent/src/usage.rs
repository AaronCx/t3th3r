//! The days of Claude Code in a saved reading, and which of them count.

use crate::view::words::count;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use t3th3r_adapters::shown_name;
use t3th3r_proto::date::Date;
use t3th3r_proto::v2::{MAX_WHOLE, UsageDay, UsageReport, UsageSource, UsageStored, read_object};

/// Claude Code gives the last 30 days, and the last one is the day of the reading.
const DAYS: i64 = 30;
const HOUR_MS: u64 = 3_600_000;
/// The most bytes in a file. 30 days need about 20 KB.
const LIMIT: u64 = 1024 * 1024;
/// For a name that can say who somebody is, or that is empty.
const OTHER: &str = "other model";

const NOT_COMPLETE: &str = "\
Only a complete reading ends with .json.
This file has another ending, so its days
can be too low. They would stay like that.";
const NOT_READ: &str = "Could not read this file.";
const NOT_A_READING: &str = "This is no saved reading of Claude Code.";
const OTHER_CALENDAR: &str = "\
This reading has another day than the
calendar of this computer. Add it where
it was made.";

/// A saved reading. The file has more fields, and nobody needs them.
#[derive(Deserialize)]
struct Saved<'a> {
    source: &'a str,
    read_ms: u64,
    /// The first day of the 30.
    from: Date,
    days: Vec<SavedDay>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedDay {
    date: Date,
    usage_by_model: BTreeMap<String, SavedModel>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedModel {
    input_tokens: u64,
    cache_read_input_tokens: u64,
    cache_creation_input_tokens: u64,
    output_tokens: u64,
}

/// What the hub gets, and why it does not get the other days.
pub struct Reading {
    pub report: UsageReport,
    /// After so many days Claude Code can delete a session.
    keep_days: i64,
    /// Days of which some sessions can be gone.
    too_old: i64,
    /// The days that were not over, or only for less than an hour.
    not_over: Vec<Date>,
}

/// The content of a file that holds a complete reading.
pub fn open(file: &Path) -> Result<Vec<u8>, &'static str> {
    if file.extension().is_none_or(|end| end != "json") {
        return Err(NOT_COMPLETE);
    }
    // A link could lead to a file with another ending, and a pipe could never end.
    if !fs::symlink_metadata(file).is_ok_and(|found| found.is_file()) {
        return Err(NOT_READ);
    }
    let mut bytes = Vec::new();
    let read = File::open(file).and_then(|file| file.take(LIMIT + 1).read_to_end(&mut bytes));
    match read {
        Ok(length) if length as u64 <= LIMIT => Ok(bytes),
        _ => Err(NOT_READ),
    }
}

/// `date_at` is the calendar of this computer.
pub fn read(
    json: &[u8],
    keep_days: u16,
    date_at: impl Fn(u64) -> Option<Date>,
) -> Result<Reading, &'static str> {
    let saved: Saved = read_object(json).map_err(|_| NOT_A_READING)?;
    let Date(from) = saved.from;
    let today = from + DAYS - 1;
    if saved.source != "claude_code" {
        return Err(NOT_A_READING);
    }
    if date_at(saved.read_ms) != Some(Date(today)) {
        return Err(OTHER_CALENDAR);
    }
    // In the first hour of a day the one before can still get tokens.
    let hour_before = date_at(saved.read_ms.saturating_sub(HOUR_MS)).ok_or(OTHER_CALENDAR)?;
    let last = hour_before.0 - 1;
    // Claude Code deletes a session after so many days. So a day that began earlier can have lost some.
    let keep_days = i64::from(keep_days).min(DAYS);
    let oldest = today + 1 - keep_days;

    let mut used = BTreeMap::new();
    for day in saved.days {
        let models = add_up(day.usage_by_model).ok_or(NOT_A_READING)?;
        if day.date > Date(today) || used.insert(day.date, models).is_some() {
            return Err(NOT_A_READING);
        }
    }
    used.retain(|_, models| !models.is_empty());
    let first = used.keys().next().copied();
    let mut days = Vec::new();
    for day in (oldest..=last).map(Date) {
        match used.remove(&day) {
            Some(models) => days.extend(
                models
                    .into_iter()
                    .map(|(model, parts)| row(day, model, parts)),
            ),
            None => days.push(row(day, String::new(), [0; 4])),
        }
    }
    Ok(Reading {
        report: UsageReport {
            version: UsageReport::VERSION,
            source: UsageSource::ClaudeCode,
            is_on: true,
            problem: None,
            total: None,
            first,
            days,
        },
        keep_days,
        too_old: oldest - from,
        not_over: (last + 1..=today).map(Date).collect(),
    })
}

/// The four parts of each model with tokens, by its shown name. None if a number cannot be true.
fn add_up(models: BTreeMap<String, SavedModel>) -> Option<BTreeMap<String, [u64; 4]>> {
    let (mut sums, mut all) = (BTreeMap::new(), 0);
    for (name, model) in models {
        let parts = [
            model.input_tokens,
            model.cache_read_input_tokens,
            model.cache_creation_input_tokens,
            model.output_tokens,
        ];
        for part in parts {
            all = u64::checked_add(all, part).filter(|all| *all <= MAX_WHOLE)?;
        }
        if parts != [0; 4] {
            let sum = sums.entry(model_name(&name)).or_insert([0; 4]);
            *sum = [0, 1, 2, 3].map(|part| sum[part] + parts[part]);
        }
    }
    Some(sums)
}

fn row(day: Date, model: String, parts: [u64; 4]) -> UsageDay {
    let [tokens_in, cached, cache_new, tokens_out] = parts.map(Some);
    UsageDay {
        day,
        model,
        tokens: parts.iter().sum(),
        tokens_in,
        cached,
        cache_new,
        tokens_out,
    }
}

/// The name as other computers may see it. An address of Amazon has the number of an account in it.
fn model_name(name: &str) -> String {
    let is_address = |part: &str| {
        let start = part.as_bytes().first_chunk::<4>();
        start.is_some_and(|start| start.eq_ignore_ascii_case(b"arn:"))
    };
    let shown = shown_name(name).filter(|name| !name.split('/').any(is_address));
    shown.unwrap_or_else(|| OTHER.into())
}

impl Reading {
    /// What the hub took of it and what not, for the person who added it.
    pub fn text(&self, hub: &UsageStored) -> String {
        let days = |number: u64| count(number as f64, "day");
        let mut text = format!("The hub took {} of Claude Code.", days(hub.stored));
        if hub.known > 0 {
            text += &format!("\nIt had {} already. They stay the same.", days(hub.known));
        }
        text += "\n\nNot taken:";
        for day in &self.not_over {
            text += &format!("\n- {day} was not over yet.");
        }
        if self.too_old > 0 {
            text += &format!(
                "\n- {} at the beginning. Claude Code\n  keeps sessions for {} here, so some\n  \
                 of them can be gone.",
                days(self.too_old as u64),
                days(self.keep_days as u64)
            );
        }
        if hub.before_first > 0 {
            text += &format!(
                "\n- {} without tokens before the first\n  day with some. Claude Code was perhaps\n  \
                 not in use yet.",
                days(hub.before_first)
            );
        }
        if hub.rejected > 0 {
            text += &format!("\n- {} that broke a rule of the hub.", days(hub.rejected));
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::path::PathBuf;

    /// 10:40 on 2027-01-01 in UTC.
    const READ_MS: u64 = 1_798_800_000_000;
    const MIDNIGHT_MS: u64 = 1_798_761_600_000;

    fn date(text: &str) -> Date {
        text.parse().unwrap()
    }

    fn utc(unix_ms: u64) -> Option<Date> {
        Some(Date((unix_ms / 86_400_000) as i64))
    }

    /// The tokens of one model: new input, read again, newly written to the cache, and output.
    fn model(parts: [u64; 4]) -> Value {
        let [input, cached, cache_new, output] = parts;
        json!({"inputTokens": input, "outputTokens": output, "cacheReadInputTokens": cached,
            "cacheCreationInputTokens": cache_new, "future": 0.5})
    }

    fn day(date: &str, models: Value) -> Value {
        json!({"date": date, "usageByModel": models})
    }

    /// A day on which one model has so many tokens.
    fn one(date: &str, tokens: u64) -> Value {
        day(date, json!({"example-model-1": model([tokens, 0, 0, 0])}))
    }

    fn saved(read_ms: u64, from: &str, days: &[Value]) -> Value {
        json!({"source": "claude_code", "read_ms": read_ms, "from": from, "days": days,
            "totals": [{"future": 999}]})
    }

    fn read_days(keep_days: u16, days: &[Value]) -> Reading {
        let saved = saved(READ_MS, "2026-12-03", days);
        read(saved.to_string().as_bytes(), keep_days, utc).unwrap()
    }

    /// The days that go to the hub, with the tokens of each row.
    fn rows(reading: &Reading) -> Vec<String> {
        let row = |row: &UsageDay| format!("{} {} {}", row.day, row.tokens, row.model);
        reading.report.days.iter().map(row).collect()
    }

    /// The number of rows, and the first and the last day.
    fn from_to(reading: &Reading) -> (usize, String, String) {
        let days = &reading.report.days;
        let of = |day: Option<&UsageDay>| day.map_or(String::new(), |day| day.day.to_string());
        (days.len(), of(days.first()), of(days.last()))
    }

    #[test]
    fn a_saved_reading_becomes_the_report_with_all_parts() {
        let models = json!({
            "example-model-1": model([1, 3, 4, 2]),
            "example-model-2": model([10, 0, 0, 5]),
        });
        let reading = read_days(30, &[day("2026-12-10", models), one("2026-12-30", 7)]);
        let report = json!(reading.report);
        assert_eq!(report["version"], 1);
        assert_eq!(report["source"], "claude_code");
        assert_eq!(report["is_on"], true);
        assert_eq!(report["first"], "2026-12-10");
        assert_eq!(report.get("total"), None);
        assert_eq!(report.get("problem"), None);
        let days = report["days"].as_array().unwrap();
        // 29 days are over, and one of them has two models.
        assert_eq!(days.len(), 30);
        let zero =
            |day| json!({"day": day, "tokens": 0, "in": 0, "cached": 0, "cache_new": 0, "out": 0});
        assert_eq!(days[0], zero("2026-12-03"));
        assert_eq!(days[6], zero("2026-12-09"));
        assert_eq!(
            days[7],
            json!({"day": "2026-12-10", "model": "example-model-1", "tokens": 10,
                "in": 1, "cached": 3, "cache_new": 4, "out": 2})
        );
        assert_eq!(
            days[8],
            json!({"day": "2026-12-10", "model": "example-model-2", "tokens": 15,
                "in": 10, "cached": 0, "cache_new": 0, "out": 5})
        );
        assert_eq!(days[9], zero("2026-12-11"));
        assert_eq!(days[28]["tokens"], 7);
        assert_eq!(days[29], zero("2026-12-31"));
    }

    /// The day of the reading has only a part of its tokens, and it would stay like that.
    #[test]
    fn a_day_counts_only_an_hour_after_its_end() {
        let days = [
            one("2026-12-10", 5),
            one("2026-12-31", 6),
            one("2027-01-01", 7),
        ];
        let reading = read_days(30, &days);
        assert_eq!(
            rows(&reading).last().unwrap(),
            "2026-12-31 6 example-model-1"
        );
        assert_eq!(reading.not_over, [date("2027-01-01")]);
        for (after_midnight, last, not_over) in [
            (0, "2026-12-30", 2),
            (HOUR_MS - 1, "2026-12-30", 2),
            (HOUR_MS, "2026-12-31", 1),
            (24 * HOUR_MS - 1, "2026-12-31", 1),
        ] {
            let saved = saved(MIDNIGHT_MS + after_midnight, "2026-12-03", &days);
            let reading = read(saved.to_string().as_bytes(), 30, utc).unwrap();
            assert_eq!(from_to(&reading).2, last, "{after_midnight}");
            assert_eq!(reading.not_over.len(), not_over, "{after_midnight}");
        }
    }

    /// 23 hours after a midnight it is midnight again on the day on which the clock goes forward.
    #[test]
    fn a_day_of_23_or_25_hours_is_one_day() {
        for (hours, from, today) in [
            (23, "2026-03-01", "2026-03-30"),
            (25, "2026-10-04", "2026-11-02"),
        ] {
            let today = date(today);
            let midnight = today.0 as u64 * 24 * HOUR_MS;
            let calendar = |unix_ms: u64| {
                let hours_before = midnight.saturating_sub(unix_ms).div_ceil(HOUR_MS) as i64;
                let before = match hours_before {
                    0 => 0,
                    some if some <= hours => 1,
                    more => 1 + (more - hours + 23) / 24,
                };
                Some(Date(today.0 - before))
            };
            let used = Date(today.0 - 20).to_string();
            for (read_ms, over) in [(midnight + HOUR_MS, 1), (midnight + HOUR_MS - 1, 2)] {
                let saved = saved(read_ms, from, &[one(&used, 5)]);
                let reading = read(saved.to_string().as_bytes(), 30, calendar).unwrap();
                let last = Date(today.0 - over).to_string();
                let length = 30 - over as usize;
                assert_eq!(
                    from_to(&reading),
                    (length, from.into(), last),
                    "{hours} {over}"
                );
            }
        }
    }

    /// Claude Code deletes old sessions, and one long session can still have a part of an old day.
    #[test]
    fn a_day_that_can_have_lost_sessions_does_not_count() {
        let days = [
            one("2026-12-08", 5),
            one("2026-12-26", 6),
            one("2026-12-30", 7),
        ];
        for (keep_days, count, from, too_old) in [
            (2, 1, "2026-12-31", 28),
            (7, 6, "2026-12-26", 23),
            (8, 7, "2026-12-25", 22),
            (29, 28, "2026-12-04", 1),
            (30, 29, "2026-12-03", 0),
            (31, 29, "2026-12-03", 0),
            (u16::MAX, 29, "2026-12-03", 0),
        ] {
            let reading = read_days(keep_days, &days);
            let expected = (count, from.into(), "2026-12-31".into());
            assert_eq!(from_to(&reading), expected, "{keep_days}");
            assert_eq!(reading.too_old, too_old, "{keep_days}");
            // The old day does not count, but it shows that Claude Code was in use there.
            assert_eq!(
                reading.report.first,
                Some(date("2026-12-08")),
                "{keep_days}"
            );
        }
        // The day on which a session of yesterday can be gone already is never whole.
        let reading = read_days(1, &days);
        assert_eq!(rows(&reading), [""; 0]);
        assert_eq!(reading.too_old, 29);
    }

    #[test]
    fn a_day_without_tokens_is_0() {
        // One day is not there, one has no model, and one has a model without tokens.
        let empty = day("2026-12-29", json!({}));
        let nothing = day("2026-12-30", json!({"example-model-1": model([0; 4])}));
        let reading = read_days(5, &[one("2026-12-28", 5), empty, nothing]);
        assert_eq!(
            rows(&reading),
            [
                "2026-12-28 5 example-model-1",
                "2026-12-29 0 ",
                "2026-12-30 0 ",
                "2026-12-31 0 "
            ]
        );
        // A model without tokens beside another one says nothing.
        let models = json!({"a": model([0; 4]), "b": model([0, 0, 0, 1])});
        let reading = read_days(2, &[day("2026-12-31", models)]);
        assert_eq!(rows(&reading), ["2026-12-31 1 b"]);

        // Nobody knows when the first day with tokens was.
        let reading = read_days(30, &[day("2026-12-29", json!({}))]);
        assert_eq!(reading.report.first, None);
        assert_eq!(reading.report.days.len(), 29);
    }

    #[test]
    fn a_name_that_says_who_somebody_is_stays_here() {
        let long = "a".repeat(300);
        let cut = "a".repeat(125) + "…";
        let arn = "arn:aws:bedrock:eu-example-1:123456789012:application-inference-profile/abc";
        for (name, shown) in [
            ("example-model-1", "example-model-1"),
            ("/home/example/models/a.gguf", "a.gguf"),
            (r"C:\Users\example\a.gguf", "a.gguf"),
            ("exam\u{200b}ple\u{202e}", "example"),
            (&long, &cut),
            (arn, OTHER),
            (&arn.to_uppercase(), OTHER),
            (&format!("bedrock/{arn}"), OTHER),
            (&format!("\u{200b} a\u{200b}{}", &arn[1..]), OTHER),
            (r"C:\Users\example\arn:aws:example:1", OTHER),
            // The letters alone are no address.
            ("learn:7b", "learn:7b"),
            ("", OTHER),
            ("/", OTHER),
            ("\u{200b}", OTHER),
        ] {
            assert_eq!(model_name(name), shown, "{name}");
        }
    }

    /// Without this the hub would keep only one of them.
    #[test]
    fn models_with_the_same_name_are_added() {
        let models = json!({
            "/home/one/a.gguf": model([1, 2, 3, 4]),
            "/home/two/a.gguf": model([10, 20, 30, 40]),
            "arn:aws:example:1": model([5, 0, 0, 0]),
            "arn:aws:example:2": model([6, 0, 0, 0]),
        });
        let reading = read_days(2, &[day("2026-12-31", models)]);
        assert_eq!(
            rows(&reading),
            ["2026-12-31 110 a.gguf", "2026-12-31 11 other model"]
        );
        let row = &reading.report.days[0];
        let parts = [row.tokens_in, row.cached, row.cache_new, row.tokens_out];
        assert_eq!(parts, [Some(11), Some(22), Some(33), Some(44)]);
    }

    #[test]
    fn a_file_with_a_mistake_gives_no_day_at_all() {
        let good = || saved(READ_MS, "2026-12-03", &[one("2026-12-10", 5)]);
        let fails = |saved: &Value| {
            let read = read(saved.to_string().as_bytes(), 30, utc);
            read.err().unwrap_or("it is good")
        };
        assert_eq!(fails(&good()), "it is good");
        let tokens = "/days/0/usageByModel/example-model-1";
        for (place, wrong) in [
            ("/source", json!("codex")),
            ("/source", Value::Null),
            ("/read_ms", json!("1")),
            ("/from", json!("2026-02-30")),
            ("/days", json!({})),
            ("/days/0", json!(7)),
            ("/days/0/date", json!("10.12.2026")),
            // The same day comes once, and none is in the future.
            ("/days/0/date", json!("2027-01-02")),
            ("/days/0/usageByModel", Value::Null),
            (tokens, json!({"inputTokens": 1})),
            (&format!("{tokens}/inputTokens"), json!(-1)),
            (&format!("{tokens}/outputTokens"), json!(1.5)),
            (&format!("{tokens}/outputTokens"), json!(MAX_WHOLE + 1)),
            (
                &format!("{tokens}/cacheReadInputTokens"),
                json!(MAX_WHOLE - 4),
            ),
            (&format!("{tokens}/cacheReadInputTokens"), json!(u64::MAX)),
        ] {
            let mut saved = good();
            *saved.pointer_mut(place).unwrap() = wrong.clone();
            assert_eq!(fails(&saved), NOT_A_READING, "{place} {wrong}");
        }
        let twice = [one("2026-12-10", 5), one("2026-12-10", 6)];
        assert_eq!(fails(&saved(READ_MS, "2026-12-03", &twice)), NOT_A_READING);
        for text in ["", "{", "[]", "7"] {
            assert!(read(text.as_bytes(), 30, utc).is_err_and(|text| text == NOT_A_READING));
        }
        // Here the days of the file are not the days of this computer.
        for from in ["2026-12-02", "2026-12-04"] {
            assert_eq!(fails(&saved(READ_MS, from, &[])), OTHER_CALENDAR, "{from}");
        }
        assert!(read(good().to_string().as_bytes(), 30, |_| None).is_err());
    }

    #[test]
    fn the_text_says_what_was_taken_and_why_the_rest_was_not() {
        let says = |reading: &Reading, hub: [u64; 4], expected: &str| {
            let [stored, known, before_first, rejected] = hub;
            let text = reading.text(&UsageStored {
                stored,
                known,
                before_first,
                rejected,
            });
            assert_eq!(text, expected.trim());
            for line in text.lines() {
                assert!(line.chars().count() <= 45, "{line}");
            }
        };
        let days = [one("2026-12-10", 777_777)];
        says(
            &read_days(30, &days),
            [1, 0, 0, 0],
            "
The hub took 1 day of Claude Code.

Not taken:
- 2027-01-01 was not over yet.",
        );
        let early = saved(MIDNIGHT_MS, "2026-12-03", &days);
        says(
            &read(early.to_string().as_bytes(), 10, utc).unwrap(),
            [18, 20, 15, 10],
            "
The hub took 18 days of Claude Code.
It had 20 days already. They stay the same.

Not taken:
- 2026-12-31 was not over yet.
- 2027-01-01 was not over yet.
- 20 days at the beginning. Claude Code
  keeps sessions for 10 days here, so some
  of them can be gone.
- 15 days without tokens before the first
  day with some. Claude Code was perhaps
  not in use yet.
- 10 days that broke a rule of the hub.",
        );
        // With 1 no finished day is ever whole.
        says(
            &read_days(1, &days),
            [0; 4],
            "
The hub took 0 days of Claude Code.

Not taken:
- 2027-01-01 was not over yet.
- 29 days at the beginning. Claude Code
  keeps sessions for 1 day here, so some
  of them can be gone.",
        );
    }

    /// A folder that goes away at the end.
    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn only_a_file_of_a_complete_reading_is_opened() {
        let name = format!("t3th3r usage {}", std::process::id());
        let folder = Folder(std::env::temp_dir().join(name));
        fs::create_dir_all(&folder.0).unwrap();
        let path = |name: &str| folder.0.join(name);
        let content = b"a reading".to_vec();
        for name in [
            "desk.json",
            "desk.json.doubtful",
            "desk.doubtful",
            "desk.json.new",
            "desk.new",
            "json",
        ] {
            fs::write(path(name), &content).unwrap();
            let expected = if name == "desk.json" {
                Ok(content.clone())
            } else {
                Err(NOT_COMPLETE)
            };
            assert_eq!(open(&path(name)), expected, "{name}");
        }
        assert_eq!(open(&path("missing.json")), Err(NOT_READ));
        fs::create_dir(path("folder.json")).unwrap();
        assert_eq!(open(&path("folder.json")), Err(NOT_READ));
        // A link could lead to a file with another ending.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(path("desk.json.doubtful"), path("link.json")).unwrap();
            assert_eq!(open(&path("link.json")), Err(NOT_READ));
        }
        let file = File::create(path("long.json")).unwrap();
        file.set_len(LIMIT).unwrap();
        assert_eq!(
            open(&path("long.json")).map(|bytes| bytes.len() as u64),
            Ok(LIMIT)
        );
        file.set_len(LIMIT + 1).unwrap();
        assert_eq!(open(&path("long.json")), Err(NOT_READ));
    }
}
