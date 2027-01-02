//! The file with the history of all machines. The functions block, and none of them reads a clock.

use crate::history::energy::date_at;
use crate::usage::{MAX_AGE, remember};
pub use rusqlite::Connection;
use rusqlite::{OpenFlags, OptionalExtension, TransactionBehavior};
use std::fs;
use std::path::Path;
use std::time::Duration;
use t3th3r_proto::date::Date;

/// Step 1 makes version 1 out of an empty file, step 2 makes version 2, and so on. Never change a
/// step that was in use.
const STEPS: [&str; 3] = [
    include_str!("schema-1.sql"),
    include_str!("schema-2.sql"),
    include_str!("schema-3.sql"),
];

/// So long the hub waits for a command. Its agents wait too.
const PATIENCE: Duration = Duration::from_secs(5);
/// So long a command waits for the hub. SQLite has no queue: a command that waits looks again every 100 ms,
/// and a hub that stores on a slow disk without a break can be first many times.
const PATIENCE_OF_A_COMMAND: Duration = Duration::from_secs(30);
/// Twice the size that the log of SQLite has while nobody reads the history.
const MAX_LOG: u64 = 8 * 1024 * 1024;

#[derive(Debug)]
pub enum OpenError {
    /// The hub has not run yet. The file is missing or still empty.
    NotYet,
    /// The file belongs to another version of the hub.
    OtherVersion,
    /// The place of the file does not allow the log that lets others read while the hub writes.
    NoWal,
    Sqlite(rusqlite::Error),
}

impl From<rusqlite::Error> for OpenError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

/// Opens the database for the hub itself, and brings it to the current version. The caller holds
/// the lock of the hub. The caller also creates the empty file, with the rights that it wants.
/// SQLite gives its extra files the same rights.
pub fn open_and_migrate(file: &Path) -> Result<Connection, OpenError> {
    let mut db = connect(file)?;
    let text = |row: &rusqlite::Row| row.get(0);
    let mode: String = db.pragma_update_and_check(None, "journal_mode", "WAL", text)?;
    if mode != "wal" {
        return Err(OpenError::NoWal);
    }
    migrate(&mut db, &STEPS)?;
    Ok(db)
}

/// Opens the database for a command beside the hub. The hub can run at the same time.
pub fn open(file: &Path) -> Result<Connection, OpenError> {
    if !file.exists() {
        return Err(OpenError::NotYet);
    }
    let db = connect(file)?;
    db.busy_timeout(PATIENCE_OF_A_COMMAND)?;
    match version(&db)? as usize {
        // The first start of the hub ended between the new file and its tables.
        0 => Err(OpenError::NotYet),
        version if version == STEPS.len() => Ok(db),
        _ => Err(OpenError::OtherVersion),
    }
}

/// A second connection to the database of the hub, for the history. It can only read. The log of SQLite
/// lets it read while the first one writes, and neither waits for the other.
pub(crate) fn reader(db: &Connection) -> rusqlite::Result<Connection> {
    let file = Path::new(db.path().unwrap_or_default());
    if file.as_os_str().is_empty() {
        return Err(rusqlite::Error::InvalidPath(file.into()));
    }
    let reader = connect(file)?;
    reader.pragma_update(None, "query_only", true)?;
    Ok(reader)
}

/// Empties the log of SQLite if it is too large. SQLite writes it from its beginning again only if nobody
/// reads at that moment, and long answers one after the other leave no such moment. So the caller makes
/// sure that nobody reads the history now.
pub(crate) fn shorten_log(db: &Connection) -> rusqlite::Result<()> {
    let log = format!("{}-wal", db.path().unwrap_or_default());
    if fs::metadata(log).map_or(0, |log| log.len()) <= MAX_LOG {
        return Ok(());
    }
    // Another program can read too, for example to make a copy. The agents must not wait for it.
    db.busy_timeout(Duration::ZERO)?;
    let done = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    db.busy_timeout(PATIENCE)?;
    done
}

fn connect(file: &Path) -> rusqlite::Result<Connection> {
    // Without the flag that creates a file, no command can leave an empty database behind.
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let db = Connection::open_with_flags(file, flags)?;
    db.busy_timeout(PATIENCE)?;
    // An agent forgets a bucket after the answer of the hub, so it must be on the disk by then.
    db.pragma_update(None, "synchronous", "FULL")?;
    // On a Mac only this reaches the disk itself. The other systems ignore it.
    db.pragma_update(None, "fullfsync", true)?;
    // Otherwise the free part of a page can keep old rows, also those that somebody forgets. It costs no more writing.
    db.pragma_update(None, "secure_delete", "FAST")?;
    Ok(db)
}

fn version(db: &Connection) -> rusqlite::Result<u32> {
    db.pragma_query_value(None, "user_version", |row| row.get(0))
}

/// Runs the missing steps, all or none.
fn migrate(db: &mut Connection, steps: &[&str]) -> Result<(), OpenError> {
    let change = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let missing = steps.get(version(&change)? as usize..);
    for step in missing.ok_or(OpenError::OtherVersion)? {
        change.execute_batch(step)?;
    }
    change.pragma_update(None, "user_version", steps.len() as u32)?;
    Ok(change.commit()?)
}

