//! The programs of a machine that use the most. Their names are private, so no error here repeats a text.

use super::{
    MAX_WHOLE, Moment, Reason, SampleWindow, Scope, Source, read_items, read_number,
    read_short_object,
};
use crate::api::Program;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;
use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;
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
pub fn is_hidden(letter: char) -> bool {
    letter.is_control()
        || matches!(letter,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffc}' | '\u{13430}'..='\u{13442}'
            | '\u{16fe4}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d159}' | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}')
}

/// One process in one pass.
// Without `Debug`, so that its name cannot get into a log.
pub struct Process {
    pub number: u32,
    /// When it started, by any clock that only goes forward, unless somebody sets it. A number can come
    /// back, but not together with its start.
    pub start: u64,
    /// The short name, as the system has it. None if there is none.
    pub name: Option<String>,
    /// Since the start of the process.
    pub cpu_time: Duration,
    pub memory_bytes: u64,
}

/// All processes that a collector can see, read one after the other.
pub struct Pass {
    pub processes: Vec<Process>,
    /// From the first read to the last one.
    pub took: Duration,
    pub logical_cpus: u32,
}

/// Decides when to read the processes, and makes the list from them. All rules are here, so a collector
/// only reads.
pub struct ProgramList {
    source: Source,
    scope: Scope,
    /// The last good pass. The next window begins there.
    base: Option<Base>,
    list: Option<List>,
    /// The boot clock at the last try.
    tried_ms: u64,
    /// Failed tries in a row.
    failures: u32,
    /// Whether the next sample tries again without a wait.
    is_early: bool,
    /// Why the last try without a list gave none.
    reason: Reason,
}

/// What the next pass needs to know about a good one.
struct Base {
    at: Moment,
    /// The CPU time of each process, by its number and its start.
    cpu_times: HashMap<(u32, u64), Duration>,
    /// The start of the newest process.
    newest: u64,
}

struct List {
    /// The boot clock of its pass.
    boot_ms: u64,
    window_ms: u64,
    by_cpu: Vec<Program>,
    by_memory: Vec<Program>,
}

impl ProgramList {
    /// The samples do not come at exact seconds, so this is a little less than 5 s.
    const PAUSE_MS: u64 = 4_500;
    /// After more failures than this in a row the next try waits as after a good pass.
    const EARLY_TRIES: u32 = 3;
    /// In a longer pass the first and the last process were read at too different times.
    const LONGEST_PASS: Duration = Duration::from_millis(100);
    const OLDEST_MS: u64 = 10_000;

    pub fn new(source: Source, scope: Scope) -> Self {
        Self {
            source,
            scope,
            base: None,
            list: None,
            tried_ms: 0,
            failures: 0,
            is_early: true,
            reason: Reason::NO_WINDOW,
        }
    }

    /// The list for the sample of this moment. Calls `read` only if it is time for a new pass. None from
    /// there means that something is missing in the pass. If nobody wants a list, it forgets everything.
    pub fn sample(
        &mut self,
        now: Moment,
        wanted: bool,
        read: impl FnOnce() -> Option<Pass>,
    ) -> Programs {
        if !wanted {
            *self = Self::new(self.source.clone(), self.scope.clone());
            return Programs::Unavailable {
                source: self.source.clone(),
                attempted_at_unix_ms: now.unix_ms,
                reason: Reason::SWITCHED_OFF,
            };
        }
        let boot_ms = now.clocks.boot_ms;
        if self.is_early || boot_ms.saturating_sub(self.tried_ms) >= Self::PAUSE_MS {
            self.tried_ms = boot_ms;
            match self.take(now, read()) {
                Ok(list) => {
                    self.list = Some(list);
                    self.failures = 0;
                    self.is_early = false;
                }
                Err(reason) => {
                    let has_failed = reason == Reason::READ_FAILED;
                    self.failures = if has_failed { self.failures + 1 } else { 0 };
                    self.is_early = self.failures <= Self::EARLY_TRIES;
                    self.reason = reason;
                }
            }
        }
        // The age by the boot clock, so that nobody can change it with the wall clock.
        let age_ms = |then_ms| boot_ms.saturating_sub(then_ms);
        let list = self.list.as_ref();
        match list.filter(|list| age_ms(list.boot_ms) <= Self::OLDEST_MS) {
            Some(list) => {
                let observed_at_unix_ms = now.unix_ms.saturating_sub(age_ms(list.boot_ms));
                Programs::Measured {
                    source: self.source.clone(),
                    scope: self.scope.clone(),
                    window_start_unix_ms: observed_at_unix_ms.saturating_sub(list.window_ms),
                    observed_at_unix_ms,
                    by_cpu: list.by_cpu.clone(),
                    by_memory: list.by_memory.clone(),
                }
            }
            None => Programs::Unavailable {
                source: self.source.clone(),
                attempted_at_unix_ms: now.unix_ms.saturating_sub(age_ms(self.tried_ms)),
                reason: self.reason.clone(),
            },
        }
    }

