//! The programs of a machine that use the most. Their names are private, so no error here repeats a text.

use super::{MAX_WHOLE, Reason, Scope, Source, read_items, read_number, read_short_object};
use crate::api::Program;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;
use utoipa::ToSchema;

/// The most programs in each of the two lists.
pub const MAX_PROGRAMS: usize = 5;
/// The longest name, in characters.
const MAX_NAME: usize = 64;

/// The programs that use the most, or the reason why there is no list. All processes with one name are
/// one program.
#[derive(Clone, Debug, PartialEq, Serialize, ToSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Programs {
    Measured {
        source: Source,
        scope: Scope,
        /// The CPU usage covers the time from here to `observed_at_unix_ms`.
        window_start_unix_ms: u64,
        observed_at_unix_ms: u64,
        /// The programs with the highest CPU usage, 5 at most. A reader keeps their order.
        #[schema(max_items = 5)]
        by_cpu: Vec<Program>,
        /// The programs with the most memory, 5 at most. A reader keeps their order.
        #[schema(max_items = 5)]
        by_memory: Vec<Program>,
    },
    Unavailable {
        source: Source,
        attempted_at_unix_ms: u64,
        reason: Reason,
    },
}

/// Never gives an error, because a broken list must not cost more than the list. Then it is as if there
/// were none. What breaks the snapshot around it still costs both: a text that is no JSON, this field
/// twice, or more than `MAX_SNAPSHOT_BYTES`.
pub(super) fn read<'de, D: Deserializer<'de>>(json: D) -> Result<Option<Programs>, D::Error> {
    let list = <&RawValue>::deserialize(json)?.get();
    Ok(read_list(list.as_bytes()))
}

fn read_list(json: &[u8]) -> Option<Programs> {
    #[derive(Deserialize)]
    struct Header<'a> {
        #[serde(borrow)]
        status: &'a RawValue,
    }
    #[derive(Deserialize)]
    struct Measured {
        source: Source,
        scope: Scope,
        #[serde(deserialize_with = "read_number")]
        window_start_unix_ms: u64,
        #[serde(deserialize_with = "read_number")]
        observed_at_unix_ms: u64,
        #[serde(deserialize_with = "read_rows")]
        by_cpu: Vec<Program>,
        #[serde(deserialize_with = "read_rows")]
        by_memory: Vec<Program>,
    }
    #[derive(Deserialize)]
    struct Unavailable {
        source: Source,
        #[serde(deserialize_with = "read_number")]
        attempted_at_unix_ms: u64,
        reason: Reason,
    }
    // An enum with a tag would keep all other fields in memory first.
    let header: Header = read_short_object(json).ok()?;
    match header.status.get() {
        r#""measured""# => {
            let list: Measured = read_short_object(json).ok()?;
            Some(Programs::Measured {
                source: list.source,
                scope: list.scope,
                window_start_unix_ms: list.window_start_unix_ms,
                observed_at_unix_ms: list.observed_at_unix_ms,
                by_cpu: list.by_cpu,
                by_memory: list.by_memory,
            })
        }
        r#""unavailable""# => {
            let none: Unavailable = read_short_object(json).ok()?;
            Some(Programs::Unavailable {
                source: none.source,
                attempted_at_unix_ms: none.attempted_at_unix_ms,
                reason: none.reason,
            })
        }
        _ => None,
    }
}

/// Leaves out every bad row, and all that come after enough good ones.
fn read_rows<'de, D: Deserializer<'de>>(json: D) -> Result<Vec<Program>, D::Error> {
    let mut rows: Vec<Program> = Vec::new();
    read_items(json, |row| {
        if rows.len() < MAX_PROGRAMS
            && let Ok(program) = read_short_object(row)
            && let Some(program) = checked(program)
            && rows.iter().all(|one| one.name != program.name)
        {
            rows.push(program);
        }
    })?;
    Ok(rows)
}

/// The rules for one row, for the agent and for the hub. None if it breaks one. Only its name gets shorter.
pub fn checked(program: Program) -> Option<Program> {
    // NaN is not in the range.
    if !(0.0..=100.0).contains(&program.cpu_percent) || program.memory_bytes > MAX_WHOLE {
        return None;
    }
    let name = clean_name(&program.name)?;
    Some(Program { name, ..program })
}

/// The name without control characters, invisible ones and those that turn the direction of the text, without
/// spaces around it, and with 64 characters at most. None if nothing is left.
pub fn clean_name(name: &str) -> Option<String> {
    let letters = name.chars().filter(|letter| !is_hidden(*letter));
    let letters = letters.skip_while(|letter| letter.is_whitespace());
    let name: String = letters.take(MAX_NAME).collect();
    let name = name.trim_end();
    (!name.is_empty()).then(|| name.into())
}

/// Control characters, everything that Unicode 18 calls `Default_Ignorable_Code_Point` or `Bidi_Control`,
/// the separators of lines and paragraphs, the marks around annotations, the format characters of Egyptian
/// and Khitan, and the signs that are empty: a Braille pattern, a note, two Egyptian blanks and the sign
/// for an object (U+FFFC). The invisible signs that join two letters stay, because languages such as Khmer
/// need them. What a single font draws as nothing is not in this list.
fn is_hidden(letter: char) -> bool {
    letter.is_control()
        || matches!(letter,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffc}' | '\u{13430}'..='\u{13442}'
            | '\u{16fe4}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d159}' | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}')
}
