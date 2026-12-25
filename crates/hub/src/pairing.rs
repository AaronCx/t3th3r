//! Codes, tokens and names. A new machine or a browser shows a code once and gets a token for it. The
//! database holds only the SHA-256 of both.

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::net::IpAddr;
use t3th3r_proto::v2::{PairRequest, Paired};

/// The letters of a code. Without vowels it cannot be a word, and no letter looks like a digit.
const LETTERS: &[u8; 20] = b"BCDFGHJKLMNPQRSTVWXZ";
/// How long a code is valid.
const VALID_S: u64 = 10 * 60;
/// So many wrong codes cancel a code that is still valid.
const MAX_WRONG: u32 = 5;
const MAX_NAME: usize = 64;

pub(crate) type Hash = [u8; 32];

/// What a token is good for. A code or a token never counts for the other role.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Role {
    /// Sends its readings.
    Machine,
    /// Reads what the hub knows. This is a browser.
    Viewer,
}

impl Role {
    fn name(self) -> &'static str {
        match self {
            Self::Machine => "machine",
            Self::Viewer => "viewer",
        }
    }
}

/// Makes a code for one machine, valid for 10 minutes. It looks like `WDJB-MJHT`. A machine that may sleep
/// makes no alert when it is silent.
pub fn new_code(
    db: &mut Connection,
    may_sleep: bool,
    now_unix_ms: u64,
) -> rusqlite::Result<String> {
    add_code(db, Role::Machine, None, may_sleep, now_unix_ms)
}

/// Makes a code for one browser. It gets this name, or a similar one that is free.
pub fn new_viewer_code(
    db: &mut Connection,
    name: &str,
    now_unix_ms: u64,
) -> rusqlite::Result<String> {
    add_code(db, Role::Viewer, Some(name), false, now_unix_ms)
}

fn add_code(
    db: &mut Connection,
    role: Role,
    name: Option<&str>,
    may_sleep: bool,
    now_unix_ms: u64,
) -> rusqlite::Result<String> {
    let mut code = String::new();
    while code.len() < 8 {
        let [byte] = random();
        // 240 is a multiple of 20, so every letter has the same chance.
        if byte < 240 {
            code.push(LETTERS[usize::from(byte) % 20].into());
        }
    }
    let now = now_unix_ms / 1_000;
    let change = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    delete_expired(&change, now)?;
    change.execute(
        "INSERT INTO pair_codes(hash, role, name, may_sleep, expires) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            code_hash(&code),
            role.name(),
            name,
            may_sleep,
            (now + VALID_S) as i64
        ],
    )?;
    change.commit()?;
    code.insert(4, '-');
    Ok(code)
}

/// Takes the token of a machine or a browser away. The history of a machine stays. None if nobody has
/// this name.
pub fn revoke(db: &Connection, name: &str) -> rusqlite::Result<Option<Role>> {
    let delete = "DELETE FROM credentials WHERE role = 'viewer' AND name = ?1";
    if db.execute(delete, [name])? > 0 {
        return Ok(Some(Role::Viewer));
    }
    let query = "SELECT id FROM nodes WHERE name = ?1";
    let id: Option<i64> = db.query_row(query, [name], |row| row.get(0)).optional()?;
    if id.is_some() {
        db.execute("DELETE FROM credentials WHERE node = ?1", [id])?;
    }
    Ok(id.map(|_| Role::Machine))
}

/// The names of all machines, also of those without a token, or of all browsers.
pub fn names(db: &Connection, role: Role) -> rusqlite::Result<Vec<String>> {
    let mut query = db.prepare(match role {
        Role::Machine => "SELECT name FROM nodes ORDER BY name",
        Role::Viewer => "SELECT name FROM credentials WHERE role = 'viewer' ORDER BY name",
    })?;
    query.query_map([], |row| row.get(0))?.collect()
}

pub(crate) enum Pairing {
    Done(Paired),
    /// Wrong, used, expired and cancelled codes are all the same.
    WrongCode {
        /// The number of codes that this guess cancelled.
        cancelled: usize,
    },
}

/// Whether the hub can use the node ID and the name. A mistake there is not a guess.
pub(crate) fn is_valid(request: &PairRequest) -> bool {
    let id = &request.node_id;
    id.len() == 32
        && id
            .bytes()
            .all(|digit| matches!(digit, b'0'..=b'9' | b'a'..=b'f'))
        && is_name(&request.name)
}

/// Whether a machine or a browser can have this name.
pub fn is_name(name: &str) -> bool {
    (1..=MAX_NAME).contains(&name.chars().count()) && !name.chars().any(char::is_control)
}

/// Uses up the code. The token of the machine works only from `address`, and its older one stops. A machine
/// that the hub knows already keeps its history. Its name and whether it may sleep are new.
pub(crate) fn pair(
    db: &mut Connection,
    request: &PairRequest,
    address: IpAddr,
    now_unix_ms: u64,
) -> rusqlite::Result<Pairing> {
    let code = &request.code;
    use_code(db, Role::Machine, code, now_unix_ms, |db, _, may_sleep| {
        let name = free_name(db, &request.name, &request.node_id)?;
        let node: i64 = db.query_row(
            "INSERT INTO nodes(node_id, name, may_sleep) VALUES (?1, ?2, ?3)
             ON CONFLICT(node_id) DO UPDATE SET name = excluded.name, may_sleep = excluded.may_sleep
             RETURNING id",
            params![&request.node_id, &name, may_sleep],
            |row| row.get(0),
        )?;
        let token = new_token();
        db.execute("DELETE FROM credentials WHERE node = ?1", [node])?;
        db.execute(
            "INSERT INTO credentials(hash, role, node, address) VALUES (?1, 'machine', ?2, ?3)",
            params![hash(&token), node, address.to_string()],
        )?;
        Ok(Paired { token, name })
    })
}

