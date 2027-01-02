//! The tokens of each day in the last 53 weeks. A day that nobody has counted is never a 0, and each sum says whether
//! somebody is missing in it.

use super::{ACCOUNT, account, machines};
use crate::history::energy::date_at;
use rusqlite::{Connection, params};
use std::collections::BTreeMap;
use t3th3r_proto::api::{Usage, UsageDay, UsageMachine, UsageSource, UsageTokens, Word};
use t3th3r_proto::date::Date;
use t3th3r_proto::v2::{MAX_WHOLE, UsageSource as Name};

const WEEKS: i64 = 53;
/// So long the hub waits for a silent machine. Without an end a sold laptop would be missing on every later day.
const PATIENCE_MS: u64 = 30 * 86_400_000;

/// A machine with its own days, or an account.
struct Counter {
    days: BTreeMap<Date, UsageTokens>,
    is_awaited: bool,
    /// The last day on which it was there and switched on.
    heard: Option<Date>,
}

impl Counter {
    fn is_missing(&self, day: Date) -> bool {
        let last = self.days.last_key_value();
        let was_there = last.is_some_and(|(last, _)| day < *last || Some(day) <= self.heard);
        !self.days.contains_key(&day) && (self.is_awaited || was_there)
    }
}

struct Source {
    about: UsageSource,
    counters: Vec<Counter>,
}

/// What the hub says about the last 53 weeks. The time is its clock.
pub fn year(db: &mut Connection, now_unix_ms: u64) -> rusqlite::Result<Usage> {
    // All of it from one moment.
    let db = db.transaction()?;
    let today = date_at(&db, now_unix_ms)?;
    // 1970 began on a Thursday.
    let sunday = today.0 - (today.0 + 4).rem_euclid(7);
    let from = Date(sunday - 7 * (WEEKS - 1));
    let source = |name| Source::read(&db, name, today, now_unix_ms);
    let (mut claude_code, mut codex) = (source(Name::ClaudeCode)?, source(Name::Codex)?);

    let (mut days, mut is_exact) = (Vec::new(), true);
    for day in (from.0..today.0).map(Date) {
        let mut missing = Vec::new();
        let [claude_code, codex] =
            [&mut claude_code, &mut codex].map(|source| source.take(day, &mut missing));
        let sum = [claude_code, codex].into_iter().flatten().reduce(plus);
        is_exact &= sum.is_some() && missing.is_empty();
        days.extend(sum.map(|UsageTokens { tokens, .. }| UsageDay {
            day,
            tokens,
            level: step_of_0(tokens, &missing),
            missing,
            claude_code,
            codex,
        }));
    }
    let of_claude_code = days.iter_mut().filter_map(|day| day.claude_code.as_mut());
    choose_steps(of_claude_code.map(|one| (one.tokens, &mut one.level)));
    let of_codex = days.iter_mut().filter_map(|day| day.codex.as_mut());
    choose_steps(of_codex.map(|one| (one.tokens, &mut one.level)));
    choose_steps(days.iter_mut().map(|day| (day.tokens, &mut day.level)));
    let own_models = UsageSource {
        source: "own_models".into(),
        state: "does_not_count".into(),
        since: None,
        newest: None,
        tokens: None,
        is_exact: false,
        machines: Vec::new(),
    };
    Ok(Usage {
        now_ms: now_unix_ms,
        today,
        from,
        tokens: days.iter().map(|day| day.tokens).reduce(sum),
        is_exact,
        sources: vec![claude_code.about, codex.about, own_models],
        days,
    })
}

impl Source {
    fn read(db: &Connection, name: Name, today: Date, now: u64) -> rusqlite::Result<Self> {
        let (mut shown, mut counters, mut last_heard) = (Vec::new(), Vec::new(), None);
        for machine in machines(db, name, now)? {
            let reporter = machine.reporter.unwrap_or_default();
            // A clock that was far ahead must not make the hub wait for longer.
            let is_new = reporter.seen_ms.abs_diff(now) < PATIENCE_MS;
            let is_awaited = machine.is_paired && reporter.is_on && is_new;
            let heard = if reporter.seen_ms <= now {
                Some(date_at(db, reporter.seen_ms)?)
            } else {
                None
            };
            last_heard = last_heard.max(heard);
            // None for Codex.
            let days = counted(db, name, machine.node, today)?;
            if !is_awaited && days.is_empty() {
                continue;
            }
            let problem = reporter.problem.filter(|_| is_awaited);
            shown.push(UsageMachine {
                device: machine.device,
                name: machine.name,
                since: days.keys().next().copied(),
                read_ms: reporter.read_ms,
                problem: problem.map(|problem| problem.to_string().into()),
            });
            counters.push(Counter {
                days,
                is_awaited,
                heard,
            });
        }
        if name == Name::Codex {
            counters = vec![Counter {
                days: counted(db, name, ACCOUNT, today)?,
                is_awaited: !shown.is_empty(),
                heard: last_heard,
            }];
        }
        let days = || counters.iter().flat_map(|one| one.days.keys()).copied();
        let state = if name == Name::Codex && account(db)?.is_other {
            "other_account"
        } else if shown.is_empty() && days().next().is_none() {
            "none"
        } else {
            "counts"
        };
        Ok(Self {
            about: UsageSource {
                source: name.to_string().into(),
                state: state.into(),
                since: days().min(),
                newest: days().max(),
                tokens: None,
                is_exact: true,
                machines: shown,
            },
            counters,
        })
    }

