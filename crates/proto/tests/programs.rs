//! The list of programs in a snapshot. All names here are invented.

use serde_json::value::RawValue;
use serde_json::{Value, json};
use t3th3r_proto::api::Program;
use t3th3r_proto::v2::{
    DeviceFacts, Gpu, Ingest, MAX_PROGRAMS, MAX_WHOLE, Metrics, Platform, Programs, ReadError,
    Reason, Scope, Snapshot, Source, checked, clean_name, schema,
};

/// A snapshot with a list, and one that says why it has none.
const EXAMPLES: &str = include_str!("fixtures/programs-v2.json");
/// Six buckets of one run.
const INGEST: &str = include_str!("fixtures/ingest-v2.json");

/// The two snapshots as they are in the file.
fn examples() -> Vec<&'static str> {
    let examples: Vec<&RawValue> = serde_json::from_str(EXAMPLES).unwrap();
    examples.into_iter().map(RawValue::get).collect()
}

fn read(json: &str) -> Snapshot {
    Snapshot::read(json.as_bytes()).unwrap()
}

/// The request of an agent with this text as its list.
fn request(list: &str) -> String {
    let (head, buckets) = INGEST.split_once("\"gpus\": []").unwrap();
    format!("{head}\"gpus\": [], \"programs\": {list}{buckets}")
}

/// What the reader kept of this list, as JSON. The rest of the request must be complete each time.
fn kept(list: &str) -> Value {
    let (ingest, broken) = Ingest::read(request(list).as_bytes()).unwrap();
    let mut ingest = json!(ingest);
    let live = ingest["live"].as_object_mut().unwrap();
    let programs = live.remove("programs").unwrap_or_default();
    let whole: Value = serde_json::from_str(INGEST).unwrap();
    assert!(ingest == whole && broken == 0, "{list}");
    programs
}

fn row(name: &str) -> Value {
    json!({"name": name, "cpu_percent": 1.5, "memory_bytes": 1024})
}

fn measured(rows: &Value) -> Value {
    json!({"status": "measured", "source": "macos_libproc", "scope": "account",
        "window_start_unix_ms": 1_700_050_265_000_u64, "observed_at_unix_ms": 1_700_050_270_000_u64,
        "by_cpu": rows, "by_memory": [row("other")]})
}

/// The rows that the reader kept of these.
fn kept_rows(rows: &Value) -> Value {
    let mut programs = kept(&measured(rows).to_string());
    let rows = programs["by_cpu"].take();
    assert_eq!(programs["by_memory"], json!([row("other")]));
    rows
}

#[test]
fn frozen_lists_read_and_write_the_same_text() {
    let snapshots: Vec<_> = examples().into_iter().map(read).collect();
    let written = serde_json::to_string_pretty(&snapshots).unwrap();
    // Compare by line, because Git can check the file out with other line ends.
    assert!(written.lines().eq(EXAMPLES.lines()), "{written}");
    let [Some(Programs::Measured { source, scope, .. }), Some(off)] =
        [&snapshots[0].programs, &snapshots[1].programs]
    else {
        panic!("both examples have the field");
    };
    let expected = (&Source::MACOS_LIBPROC, &Scope::ACCOUNT);
    assert_eq!((source, scope), expected);
    let expected = Programs::Unavailable {
        source: Source::WINDOWS_PROCESS_LIST,
        attempted_at_unix_ms: 1_700_000_000_000,
        reason: Reason::SWITCHED_OFF,
    };
    assert_eq!(*off, expected);
    assert_eq!(json!(Scope::MACHINE), "machine");
}

#[test]
fn a_newer_list_loses_only_what_nobody_knows() {
    fn add_unknown(value: &mut Value) {
        match value {
            Value::Object(fields) => {
                fields.values_mut().for_each(add_unknown);
                fields.insert("future_field".into(), json!({"nested": [1, null]}));
            }
            Value::Array(items) => items.iter_mut().for_each(add_unknown),
            _ => {}
        }
    }
    for text in examples() {
        let mut newer: Value = serde_json::from_str(text).unwrap();
        add_unknown(&mut newer);
        assert!(read(&newer.to_string()) == read(text));
    }
    let mut list = measured(&json!([row("a")]));
    (list["source"], list["scope"]) = (json!("future_source"), json!("future_scope"));
    assert_eq!(kept(&list.to_string()), list);
    let off = json!({"status": "unavailable", "source": "future_source",
        "attempted_at_unix_ms": 1, "reason": "future_reason"});
    assert_eq!(kept(&off.to_string()), off);
}

/// A hub or a script from before the list, with the fields that it knew.
#[test]
fn an_older_reader_sees_the_rest_unchanged() {
    #[derive(serde::Deserialize, serde::Serialize)]
    struct Older {
        version: u32,
        agent_version: String,
        platform: Platform,
        run_id: String,
        seq: u64,
        taken_at_unix_ms: u64,
        boot_ms: u64,
        awake_ms: u64,
        device: DeviceFacts,
        metrics: Metrics,
        gpus: Vec<Gpu>,
    }
    for text in examples() {
        let older: Older = serde_json::from_str(text).unwrap();
        let mut rest: Value = serde_json::from_str(text).unwrap();
        rest.as_object_mut().unwrap().remove("programs").unwrap();
        assert_eq!(json!(older), rest);
        // This is a snapshot from before the list, and it stays one.
        let snapshot = read(&rest.to_string());
        assert_eq!(snapshot.programs, None);
        assert_eq!(json!(snapshot), rest);
    }
}