/// The same for a browser. The name comes with its code. `old` are the tokens that it had until now.
/// It forgets them, so they stop too.
pub(crate) fn pair_viewer(
    db: &mut Connection,
    code: &str,
    old: &[String],
    address: IpAddr,
    now_unix_ms: u64,
) -> rusqlite::Result<Pairing> {
    use_code(db, Role::Viewer, code, now_unix_ms, |db, name, _| {
        for token in old {
            let delete = "DELETE FROM credentials WHERE hash = ?1 AND role = 'viewer'";
            db.execute(delete, [hash(token)])?;
        }
        let name = free_name(db, &name.unwrap_or_default(), "")?;
        let token = new_token();
        db.execute(
            "INSERT INTO credentials(hash, role, name, address) VALUES (?1, 'viewer', ?2, ?3)",
            params![hash(&token), name, address.to_string()],
        )?;
        Ok(Paired { token, name })
    })
}

/// `pair` gets the name that belongs to the code, and whether the machine may sleep.
fn use_code(
    db: &mut Connection,
    role: Role,
    code: &str,
    now_unix_ms: u64,
    pair: impl FnOnce(&Connection, Option<String>, bool) -> rusqlite::Result<Paired>,
) -> rusqlite::Result<Pairing> {
    let change = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    delete_expired(&change, now_unix_ms / 1_000)?;
    let delete = "DELETE FROM pair_codes WHERE hash = ?1 AND role = ?2 RETURNING name, may_sleep";
    let known = params![code_hash(code), role.name()];
    let used = change.query_row(delete, known, |row| Ok((row.get(0)?, row.get(1)?)));
    let result = match used.optional()? {
        Some((name, may_sleep)) => Pairing::Done(pair(&change, name, may_sleep)?),
        None => {
            change.execute("UPDATE pair_codes SET wrong = wrong + 1", [])?;
            let delete = "DELETE FROM pair_codes WHERE wrong >= ?1";
            let cancelled = change.execute(delete, [MAX_WRONG])?;
            Pairing::WrongCode { cancelled }
        }
    };
    // Also after a wrong code. Without the commit nobody would count it.
    change.commit()?;
    Ok(result)
}

/// The row of the machine that has this token. None if the token comes from another address.
pub(crate) fn node(db: &Connection, token: &str, address: IpAddr) -> rusqlite::Result<Option<i64>> {
    db.query_row(
        "SELECT node FROM credentials WHERE hash = ?1 AND role = 'machine' AND address = ?2",
        params![hash(token), address.to_string()],
        |row| row.get(0),
    )
    .optional()
}

/// The first of these that is the token of a browser. None if it comes from another address.
pub(crate) fn viewer(
    db: &Connection,
    tokens: Vec<String>,
    address: IpAddr,
) -> rusqlite::Result<Option<String>> {
    let mut query = db.prepare(
        "SELECT 1 FROM credentials WHERE hash = ?1 AND role = 'viewer' AND address = ?2",
    )?;
    for token in tokens {
        if query.exists(params![hash(&token), address.to_string()])? {
            return Ok(Some(token));
        }
    }
    Ok(None)
}

/// The SHA-256 of the tokens of all browsers.
pub(crate) fn viewers(db: &Connection) -> rusqlite::Result<Vec<Hash>> {
    let mut query = db.prepare("SELECT hash FROM credentials WHERE role = 'viewer'")?;
    query.query_map([], |row| row.get(0))?.collect()
}

fn delete_expired(db: &Connection, now: u64) -> rusqlite::Result<usize> {
    db.execute("DELETE FROM pair_codes WHERE expires <= ?1", [now as i64])
}

/// This name, or the first free one of `NAME (2)`, `NAME (3)` and so on. Machines and browsers share
/// one list. `node_id` is the machine that can have the name already.
fn free_name(db: &Connection, wanted: &str, node_id: &str) -> rusqlite::Result<String> {
    let mut taken = db.prepare(
        "SELECT 1 FROM nodes WHERE name = ?1 AND node_id <> ?2
         UNION ALL SELECT 1 FROM credentials WHERE role = 'viewer' AND name = ?1",
    )?;
    let mut name = wanted.to_string();
    let mut number = 1;
    while taken.exists([&name, node_id])? {
        number += 1;
        let end = format!(" ({number})");
        name = wanted.chars().take(MAX_NAME - end.len()).collect();
        name += &end;
    }
    Ok(name)
}

/// People may write a code in small letters, with other signs or without the one in the middle.
fn code_hash(code: &str) -> Hash {
    let letters = code.chars().map(|letter| letter.to_ascii_uppercase());
    let is_letter = |letter: &char| LETTERS.iter().any(|known| char::from(*known) == *letter);
    hash(&letters.filter(is_letter).collect::<String>())
}

pub(crate) fn hash(secret: &str) -> Hash {
    Sha256::digest(secret).into()
}

pub(crate) fn new_token() -> String {
    random::<32>().map(|byte| format!("{byte:02x}")).concat()
}

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the system has random numbers");
    bytes
}
