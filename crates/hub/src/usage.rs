//! The tokens of whole days, as Claude Code and OpenAI count them. Who reports them is in `settings`, in rows such
//! as `usage claude_code 3` with the number of the machine, and for the account of Codex in `usage codex 0`.

mod year;

use crate::history::energy::date_at;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;
use t3th3r_proto::date::Date;
use t3th3r_proto::v2::{
    MAX_WHOLE, UsageDay, UsageProblem, UsageReport, UsageSource, UsageStored, clean_model,
};
pub use year::year;

/// The number of days for which the hub keeps a day.
pub const MAX_AGE: i64 = 400;
/// So many models of one machine can have tokens on one day.
const MAX_MODELS: usize = 40;
/// So long a machine that has asked Codex keeps the others out.
const TURN_MS: u64 = 7 * 86_400_000;
/// Stands for the machine where the days belong to a whole account.
const ACCOUNT: i64 = 0;

/// What the hub knows about a machine and one source.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Reporter {
    pub is_on: bool,
    /// Until when it was there with this source switched on, by the clock of the hub.
    pub seen_ms: u64,
    /// When its last good reading came.
    pub read_ms: Option<u64>,
    /// Why the newest reading does not count.
    pub problem: Option<UsageProblem>,
}

pub struct Machine {
    pub node: i64,
    /// Its `id` in the answers of the hub.
    pub device: String,
    pub name: String,
    pub is_paired: bool,
    /// None if it has never said anything about this source.
    pub reporter: Option<Reporter>,
}

/// The one account of Codex.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Account {
    /// The sum of all its days in the last good answer.
    pub total: Option<u64>,
    /// Somebody else seems to answer now. So the hub takes nothing more until somebody forgets the days.
    pub is_other: bool,
}

/// Why the hub takes nothing of a report.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Refused {
    /// Another machine asks Codex already.
    OtherMachine,
    OtherAccount,
}

/// Stores the days of one report. `node` is the row of the machine, and the time is the clock of the hub. After an
/// error nothing is stored.
pub fn store(
    db: &mut Connection,
    node: i64,
    now_unix_ms: u64,
    report: &UsageReport,
) -> rusqlite::Result<Result<UsageStored, Refused>> {
    let change = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let source = report.source;
    let is_codex = source == UsageSource::Codex;
    let counts = report.is_on && report.problem.is_none();
    let has_answer = counts && (!is_codex || report.total.is_some() || !report.days.is_empty());
    let mut answer = Ok(UsageStored::default());
    if is_codex && counts {
        if another_has_the_turn(&change, node, now_unix_ms)? {
            return Ok(Err(Refused::OtherMachine));
        }
        let mut account = account(&change)?;
        if let (Some(new), Some(old)) = (report.total, account.total)
            && new < old.div_ceil(2)
        {
            account.is_other = true;
        }
        if account.is_other {
            answer = Err(Refused::OtherAccount);
        } else {
            account.total = report.total.or(account.total);
        }
        write(&change, source, ACCOUNT, &account)?;
    }
    if counts && answer.is_ok() {
        answer = Ok(add(&change, node, now_unix_ms, report)?);
    }
    let before: Option<Reporter> = read(&change, source, node)?;
    if !report.is_on && before.as_ref().is_none_or(|before| !before.is_on) {
        // It was off already, so this is no new day on which it was on.
        return Ok(answer);
    }
    let reporter = Reporter {
        is_on: report.is_on,
        seen_ms: now_unix_ms,
        read_ms: if has_answer && answer.is_ok() {
            Some(now_unix_ms)
        } else {
            before.and_then(|before| before.read_ms)
        },
        problem: report.problem,
    };
    write(&change, source, node, &reporter)?;
    change.commit()?;
    Ok(answer)
}

/// Whether another machine has asked Codex in the last days. One without a token does not count.
fn another_has_the_turn(db: &Connection, node: i64, now: u64) -> rusqlite::Result<bool> {
    // A clock that was far ahead must not keep the others out for longer.
    let is_new = |read_ms: u64| read_ms.abs_diff(now) < TURN_MS;
    let has_it = |reporter: &Reporter| reporter.is_on && reporter.read_ms.is_some_and(is_new);
    let machines = machines(db, UsageSource::Codex, now)?;
    Ok(machines
        .iter()
        .any(|one| one.node != node && one.is_paired && one.reporter.as_ref().is_some_and(has_it)))
}