/// The port on which the hub listened last. None if it never did.
pub fn port(db: &Connection) -> rusqlite::Result<Option<u16>> {
    let query = "SELECT CAST(value AS INTEGER) FROM settings WHERE name = 'port'";
    db.query_row(query, [], |row| row.get(0)).optional()
}

pub(crate) fn set_port(db: &Connection, port: u16) -> rusqlite::Result<()> {
    let insert = "INSERT OR REPLACE INTO settings(name, value) VALUES ('port', ?1)";
    db.execute(insert, [port]).map(|_| ())
}

/// Deletes what is too old. The hub does this at its start and every hour. One pass takes at most
/// the two oldest hours of each table, and the two oldest days of the tokens. That is enough to catch
/// up after a break, and a wrong clock cannot delete the whole history at once.
pub fn delete_old(db: &Connection, now_unix_ms: u64) -> rusqlite::Result<()> {
    remember(db, now_unix_ms)?;
    let now = (now_unix_ms / 1_000) as i64;
    // A bucket can arrive when it is 7 days old. Its key stays longer, so that a repeat of it is
    // still known and does not count twice.
    for (table, days) in [("p10", 7), ("p300", 400), ("buckets", 8)] {
        let delete =
            format!("DELETE FROM {table} WHERE t < ?1 AND t < (SELECT min(t) FROM {table}) + 7200");
        db.execute(&delete, [now - days * 86_400])?;
    }
    let delete = "DELETE FROM token_days WHERE day < ?1
                  AND day < (SELECT date(min(day), '+2 days') FROM token_days)";
    let Date(today) = date_at(db, now_unix_ms)?;
    db.execute(delete, [Date(today - MAX_AGE).to_string()])?;
    Ok(())
}

/// A database for a test that needs no file.
#[cfg(test)]
pub(crate) fn in_memory() -> Connection {
    let mut db = Connection::open_in_memory().unwrap();
    migrate(&mut db, &STEPS).unwrap();
    db
}

/// A database in a file, with the two connections of the hub. The last part deletes the file, so it must
/// live longer than the others.
#[cfg(test)]
pub(crate) fn in_file() -> (Connection, Connection, TestFile) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    // A name that is hard to quote.
    let name = format!("t3th3r & 'hub' {} {number}.db", std::process::id());
    let file = TestFile(std::env::temp_dir().join(name));
    fs::File::create(&file.0).unwrap();
    let db = open_and_migrate(&file.0).unwrap();
    // Only for the speed of the tests.
    db.pragma_update(None, "synchronous", "OFF").unwrap();
    let reader = reader(&db).unwrap();
    (db, reader, file)
}

#[cfg(test)]
pub(crate) struct TestFile(pub(crate) std::path::PathBuf);

#[cfg(test)]
impl TestFile {
    pub(crate) fn log_size(&self) -> u64 {
        let log = format!("{}-wal", self.0.display());
        fs::metadata(log).unwrap().len()
    }
}

#[cfg(test)]
impl Drop for TestFile {
    fn drop(&mut self) {
        for end in ["", "-wal", "-shm"] {
            let _ = fs::remove_file(format!("{}{end}", self.0.display()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tables(db: &Connection) -> i64 {
        let query = "SELECT count(*) FROM sqlite_schema WHERE type = 'table'";
        db.query_row(query, [], |row| row.get(0)).unwrap()
    }

    #[test]
    fn the_connection_for_the_history_only_reads() {
        let (db, reader, _file) = in_file();
        // It reads what the other one has just stored, also while that one stores more.
        set_port(&db, 7).unwrap();
        db.execute_batch("BEGIN IMMEDIATE; DELETE FROM settings;")
            .unwrap();
        assert_eq!(port(&reader).unwrap(), Some(7));
        db.execute_batch("COMMIT").unwrap();
        assert_eq!(port(&reader).unwrap(), None);
        assert!(set_port(&reader, 8).is_err());
        assert_eq!(port(&db).unwrap(), None);
        // A database without a file has no second connection.
        assert!(super::reader(&in_memory()).is_err());
    }

    #[test]
    fn a_failed_step_leaves_nothing_behind() {
        let mut db = Connection::open_in_memory().unwrap();
        let first = "CREATE TABLE one(n INTEGER) STRICT;";
        migrate(&mut db, &[first]).unwrap();
        let second = "CREATE TABLE two(n INTEGER) STRICT; INSERT INTO one VALUES (1);";
        // The third step works at first and then fails.
        let third = "CREATE TABLE three(n INTEGER) STRICT; INSERT INTO one VALUES ('text');";
        let failed = migrate(&mut db, &[first, second, third]);
        assert!(matches!(failed, Err(OpenError::Sqlite(_))));
        assert_eq!((version(&db).unwrap(), tables(&db)), (1, 1));

        // Later the first step does not run again.
        migrate(&mut db, &[first, second]).unwrap();
        assert_eq!((version(&db).unwrap(), tables(&db)), (2, 2));
        let older = migrate(&mut db, &[first]);
        assert!(matches!(older, Err(OpenError::OtherVersion)));
        assert_eq!((version(&db).unwrap(), tables(&db)), (2, 2));
    }
}
