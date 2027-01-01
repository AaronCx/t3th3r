//! How much memory a hostile list can need. The count is for the whole process, so this test is alone.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use t3th3r_adapters::lm_studio::LmStudio;
use t3th3r_adapters::ollama::Ollama;
use t3th3r_adapters::{Failure, Found, Http, InferenceAdapter, Reply};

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

/// The largest answer that the connection takes.
const MOST: usize = 1024 * 1024;

/// Gives this answer once.
struct Once(Option<Vec<u8>>);

impl Http for Once {
    fn get(&mut self, _: &str) -> Result<Reply, Failure> {
        let body = self.0.take().unwrap();
        Ok(Reply { status: 200, body })
    }
}

/// So many copies of an entry as fit into the largest answer.
fn list(entry: &str) -> String {
    let count = (MOST - 20) / (entry.len() + 1);
    format!("{{\"models\":[{}]}}", vec![entry; count].join(","))
}

#[test]
fn a_hostile_list_needs_little_memory() {
    let long = |letter: &str, bytes: usize| letter.repeat(bytes / letter.len());
    let name = |letter| format!(r#"{{"name":"{}"}}"#, long(letter, 256 * 1024 - 20));
    let key = |letter| {
        format!(
            r#"{{"key":"{}","loaded_instances":[]}}"#,
            long(letter, 256 * 1024 - 50)
        )
    };
    let instances = |list: &str| format!(r#"{{"key":"a","loaded_instances":{list}}}"#);
    let empty = vec!["{}"; 87_000].join(",");
    let details = long("\u{7f}", 256 * 1024 - 40);
    let ollama: &dyn InferenceAdapter = &Ollama;
    let lm_studio: &dyn InferenceAdapter = &LmStudio;
    // Whether the models can be read, first as loaded ones and then as those on the disk.
    for (server, what, body, are_good, limit) in [
        (ollama, "empty objects", list("{}"), (false, false), 1_000),
        (
            ollama,
            "entries with only a name",
            list(r#"{"name":"a"}"#),
            (false, true),
            200_000,
        ),
        (
            ollama,
            "a text instead of the list",
            format!(r#"{{"models":"{}"}}"#, long("\u{7f}", MOST - 20)),
            (false, false),
            1_000,
        ),
        (
            ollama,
            "long names",
            list(&name("a")),
            (true, true),
            1_000_000,
        ),
        (
            ollama,
            "long names in another form",
            list(&name(r"\u0061")),
            (true, true),
            1_000_000,
        ),
        // The error of serde repeats this text, and each letter as `\u{7f}`.
        (
            ollama,
            "a text instead of the details",
            list(&format!(r#"{{"name":"a","details":"{details}"}}"#)),
            (false, true),
            4_000_000,
        ),
        // An entry above 256 KB is not read at all.
        (
            ollama,
            "the same with a longer text",
            list(&format!(
                r#"{{"name":"a","details":"{}"}}"#,
                long("\u{7f}", MOST - 100)
            )),
            (false, false),
            1_000,
        ),
        (
            lm_studio,
            "empty objects",
            list("{}"),
            (false, false),
            1_000,
        ),
        (
            lm_studio,
            "a text instead of the list",
            format!(r#"{{"models":"{}"}}"#, long("\u{7f}", MOST - 20)),
            (false, false),
            1_000,
        ),
        (
            lm_studio,
            "entries with only a key",
            list(&instances("[]")),
            (true, true),
            1_000,
        ),
        (
            lm_studio,
            "entries with a small instance",
            list(&instances(r#"[{"id":"a"}]"#)),
            (false, true),
            200_000,
        ),
        (
            lm_studio,
            "long keys",
            list(&key(r"\u0061")),
            (true, true),
            1_000_000,
        ),
        (
            lm_studio,
            "empty instances",
            list(&instances(&format!("[{empty}]"))),
            (false, true),
            1_000,
        ),
        (
            lm_studio,
            "a text instead of the instances",
            list(&instances(&format!(r#""{details}""#))),
            (false, true),
            1_000,
        ),
        (
            lm_studio,
            "a text instead of the config",
            list(&instances(&format!(
                r#"[{{"id":"a","config":"{}"}}]"#,
                &details[100..]
            ))),
            (false, true),
            4_000_000,
        ),
    ] {
        assert!(body.len() <= MOST, "{what}");
        let found = Found {
            version: Some("0.24.0".into()),
        };
        let mut http = [(); 3].map(|()| Once(Some(body.clone().into())));
        let before = NOW.load(SeqCst);
        PEAK.store(before, SeqCst);
        let loaded = server.models(&mut http[0], &found).is_ok();
        let on_disk = server.on_disk(&mut http[1]).is_ok();
        let _ = server.discover(&mut http[2]);
        let used = PEAK.load(SeqCst) - before;
        let what = format!("{what} ({})", server.name());
        println!("{used} bytes for {what}");
        assert_eq!((loaded, on_disk), are_good, "{what}");
        assert!(used < limit, "{used} bytes for {what}");
    }
}
