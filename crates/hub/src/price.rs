//! What electricity costs. Each price is a row in `settings`, such as `price 2026-01-01` with `0.2`: the date
//! from which it counts, and the dollars for a kilowatt-hour as somebody typed them. A hub from before keeps
//! these rows and does not read them, so they need no new version of the database. `schema-1.sql` still says
//! that only the port is in this table, because a step that was in use never changes.

use crate::history::energy::Day;
use rusqlite::{Connection, OptionalExtension, Row, params};
use t3th3r_proto::api::Price;

/// The cents of a price in dollars, with four decimals at most. Only a price from 0.01 to 2 has them, because
/// somebody can have typed cents.
pub fn cents(dollars: &str) -> Option<f64> {
    let dollars: f64 = dollars.parse().ok()?;
    let cents = (dollars * 1_000_000.0).round() / 10_000.0;
    (0.01..=2.0).contains(&dollars).then_some(cents)
}

/// Writes a price that counts from this date on, or from today on. It replaces the one with the same date.
/// False if there is no such date.
pub fn set(
    db: &Connection,
    dollars: &str,
    from: Option<&str>,
    today: Day,
) -> rusqlite::Result<bool> {
    // SQLite makes 2 March out of 30 February, and it knows words such as "now".
    let insert = "INSERT OR REPLACE INTO settings(name, value) SELECT 'price ' || day, ?1
                  FROM (SELECT ifnull(?2, date(?3, 'unixepoch', 'localtime')) AS day)
                  WHERE date(day) = day";
    let rows = db.execute(insert, params![dollars, from, first_second(today)])?;
    Ok(rows == 1)
}

/// Every price with its date, the oldest first. One that somebody has broken by hand has no cents.
pub fn all(db: &Connection) -> rusqlite::Result<Vec<(String, Option<f64>)>> {
    let mut query = db.prepare(
        "SELECT substr(name, 7), value FROM settings WHERE name GLOB 'price *' ORDER BY name",
    )?;
    query.query_map([], read)?.collect()
}

/// The price of this day. None also if somebody has broken its row by hand, and not the price before it.
/// `Day::of` has read the time zone of the computer already.
pub fn on(db: &Connection, day: Day) -> rusqlite::Result<Option<Price>> {
    let query = "SELECT substr(name, 7), value FROM settings
                 WHERE name GLOB 'price *' AND name <= 'price ' || date(?1, 'unixepoch', 'localtime')
                 ORDER BY name DESC LIMIT 1";
    let newest = db.query_row(query, [first_second(day)], read).optional()?;
    Ok(newest.and_then(|(from, cents)| {
        let cents_per_kwh = cents?;
        Some(Price {
            cents_per_kwh,
            from,
        })
    }))
}

fn first_second(day: Day) -> i64 {
    (day.from_ms / 1_000) as i64
}

fn read(row: &Row) -> rusqlite::Result<(String, Option<f64>)> {
    // It fails if somebody has put bytes there that are no text. The list then still shows the date.
    let dollars: Option<String> = row.get(1).ok();
    Ok((row.get(0)?, dollars.and_then(|dollars| cents(&dollars))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::{in_memory, port, set_port};

    #[test]
    fn only_a_price_in_dollars_is_a_price() {
        for (dollars, expected) in [
            ("0.01", 1.0),
            ("0.2", 20.0),
            ("0.20", 20.0),
            ("0.12345", 12.345),
            ("0.123456789", 12.3457),
            ("2", 200.0),
        ] {
            assert_eq!(cents(dollars), Some(expected), "{dollars}");
        }
        for wrong in [
            "0", "0.009", "2.01", "20", "-0.2", "0,20", "$0.20", "", " ", "NaN", "inf",
        ] {
            assert_eq!(cents(wrong), None, "{wrong}");
        }
    }

    /// This day in the time zone of this computer.
    fn day(db: &Connection, date: &str) -> Day {
        let noon = "SELECT unixepoch(?1 || ' 12:00', 'utc')";
        let noon: i64 = db.query_row(noon, [date], |row| row.get(0)).unwrap();
        Day::of(db, noon as u64 * 1_000).unwrap()
    }

    #[test]
    fn a_price_begins_only_on_a_real_day() {
        let db = in_memory();
        let today = day(&db, "2026-01-31");
        for (from, is_real) in [
            ("2024-02-29", true),
            ("2025-02-29", false),
            ("2026-02-30", false),
            ("2026-13-01", false),
            ("2026-1-1", false),
            ("2026-01-01 00:00", false),
            ("now", false),
            ("", false),
        ] {
            assert_eq!(set(&db, "0.20", Some(from), today), Ok(is_real), "{from}");
        }
        assert_eq!(all(&db), Ok(vec![("2024-02-29".into(), Some(20.0))]));
        // Without a date it counts from today on.
        assert_eq!(set(&db, "0.25", None, today), Ok(true));
        let from = |price: &(String, _)| price.0.clone();
        assert_eq!(
            all(&db).unwrap().last().map(from),
            Some("2026-01-31".into())
        );
    }

    #[test]
    fn each_price_counts_from_its_date_until_the_next_one() {
        let db = in_memory();
        // As a price it would be a dollar.
        set_port(&db, 1).unwrap();
        let today = day(&db, "2026-06-01");
        let set = |dollars, from| set(&db, dollars, Some(from), today);
        let on = |date| {
            let price = on(&db, day(&db, date)).unwrap();
            price.map(|price| (price.cents_per_kwh, price.from))
        };
        assert_eq!(on("2026-06-01"), None);
        // The later one comes first, and somebody corrects the other one.
        for (dollars, from) in [
            ("0.25", "2026-07-01"),
            ("0.02", "2026-01-01"),
            ("0.20", "2026-01-01"),
        ] {
            assert_eq!(set(dollars, from), Ok(true));
        }
        let first = Some((20.0, "2026-01-01".to_string()));
        let second = Some((25.0, "2026-07-01".to_string()));
        for (date, expected) in [
            ("2025-12-31", &None),
            ("2026-01-01", &first),
            ("2026-06-30", &first),
            ("2026-07-01", &second),
            ("2027-01-01", &second),
        ] {
            assert_eq!(on(date), *expected, "{date}");
        }
        let both = [
            ("2026-01-01".into(), Some(20.0)),
            ("2026-07-01".into(), Some(25.0)),
        ];
        assert_eq!(all(&db).unwrap(), both);

        // Somebody has changed the row by hand. It is no price then, and not the one before. The second value is
        // not even a text.
        for value in ["'20 cents'", "CAST(x'ff' AS TEXT)"] {
            let change = "UPDATE settings SET value = {} WHERE name = 'price 2026-07-01'";
            db.execute_batch(&change.replace("{}", value)).unwrap();
            assert_eq!(all(&db).unwrap()[1], ("2026-07-01".into(), None), "{value}");
            assert_eq!(on("2026-06-30"), first, "{value}");
            assert_eq!(on("2026-07-01"), None, "{value}");
        }

        // A hub from before opens this file, and its row is still there.
        let version = db.pragma_query_value(None, "user_version", |row| row.get(0));
        assert_eq!((version, port(&db)), (Ok(2), Ok(Some(1))));
    }
}
