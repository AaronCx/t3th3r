//! The tokens of whole days: what the hub takes, what it keeps, what it never changes, and what it says about a year.

use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::fs::{self, File};
use std::path::PathBuf;
use t3th3r_hub::database::{delete_old, open, open_and_migrate};
use t3th3r_hub::history::energy::date_at;
use t3th3r_hub::pairing::revoke;
use t3th3r_hub::usage::{Account, Refused, Reporter, account, forget, machines, store, year};
use t3th3r_proto::api::{Usage, UsageDay, UsageSource as Counted};
use t3th3r_proto::date::Date;
use t3th3r_proto::v2::{MAX_WHOLE, UsageProblem, UsageReport, UsageSource, UsageStored};

/// An answer of the hub. The schema check uses it too.
const FROZEN: &str = include_str!("fixtures/usage.json");

const DAY_MS: u64 = 86_400_000;
const DESK: i64 = 1;
const STUDIO: i64 = 2;
const LAPTOP: i64 = 3;

/// The database of one test, with three paired machines. Its folder goes away at the end.
struct Hub {
    folder: PathBuf,
    db: Connection,
    /// 18:00 on 2026-12-31 by the calendar of this computer. Then the day before is over in UTC too, wherever this
    /// computer is.
    now: u64,
}

type Said = Result<UsageStored, Refused>;

const fn said(stored: u64, known: u64, before_first: u64, rejected: u64) -> Said {
    Ok(UsageStored {
        stored,
        known,
        before_first,
        rejected,
    })
}

impl Hub {
    fn new(test: &str) -> Self {
        let name = format!("t3th3r usage & {test} {}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(&folder).unwrap();
        File::create(folder.join("hub.db")).unwrap();
        let db = open_and_migrate(&folder.join("hub.db")).unwrap();
        for (node, name) in [(DESK, "Desk"), (STUDIO, "Studio"), (LAPTOP, "Laptop")] {
            let add = "INSERT INTO nodes(id, node_id, name) VALUES (?1, format('%032x', ?1), ?2)";
            db.execute(add, params![node, name]).unwrap();
            let add = "INSERT INTO credentials(hash, role, node) VALUES (?1, 'machine', ?2)";
            db.execute(add, params![[node as u8], node]).unwrap();
        }
        let mut hub = Self { folder, db, now: 0 };
        hub.now = hub.evening("2026-12-31");
        hub
    }

    fn evening(&self, day: &str) -> u64 {
        let evening = "SELECT unixepoch(?1 || ' 18:00', 'utc')";
        let evening: i64 = self.db.query_row(evening, [day], |row| row.get(0)).unwrap();
        evening as u64 * 1_000
    }

    fn year(&mut self) -> Usage {
        year(&mut self.db, self.now).unwrap()
    }

    fn take(&mut self, node: i64, report: &Value) -> Said {
        let report = UsageReport::read(report.to_string().as_bytes()).unwrap();
        store(&mut self.db, node, self.now, &report).unwrap()
    }

    /// Goes on by so many days of 24 hours. The time of the day changes by an hour at most.
    fn later(&mut self, days: i64) {
        self.now = self.now.wrapping_add_signed(days * DAY_MS as i64);
    }

    /// Each row with its machine, its day, its model and its tokens.
    fn rows(&self, source: &str) -> Vec<String> {
        self.query(&format!(
            "SELECT node || ' ' || day || ' ' || tokens || ' ' || model FROM token_days
             WHERE source = '{source}' ORDER BY node, day, model"
        ))
    }

    fn query(&self, query: &str) -> Vec<String> {
        let mut query = self.db.prepare(query).unwrap();
        let rows = query.query_map([], |row| row.get(0)).unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    }

    fn reporter(&self, source: UsageSource, node: i64) -> Option<Reporter> {
        let all = machines(&self.db, source, self.now).unwrap();
        let mut found = all.into_iter().filter(|one| one.node == node);
        found.next().unwrap().reporter
    }

    fn account(&self) -> Account {
        account(&self.db).unwrap()
    }

    fn forget(&mut self, source: UsageSource, name: Option<&str>) -> Option<u64> {
        forget(&mut self.db, source, name, self.now).unwrap()
    }

    /// The machine sends its normal readings, as it does all the time.
    fn reading(&self, node: i64) {
        let add =
            "INSERT INTO buckets VALUES (?1, 'a', ?2, ?2, 1, ?2 / 1000, ?2, 0, 0, 0, 0, 0, 0, 0)";
        self.db
            .execute(add, params![node, self.now as i64])
            .unwrap();
    }

    /// The next day has come, and the desk counts the one before.
    fn next_day(&mut self) {
        let day = date_at(&self.db, self.now).unwrap().to_string();
        self.later(1);
        self.take(DESK, &claude_code(&day, &[(&day, 1)])).unwrap();
        delete_old(&self.db, self.now).unwrap();
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        // Windows cannot delete a file that is still open.
        self.db = Connection::open_in_memory().unwrap();
        let _ = fs::remove_dir_all(&self.folder);
    }
}

/// A reading of Claude Code in which one model has so many tokens on each day.
fn claude_code(first: &str, days: &[(&str, u64)]) -> Value {
    let day = |(day, tokens): &(&str, u64)| match tokens {
        0 => json!({"day": day, "tokens": 0, "in": 0, "cached": 0, "cache_new": 0, "out": 0}),
        _ => row(day, "example-model-1", *tokens),
    };
    let days: Vec<_> = days.iter().map(day).collect();
    report(first, &days)
}

fn report(first: &str, days: &[Value]) -> Value {
    json!({"version": 1, "source": "claude_code", "is_on": true, "first": first, "days": days})
}

fn row(day: &str, model: &str, tokens: u64) -> Value {
    json!({"day": day, "model": model, "tokens": tokens,
        "in": tokens, "cached": 0, "cache_new": 0, "out": 0})
}

fn codex(total: u64, days: &[(&str, u64)]) -> Value {
    let day = |(day, tokens): &(&str, u64)| json!({"day": day, "tokens": tokens});
    let days: Vec<_> = days.iter().map(day).collect();
    json!({"version": 1, "source": "codex", "is_on": true, "total": total, "days": days})
}

fn off(source: &str) -> Value {
    json!({"version": 1, "source": source, "is_on": false, "days": []})
}

fn problem(source: &str, word: &str) -> Value {
    json!({"version": 1, "source": source, "is_on": true, "problem": word, "days": []})
}

#[test]
fn every_column_of_a_day_is_right() {
    let mut hub = Hub::new("columns");
    let parts = json!({"day": "2026-12-10", "model": "example-model-1", "tokens": 10,
        "in": 1, "cached": 3, "cache_new": 4, "out": 2});
    let other = row("2026-12-10", "example-model-2", 7);
    let zero = claude_code("", &[("2026-12-11", 0)])["days"][0].clone();
    assert_eq!(
        hub.take(DESK, &report("2026-12-10", &[parts, other, zero])),
        said(2, 0, 0, 0)
    );
    assert_eq!(
        hub.take(DESK, &codex(123, &[("2026-12-10", 12)])),
        said(1, 0, 0, 0)
    );
    let now = hub.now;
    assert_eq!(
        hub.query(
            "SELECT concat_ws(' ', source, node, day, quote(model), tokens, quote(tokens_in), quote(tokens_cached),
               quote(tokens_cache_new), quote(tokens_out), read_ms) FROM token_days"
        ),
        [
            format!("claude_code 1 2026-12-10 'example-model-1' 10 1 3 4 2 {now}"),
            format!("claude_code 1 2026-12-10 'example-model-2' 7 7 0 0 0 {now}"),
            format!("claude_code 1 2026-12-11 '' 0 0 0 0 0 {now}"),
            format!("codex 0 2026-12-10 '' 12 NULL NULL NULL NULL {now}"),
        ]
    );
}

