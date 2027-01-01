//! Asks the model servers on this computer. Each kind of server has an adapter, and each adapter has a list of the
//! only paths that it may ask.

use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;
use std::fmt;
use t3th3r_proto::v2::{
    MAX_WHOLE, ServerKind, clean_model, is_hidden, read_items, read_object, read_short_object,
};

pub mod http;
pub mod lm_studio;
pub mod ollama;

#[cfg(test)]
#[path = "../tests/fake/mod.rs"]
mod fake;

/// No computer holds more, so such an answer is wrong.
const MAX_LOADED: usize = 1_000;

/// One question to a server. In a test it can be a table of answers.
pub trait Http {
    fn get(&mut self, path: &str) -> Result<Reply, Failure>;
}

/// Has no `Debug`, because an answer can hold private texts, and none of them may get into a log.
pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
}

/// A path that an adapter may ask with GET, and the most bytes of its answer.
pub struct Allowed {
    pub path: &'static str,
    pub most: usize,
}

/// Why there is no answer. It never holds a text of the server.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Failure {
    /// The path is not on the list, so nothing was sent.
    NotAllowed,
    NoConnection,
    Timeout,
    /// The connection ended before the answer was complete.
    NoAnswer,
    /// The server says that it has a problem itself: a status from 500 to 599.
    ServerError,
    /// Too large, no good HTTP, or not what the adapter knows.
    BadReply,
}

/// What T3TH3R knows about one kind of server. It only asks, and changes nothing.
pub trait InferenceAdapter {
    /// The word in a snapshot.
    fn kind(&self) -> ServerKind;
    fn name(&self) -> &'static str;
    /// Where such a server listens if nobody has changed it.
    fn ports(&self) -> &'static [u16];
    /// What lies in the home folder of an account that has such a server, one of these or all. Without any of it
    /// nobody asks its usual ports unless the user says so, because another program can be there. If this is empty,
    /// they are always asked.
    fn in_home(&self) -> &'static [&'static str] {
        &[]
    }
    fn allowed(&self) -> &'static [Allowed];
    /// None if another program answers here. That is no failure.
    fn discover(&self, http: &mut dyn Http) -> Result<Option<Found>, Failure>;
    /// The models that are loaded. All of them, or a failure.
    fn models(&self, http: &mut dyn Http, server: &Found) -> Result<Vec<LoadedModel>, Failure>;
    fn on_disk(&self, http: &mut dyn Http) -> Result<OnDisk, Failure>;
}

/// A server that an adapter knows.
#[derive(Debug, PartialEq)]
pub struct Found {
    /// None if the server does not say it.
    pub version: Option<String>,
}

/// Its own `Debug` leaves the name out, so that it cannot get into a log.
#[derive(PartialEq)]
pub struct LoadedModel {
    /// The one from `shown_name`.
    pub name: String,
    pub memory_bytes: Result<u64, NoSize>,
    /// The most tokens that fit in, not those that are in use.
    pub context: Option<u64>,
}

impl fmt::Debug for LoadedModel {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("LoadedModel")
            .field("memory_bytes", &self.memory_bytes)
            .field("context", &self.context)
            .finish_non_exhaustive()
    }
}

/// Why there is no size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NoSize {
    /// The server says one, but this version only estimates it or gets it wrong.
    Unreliable,
    NotReported,
}

#[derive(Debug, PartialEq)]
pub struct OnDisk {
    pub models: usize,
    /// Models that the server lists, but that run on other computers.
    pub cloud: usize,
}

/// The name of a model as `clean_model` makes it. Of a path only the last part, because a folder can have the name of
/// a person. None if nothing is left.
pub fn shown_name(name: &str) -> Option<String> {
    // First, because such a letter could hide that it is a path.
    let name: String = name.chars().filter(|letter| !is_hidden(*letter)).collect();
    let name = name.trim();
    let is_split = |letter| letter == '/' || letter == '\\';
    let has_drive =
        matches!(name.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic());
    // LM Studio puts `:2` behind the name of a second copy.
    let file = name.trim_end_matches(|letter: char| letter.is_ascii_digit());
    let file = file.strip_suffix(':').unwrap_or(name);
    let is_file = file
        .as_bytes()
        .last_chunk::<5>()
        .is_some_and(|end| end.eq_ignore_ascii_case(b".gguf"));
    let is_path = name.starts_with(['/', '~', '.', '\\']) || has_drive || is_file;
    let name = if is_path {
        let mut parts = name.trim_end_matches(is_split).rsplit(is_split);
        parts.next()?
    } else {
        name
    };
    clean_model(name)
}

/// The body of a good answer. The text of an error can hold a path, so nobody gets it.
fn ask(http: &mut dyn Http, path: &str) -> Result<Vec<u8>, Failure> {
    let reply = http.get(path)?;
    match reply.status {
        200 => Ok(reply.body),
        500..=599 => Err(Failure::ServerError),
        _ => Err(Failure::BadReply),
    }
}