    /// The list of a new pass, or why it gives none. After a failed pass the one before stays the base.
    fn take(&mut self, now: Moment, pass: Option<Pass>) -> Result<List, Reason> {
        let pass = pass.filter(|pass| pass.took <= Self::LONGEST_PASS);
        let pass = pass.ok_or(Reason::READ_FAILED)?;
        let next = Base::new(now, &pass);
        let base = self.base.as_ref();
        let window = base.and_then(|base| Some((base, SampleWindow::between(base.at, now)?)));
        let Some((base, window)) = window else {
            self.base = Some(next);
            return Err(Reason::NO_WINDOW);
        };
        let ignores_case = self.source == Source::WINDOWS_PROCESS_LIST;
        let programs = join(pass, base, window.length(), ignores_case);
        let programs = programs.ok_or(Reason::READ_FAILED)?;
        // A list from before a gap says nothing about the order.
        let old = self.list.as_ref();
        let old = old.filter(|list| list.boot_ms == base.at.clocks.boot_ms);
        let list = List {
            boot_ms: now.clocks.boot_ms,
            window_ms: window.length().as_millis() as u64,
            by_cpu: largest(
                &programs,
                old.map_or(&[], |list| &list.by_cpu),
                ignores_case,
                |program| (program.cpu_percent * 100.0).round() as u64,
                // One point.
                |new, old| new >= old + 100,
            ),
            by_memory: largest(
                &programs,
                old.map_or(&[], |list| &list.by_memory),
                ignores_case,
                |program| program.memory_bytes,
                // One tenth. No number here is above `MAX_WHOLE`.
                |new, old| new > old && new * 10 >= old * 11,
            ),
        };
        self.base = Some(next);
        Ok(list)
    }
}

impl Base {
    fn new(at: Moment, pass: &Pass) -> Self {
        let processes = pass.processes.iter();
        let cpu_time = |one: &Process| ((one.number, one.start), one.cpu_time);
        Self {
            at,
            cpu_times: processes.clone().map(cpu_time).collect(),
            newest: processes.map(|one| one.start).max().unwrap_or(0),
        }
    }
}

/// What all spellings of a name have in common. The file system of Windows does not tell `A.exe` from `a.exe`.
fn key(name: &str, ignores_case: bool) -> Cow<'_, str> {
    if ignores_case {
        name.to_lowercase().into()
    } else {
        name.into()
    }
}

/// The programs of a pass in the order of their names, with their CPU usage since the pass before. None if
/// they used clearly more than the machine has. Then a field or a unit is wrong.
fn join(pass: Pass, base: &Base, window: Duration, ignores_case: bool) -> Option<Vec<Program>> {
    #[derive(Default)]
    struct Sum {
        name: String,
        cpu_time: Duration,
        memory_bytes: u64,
    }
    let mut all = Duration::ZERO;
    let mut sums = BTreeMap::<String, Sum>::new();
    for process in pass.processes {
        let cpu_time = match base.cpu_times.get(&(process.number, process.start)) {
            // Zero if the counter goes back.
            Some(before) => process.cpu_time.saturating_sub(*before),
            None if process.start > base.newest => process.cpu_time,
            // It is older than that pass, which missed it. So nobody knows how much of this is new.
            None => Duration::ZERO,
        };
        all = all.saturating_add(cpu_time);
        // First clean the names, then join. Otherwise two rows could have the same name.
        let Some(name) = process.name.as_deref().and_then(clean_name) else {
            continue;
        };
        let sum = sums.entry(key(&name, ignores_case).into_owned());
        let sum = sum.or_default();
        // Of several spellings the first one in the alphabet.
        if sum.name.is_empty() || name < sum.name {
            sum.name = name;
        }
        sum.cpu_time = sum.cpu_time.saturating_add(cpu_time);
        sum.memory_bytes = sum.memory_bytes.saturating_add(process.memory_bytes);
    }
    let whole = window.as_secs_f64() * f64::from(pass.logical_cpus);
    let percent = |time: Duration| 100.0 * time.as_secs_f64() / whole;
    // The processes are not all read at the same time, so a little too much is right. NaN is not in the range.
    if !(0.0..=105.0).contains(&percent(all)) {
        return None;
    }
    let program = |sum: Sum| Program {
        name: sum.name,
        cpu_percent: ((percent(sum.cpu_time) * 100.0).round() / 100.0).min(100.0),
        memory_bytes: sum.memory_bytes,
    };
    Some(
        sums.into_values()
            .map(program)
            .filter_map(checked)
            .collect(),
    )
}

/// The largest programs, 5 at most. The program of a line in the old list keeps its line until another one
/// is clearly larger. So two programs that are about equal do not change places all the time, and still no
/// program below a line is clearly larger. As a comparison for a sort this rule would contradict itself.
fn largest(
    programs: &[Program],
    old: &[Program],
    ignores_case: bool,
    size: impl Fn(&Program) -> u64,
    is_clearly_larger: impl Fn(u64, u64) -> bool,
) -> Vec<Program> {
    let mut left: Vec<&Program> = programs.iter().collect();
    let mut lines = Vec::new();
    while lines.len() < MAX_PROGRAMS {
        // The first name, if several are equal.
        let Some(largest) = (0..left.len()).min_by_key(|&at| Reverse(size(left[at]))) else {
            break;
        };
        let old = old.get(lines.len());
        let old = old.map(|old| key(&old.name, ignores_case));
        let old = old.and_then(|old| {
            let mut left = left.iter();
            left.position(|one| key(&one.name, ignores_case) == old)
        });
        let old = old.filter(|&old| !is_clearly_larger(size(left[largest]), size(left[old])));
        lines.push(left.remove(old.unwrap_or(largest)).clone());
    }
    lines
}