/// Sessions get deleted, so a later reading can only be too low.
#[test]
fn a_stored_day_of_claude_code_never_changes() {
    let mut hub = Hub::new("never");
    let first = claude_code(
        "2026-12-10",
        &[("2026-12-10", 50), ("2026-12-11", 0), ("2026-12-13", 70)],
    );
    assert_eq!(hub.take(DESK, &first), said(3, 0, 0, 0));
    let before = hub.rows("claude_code");
    hub.later(1);
    for again in [
        first.clone(),
        claude_code(
            "2026-12-10",
            &[("2026-12-10", 5), ("2026-12-11", 0), ("2026-12-13", 0)],
        ),
        claude_code(
            "2026-12-10",
            &[("2026-12-10", 500), ("2026-12-11", 1), ("2026-12-13", 71)],
        ),
        // Another model on the same day is no new day.
        report(
            "2026-12-10",
            &["10", "11", "13"].map(|day| row(&format!("2026-12-{day}"), "other", 9)),
        ),
    ] {
        assert_eq!(hub.take(DESK, &again), said(0, 3, 0, 0));
        assert_eq!(hub.rows("claude_code"), before);
    }
    // A day that is missing can still come.
    let missing = claude_code(
        "2026-12-10",
        &[("2026-12-12", 60), ("2026-12-13", 1), ("2026-12-14", 0)],
    );
    assert_eq!(hub.take(DESK, &missing), said(2, 1, 0, 0));
    assert_eq!(
        hub.rows("claude_code"),
        [
            "1 2026-12-10 50 example-model-1",
            "1 2026-12-11 0 ",
            "1 2026-12-12 60 example-model-1",
            "1 2026-12-13 70 example-model-1",
            "1 2026-12-14 0 ",
        ]
    );
}

/// Nobody knows whether Claude Code was in use before its first day with tokens.
#[test]
fn a_day_with_0_counts_only_after_the_first_day_with_tokens() {
    let mut hub = Hub::new("first");
    let days = [
        ("2026-12-08", 0),
        ("2026-12-09", 0),
        ("2026-12-10", 5),
        ("2026-12-11", 0),
    ];
    assert_eq!(
        hub.take(DESK, &claude_code("2026-12-10", &days)),
        said(2, 0, 2, 0)
    );
    assert_eq!(
        hub.rows("claude_code"),
        ["1 2026-12-10 5 example-model-1", "1 2026-12-11 0 "]
    );

    // The first day of this reading is too old, so it is not in the list. But it was a day with tokens.
    assert_eq!(
        hub.take(STUDIO, &claude_code("2026-12-08", &days[1..])),
        said(3, 0, 0, 0)
    );
    // Nothing at all in 30 days, and each machine is on its own.
    let mut nothing = claude_code("", &[("2026-12-20", 0), ("2026-12-21", 0)]);
    nothing.as_object_mut().unwrap().remove("first");
    assert_eq!(hub.take(LAPTOP, &nothing), said(0, 0, 2, 0));
    // The hub knows an older day, and the reading does not.
    assert_eq!(hub.take(DESK, &nothing), said(2, 0, 0, 0));
    // A stored 0 is no day with tokens.
    let only_zero = "DELETE FROM token_days WHERE node = 1 AND tokens > 0";
    hub.db.execute_batch(only_zero).unwrap();
    nothing["days"][0]["day"] = json!("2026-12-22");
    assert_eq!(hub.take(DESK, &nothing), said(0, 1, 1, 0));
}

#[test]
fn each_good_answer_of_codex_replaces_its_days() {
    let mut hub = Hub::new("codex");
    let days = [("2026-12-10", 50), ("2026-12-11", 0), ("2026-12-13", 70)];
    // The days add up to the total, and still nobody knows anything about the 12th.
    assert_eq!(hub.take(DESK, &codex(120, &days)), said(3, 0, 0, 0));
    let first = ["0 2026-12-10 50 ", "0 2026-12-11 0 ", "0 2026-12-13 70 "];
    assert_eq!(hub.rows("codex"), first);
    // OpenAI has corrected one day down and one up, and it has one more.
    hub.later(1);
    let days = [
        ("2026-12-10", 40),
        ("2026-12-11", 3),
        ("2026-12-12", 7),
        ("2026-12-13", 70),
    ];
    assert_eq!(hub.take(DESK, &codex(120, &days)), said(4, 0, 0, 0));
    let corrected = [
        "0 2026-12-10 40 ",
        "0 2026-12-11 3 ",
        "0 2026-12-12 7 ",
        "0 2026-12-13 70 ",
    ];
    assert_eq!(hub.rows("codex"), corrected);
    let read_ms = hub.now;
    // An answer without days, a problem, and an answer in which a day is gone.
    hub.later(1);
    let mut nothing = codex(0, &[]);
    nothing.as_object_mut().unwrap().remove("total");
    assert_eq!(hub.take(DESK, &nothing), said(0, 0, 0, 0));
    assert_eq!(
        hub.take(DESK, &problem("codex", "files_unreadable")),
        said(0, 0, 0, 0)
    );
    assert_eq!(
        hub.reporter(UsageSource::Codex, DESK).unwrap().read_ms,
        Some(read_ms)
    );
    assert_eq!(
        hub.take(DESK, &codex(120, &[("2026-12-13", 71)])),
        said(1, 0, 0, 0)
    );
    assert_eq!(
        hub.reporter(UsageSource::Codex, DESK).unwrap().read_ms,
        Some(hub.now)
    );
    assert_eq!(hub.rows("codex")[..3], corrected[..3]);
    assert_eq!(hub.rows("codex")[3], "0 2026-12-13 71 ");
}

/// Its day is not over, and by the calendar of OpenAI it can already be tomorrow.
#[test]
fn a_day_of_codex_counts_only_from_a_later_day_of_the_hub() {
    let mut hub = Hub::new("tomorrow");
    let days = [("2026-12-30", 5), ("2026-12-31", 6), ("2027-01-01", 7)];
    assert_eq!(hub.take(DESK, &codex(100, &days)), said(1, 0, 0, 0));
    assert_eq!(hub.rows("codex"), ["0 2026-12-30 5 "]);
    hub.later(1);
    assert_eq!(hub.take(DESK, &codex(100, &days)), said(2, 0, 0, 0));
    assert_eq!(hub.rows("codex"), ["0 2026-12-30 5 ", "0 2026-12-31 6 "]);
    // A later day than tomorrow is a mistake.
    assert_eq!(
        hub.take(DESK, &codex(100, &[("2027-01-03", 1)])),
        said(0, 0, 0, 1)
    );
}

#[test]
fn codex_with_less_than_half_of_its_total_is_another_account() {
    let mut hub = Hub::new("account");
    let days = [("2026-12-10", 50)];
    assert_eq!(hub.take(DESK, &codex(1_001, &days)), said(1, 0, 0, 0));
    assert_eq!(
        hub.take(DESK, &codex(501, &[("2026-12-10", 51)])),
        said(1, 0, 0, 0)
    );
    let total = |total, is_other| Account {
        total: Some(total),
        is_other,
    };
    assert_eq!(hub.account(), total(501, false));
    let read_ms = hub.now;
    hub.later(1);
    // Half of 501 is 250.5.
    assert_eq!(
        hub.take(DESK, &codex(250, &[("2026-12-10", 1)])),
        Err(Refused::OtherAccount)
    );
    assert_eq!(hub.account(), total(501, true));
    // It stops, also for a good answer, for an answer without a total and for another machine.
    for report in [
        codex(501, &[("2026-12-10", 2)]),
        codex(9_999, &[("2026-12-11", 2)]),
    ] {
        assert_eq!(hub.take(DESK, &report), Err(Refused::OtherAccount));
        hub.later(8);
        assert_eq!(hub.take(STUDIO, &report), Err(Refused::OtherAccount));
    }
    assert_eq!(hub.rows("codex"), ["0 2026-12-10 51 "]);
    assert_eq!(hub.account(), total(501, true));
    // The hub still knows that the machine is there, and from when its days are.
    let desk = hub.reporter(UsageSource::Codex, DESK).unwrap();
    assert_eq!((desk.is_on, desk.read_ms), (true, Some(read_ms)));
    assert!(desk.seen_ms > read_ms);
    // Claude Code has nothing to do with it.
    assert_eq!(
        hub.take(DESK, &claude_code("2026-12-10", &[("2026-12-10", 5)])),
        said(1, 0, 0, 0)
    );
}