/// Gives each entry of the list `models` to `take`. If one cannot be read, or if `take` refuses one, the whole answer
/// is bad, because a list without it would look right.
fn each<'a, T: Deserialize<'a>>(
    body: &'a [u8],
    take: impl FnMut(T) -> Option<()>,
) -> Result<(), Failure> {
    #[derive(Deserialize)]
    struct List<'a> {
        #[serde(borrow)]
        models: &'a RawValue,
    }
    let list: List = read_object(body).map_err(|_| Failure::BadReply)?;
    each_of(list.models, take)
}

/// The same for a list inside of an entry.
fn each_of<'a, T: Deserialize<'a>>(
    list: &'a RawValue,
    mut take: impl FnMut(T) -> Option<()>,
) -> Result<(), Failure> {
    let mut json = serde_json::Deserializer::from_str(list.get());
    let mut is_good = true;
    let read = read_items(&mut json, |entry| {
        is_good = is_good && read_short_object(entry).ok().and_then(&mut take).is_some();
    });
    match read {
        Ok(()) if is_good => Ok(()),
        _ => Err(Failure::BadReply),
    }
}

/// Reads a whole number from 1 to `MAX_WHOLE`. Everything else is "not reported", also a text or a list, and does
/// not break the object around it.
fn read_whole<'de, D: Deserializer<'de>>(json: D) -> Result<Option<u64>, D::Error> {
    let number = <&RawValue>::deserialize(json)?.get().parse().ok();
    Ok(number.filter(|number| (1..=MAX_WHOLE).contains(number)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_stays_whole_and_a_path_becomes_its_last_part() {
        for name in [
            "llama3.2:3b",
            "meta-llama/Llama-3.2-3B-Instruct",
            "hf.co/example/Model-GGUF:Q4_K_M",
            "registry.example:5000/a/b:latest",
            "model.gguf",
            // Nothing that splits comes after the drive letter.
            "c:latest",
            "e\u{301}té 書斎",
        ] {
            assert_eq!(shown_name(name).as_deref(), Some(name));
        }
        for (name, shown) in [
            ("/home/example/models/a.gguf", "a.gguf"),
            ("/home/example/models/a/", "a"),
            ("~/models/a", "a"),
            ("./a", "a"),
            ("../example/a", "a"),
            (r"C:\Users\example\a.gguf", "a.gguf"),
            ("d:/example/a", "a"),
            (r"\\server\example\a", "a"),
            (r"/home/example\a", "a"),
            ("models/a.GGUF", "a.GGUF"),
            ("example/tune/a.gguf:2", "a.gguf:2"),
            ("example/tune/a.gguf:12", "a.gguf:12"),
            (
                "hf.co/example/Model-GGUF:model.gguf",
                "Model-GGUF:model.gguf",
            ),
        ] {
            assert_eq!(shown_name(name).as_deref(), Some(shown), "{name}");
        }
    }

    #[test]
    fn invisible_letters_go_first_and_hide_no_path() {
        for (name, shown) in [
            (" a\u{0}\nb\u{202e} ", "ab"),
            ("\u{200b}/home/example/a", "a"),
            ("\u{200b} /home/example/a", "a"),
            ("C\u{2060}:\\example\\a", "a"),
            ("example/a.gg\u{ad}uf", "a.gguf"),
            ("example/a.gguf\u{200b}", "a.gguf"),
        ] {
            assert_eq!(shown_name(name).as_deref(), Some(shown), "{name:?}");
        }
        for name in ["", "  ", "\u{200b}", "/", "//", " \u{200b}/ "] {
            assert_eq!(shown_name(name), None, "{name:?}");
        }
    }

    #[test]
    fn only_the_part_that_is_shown_counts_for_the_longest_name() {
        let a = |count| "a".repeat(count);
        let path = |count| format!("/{}/{}", a(200), a(count));
        assert_eq!(shown_name(&path(128)), Some(a(128)));
        assert_eq!(shown_name(&path(129)), Some(a(125) + "…"));
    }

    #[test]
    fn no_debug_text_has_the_name_of_a_model() {
        let model = LoadedModel {
            name: "example-chat:8b".into(),
            memory_bytes: Ok(1_234),
            context: Some(4_096),
        };
        let text = format!("{model:?} {model:#?}");
        assert!(!text.contains("example-chat"), "{text}");
        assert!(text.contains("1234") && text.contains("4096"), "{text}");
    }

    #[test]
    fn only_whole_numbers_that_can_be_true_are_reported() {
        #[derive(Deserialize)]
        struct One {
            #[serde(default, deserialize_with = "read_whole")]
            size: Option<u64>,
        }
        let read = |json: &str| serde_json::from_str::<One>(json).unwrap().size;
        for number in [1, 12, MAX_WHOLE] {
            assert_eq!(read(&format!("{{\"size\": {number}}}")), Some(number));
        }
        let long = "9".repeat(1_000);
        for wrong in [
            "0",
            "-1",
            "1.5",
            "1e3",
            "9007199254740992",
            "1e400",
            &long,
            "\"12\"",
            "null",
            "true",
            "[12]",
            "{\"size\": 12}",
        ] {
            assert_eq!(read(&format!("{{\"size\": {wrong}}}")), None, "{wrong}");
        }
        assert_eq!(read("{}"), None);
    }
}