#[test]
fn a_list_that_nobody_can_read_costs_only_itself() {
    let good = measured(&json!([row("a")]));
    assert_eq!(kept(&good.to_string()), good);
    for part in [
        "null",
        "7",
        "-1e999",
        "true",
        "\"measured\"",
        "[]",
        "{}",
        r#"["measured", "macos_libproc", "account", 1, 2, [], []]"#,
        r#"{"status": null}"#,
        r#"{"status": ["measured"]}"#,
        r#"{"status": "measured"}"#,
        r#"{"status": "unavailable"}"#,
        r#"{"status": "unavailable", "status": "unavailable"}"#,
    ] {
        assert_eq!(kept(part), Value::Null, "{part}");
    }
    // A second list is no broken list. It breaks the snapshot, like every field that is there twice.
    let twice = request(&format!("{good}, \"programs\": {good}"));
    let refused = Ingest::read(twice.as_bytes()).err();
    assert_eq!(refused, Some(ReadError::Invalid));

    let off = json!({"status": "unavailable", "source": "macos_libproc",
        "attempted_at_unix_ms": 1, "reason": "no_window"});
    assert_eq!(kept(&off.to_string()), off);
    for list in [good, off] {
        let wrong = [json!(null), json!(-1), json!(1.5), json!([1]), json!({})];
        for field in list.as_object().unwrap().keys() {
            let mut without = list.clone();
            without.as_object_mut().unwrap().remove(field).unwrap();
            assert_eq!(kept(&without.to_string()), Value::Null, "{field}");
            for value in &wrong {
                // This one has only bad rows, so it is empty.
                if list[field].is_array() && value.is_array() {
                    continue;
                }
                let mut other = list.clone();
                other[field] = value.clone();
                let text = other.to_string();
                assert_eq!(kept(&text), Value::Null, "{field} {value}");
            }
        }
        // A later agent can have a third one.
        let mut future = list;
        future["status"] = json!("future");
        assert_eq!(kept(&future.to_string()), Value::Null);
    }
}

#[test]
fn a_bad_row_costs_only_itself() {
    let all: Vec<_> = (0..11).map(|n| row(&n.to_string())).collect();
    assert_eq!(MAX_PROGRAMS, 5);
    assert_eq!(kept_rows(&json!(all)), json!(all[..5]));
    assert_eq!(kept_rows(&json!([])), json!([]));

    let with = |field: &str, value: Value| {
        let mut row = row("bad");
        row[field] = value;
        row
    };
    let without = |field: &str| {
        let mut row = row("bad");
        row.as_object_mut().unwrap().remove(field).unwrap();
        row
    };
    for bad in [
        json!(["bad", 1.5, 1024]),
        json!("bad"),
        json!(null),
        json!(7),
        json!({}),
        with("cpu_percent", json!(-1)),
        with("cpu_percent", json!(-0.01)),
        with("cpu_percent", json!(100.01)),
        with("cpu_percent", json!(101)),
        with("cpu_percent", json!(1e300)),
        with("cpu_percent", json!(null)),
        with("cpu_percent", json!("NaN")),
        with("memory_bytes", json!(-1)),
        with("memory_bytes", json!(0.5)),
        with("memory_bytes", json!(MAX_WHOLE + 1)),
        with("memory_bytes", json!(u64::MAX)),
        with("memory_bytes", json!(null)),
        with("name", json!(null)),
        with("name", json!(7)),
        with("name", json!("")),
        with("name", json!(" \u{200b}\n ")),
        without("name"),
        without("cpu_percent"),
        without("memory_bytes"),
        // The first one with this name counts.
        with("name", json!("first")),
        with("name", json!(" fi\u{200b}rst")),
    ] {
        let rows = json!([row("first"), bad, row("last")]);
        assert_eq!(
            kept_rows(&rows),
            json!([row("first"), row("last")]),
            "{bad}"
        );
        // It does not take the place of a good one.
        let mut rows = vec![row("first"), bad];
        rows.extend_from_slice(&all);
        let mut good = vec![row("first")];
        good.extend_from_slice(&all[..4]);
        assert_eq!(kept_rows(&json!(rows)), json!(good));
    }
    // No f64 can hold this one.
    let rows = json!([row("a"), row("b")]).to_string();
    let list = measured(&json!("rows")).to_string();
    let list = list.replace("\"rows\"", &rows.replacen("1.5", "1e999", 1));
    assert_eq!(kept(&list)["by_cpu"], json!([row("b")]));

    // The borders, and a list that nobody has put in order.
    let mut most = with("cpu_percent", json!(100.0));
    most["memory_bytes"] = json!(MAX_WHOLE);
    let least = json!({"name": "é".repeat(64), "cpu_percent": 0.0, "memory_bytes": 0});
    let rows = json!([least, row("middle"), most]);
    assert_eq!(kept_rows(&rows), rows);
}