/// The days belong to the account and not to a machine.
#[test]
fn only_one_machine_asks_codex() {
    let mut hub = Hub::new("one");
    let days = [("2026-12-10", 50)];
    assert_eq!(hub.take(STUDIO, &codex(100, &days)), said(1, 0, 0, 0));
    let refused = Err(Refused::OtherMachine);
    assert_eq!(hub.take(DESK, &codex(100, &days)), refused);
    assert_eq!(hub.reporter(UsageSource::Codex, DESK), None);
    assert_eq!(hub.rows("codex"), ["0 2026-12-10 50 "]);
    // A machine that has nothing to say can always say that.
    assert_eq!(hub.take(DESK, &off("codex")), said(0, 0, 0, 0));
    hub.later(7);
    hub.now -= 1;
    assert_eq!(hub.take(DESK, &codex(100, &days)), refused);
    hub.now += 1;
    assert_eq!(hub.take(DESK, &codex(100, &days)), said(1, 0, 0, 0));
    assert_eq!(hub.rows("codex").len(), 1);
    // Now the first one is the second one. An answer without days is no answer.
    assert_eq!(hub.take(STUDIO, &codex(100, &days)), refused);
    hub.later(6);
    assert_eq!(
        hub.take(DESK, &problem("codex", "files_unreadable")),
        said(0, 0, 0, 0)
    );
    hub.later(1);
    assert_eq!(hub.take(STUDIO, &codex(100, &days)), said(1, 0, 0, 0));
    // Nobody waits for a machine that was switched off, or that lost its token.
    assert_eq!(hub.take(STUDIO, &off("codex")), said(0, 0, 0, 0));
    assert_eq!(hub.take(LAPTOP, &codex(100, &days)), said(1, 0, 0, 0));
    assert_eq!(hub.take(DESK, &codex(100, &days)), refused);
    revoke(&hub.db, "Laptop").unwrap();
    assert_eq!(hub.take(DESK, &codex(100, &days)), said(1, 0, 0, 0));
    // A clock of the hub that was far ahead does not keep the others out for that long.
    hub.later(-300);
    assert_eq!(hub.take(STUDIO, &codex(100, &[])), said(0, 0, 0, 0));
}

#[test]
fn the_days_of_claude_code_belong_to_each_machine() {
    let mut hub = Hub::new("both");
    let days = [("2026-12-10", 50)];
    assert_eq!(
        hub.take(DESK, &claude_code("2026-12-10", &days)),
        said(1, 0, 0, 0)
    );
    assert_eq!(
        hub.take(STUDIO, &claude_code("2026-12-10", &days)),
        said(1, 0, 0, 0)
    );
    let both = [
        "1 2026-12-10 50 example-model-1",
        "2 2026-12-10 50 example-model-1",
    ];
    assert_eq!(hub.rows("claude_code"), both);
}

#[test]
fn the_hub_knows_who_reports_and_when_last() {
    let mut hub = Hub::new("who");
    let source = UsageSource::ClaudeCode;
    assert_eq!(hub.reporter(source, DESK), None);
    hub.take(DESK, &claude_code("2026-12-10", &[("2026-12-10", 5)]))
        .unwrap();
    let read = hub.now;
    let expected = |is_on, seen_ms, problem| Reporter {
        is_on,
        seen_ms,
        read_ms: Some(read),
        problem,
    };
    assert_eq!(hub.reporter(source, DESK), Some(expected(true, read, None)));
    // A bad reading gives no day, and the good one before it keeps its time.
    for (word, problem) in [
        ("files_unreadable", UsageProblem::FilesUnreadable),
        ("keep_days_unknown", UsageProblem::KeepDaysUnknown),
    ] {
        hub.later(1);
        let mut report = claude_code("2026-12-10", &[("2026-12-11", 5)]);
        report["problem"] = json!(word);
        assert_eq!(hub.take(DESK, &report), said(0, 0, 0, 0));
        let expected = expected(true, hub.now, Some(problem));
        assert_eq!(hub.reporter(source, DESK), Some(expected));
    }
    hub.later(1);
    assert_eq!(hub.take(DESK, &off("claude_code")), said(0, 0, 0, 0));
    assert_eq!(
        hub.reporter(source, DESK),
        Some(expected(false, hub.now, None))
    );
    assert_eq!(hub.rows("claude_code").len(), 1);
    assert_eq!(hub.reporter(source, STUDIO), None);
    assert_eq!(hub.reporter(UsageSource::Codex, DESK), None);

    // Somebody has broken a row by hand. Then the machine is new here.
    let broken = "UPDATE settings SET value = 'often' WHERE name = 'usage claude_code 1'";
    assert_eq!(hub.db.execute(broken, []).unwrap(), 1);
    assert_eq!(hub.reporter(source, DESK), None);
    hub.take(DESK, &off("claude_code")).unwrap();
    assert_eq!(hub.reporter(source, DESK), None);
    hub.take(DESK, &problem("claude_code", "files_unreadable"))
        .unwrap();
    assert_eq!(hub.reporter(source, DESK).unwrap().read_ms, None);
}

/// A day is stored whole or not at all. Without one of its rows it would be too low for good.
#[test]
fn a_row_that_breaks_a_rule_takes_only_its_day_along() {
    let mut hub = Hub::new("rules");
    let name = |letter: &str, count: usize| letter.repeat(count);
    let (long, too_long) = (name("a", 128), name("a", 129));
    let models = |count: u64| -> Vec<_> {
        let model = |number| row("2026-12-20", &format!("model {number}"), 1);
        (0..count).map(model).collect()
    };
    let with = |field: &str, value: Value| {
        let mut row = row("2026-12-20", "example-model-1", 10);
        row[field] = value;
        vec![row]
    };
    let without = |field: &str| {
        let mut row = with("in", json!(9)).remove(0);
        row.as_object_mut().unwrap().remove(field).unwrap();
        vec![row]
    };
    let day = |day: &str| vec![row(day, "example-model-1", 1)];
    for (what, rows, is_good) in [
        ("as it should be", with("in", json!(10)), true),
        ("a sum that does not fit", with("in", json!(9)), false),
        ("a part that is missing", without("out"), true),
        ("40 models", models(40), true),
        ("41 models", models(41), false),
        ("10,000 models", models(10_000), false),
        ("the longest name", with("model", json!(long)), true),
        (
            "a name that is too long",
            with("model", json!(too_long)),
            false,
        ),
        ("a hidden letter", with("model", json!("a\u{202e}b")), false),
        ("a new line", with("model", json!("a\nb")), false),
        (
            "a model twice",
            [day("2026-12-20"), day("2026-12-20")].concat(),
            false,
        ),
        (
            "the largest number",
            vec![row("2026-12-20", "a", MAX_WHOLE)],
            true,
        ),
        (
            "a number that is too large",
            vec![row("2026-12-20", "a", MAX_WHOLE + 1)],
            false,
        ),
        (
            "a sum that is too large",
            vec![row("2026-12-20", "a", MAX_WHOLE), row("2026-12-20", "b", 1)],
            false,
        ),
        (
            "the largest number of all",
            vec![row("2026-12-20", "a", u64::MAX); 3],
            false,
        ),
        ("400 days ago", day("2025-11-26"), true),
        ("401 days ago", day("2025-11-25"), false),
        ("1970", day("1970-01-01"), false),
        ("tomorrow", day("2027-01-01"), true),
        ("the day after", day("2027-01-02"), false),
        ("9999", day("9999-12-31"), false),
    ] {
        // Each time the bad day stands between two good ones.
        let others = ["2026-12-19", "2026-12-21"].map(|day| row(day, "example-model-1", 5));
        let all = [&others[..1], &rows, &others[1..]].concat();
        let expected = if is_good {
            said(3, 0, 0, 0)
        } else {
            said(2, 0, 0, 1)
        };
        assert_eq!(
            hub.take(DESK, &report("2025-01-01", &all)),
            expected,
            "{what}"
        );
        let stored = if is_good { rows.len() + 2 } else { 2 };
        assert_eq!(hub.rows("claude_code").len(), stored, "{what}");
        hub.db.execute_batch("DELETE FROM token_days").unwrap();
    }
    // The same rules for the days of an account. A bad one does not take the place of a good one.
    hub.take(DESK, &codex(7, &[("2026-12-20", 7)])).unwrap();
    for bad in [
        codex(7, &[("2026-12-20", 1), ("2026-12-20", 1)]),
        codex(7, &[("2026-12-20", MAX_WHOLE + 1)]),
    ] {
        assert_eq!(hub.take(DESK, &bad), said(0, 0, 0, 1));
        assert_eq!(hub.rows("codex"), ["0 2026-12-20 7 "]);
    }
}

