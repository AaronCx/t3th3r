//! Codes, tokens and names. A new machine shows a code once and gets a token for it. The database
//! holds only the SHA-256 of both.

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

/// Makes a code for one machine, valid for 10 minutes. It looks like `WDJB-MJHT`.
pub fn new_code(db: &mut Connection, now_unix_ms: u64) -> rusqlite::Result<String> {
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
        "INSERT INTO pair_codes(hash, role, expires) VALUES (?1, 'machine', ?2)",
        params![code_hash(&code), (now + VALID_S) as i64],
    )?;
    change.commit()?;
    code.insert(4, '-');
    Ok(code)
}

/// Takes the token of a machine away. Its history stays. False if no machine has this name.
pub fn revoke(db: &Connection, name: &str) -> rusqlite::Result<bool> {
    let query = "SELECT id FROM nodes WHERE name = ?1";
    let id: Option<i64> = db.query_row(query, [name], |row| row.get(0)).optional()?;
    if id.is_some() {
        db.execute("DELETE FROM credentials WHERE node = ?1", [id])?;
    }
    Ok(id.is_some())
}

/// The names of all machines, also of those without a token.
pub fn names(db: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut query = db.prepare("SELECT name FROM nodes ORDER BY name")?;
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
    let (id, name) = (&request.node_id, &request.name);
    id.len() == 32
        && id
            .bytes()
            .all(|digit| matches!(digit, b'0'..=b'9' | b'a'..=b'f'))
        && (1..=MAX_NAME).contains(&name.chars().count())
        && !name.chars().any(char::is_control)
}

/// Uses up the code. The token of the machine works only from `address`, and its older one stops.
pub(crate) fn pair(
    db: &mut Connection,
    request: &PairRequest,
    address: IpAddr,
    now_unix_ms: u64,
) -> rusqlite::Result<Pairing> {
    let change = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    delete_expired(&change, now_unix_ms / 1_000)?;
    let used = change.execute(
        "DELETE FROM pair_codes WHERE hash = ?1 AND role = 'machine'",
        [code_hash(&request.code)],
    )?;
    let result = if used == 0 {
        change.execute("UPDATE pair_codes SET wrong = wrong + 1", [])?;
        let delete = "DELETE FROM pair_codes WHERE wrong >= ?1";
        let cancelled = change.execute(delete, [MAX_WRONG])?;
        Pairing::WrongCode { cancelled }
    } else {
        let name = free_name(&change, request)?;
        let node: i64 = change.query_row(
            "INSERT INTO nodes(node_id, name) VALUES (?1, ?2)
             ON CONFLICT(node_id) DO UPDATE SET name = excluded.name RETURNING id",
            [&request.node_id, &name],
            |row| row.get(0),
        )?;
        let token = random::<32>().map(|byte| format!("{byte:02x}")).concat();
        change.execute("DELETE FROM credentials WHERE node = ?1", [node])?;
        change.execute(
            "INSERT INTO credentials(hash, role, node, address) VALUES (?1, 'machine', ?2, ?3)",
            params![hash(&token), node, address.to_string()],
        )?;
        Pairing::Done(Paired { token, name })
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

fn delete_expired(db: &Connection, now: u64) -> rusqlite::Result<usize> {
    db.execute("DELETE FROM pair_codes WHERE expires <= ?1", [now as i64])
}

/// The name of the machine, or the first free one of `NAME (2)`, `NAME (3)` and so on.
fn free_name(db: &Connection, request: &PairRequest) -> rusqlite::Result<String> {
    let mut taken = db.prepare("SELECT 1 FROM nodes WHERE name = ?1 AND node_id <> ?2")?;
    let mut name = request.name.clone();
    let mut number = 1;
    while taken.exists([&name, &request.node_id])? {
        number += 1;
        let end = format!(" ({number})");
        name = request.name.chars().take(MAX_NAME - end.len()).collect();
        name += &end;
    }
    Ok(name)
}

/// People may write a code in small letters, with other signs or without the one in the middle.
fn code_hash(code: &str) -> [u8; 32] {
    let letters = code.chars().map(|letter| letter.to_ascii_uppercase());
    let is_letter = |letter: &char| LETTERS.iter().any(|known| char::from(*known) == *letter);
    hash(&letters.filter(is_letter).collect::<String>())
}

fn hash(secret: &str) -> [u8; 32] {
    Sha256::digest(secret).into()
}

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the system has random numbers");
    bytes
}