/// The agent uses the same function, because JSON has no word for these.
#[test]
fn a_number_that_json_cannot_hold_is_no_row() {
    let row = |cpu_percent| {
        checked(Program {
            name: " Example ".into(),
            cpu_percent,
            memory_bytes: 1,
        })
    };
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 100.1, -0.1] {
        assert_eq!(row(bad), None, "{bad}");
    }
    assert_eq!(row(100.0).unwrap().name, "Example");
}

/// The first and the last one of each range that nobody can see, or that turns the direction of the text.
const HIDDEN: [(char, char); 23] = [
    ('\0', '\u{1f}'),
    ('\u{7f}', '\u{9f}'),
    ('\u{ad}', '\u{ad}'),
    ('\u{34f}', '\u{34f}'),
    ('\u{61c}', '\u{61c}'),
    ('\u{115f}', '\u{1160}'),
    ('\u{17b4}', '\u{17b5}'),
    ('\u{180b}', '\u{180f}'),
    ('\u{200b}', '\u{200f}'),
    ('\u{2028}', '\u{202e}'),
    ('\u{2060}', '\u{206f}'),
    ('\u{2800}', '\u{2800}'),
    ('\u{3164}', '\u{3164}'),
    ('\u{fe00}', '\u{fe0f}'),
    ('\u{feff}', '\u{feff}'),
    ('\u{ffa0}', '\u{ffa0}'),
    ('\u{fff0}', '\u{fffc}'),
    ('\u{13430}', '\u{13442}'),
    ('\u{16fe4}', '\u{16fe4}'),
    ('\u{1bca0}', '\u{1bca3}'),
    ('\u{1d159}', '\u{1d159}'),
    ('\u{1d173}', '\u{1d17a}'),
    ('\u{e0000}', '\u{e0fff}'),
];

#[test]
fn a_name_has_only_what_somebody_can_see() {
    let name = |text: &str| clean_name(text);
    // Every letter that there is.
    let is_hidden = |letter: &char| HIDDEN.iter().any(|(a, b)| (*a..=*b).contains(letter));
    let all: Vec<char> = ('\0'..=char::MAX).collect();
    for some in all.chunks(50) {
        let text = |letters: &mut dyn Iterator<Item = &char>| -> String {
            format!("a{}z", letters.collect::<String>())
        };
        let visible = text(&mut some.iter().filter(|letter| !is_hidden(letter)));
        assert_eq!(name(&text(&mut some.iter())), Some(visible));
    }
    let hidden: String = all.iter().filter(|letter| is_hidden(letter)).collect();
    for nothing in ["", " ", "\u{3000}\u{a0}\t", &hidden, &format!(" {hidden} ")] {
        assert_eq!(name(nothing), None);
    }
    assert_eq!(name("Exam\u{200b}ple"), name("Example"));

    // Letters of all languages stay, and so does everything that a name can have in the middle.
    let long = "é".repeat(64);
    for same in [
        "Example Browser",
        "1.2.3",
        "com.example.Web-Helper_2 (GPU)",
        "برنامج مثال",
        "示例程序",
        "उदाहरण",
        // The second character of this word is invisible, but it joins two letters.
        "ខ្មែរ",
        "Beispiel für \"Töne\"",
        "🎵",
        &long,
    ] {
        assert_eq!(name(same).as_deref(), Some(same));
    }
    assert_eq!(name(&format!("{long}x")), Some(long.clone()));
    assert_eq!(name(&format!(" \n {long}")), Some(long));
    // Nothing invisible counts, and the cut leaves no space at the end.
    let text = format!("{hidden}{}\u{200b}  x", "a".repeat(63));
    assert_eq!(name(&text), Some("a".repeat(63)));
    let again = name(" a \u{200b} b ").unwrap();
    assert_eq!((name(&again), &*again), (Some(again.clone()), "a  b"));
}

#[test]
fn no_debug_text_has_the_name_of_a_program() {
    let text = examples()[0];
    assert!(text.contains("model-server"));
    let snapshot = read(text);
    let list = json!(snapshot.programs).to_string();
    let ingest = Ingest::read(request(&list).as_bytes()).unwrap();
    assert!(ingest.0.live.programs == snapshot.programs);
    for debug in [
        format!("{snapshot:?} {snapshot:#?}"),
        format!("{ingest:?} {:?}", snapshot.programs),
    ] {
        for word in ["model-server", "Example Browser", "Beispiel"] {
            assert!(!debug.contains(word), "{word}");
        }
        assert!(debug.contains("10522669875"));
    }
}

#[test]
fn the_schema_knows_the_list() {
    let schema = schema();
    let list = &schema["properties"]["programs"];
    assert_eq!(list["$ref"], "#/$defs/Programs", "{list}");
    let required = schema["required"].as_array().unwrap();
    assert!(!required.contains(&json!("programs")));
}