/// A stolen token can fill one machine and the account, and no more.
#[test]
fn a_machine_has_400_days_with_40_models_at_most() {
    let mut hub = Hub::new("full");
    let today = date_at(&hub.db, hub.now).unwrap();
    for from in [500, 0] {
        let days = (0..500).map(|ago| Date(today.0 + 2 - from - ago).to_string());
        let rows = days.flat_map(|day| [0, 1].map(|model| row(&day, &format!("model {model}"), 1)));
        let rows: Vec<_> = rows.collect();
        let UsageStored {
            stored, rejected, ..
        } = hub.take(DESK, &report("2020-01-01", &rows)).unwrap();
        assert_eq!(stored + rejected, 500);
    }
    // From 400 days ago to tomorrow.
    assert_eq!(hub.rows("claude_code").len(), 402 * 2);
}

#[test]
fn a_day_is_kept_for_400_days_and_a_wrong_clock_deletes_two_at_most() {
    let mut hub = Hub::new("old");
    let days: Vec<_> = (1..=30).map(|day| format!("2026-12-{day:02}")).collect();
    for node in [DESK, STUDIO] {
        let rows = days
            .iter()
            .flat_map(|day| ["a", "b"].map(|model| row(day, model, 5)));
        hub.take(node, &report("2026-12-01", &rows.collect::<Vec<_>>()))
            .unwrap();
    }
    let oldest =
        |hub: &Hub| hub.query("SELECT min(day) || ' ' || count(*) FROM token_days")[0].clone();
    // 1 December is exactly 400 days old, and a day later it is too old.
    let (today, first) = (
        date_at(&hub.db, hub.now).unwrap(),
        "2026-12-01".parse::<Date>().unwrap(),
    );
    hub.later(400 - (today.0 - first.0));
    delete_old(&hub.db, hub.now).unwrap();
    assert_eq!(oldest(&hub), "2026-12-01 120");
    hub.later(1);
    delete_old(&hub.db, hub.now).unwrap();
    assert_eq!(oldest(&hub), "2026-12-02 116");
    // The clock is wrong by years.
    hub.later(4_000);
    for (oldest_day, rows) in [("2026-12-04", 108), ("2026-12-06", 100)] {
        delete_old(&hub.db, hub.now).unwrap();
        assert_eq!(oldest(&hub), format!("{oldest_day} {rows}"));
    }
    // And with the right clock again nothing more goes away.
    hub.later(-4_100);
    delete_old(&hub.db, hub.now).unwrap();
    assert_eq!(oldest(&hub), "2026-12-06 100");
}

#[test]
fn an_error_stores_no_day_and_no_time() {
    let mut hub = Hub::new("error");
    hub.db
        .execute_batch(
            "CREATE TRIGGER fail BEFORE INSERT ON token_days WHEN NEW.day = '2026-12-11'
             BEGIN SELECT RAISE(ABORT, 'synthetic'); END;",
        )
        .unwrap();
    let days = [("2026-12-10", 50), ("2026-12-11", 60)];
    let json = claude_code("2026-12-10", &days).to_string();
    let report = UsageReport::read(json.as_bytes()).unwrap();
    assert!(store(&mut hub.db, DESK, hub.now, &report).is_err());
    assert_eq!(hub.rows("claude_code"), [""; 0]);
    assert_eq!(hub.reporter(UsageSource::ClaudeCode, DESK), None);
    hub.db.execute_batch("DROP TRIGGER fail").unwrap();
    assert_eq!(
        hub.take(DESK, &claude_code("2026-12-10", &days)),
        said(2, 0, 0, 0)
    );
}

/// SQLite has a calendar too.
#[test]
fn a_date_is_the_one_of_the_database() {
    let hub = Hub::new("calendar");
    let mut query = hub
        .db
        .prepare("SELECT date(?1 * 86400, 'unixepoch')")
        .unwrap();
    for day in (-719_528..2_932_897).step_by(97) {
        let text: String = query.query_row([day], |row| row.get(0)).unwrap();
        assert_eq!(Date(day).to_string(), text);
        assert_eq!(text.parse(), Ok(Date(day)));
    }
}

/// These days and all between them.
fn span(first: &str, last: &str) -> Vec<String> {
    let [first, last] = [first, last].map(|day| day.parse::<Date>().unwrap());
    (first.0..=last.0)
        .map(|day| Date(day).to_string())
        .collect()
}

/// What `missing` gives if the second machine is missing from New Year's Eve until this day.
fn without_laptop(last: &str) -> Vec<String> {
    let days = span("2026-12-31", last).into_iter();
    days.map(|day| format!("{day} claude_code:1")).collect()
}

/// The same number of tokens on each of these days.
fn each(days: &[String], tokens: u64) -> Vec<(&str, u64)> {
    days.iter().map(|day| (&**day, tokens)).collect()
}

/// A day in one line: its tokens and their step, the same for each source, and who is missing.
fn line(day: &UsageDay) -> String {
    let number = |tokens: u64, level: Option<u8>| {
        let level = level.map_or("-".into(), |level| level.to_string());
        format!("{tokens} {level}")
    };
    let mut line = format!("{}: {}", day.day, number(day.tokens, day.level));
    for (name, one) in [("claude_code", &day.claude_code), ("codex", &day.codex)] {
        if let Some(one) = one {
            line += &format!(", {name} {}", number(one.tokens, one.level));
        }
    }
    if !day.missing.is_empty() {
        line += &format!(", without {}", day.missing.join(" "));
    }
    line
}

fn lines(year: &Usage) -> Vec<String> {
    year.days.iter().map(line).collect()
}

/// The days of a year on which somebody is missing, and who.
fn missing(year: &Usage) -> Vec<String> {
    let days = year.days.iter().filter(|day| !day.missing.is_empty());
    days.map(|day| format!("{} {}", day.day, day.missing.join(" ")))
        .collect()
}

/// Each source with its state, its first and last day, its tokens, whether they are exact, and its machines.
fn sources(year: &Usage) -> Vec<String> {
    let day = |day: Option<Date>| day.map_or("-".into(), |day| day.to_string());
    let source = |one: &Counted| {
        let tokens = one
            .tokens
            .map_or("-".into(), |tokens: u64| tokens.to_string());
        let machines = one.machines.iter().map(|machine| &*machine.name);
        let words = [
            one.source.to_string(),
            one.state.to_string(),
            day(one.since),
            day(one.newest),
            tokens,
            one.is_exact.to_string(),
            machines.collect::<Vec<_>>().join("+"),
        ];
        words.join(" ").trim_end().to_string()
    };
    year.sources.iter().map(source).collect()
}

const OWN_MODELS: &str = "own_models does_not_count - - - false";

#[test]
fn a_hub_without_days_has_an_empty_year() {
    let mut hub = Hub::new("empty");
    let year = hub.year();
    assert_eq!((year.now_ms, year.tokens), (hub.now, None));
    assert!(!year.is_exact);
    assert_eq!(year.days, []);
    let none = ["claude_code", "codex"].map(|name| format!("{name} none - - - false"));
    assert_eq!(sources(&year), [&*none[0], &none[1], OWN_MODELS]);
}

