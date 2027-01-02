use serde_json::{Value, json};
use t3th3r_proto::date::{Date, NoDate};
use t3th3r_proto::v2::{MAX_WHOLE, ReadError, UsageProblem, UsageReport, UsageSource, UsageStored};

fn read(report: &Value) -> Result<UsageReport, ReadError> {
    UsageReport::read(report.to_string().as_bytes())
}

/// What the reader kept, as JSON.
fn kept(report: &Value) -> Value {
    json!(read(report).unwrap())
}

fn claude_code() -> Value {
    json!({
        "version": 1, "source": "claude_code", "is_on": true, "first": "2026-12-08",
        "days": [
            {"day": "2026-12-09", "tokens": 0, "in": 0, "cached": 0, "cache_new": 0, "out": 0},
            {"day": "2026-12-10", "model": "example-model-1", "tokens": 10,
                "in": 1, "cached": 3, "cache_new": 4, "out": 2},
        ],
    })
}

fn codex() -> Value {
    json!({
        "version": 1, "source": "codex", "is_on": true, "total": 123,
        "days": [{"day": "2026-12-10", "tokens": 12}, {"day": "2026-12-11", "tokens": 0}],
    })
}

#[test]
fn a_date_is_a_number_of_days_and_a_text() {
    for (number, text) in [
        (-719_528, "0000-01-01"),
        (-1, "1969-12-31"),
        (0, "1970-01-01"),
        (11_015, "2000-02-28"),
        (11_016, "2000-02-29"),
        (11_017, "2000-03-01"),
        (20_818, "2026-12-31"),
        (20_819, "2027-01-01"),
        (21_243, "2028-02-29"),
        (47_540, "2100-02-28"),
        (47_541, "2100-03-01"),
        (2_932_896, "9999-12-31"),
    ] {
        assert_eq!(Date(number).to_string(), text);
        assert_eq!(text.parse(), Ok(Date(number)));
        assert_eq!(json!(Date(number)), json!(text));
    }
    // Each day of the calendar comes once, and in order.
    let (mut before, mut day) = (String::from("1999-12-31"), Date(10_957));
    while before != "2101-01-01" {
        let text = day.to_string();
        assert!(text > before, "{text} after {before}");
        assert_eq!(text.parse(), Ok(day), "{text}");
        (before, day) = (text, Date(day.0 + 1));
    }
    for wrong in [
        "",
        "now",
        "2026-02-29",
        "2026-02-30",
        "2026-04-31",
        "2026-13-01",
        "2026-00-01",
        "2026-01-00",
        "2100-02-29",
        "2026-1-1",
        "2026-01-1 ",
        " 2026-1-01",
        "+026-01-01",
        "-001-01-01",
        "-2026-12-31",
        "2026-12-31-1",
        "2026-12-99999999999999999999",
        "2026--1-01",
        "2026-01--1",
        "2026-+1-01",
        "2026/01/01",
        "2026-01-01T00:00",
        "12026-01-01",
        "２026-1-1",
    ] {
        assert_eq!(wrong.parse::<Date>(), Err(NoDate), "{wrong}");
    }
}

#[test]
fn a_report_reads_and_writes_the_same_values() {
    for report in [claude_code(), codex()] {
        assert_eq!(kept(&report), report);
    }
    let report = read(&codex()).unwrap();
    assert_eq!(report.source, UsageSource::Codex);
    assert_eq!(report.source.to_string(), "codex");
    assert_eq!(UsageSource::ClaudeCode.to_string(), "claude_code");
    assert_eq!((report.total, report.first), (Some(123), None));

    let mut most = codex();
    most["total"] = json!(MAX_WHOLE);
    assert_eq!(kept(&most), most);

    let mut problem = claude_code();
    problem["days"] = json!([]);
    for (word, expected) in [
        ("files_unreadable", UsageProblem::FilesUnreadable),
        ("keep_days_unknown", UsageProblem::KeepDaysUnknown),
    ] {
        problem["problem"] = json!(word);
        assert_eq!(read(&problem).unwrap().problem, Some(expected));
        assert_eq!(kept(&problem), problem);
    }
    let stored = UsageStored {
        stored: 1,
        known: 2,
        before_first: 3,
        rejected: 4,
    };
    let text = json!({"stored": 1, "known": 2, "before_first": 3, "rejected": 4});
    assert_eq!(json!(stored), text);
}

#[test]
fn the_version_is_checked_first_and_a_new_field_is_ignored() {
    let other = json!({"version": 2, "source": "other", "days": 7});
    assert_eq!(read(&other), Err(ReadError::UnsupportedVersion(2)));
    let mut newer = claude_code();
    newer["future_field"] = json!({"nested": [1, null]});
    newer["days"][1]["future_field"] = json!("private");
    assert_eq!(kept(&newer), claude_code());
    for field in ["version", "source", "is_on", "days"] {
        let mut report = claude_code();
        report.as_object_mut().unwrap().remove(field).unwrap();
        assert_eq!(read(&report), Err(ReadError::Invalid), "{field}");
    }
}

/// The day would look whole without this row, and it would stay like that for good.
#[test]
fn one_row_that_nobody_can_read_stops_the_report() {
    for (field, wrong) in [
        ("day", json!("2026-02-30")),
        ("day", json!(7)),
        ("day", Value::Null),
        ("model", json!(7)),
        ("tokens", json!(-1)),
        ("tokens", json!(1.5)),
        ("tokens", json!("1")),
        ("tokens", Value::Null),
        ("in", json!(-1)),
        ("out", json!("1")),
    ] {
        let mut report = claude_code();
        report["days"][1][field] = wrong.clone();
        assert_eq!(read(&report), Err(ReadError::Invalid), "{field} {wrong}");
    }
    for row in [
        json!(7),
        json!({}),
        json!(["2026-12-10", "a", 1, 1, 0, 0, 0]),
    ] {
        let mut report = claude_code();
        report["days"][1] = row.clone();
        assert_eq!(read(&report), Err(ReadError::Invalid), "{row}");
    }
    for (field, wrong) in [
        ("source", json!("other")),
        ("is_on", json!("true")),
        ("problem", json!("private")),
        ("total", json!(-1)),
        ("total", json!(MAX_WHOLE + 1)),
        ("first", json!("yesterday")),
        ("days", json!({})),
        ("days", Value::Null),
    ] {
        let mut report = claude_code();
        report[field] = wrong.clone();
        let error = read(&report).unwrap_err();
        assert_eq!(error, ReadError::Invalid, "{field} {wrong}");
        assert!(!format!("{error} {error:?}").contains("private"));
    }
}
