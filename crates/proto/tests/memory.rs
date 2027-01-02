//! How much memory a request can need. The count is for the whole process, so this test is alone.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use t3th3r_proto::v2::{Ingest, ReadError, UsageReport};

const EXAMPLE: &str = include_str!("fixtures/ingest-v2.json");

static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let now = NOW.fetch_add(layout.size(), SeqCst) + layout.size();
        PEAK.fetch_max(now, SeqCst);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, memory: *mut u8, layout: Layout) {
        NOW.fetch_sub(layout.size(), SeqCst);
        unsafe { System.dealloc(memory, layout) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

const LITTLE: usize = 64 * 1024;
const BODY: usize = 2_000_000;

/// The number of good buckets, all without a series, and of broken ones.
type Read = Result<(usize, u64), ReadError>;

/// What this gives, and the most bytes that it had at once.
fn measured<T>(read: impl FnOnce() -> T) -> (T, usize) {
    let before = NOW.load(SeqCst);
    PEAK.store(before, SeqCst);
    let read = read();
    (read, PEAK.load(SeqCst) - before)
}

fn check(what: &str, body: &str, expected: Read, limit: usize) {
    let (read, used) = measured(|| Ingest::read(body.as_bytes()));
    let read = read.map(|(ingest, broken)| {
        assert!(ingest.buckets.iter().all(|bucket| bucket.series.is_empty()));
        (ingest.buckets.len(), broken)
    });
    assert_eq!(read, expected, "{what}");
    assert!(used < limit, "{used} bytes for {what}");
}

/// A list of so many bytes, and the number of its items.
fn list(item: &str, bytes: usize) -> (String, u64) {
    let count = bytes / (item.len() + 1);
    (format!("[{}]", vec![item; count].join(",")), count as u64)
}

#[test]
fn a_hostile_body_needs_little_memory() {
    let (head, buckets) = EXAMPLE.split_once("\"buckets\": ").unwrap();
    let (first, _) = buckets.split_once("\"series\": ").unwrap();
    let bucket = format!("{}\"series\": []}}", first.strip_prefix('[').unwrap());
    let example = format!("{head}\"paused\": true, \"buckets\": [{bucket}]}}");
    check("the example", &example, Ok((1, 0)), LITTLE);
    // The first field with this name gets another value.
    let with = |field: &str, value: &str| {
        let changed = format!("\"{field}\": {value}, \"old\": ");
        example.replacen(&format!("\"{field}\": "), &changed, 1)
    };

    // The errors of serde repeat a text in a wrong place, and each of these letters as `\u{7f}`.
    let text = format!("\"{}\"", "\u{7f}".repeat(BODY));
    check("a text", &text, Err(ReadError::Invalid), LITTLE);
    let fields = "sent_at_unix_ms sent_boot_ms paused live version agent_version platform run_id seq \
        taken_at_unix_ms boot_ms awake_ms device os_version metrics gpus buckets";
    for field in fields.split_whitespace() {
        check(field, &with(field, &text), Err(ReadError::Invalid), LITTLE);
    }
    let fields = "first_seq last_seq n first_boot_ms last_boot_ms first_awake_ms last_awake_ms \
        max_step_ms max_wake_step_ms paused_ms series";
    for field in fields.split_whitespace() {
        check(field, &with(field, &text), Ok((0, 1)), LITTLE);
    }
    check(
        "one bucket",
        &with("buckets", &format!("[{text}]")),
        Ok((0, 1)),
        LITTLE,
    );

    // serde also reads the values of an object without their names. So the last bucket and the last
    // series would be good ones in a few bytes.
    for item in ["0", "{}", "[1,1,1,1,1,1,1,0,0,0,[]]"] {
        let (list, count) = list(item, BODY);
        check(item, &with("buckets", &list), Ok((0, count)), LITTLE);
    }
    for item in ["0", "{}", r#"["a","b","c","rpm","measured",1,0,0,0]"#] {
        let series = |bytes| with("series", &list(item, bytes).0);
        check(item, &series(200_000), Ok((1, 0)), LITTLE);
        // This bucket is too long to look at.
        check(item, &series(BODY), Ok((0, 1)), LITTLE);
    }

    // With the names, not enough good ones fit in.
    let short: String = bucket.split_whitespace().collect();
    let (list_of_good, count) = list(&short, BODY);
    let expected = Ok((count as usize, 0));
    check(
        "good buckets",
        &with("buckets", &list_of_good),
        expected,
        2 * BODY,
    );
    // A list of programs. Its rows and its texts end, however long they were in the request.
    let programs = |rows: &str| {
        let list = format!(
            r#"{{"status": "measured", "source": "a", "scope": "b", "window_start_unix_ms": 1,
                "observed_at_unix_ms": 2, "by_cpu": {rows}, "by_memory": []}}"#
        );
        with("gpus", &format!("[], \"programs\": {list}"))
    };
    let row = |name: &str| format!(r#"{{"name":"{name}","cpu_percent":1,"memory_bytes":1}}"#);
    let short = |item: &str| programs(&list(item, 200_000).0);
    let long = |letter: &str| {
        programs(&format!(
            "[{}]",
            row(&letter.repeat(200_000 / letter.len()))
        ))
    };
    for (what, body, limit) in [
        ("rows without names", short(r#"["a",1,1]"#), LITTLE),
        ("rows with one name", short(&row("a")), LITTLE),
        ("a long name", long("a"), 1_000_000),
        ("a long name in another form", long("\\u0061"), 1_000_000),
    ] {
        check(what, &body, Ok((1, 0)), limit);
    }
    let text = with("gpus", &format!("[], \"programs\": {text}"));
    check("a text as the list", &text, Err(ReadError::Invalid), LITTLE);

    // The same for the model servers.
    let servers = |rows: &str| {
        let list = format!(r#"{{"status": "measured", "list": {rows}}}"#);
        with("gpus", &format!("[], \"servers\": {list}"))
    };
    let server = |port: usize, models: &str| {
        format!(r#"{{"kind":"a","port":{port},"state":"b","models":{models}}}"#)
    };
    let many = |item: &str| list(item, 200_000).0;
    let models = |item: &str| servers(&format!("[{}]", server(1, &many(item))));
    let model = |name: &str| format!(r#"{{"name":"{name}"}}"#);
    let long = |letter: &str| letter.repeat(200_000 / letter.len());
    let every_port: Vec<_> = (1..4_000).map(|port| server(port, "[]")).collect();
    let every_name: Vec<_> = (0..10_000).map(|name| model(&name.to_string())).collect();
    let every_field = r#"[{"kind":"a","port":1,"state":"b","is_added":true,"on_disk":1,"observed_at_unix_ms":1,
        "models":[{"name":"a","memory_bytes":1,"context":1}]}]"#;
    let text_instead = |field: &str| {
        let old = format!("\"{field}\":");
        assert!(every_field.contains(&old), "{field}");
        let new = format!("{old}\"{}\",\"old\":", long("\u{7f}"));
        servers(&every_field.replacen(&old, &new, 1))
    };
    for (what, body, limit) in [
        (
            "servers without names",
            servers(&many(r#"["a",1,"b",[]]"#)),
            LITTLE,
        ),
        (
            "one server many times",
            servers(&many(&server(1, "[]"))),
            LITTLE,
        ),
        (
            "a server on every port",
            servers(&format!("[{}]", every_port.join(","))),
            LITTLE,
        ),
        ("models without names", models(r#"["a"]"#), LITTLE),
        ("one model many times", models(&model("a")), LITTLE),
        (
            "many models",
            servers(&format!(
                "[{}]",
                server(1, &format!("[{}]", every_name.join(",")))
            )),
            LITTLE,
        ),
        ("a long name", models(&model(&long("a"))), 1_000_000),
        (
            "a long name in another form",
            models(&model(&long("\\u0061"))),
            1_000_000,
        ),
        ("a long kind", text_instead("kind"), 1_000_000),
    ] {
        check(what, &body, Ok((1, 0)), limit);
    }
    let fields = "port is_added on_disk observed_at_unix_ms models memory_bytes context";
    for field in fields.split_whitespace() {
        check(field, &text_instead(field), Ok((1, 0)), LITTLE);
    }
    let long = "\u{7f}".repeat(BODY);
    let long = with("gpus", &format!("[], \"servers\": \"{long}\""));
    check(
        "a text as the servers",
        &long,
        Err(ReadError::Invalid),
        LITTLE,
    );

    // The largest need of all.
    let deep = list(&format!("{}{}", "[".repeat(100), "]".repeat(100)), 260_000).0;
    let metrics = format!(r#"{{"cpu_usage": {{"status": "measured", "future": {deep}}}}}"#);
    let body = with("metrics", &metrics);
    check(
        "an unknown field",
        &body,
        Err(ReadError::Invalid),
        70 * deep.len(),
    );

    hostile_days();
}

/// The same for the tokens of whole days.
fn hostile_days() {
    let example = r#"{"version":1,"source":"codex","is_on":true,"problem":null,"total":1,"first":null,
        "days":[{"day":"2026-12-10","tokens":1}]}"#;
    let check = |what: &str, body: &str, expected: Option<usize>, limit: usize| {
        let (read, used) = measured(|| UsageReport::read(body.as_bytes()));
        let read = read.ok().map(|report| report.days.len());
        assert_eq!(read, expected, "{what}");
        assert!(used < limit, "{used} bytes for {what}");
    };
    let with = |field: &str, value: &str| {
        let changed = format!("\"{field}\":{value},\"old\":");
        example.replacen(&format!("\"{field}\":"), &changed, 1)
    };
    check("the example", example, Some(1), LITTLE);
    let text = format!("\"{}\"", "\u{7f}".repeat(BODY));
    check("a text", &text, None, LITTLE);
    for field in "version source is_on problem total first days day tokens".split(' ') {
        check(field, &with(field, &text), None, LITTLE);
    }
    for item in ["0", "{}", r#"["2026-12-10","a",1,1,1,1,1]"#] {
        check(item, &with("days", &list(item, BODY).0), None, LITTLE);
    }
    let (days, count) = list(r#"{"day":"2026-12-10","tokens":1}"#, BODY);
    let count = Some(count as usize);
    check("good days", &with("days", &days), count, 6 * BODY);
}