#[test]
fn a_year_has_53_weeks_that_begin_on_a_sunday() {
    let mut hub = Hub::new("weeks");
    for (today, from) in [
        ("2026-12-26", "2025-12-21"),
        ("2026-12-27", "2025-12-28"),
        ("2026-12-31", "2025-12-28"),
        ("2027-01-01", "2025-12-28"),
        ("2027-01-02", "2025-12-28"),
        ("2027-01-03", "2026-01-04"),
        // On a leap day, and with one in it.
        ("2028-02-29", "2027-02-28"),
        ("2028-03-05", "2027-03-07"),
        ("2029-02-28", "2028-02-27"),
    ] {
        hub.now = hub.evening(today);
        assert_eq!(
            hub.query(&format!("SELECT strftime('%w', '{from}')")),
            ["0"]
        );
        // There are days before the first week, and Claude Code has counted today and tomorrow on a computer that is
        // ahead of the hub.
        let [first, last] = [from, today].map(|day| day.parse::<Date>().unwrap());
        let days = span(
            &Date(first.0 - 20).to_string(),
            &Date(last.0 + 1).to_string(),
        );
        let reading = claude_code("2020-01-01", &each(&days, 1));
        assert_eq!(hub.take(DESK, &reading), said(days.len() as u64, 0, 0, 0));
        let year = hub.year();
        assert_eq!((year.today, year.from), (last, first));
        // Each day once, and today is not over.
        let counted: Vec<_> = year.days.iter().map(|day| day.day.to_string()).collect();
        let expected = span(from, &Date(last.0 - 1).to_string());
        assert_eq!(counted, expected);
        assert!((364..=370).contains(&expected.len()));
        let count = expected.len() as u64;
        assert_eq!((year.tokens, year.is_exact), (Some(count), true));
        let source = &year.sources[0];
        let (since, newest) = (Date(first.0 - 20), Date(last.0 - 1));
        assert_eq!((source.since, source.newest), (Some(since), Some(newest)));
        assert_eq!((source.tokens, source.is_exact), (Some(count), true));
        hub.db
            .execute_batch("DELETE FROM token_days; DELETE FROM settings;")
            .unwrap();
    }
}

/// So the year of most people begins: a year of Codex beside a month of Claude Code.
#[test]
fn a_source_is_missing_on_the_days_before_it_began() {
    let mut hub = Hub::new("began");
    // OpenAI says nothing about one day, although the others add up to its total.
    let mut of_codex = span("2025-12-20", "2026-12-30");
    of_codex.retain(|day| day != "2026-11-15");
    let total = of_codex.len() as u64;
    hub.take(STUDIO, &codex(total, &each(&of_codex, 1)))
        .unwrap();
    let month = span("2026-12-03", "2026-12-30");
    hub.take(DESK, &claude_code("2026-12-03", &each(&month, 10)))
        .unwrap();
    let year = hub.year();
    // From 28 December 2025 to 30 December 2026 there are 368 days.
    assert_eq!(
        sources(&year),
        [
            "claude_code counts 2026-12-03 2026-12-30 280 false Desk",
            "codex counts 2025-12-20 2026-12-30 367 false Studio",
            OWN_MODELS,
        ]
    );
    assert_eq!((year.tokens, year.is_exact), (Some(647), false));
    let before = of_codex.iter().filter(|day| day.as_str() >= "2025-12-28");
    let before = before.filter(|day| day.as_str() < "2026-12-03");
    let mut expected: Vec<_> = before
        .map(|day| format!("{day}: 1 4, codex 1 4, without claude_code"))
        .collect();
    assert_eq!(expected.len(), 339);
    expected.extend(
        month
            .iter()
            .map(|day| format!("{day}: 11 4, claude_code 10 4, codex 1 4")),
    );
    assert_eq!(lines(&year), expected);
    let [machine] = &year.sources[0].machines[..] else {
        panic!("only one has Claude Code");
    };
    assert_eq!(
        (&*machine.device, &*machine.name),
        ("00000000000000000000000000000001", "Desk")
    );
    assert_eq!(machine.since, month[0].parse().ok());
    assert_eq!((machine.read_ms, &machine.problem), (Some(hub.now), &None));
    // The days of an account belong to no machine.
    assert_eq!(year.sources[1].machines[0].since, None);
}

#[test]
fn a_year_is_exact_only_without_any_hole() {
    let mut hub = Hub::new("exact");
    let all = span("2025-12-27", "2026-12-30");
    let without = |hole: &str| all.iter().filter(|day| **day != hole).cloned().collect();
    for (what, days, expected) in [
        ("all days", all.clone(), true),
        ("a hole before the first week", without("2025-12-27"), true),
        ("the first day", without("2025-12-28"), false),
        ("a day in the middle", without("2026-06-01"), false),
        ("yesterday", without("2026-12-30"), false),
    ] {
        // A day with 0 is no hole.
        let days: Vec<(&str, u64)> = (days.iter().enumerate())
            .map(|(place, day)| (&**day, place as u64 % 2))
            .collect();
        hub.take(DESK, &claude_code(days[0].0, &days)).unwrap();
        let year = hub.year();
        assert_eq!(year.sources[0].is_exact, expected, "{what}");
        assert_eq!(year.is_exact, expected, "{what}");
        hub.db.execute_batch("DELETE FROM token_days").unwrap();
    }

    // Every day has a number. But Codex is missing once, and then also one of two machines.
    let exact = |hub: &mut Hub| {
        let year = hub.year();
        let [claude_code, codex, _] = [0, 1, 2].map(|place| year.sources[place].is_exact);
        (claude_code, codex, year.is_exact)
    };
    let first = claude_code("2025-12-27", &each(&all, 1));
    hub.take(DESK, &first).unwrap();
    hub.take(STUDIO, &codex(1, &each(&all, 1))).unwrap();
    hub.take(LAPTOP, &first).unwrap();
    assert_eq!(exact(&mut hub), (true, true, true));
    let delete = "DELETE FROM token_days WHERE day = '2026-06-01' AND node =";
    hub.db.execute(&format!("{delete} 0"), []).unwrap();
    assert_eq!(exact(&mut hub), (true, false, false));
    hub.db.execute(&format!("{delete} 3"), []).unwrap();
    assert_eq!(exact(&mut hub), (false, false, false));
}

/// Nobody knows such a day. But the one who has counted it still says its 0.
#[test]
fn a_0_has_no_step_if_somebody_is_missing() {
    let mut hub = Hub::new("zero");
    let desk = [
        ("2026-12-10", 5),
        ("2026-12-11", 0),
        ("2026-12-12", 0),
        ("2026-12-13", 0),
        ("2026-12-14", 0),
    ];
    let laptop = [desk[0], desk[1], desk[3]];
    hub.take(DESK, &claude_code(desk[0].0, &desk)).unwrap();
    hub.take(LAPTOP, &claude_code(desk[0].0, &laptop)).unwrap();
    let account = [
        ("2026-12-10", 2),
        ("2026-12-11", 0),
        ("2026-12-14", 0),
        ("2026-12-15", 0),
        ("2026-12-16", 7),
    ];
    hub.take(STUDIO, &codex(9, &account)).unwrap();
    assert_eq!(
        lines(&hub.year()),
        [
            "2026-12-10: 12 4, claude_code 10 4, codex 2 2",
            "2026-12-11: 0 0, claude_code 0 0, codex 0 0",
            "2026-12-12: 0 -, claude_code 0 -, without claude_code:1 codex",
            "2026-12-13: 0 -, claude_code 0 0, without codex",
            "2026-12-14: 0 -, claude_code 0 -, codex 0 0, without claude_code:1",
            "2026-12-15: 0 -, codex 0 0, without claude_code",
            "2026-12-16: 7 2, codex 7 4, without claude_code",
        ]
    );
}

