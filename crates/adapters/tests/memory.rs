//! How much memory a hostile list can need. The count is for the whole process, so this test is alone.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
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
    let details = long("\u{7f}", 256 * 1024 - 40);
    // Whether the models can be read, first as loaded ones and then as those on the disk.
    for (what, body, are_good, limit) in [
        ("empty objects", list("{}"), (false, false), 1_000),
        (
            "entries with only a name",
            list(r#"{"name":"a"}"#),
            (false, true),
            200_000,
        ),
        (
            "a text instead of the list",
            format!(r#"{{"models":"{}"}}"#, long("\u{7f}", MOST - 20)),
            (false, false),
            1_000,
        ),
        ("long names", list(&name("a")), (true, true), 1_000_000),
        (
            "long names in another form",
            list(&name(r"\u0061")),
            (true, true),
            1_000_000,
        ),
        // The error of serde repeats this text, and each letter as `\u{7f}`.
        (
            "a text instead of the details",
            list(&format!(r#"{{"name":"a","details":"{details}"}}"#)),
            (false, true),
            4_000_000,
        ),
        // An entry above 256 KB is not read at all.
        (
            "the same with a longer text",
            list(&format!(
                r#"{{"name":"a","details":"{}"}}"#,
                long("\u{7f}", MOST - 100)
            )),
            (false, false),
            1_000,
        ),
    ] {
        assert!(body.len() <= MOST, "{what}");
        let server = Found {
            version: "0.24.0".into(),
        };
        let mut http = [(); 2].map(|()| Once(Some(body.clone().into())));
        let before = NOW.load(SeqCst);
        PEAK.store(before, SeqCst);
        let loaded = Ollama.models(&mut http[0], &server).is_ok();
        let on_disk = Ollama.on_disk(&mut http[1]).is_ok();
        let used = PEAK.load(SeqCst) - before;
        println!("{used} bytes for {what}");
        assert_eq!((loaded, on_disk), are_good, "{what}");
        assert!(used < limit, "{used} bytes for {what}");
    }
}