fn add(
    db: &Connection,
    node: i64,
    now_unix_ms: u64,
    report: &UsageReport,
) -> rusqlite::Result<UsageStored> {
    let today = date_at(db, now_unix_ms)?;
    // The days of OpenAI probably end at midnight in UTC, and that can be later than here.
    let today_of_codex = today.min(Date((now_unix_ms / 86_400_000) as i64));
    let is_codex = report.source == UsageSource::Codex;
    let (source, node) = (
        report.source.to_string(),
        if is_codex { ACCOUNT } else { node },
    );
    let mut days: BTreeMap<Date, Vec<&UsageDay>> = BTreeMap::new();
    for row in &report.days {
        days.entry(row.day).or_default().push(row);
    }
    // Before the first day with tokens nobody knows whether Claude Code was in use.
    let query = "SELECT min(day) FROM token_days WHERE source = ?1 AND node = ?2 AND tokens > 0";
    let stored: Option<String> = db.query_row(query, params![source, node], |row| row.get(0))?;
    let stored = stored.and_then(|day| day.parse().ok());
    let first: Option<Date> = report.first.into_iter().chain(stored).min();

    let mut known =
        db.prepare("SELECT 1 FROM token_days WHERE source = ?1 AND node = ?2 AND day = ?3")?;
    let mut delete =
        db.prepare("DELETE FROM token_days WHERE source = ?1 AND node = ?2 AND day = ?3")?;
    let mut insert =
        db.prepare("INSERT INTO token_days VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)")?;
    let mut answer = UsageStored::default();
    for (day, rows) in days {
        let key = params![source, node, day.to_string()];
        if !(today.0 - MAX_AGE..=today.0 + 1).contains(&day.0) || !is_good(&rows) {
            answer.rejected += 1;
            continue;
        }
        if is_codex {
            // It is not over, and the next answers have it again.
            if day >= today_of_codex {
                continue;
            }
            delete.execute(key)?;
        } else if known.exists(key)? {
            // Sessions get deleted, so a later reading can only be too low.
            answer.known += 1;
            continue;
        } else if rows.iter().all(|row| row.tokens == 0) && first.is_none_or(|first| day < first) {
            answer.before_first += 1;
            continue;
        }
        for row in rows {
            let parts = [
                Some(row.tokens),
                row.tokens_in,
                row.cached,
                row.cache_new,
                row.tokens_out,
            ];
            let [tokens, new, cached, cache_new, out] =
                parts.map(|part| part.map(|part| part as i64));
            let (day, read_ms) = (day.to_string(), now_unix_ms as i64);
            insert.execute(params![
                source, node, day, row.model, tokens, new, cached, cache_new, out, read_ms
            ])?;
        }
        answer.stored += 1;
    }
    Ok(answer)
}

/// Whether all rows of a day keep the rules. Without one of them the day would be too low, and nobody would see it.
fn is_good(rows: &[&UsageDay]) -> bool {
    let models: BTreeSet<_> = rows.iter().map(|row| &row.model).collect();
    let is_good = |row: &&UsageDay| {
        let parts = [row.tokens_in, row.cached, row.cache_new, row.tokens_out];
        let mut numbers = parts.into_iter().flatten().chain([row.tokens]);
        numbers.all(|number| number <= MAX_WHOLE)
            // With all four parts nothing is missing.
            && parts.into_iter().sum::<Option<u64>>().is_none_or(|sum| sum == row.tokens)
            && (row.model.is_empty() || clean_model(&row.model).as_ref() == Some(&row.model))
    };
    models.len() == rows.len()
        && rows.len() <= MAX_MODELS
        && rows.iter().all(is_good)
        && rows.iter().map(|row| row.tokens).sum::<u64>() <= MAX_WHOLE
}