/// Otherwise a sold laptop would make every later day "at least". But until its last word it was there.
#[test]
fn the_hub_does_not_wait_for_a_machine_for_good() {
    let mut hub = Hub::new("waits");
    let all = span("2025-12-20", "2026-12-30");
    hub.take(DESK, &claude_code("2025-12-20", &each(&all, 1)))
        .unwrap();
    // One day of the laptop is missing for good.
    const HOLE: &str = "2026-12-05 claude_code:1";
    let mut of_laptop = all.clone();
    of_laptop.retain(|day| !HOLE.starts_with(day));
    hub.take(LAPTOP, &claude_code("2025-12-20", &each(&of_laptop, 1)))
        .unwrap();
    assert_eq!(missing(&hub.year()), [HOLE]);

    // The desk goes on, and the laptop is silent.
    let until = |last: &str| [vec![HOLE.to_string()], without_laptop(last)].concat();
    (0..20).for_each(|_| hub.next_day());
    assert_eq!(missing(&hub.year()), until("2027-01-19"));
    // Without its token it cannot come back by itself. Its days stay, and so do the holes until its last word. On
    // that day it was there, and nobody has counted it.
    let hash = "SELECT hex(hash) FROM credentials WHERE node = 3";
    let hash = hub.query(hash).remove(0);
    revoke(&hub.db, "Laptop").unwrap();
    let year = hub.year();
    assert_eq!(missing(&year), until("2026-12-31"));
    let [first, last] = [&year.days[0], year.days.last().unwrap()];
    assert_eq!((first.tokens, last.tokens), (2, 1));
    assert!(sources(&year)[0].ends_with(" Desk+Laptop"));
    let add = "INSERT INTO credentials(hash, role, node) VALUES (x'00', 'machine', 3)";
    hub.db.execute(&add.replace("00", &hash), []).unwrap();
    assert_eq!(missing(&hub.year()), until("2027-01-19"));

    (0..10).for_each(|_| hub.next_day());
    hub.now -= 1;
    assert_eq!(missing(&hub.year()), until("2027-01-29"));
    hub.now += 1;
    assert_eq!(missing(&hub.year()), until("2026-12-31"));

    // It is back. Two days are older than what it can still count.
    let back = span("2027-01-02", "2027-01-29");
    hub.take(LAPTOP, &claude_code("2027-01-02", &each(&back, 1)))
        .unwrap();
    assert_eq!(missing(&hub.year()), until("2027-01-01"));
    hub.next_day();
    let mut expected = until("2027-01-01");
    expected.push("2027-01-30 claude_code:1".into());
    assert_eq!(missing(&hub.year()), expected);
    // Somebody switches it off there. It was still on for a part of this day.
    hub.take(LAPTOP, &off("claude_code")).unwrap();
    assert_eq!(missing(&hub.year()), expected);
    hub.next_day();
    expected.push("2027-01-31 claude_code:1".into());
    assert_eq!(missing(&hub.year()), expected);
    for _ in 0..3 {
        hub.next_day();
        assert_eq!(missing(&hub.year()), expected);
        // It is still off.
        hub.take(LAPTOP, &off("claude_code")).unwrap();
    }

    // A clock of the hub that was far ahead does not make it wait for longer.
    hub.later(300);
    hub.take(LAPTOP, &claude_code("2027-01-02", &[])).unwrap();
    hub.later(-300);
    assert_eq!(missing(&hub.year()), until("2027-01-01"));
}

/// It can be there all the time without a word about its tokens, for example with an agent that is too old for that.
#[test]
fn a_machine_that_sends_its_readings_is_not_silent() {
    let mut hub = Hub::new("readings");
    for node in [DESK, LAPTOP] {
        hub.take(node, &claude_code("2026-12-30", &[("2026-12-30", 1)]))
            .unwrap();
    }
    // For a while the clock of the hub is far ahead.
    hub.later(300);
    hub.take(LAPTOP, &claude_code("2026-12-30", &[])).unwrap();
    hub.reading(LAPTOP);
    hub.later(-300);
    for _ in 0..40 {
        hub.reading(LAPTOP);
        hub.next_day();
    }
    assert_eq!(missing(&hub.year()), without_laptop("2027-02-08"));

    // Now it is away. The readings say until when it was there, and the hub deletes them much earlier than it stops
    // waiting.
    (0..28).for_each(|_| hub.next_day());
    let readings = "SELECT count(*) || '' FROM buckets WHERE first_ms < 1805000000000";
    assert_eq!(hub.query(readings), ["0"]);
    assert_eq!(missing(&hub.year()), without_laptop("2027-03-08"));
    hub.next_day();
    assert_eq!(missing(&hub.year()), without_laptop("2027-02-08"));

    // After somebody has switched Claude Code off there, its readings say nothing about it.
    hub.take(LAPTOP, &off("claude_code")).unwrap();
    for _ in 0..3 {
        hub.reading(LAPTOP);
        hub.next_day();
    }
    assert_eq!(missing(&hub.year()), without_laptop("2027-03-10"));
}

/// The last one came after the hub had written down until when the machine was there.
#[test]
fn a_revoked_machine_was_there_until_its_last_reading() {
    let mut hub = Hub::new("revoked");
    for node in [DESK, LAPTOP] {
        hub.take(node, &claude_code("2026-12-30", &[("2026-12-30", 1)]))
            .unwrap();
    }
    for _ in 0..3 {
        hub.next_day();
        hub.reading(LAPTOP);
    }
    revoke(&hub.db, "Laptop").unwrap();
    assert_eq!(missing(&hub.year()), without_laptop("2027-01-02"));
    (0..3).for_each(|_| hub.next_day());
    assert_eq!(missing(&hub.year()), without_laptop("2027-01-03"));
}

/// The hub deletes the readings much earlier than it stops waiting, also for the days of an account.
#[test]
fn a_silent_machine_that_asks_codex_is_awaited_for_30_days() {
    let mut hub = Hub::new("silent codex");
    hub.take(DESK, &claude_code("2026-12-30", &[("2026-12-30", 1)]))
        .unwrap();
    hub.take(LAPTOP, &codex(5, &[("2026-12-30", 5)])).unwrap();
    for _ in 0..10 {
        hub.next_day();
        hub.reading(LAPTOP);
    }
    let without_codex = |last: &str| -> Vec<String> {
        let days = span("2026-12-31", last);
        days.iter().map(|day| format!("{day} codex")).collect()
    };
    (0..29).for_each(|_| hub.next_day());
    assert_eq!(hub.query("SELECT 'a reading' FROM buckets"), [""; 0]);
    assert_eq!(missing(&hub.year()), without_codex("2027-02-07"));
    hub.next_day();
    assert_eq!(missing(&hub.year()), without_codex("2027-01-10"));
}

/// Each night it says that it cannot read its files. So it is there, and its last good reading gets old.
#[test]
fn a_machine_with_a_problem_is_not_silent() {
    let mut hub = Hub::new("nights");
    for node in [DESK, LAPTOP] {
        hub.take(node, &claude_code("2026-12-30", &[("2026-12-30", 1)]))
            .unwrap();
    }
    for _ in 0..40 {
        hub.next_day();
        hub.take(LAPTOP, &problem("claude_code", "files_unreadable"))
            .unwrap();
    }
    assert_eq!(missing(&hub.year()), without_laptop("2027-02-08"));
    hub.take(LAPTOP, &off("claude_code")).unwrap();
    assert_eq!(missing(&hub.year()), without_laptop("2027-02-08"));
}