    /// Gives the number of this day and adds it to the sum. Who has none goes into `missing`.
    fn take(&mut self, day: Date, missing: &mut Vec<Word>) -> Option<UsageTokens> {
        let about = &mut self.about;
        let counted = self.counters.iter().filter_map(|one| one.days.get(&day));
        let mut counted = counted.copied().reduce(plus);
        let places = (0..self.counters.len()).filter(|place| self.counters[*place].is_missing(day));
        let name = &about.source;
        let absent: Vec<Word> = if counted.is_some() {
            places
                .map(|place| format!("{name}:{place}").into())
                .collect()
        } else {
            places.take(1).map(|_| name.clone()).collect()
        };
        if let Some(one) = &mut counted {
            one.level = step_of_0(one.tokens, &absent);
            about.tokens = Some(sum(about.tokens.unwrap_or(0), one.tokens));
        }
        about.is_exact &= counted.is_some() && absent.is_empty();
        missing.extend(absent);
        counted
    }
}

/// The days of a machine or an account until yesterday, each with the sum of its models.
fn counted(
    db: &Connection,
    source: Name,
    node: i64,
    today: Date,
) -> rusqlite::Result<BTreeMap<Date, UsageTokens>> {
    let mut query = db.prepare(
        "SELECT unixepoch(day) / 86400, tokens, tokens_in, tokens_cached, tokens_cache_new, tokens_out
         FROM token_days WHERE source = ?1 AND node = ?2 AND day < ?3",
    )?;
    let mut rows = query.query(params![source.to_string(), node, today.to_string()])?;
    let mut days = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let number = |column| {
            Ok::<_, rusqlite::Error>(row.get::<_, Option<i64>>(column)?.map(|one| one as u64))
        };
        let one = UsageTokens {
            tokens: row.get::<_, i64>(1)? as u64,
            level: None,
            tokens_in: number(2)?,
            cached: number(3)?,
            cache_new: number(4)?,
            tokens_out: number(5)?,
        };
        let day = days.entry(Date(row.get(0)?));
        day.and_modify(|sum| *sum = plus(*sum, one)).or_insert(one);
    }
    Ok(days)
}

/// A day without tokens has a step only if nobody is missing. The other days get theirs from `choose_steps`.
fn step_of_0(tokens: u64, missing: &[Word]) -> Option<u8> {
    (tokens == 0 && missing.is_empty()).then_some(0)
}

/// Gives each day with tokens its quarter: how many of these days have at most as many as it.
fn choose_steps<'a>(days: impl Iterator<Item = (u64, &'a mut Option<u8>)>) {
    let days: Vec<_> = days.filter(|(tokens, _)| *tokens > 0).collect();
    let mut sorted: Vec<u64> = days.iter().map(|(tokens, _)| *tokens).collect();
    sorted.sort_unstable();
    for (tokens, level) in days {
        let at_most = sorted.partition_point(|other| *other <= tokens);
        *level = Some((4 * at_most).div_ceil(sorted.len()) as u8);
    }
}

/// A part that one of the two does not say is not known for both.
fn plus(one: UsageTokens, other: UsageTokens) -> UsageTokens {
    let part = |one: Option<u64>, other: Option<u64>| Some(sum(one?, other?));
    UsageTokens {
        tokens: sum(one.tokens, other.tokens),
        level: None,
        tokens_in: part(one.tokens_in, other.tokens_in),
        cached: part(one.cached, other.cached),
        cache_new: part(one.cache_new, other.cache_new),
        tokens_out: part(one.tokens_out, other.tokens_out),
    }
}

/// No browser can hold more. Only stolen tokens can send so many.
fn sum(one: u64, other: u64) -> u64 {
    (one + other).min(MAX_WHOLE)
}