/// All machines, also those that are no longer paired.
pub fn machines(
    db: &Connection,
    source: UsageSource,
    now_unix_ms: u64,
) -> rusqlite::Result<Vec<Machine>> {
    let mut query = db.prepare(
        "SELECT id, node_id, name, EXISTS (SELECT 1 FROM credentials WHERE node = id),
           (SELECT max(first_ms) FROM buckets WHERE node = id AND first_ms <= ?1)
         FROM nodes ORDER BY id",
    )?;
    let machines = query.query_map([now_unix_ms as i64], |row| {
        let (node, last): (_, Option<i64>) = (row.get(0)?, row.get(4)?);
        let mut reporter: Option<Reporter> = read(db, source, node)?;
        // It can send its normal readings and say nothing about its tokens. Then it is still there.
        if let (Some(reporter), Some(last)) = (&mut reporter, last)
            && reporter.is_on
            && !(last as u64..=now_unix_ms).contains(&reporter.seen_ms)
        {
            reporter.seen_ms = last as u64;
        }
        Ok(Machine {
            node,
            device: row.get(1)?,
            name: row.get(2)?,
            is_paired: row.get(3)?,
            reporter,
        })
    })?;
    machines.collect()
}

/// Writes down until when each machine was there. The normal readings say it too, but only for 8 days.
pub(crate) fn remember(db: &Connection, now_unix_ms: u64) -> rusqlite::Result<()> {
    let change = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    for source in [UsageSource::ClaudeCode, UsageSource::Codex] {
        for machine in machines(&change, source, now_unix_ms)? {
            if let Some(reporter) = machine.reporter {
                write(&change, source, machine.node, &reporter)?;
            }
        }
    }
    change.commit()
}

pub fn account(db: &Connection) -> rusqlite::Result<Account> {
    Ok(read(db, UsageSource::Codex, ACCOUNT)?.unwrap_or_default())
}

/// Deletes the days of a source, or only those of the machine with this name. Gives the number of days, or None if no
/// machine has this name.
pub fn forget(
    db: &mut Connection,
    source: UsageSource,
    name: Option<&str>,
    now_unix_ms: u64,
) -> rusqlite::Result<Option<u64>> {
    // Without this SQLite leaves the old content in the file.
    db.pragma_update(None, "secure_delete", true)?;
    let change = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut machines = machines(&change, source, now_unix_ms)?;
    let mut node = None;
    if let Some(name) = name {
        machines.retain(|machine| machine.name == name);
        let [machine] = &machines[..] else {
            return Ok(None);
        };
        node = Some(machine.node);
    }
    let rows = "FROM token_days WHERE source = ?1 AND node = ifnull(?2, node)";
    let of_node = params![source.to_string(), node];
    let count = format!("SELECT count(DISTINCT day) {rows}");
    let days: i64 = change.query_row(&count, of_node, |row| row.get(0))?;
    change.execute(&format!("DELETE {rows}"), of_node)?;
    let node = node.map_or("*".into(), |node| node.to_string());
    let delete = "DELETE FROM settings WHERE name GLOB ?1";
    change.execute(delete, [format!("usage {source} {node}")])?;
    for machine in machines.into_iter().filter(|machine| machine.is_paired) {
        // It is still on, so the hub waits for its next report. Until then the days of the others are not all.
        if let Some(reporter) = machine.reporter.filter(|reporter| reporter.is_on) {
            let reporter = Reporter {
                read_ms: None,
                ..reporter
            };
            write(&change, source, machine.node, &reporter)?;
        }
    }
    change.commit()?;
    // The log of SQLite has the old content too. The hub cannot store while this waits for a reader, and it has more
    // patience than that.
    db.busy_timeout(Duration::from_secs(1))?;
    db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    Ok(Some(days as u64))
}

/// None also if somebody has broken the row by hand.
fn read<T: DeserializeOwned>(
    db: &Connection,
    source: UsageSource,
    node: i64,
) -> rusqlite::Result<Option<T>> {
    let query = "SELECT value FROM settings WHERE name = ?1";
    let name = format!("usage {source} {node}");
    let json: Option<String> = db.query_row(query, [name], |row| row.get(0)).optional()?;
    Ok(json.and_then(|json| serde_json::from_str(&json).ok()))
}

fn write(
    db: &Connection,
    source: UsageSource,
    node: i64,
    value: &impl Serialize,
) -> rusqlite::Result<()> {
    let insert = "INSERT OR REPLACE INTO settings(name, value) VALUES (?1, ?2)";
    let json = serde_json::to_string(value).expect("numbers and words are plain JSON");
    let name = format!("usage {source} {node}");
    db.execute(insert, params![name, json]).map(|_| ())
}