/// Somebody has switched Claude Code on there, and nobody knows what it has used.
#[test]
fn a_machine_without_a_good_reading_is_missing_on_every_day() {
    let mut hub = Hub::new("never good");
    hub.take(DESK, &claude_code("2026-12-10", &[("2026-12-10", 5)]))
        .unwrap();
    hub.take(STUDIO, &problem("claude_code", "keep_days_unknown"))
        .unwrap();
    let year = hub.year();
    assert_eq!(missing(&year), ["2026-12-10 claude_code:1"]);
    let machine = &year.sources[0].machines[1];
    assert_eq!((&*machine.name, machine.since), ("Studio", None));
    assert_eq!(machine.read_ms, None);
    assert_eq!(machine.problem.as_deref(), Some("keep_days_unknown"));
    // The same word as in the report.
    hub.take(STUDIO, &problem("claude_code", "files_unreadable"))
        .unwrap();
    let machine = hub.year().sources[0].machines.remove(1);
    assert_eq!(machine.problem.as_deref(), Some("files_unreadable"));
    hub.take(STUDIO, &off("claude_code")).unwrap();
    let year = hub.year();
    assert_eq!(missing(&year), [""; 0]);
    assert!(sources(&year)[0].ends_with(" Desk"));

    // Nobody can repair a machine that is gone.
    hub.take(DESK, &problem("claude_code", "files_unreadable"))
        .unwrap();
    let problem = |hub: &mut Hub| hub.year().sources[0].machines[0].problem.clone();
    assert!(problem(&mut hub).is_some());
    revoke(&hub.db, "Desk").unwrap();
    assert_eq!(problem(&mut hub), None);
}

#[test]
fn each_source_says_its_state() {
    let mut hub = Hub::new("states");
    let state = |hub: &mut Hub, place: usize| sources(&hub.year())[place].clone();
    // Switched on, and nothing has come yet. And switched off again.
    hub.take(DESK, &problem("claude_code", "files_unreadable"))
        .unwrap();
    assert_eq!(state(&mut hub, 0), "claude_code counts - - - false Desk");
    hub.take(DESK, &off("claude_code")).unwrap();
    assert_eq!(state(&mut hub, 0), "claude_code none - - - false");

    hub.take(
        STUDIO,
        &codex(100, &[("2026-12-10", 50), ("2026-12-12", 50)]),
    )
    .unwrap();
    let days = "2026-12-10 2026-12-12 100 false";
    assert_eq!(state(&mut hub, 1), format!("codex counts {days} Studio"));
    assert_eq!(
        hub.take(STUDIO, &codex(10, &[])),
        Err(Refused::OtherAccount)
    );
    let other = format!("codex other_account {days} Studio");
    assert_eq!(state(&mut hub, 1), other);
    // Its days stay without the machine too.
    hub.take(STUDIO, &off("codex")).unwrap();
    assert_eq!(state(&mut hub, 1), other.replace(" Studio", ""));
    hub.forget(UsageSource::Codex, None).unwrap();
    assert_eq!(state(&mut hub, 1), "codex none - - - false");

    // The hub waits for an account as long as for a machine.
    let of_desk = claude_code("2026-12-10", &each(&span("2026-12-10", "2026-12-15"), 1));
    hub.take(DESK, &of_desk).unwrap();
    hub.take(STUDIO, &codex(100, &[("2026-12-10", 1), ("2026-12-13", 1)]))
        .unwrap();
    let holes = |days: &[&str]| -> Vec<String> {
        days.iter()
            .map(|day| format!("2026-12-{day} codex"))
            .collect()
    };
    assert_eq!(missing(&hub.year()), holes(&["11", "12", "14", "15"]));
    // Somebody switches it off. What was missing until then stays missing, and the later days are not.
    hub.take(STUDIO, &off("codex")).unwrap();
    hub.next_day();
    assert_eq!(missing(&hub.year()), holes(&["11", "12", "14", "15", "31"]));
    hub.next_day();
    // Another machine has never asked Codex.
    hub.take(LAPTOP, &off("codex")).unwrap();
    assert_eq!(missing(&hub.year()), holes(&["11", "12", "14", "15", "31"]));
}

/// Quarters of all days with tokens.
#[test]
fn a_step_says_how_many_days_have_at_most_as_many_tokens() {
    let mut hub = Hub::new("steps");
    let days = span("2026-06-01", "2026-09-30");
    let normal: Vec<u64> = (1..100).collect();
    let quarters: Vec<u8> = (1..=100_u8).map(|place| place.div_ceil(25)).collect();
    for (tokens, steps) in [
        (vec![7], vec![4]),
        (vec![7; 3], vec![4; 3]),
        (vec![7; 4], vec![4; 4]),
        (vec![7; 100], vec![4; 100]),
        (vec![30, 10, 40, 20], vec![3, 1, 4, 2]),
        // Equal days have the same step, and 0 counts nowhere.
        (vec![5, 1, 0, 1, 0, 1], vec![4, 3, 0, 3, 0, 3]),
        (vec![1, 2, 3], vec![2, 3, 4]),
        // A huge day changes nothing for the others.
        ([&normal[..], &[1_000_000_000]].concat(), quarters.clone()),
        ([&normal[..], &[100]].concat(), quarters),
        (vec![0, 0], vec![0, 0]),
    ] {
        // One more huge day is before the first week.
        let mut all: Vec<_> = (days.iter().zip(&tokens))
            .map(|(day, tokens)| (&**day, *tokens))
            .collect();
        all.push(("2025-12-27", MAX_WHOLE));
        hub.take(DESK, &codex(1, &all)).unwrap();
        let year = hub.year();
        let found: Vec<_> = year.days.iter().map(|day| day.level.unwrap()).collect();
        assert_eq!(found, steps, "{tokens:?}");
        let of_codex = year.days.iter().map(|day| day.codex.as_ref().unwrap());
        assert!(of_codex.map(|one| one.level.unwrap()).eq(steps));
        hub.db.execute_batch("DELETE FROM token_days").unwrap();
    }
}

#[test]
fn a_day_adds_up_its_models_and_its_machines() {
    let mut hub = Hub::new("sums");
    let parts = |model: &str, numbers: [u64; 4]| {
        let [new, cached, cache_new, out] = numbers;
        json!({"day": "2026-12-10", "model": model, "tokens": numbers.iter().sum::<u64>(),
            "in": new, "cached": cached, "cache_new": cache_new, "out": out})
    };
    let desk = [
        parts("example-model-1", [1, 20, 300, 4_000]),
        parts("example-model-2", [1, 10, 100, 1_000]),
    ];
    hub.take(DESK, &report("2026-12-10", &desk)).unwrap();
    let laptop = parts("example-model-1", [5, 0, 7, 0]);
    hub.take(LAPTOP, &report("2026-12-10", std::slice::from_ref(&laptop)))
        .unwrap();
    let days = [("2026-12-10", 100_000)];
    hub.take(DESK, &codex(100_000, &days)).unwrap();
    // No name of a model is in the answer.
    assert_eq!(
        json!(hub.year().days),
        json!([{"day": "2026-12-10", "tokens": 105_444, "level": 4,
            "claude_code": {"tokens": 5_444, "level": 4, "in": 7, "cached": 30, "cache_new": 407, "out": 5_000},
            "codex": {"tokens": 100_000, "level": 4}}])
    );

    // A part that one machine does not say is not known for the day, and never 0.
    hub.db
        .execute_batch("DELETE FROM token_days WHERE node = 3")
        .unwrap();
    let mut unknown = laptop;
    unknown.as_object_mut().unwrap().remove("cached");
    hub.take(LAPTOP, &report("2026-12-10", &[unknown])).unwrap();
    let day = hub.year().days.remove(0).claude_code.unwrap();
    let parts = [day.tokens_in, day.cached, day.cache_new, day.tokens_out];
    assert_eq!(parts, [Some(7), None, Some(407), Some(5_000)]);
    assert_eq!(day.tokens, 5_444);
}

/// A browser cannot hold a larger number. Only stolen tokens can send so many.
#[test]
fn a_sum_ends_at_the_largest_number() {
    let mut hub = Hub::new("largest");
    let days = [("2026-12-10", MAX_WHOLE), ("2026-12-11", MAX_WHOLE)];
    for node in [DESK, LAPTOP] {
        hub.take(node, &claude_code("2026-12-10", &days)).unwrap();
    }
    hub.take(STUDIO, &codex(MAX_WHOLE, &days)).unwrap();
    let year = hub.year();
    assert_eq!(year.tokens, Some(MAX_WHOLE));
    assert_eq!(year.sources[0].tokens, Some(MAX_WHOLE));
    let day = &year.days[0];
    let of_claude_code = day.claude_code.as_ref().unwrap();
    assert_eq!((day.tokens, of_claude_code.tokens), (MAX_WHOLE, MAX_WHOLE));
    assert_eq!(of_claude_code.tokens_in, Some(MAX_WHOLE));
}

#[test]
fn somebody_can_forget_the_days_of_a_machine_or_of_a_source() {
    let mut hub = Hub::new("forget");
    let days = [("2026-12-10", 50), ("2026-12-11", 0)];
    for node in [DESK, LAPTOP] {
        hub.take(node, &claude_code("2026-12-10", &days)).unwrap();
    }
    hub.take(LAPTOP, &codex(100, &days)).unwrap();
    hub.take(LAPTOP, &codex(1, &[])).unwrap_err();
    let price = "INSERT INTO settings VALUES ('price 2026-01-01', '0.2'), ('usage', 'x')";
    hub.db.execute(price, []).unwrap();
    let names = |hub: &Hub| hub.query("SELECT name FROM settings ORDER BY name");
    let before = (names(&hub), hub.rows("claude_code"), hub.rows("codex"));
    let source = UsageSource::ClaudeCode;
    for unknown in ["laptop", "*", "", "3"] {
        assert_eq!(hub.forget(source, Some(unknown)), None);
    }
    assert_eq!(
        (names(&hub), hub.rows("claude_code"), hub.rows("codex")),
        before
    );

    let reporter = hub.reporter(source, LAPTOP).unwrap();
    hub.later(1);
    assert_eq!(hub.forget(source, Some("Laptop")), Some(2));
    assert_eq!(hub.rows("claude_code"), before.1[..2]);
    // It is still switched on. So the days of the others are not the whole number.
    let waits = Reporter {
        read_ms: None,
        ..reporter
    };
    assert_eq!(hub.reporter(source, LAPTOP), Some(waits));
    assert!(hub.reporter(source, DESK).unwrap().read_ms.is_some());
    let of_laptop = ["2026-12-10", "2026-12-11"].map(|day| format!("{day} claude_code:1"));
    assert_eq!(missing(&hub.year()), of_laptop);
    // A machine without any day.
    assert_eq!(hub.forget(source, Some("Laptop")), Some(0));
    let days = [("2026-12-11", 5), ("2026-12-12", 5)];
    hub.take(LAPTOP, &claude_code("2026-12-10", &days)).unwrap();
    // Two days of each machine, and one of them is the same.
    assert_eq!(hub.forget(source, None), Some(3));
    assert_eq!(hub.rows("claude_code"), [""; 0]);

    // Also that somebody else seemed to answer. So any machine can begin anew.
    assert_eq!(hub.rows("codex"), before.2);
    assert_eq!(hub.forget(UsageSource::Codex, None), Some(2));
    assert_eq!(hub.account(), Account::default());
    assert_eq!(names(&hub).len(), before.0.len() - 1);
    assert_eq!(hub.take(DESK, &codex(1, &days)), said(2, 0, 0, 0));

    // Nobody waits for these two any more, so nothing is left of them.
    hub.take(DESK, &off("codex")).unwrap();
    hub.take(DESK, &off("claude_code")).unwrap();
    revoke(&hub.db, "Laptop").unwrap();
    hub.forget(source, None).unwrap();
    hub.forget(UsageSource::Codex, None).unwrap();
    assert_eq!(names(&hub), ["price 2026-01-01", "usage"]);
}

/// SQLite only marks the place of a deleted row as free. So a copy of the files could still show it.
#[test]
fn a_forgotten_day_is_not_in_the_files_any_more() {
    let mut hub = Hub::new("bytes");
    let machines = [
        (DESK, "example-model-desk"),
        (LAPTOP, "example-model-laptop"),
    ];
    for days in span("2025-12-01", "2026-12-30").chunks(7) {
        for (node, model) in machines {
            let rows = days
                .iter()
                .flat_map(|day| [0, 1, 2].map(|number| row(day, &format!("{model}-{number}"), 5)));
            hub.take(node, &report("2025-12-01", &rows.collect::<Vec<_>>()))
                .unwrap();
        }
    }
    let count = |hub: &Hub, model: &str| -> usize {
        let count = |file| {
            let bytes = fs::read(hub.folder.join(file)).unwrap();
            let found = bytes.windows(model.len());
            found.filter(|part| *part == model.as_bytes()).count()
        };
        ["hub.db", "hub.db-wal"].map(count).iter().sum()
    };
    let [desk, laptop] = machines.map(|(_, model)| model);
    assert!(count(&hub, laptop) >= 395 * 3);
    // A command does it with a connection of its own, while the hub has the file open.
    let mut command = open(&hub.folder.join("hub.db")).unwrap();
    let source = UsageSource::ClaudeCode;
    let forgotten = forget(&mut command, source, Some("Laptop"), hub.now);
    assert_eq!(forgotten, Ok(Some(395)));
    assert_eq!(count(&hub, laptop), 0);
    assert!(count(&hub, desk) >= 395 * 3);
    assert_eq!(hub.forget(source, None), Some(395));
    assert_eq!(count(&hub, desk), 0);
}

/// The times in the file are those of a hub in UTC, so that they do not depend on this computer.
#[test]
fn the_frozen_answer_is_what_the_hub_gives() {
    const NOW: u64 = 1_798_718_400_000;
    let mut hub = Hub::new("frozen");
    let parts = |day: &str, model: u64, numbers: [u64; 4]| {
        let [new, cached, cache_new, out] = numbers;
        json!({"day": day, "model": format!("example-model-{model}"), "tokens": numbers.iter().sum::<u64>(),
            "in": new, "cached": cached, "cache_new": cache_new, "out": out})
    };
    let zero = |day: &str| claude_code("", &[(day, 0)])["days"][0].clone();
    hub.now -= 9 * 3_600_000;
    let desk = [
        parts(
            "2026-12-03",
            1,
            [80_000, 300_000_000, 10_000_000, 2_000_000],
        ),
        parts("2026-12-03", 2, [2_000, 9_000, 500, 100]),
        zero("2026-12-04"),
        parts(
            "2026-12-05",
            1,
            [1_000_000, 500_000_000, 20_000_000, 4_000_000],
        ),
        zero("2026-12-06"),
        zero("2026-12-29"),
        parts("2026-12-30", 1, [1, 2, 3, 4]),
    ];
    hub.take(DESK, &report("2026-12-03", &desk)).unwrap();
    hub.now += 3_600_000;
    let laptop = [
        parts("2026-12-05", 2, [700, 80_000_000, 9_000_000, 20_000]),
        zero("2026-12-06"),
    ];
    hub.take(LAPTOP, &report("2026-12-05", &laptop)).unwrap();
    hub.take(LAPTOP, &problem("claude_code", "files_unreadable"))
        .unwrap();
    hub.now += 3_600_000;
    let account = [
        ("2025-12-20", 5_000_000),
        ("2026-01-05", 25_000_000),
        ("2026-03-03", 15_000_000),
        ("2026-03-04", 15_000_000),
        ("2026-12-03", 450_000_000),
        ("2026-12-06", 0),
        ("2026-12-29", 30_000_000),
    ];
    hub.take(STUDIO, &codex(540_000_000, &account)).unwrap();
    hub.now += 7 * 3_600_000;
    let mut year = hub.year();
    year.now_ms = NOW;
    for machine in year.sources.iter_mut().flat_map(|one| &mut one.machines) {
        machine.read_ms = machine.read_ms.map(|ms| NOW + ms - hub.now);
    }
    let text = serde_json::to_string_pretty(&year).unwrap();
    // Compare by line, because Git can check the file out with other line ends.
    let lines = |text: &str| text.lines().map(String::from).collect::<Vec<_>>();
    assert_eq!(lines(&text), lines(FROZEN), "{text}");
    assert_eq!(serde_json::from_str::<Usage>(FROZEN).unwrap(), year);
}
