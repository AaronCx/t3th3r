//! When a day begins and ends in the time zone of the hub computer. This test sets the time zone of its own
//! process, so it is alone in here. Windows does not read the names of these zones.
#![cfg(unix)]

use rusqlite::Connection;
use t3th3r_hub::history::energy::{Day, date_at};
use t3th3r_hub::{price, usage};
use t3th3r_proto::date::Date;
use t3th3r_proto::v2::UsageReport;

/// 2025-01-01 00:00 UTC.
const YEAR: i64 = 1_735_689_600;
const HOUR: i64 = 3_600;

/// The time after so many days of this year, in UTC.
fn on(day: i64, hour: i64, minute: i64) -> i64 {
    YEAR + ((day - 1) * 24 + hour) * HOUR + minute * 60
}

#[test]
fn a_day_goes_from_midnight_to_midnight_in_every_time_zone() {
    let mut db = Connection::open_in_memory().unwrap();
    for step in [
        include_str!("../src/schema-1.sql"),
        include_str!("../src/schema-2.sql"),
        include_str!("../src/schema-3.sql"),
    ] {
        db.execute_batch(step).unwrap();
    }
    // The number of a day in this year: 9 March is 68, 30 March 89, 25 April 115, 26 October 299,
    // 30 October 303 and 2 November 306.
    let zones = [
        ("UTC", "2025-04-10", on(100, 0, 0), 24 * HOUR),
        // The two days of the year in which the clock changes.
        ("America/New_York", "2025-03-09", on(68, 5, 0), 23 * HOUR),
        ("America/New_York", "2025-11-02", on(306, 4, 0), 25 * HOUR),
        ("Europe/Berlin", "2025-03-30", on(88, 23, 0), 23 * HOUR),
        ("Europe/Berlin", "2025-10-26", on(298, 22, 0), 25 * HOUR),
        ("Asia/Kolkata", "2025-04-10", on(99, 18, 30), 24 * HOUR),
        (
            "Australia/Lord_Howe",
            "2025-04-06",
            on(95, 13, 0),
            24 * HOUR + HOUR / 2,
        ),
        // Here the clock changes at midnight. In spring the day begins at 1, and the hour before midnight
        // comes twice in autumn.
        ("Asia/Beirut", "2025-03-30", on(88, 22, 0), 23 * HOUR),
        ("Asia/Beirut", "2025-03-29", on(87, 22, 0), 24 * HOUR),
        ("Asia/Beirut", "2025-10-25", on(297, 21, 0), 25 * HOUR),
        ("Asia/Beirut", "2025-10-26", on(298, 22, 0), 24 * HOUR),
        ("Africa/Cairo", "2025-04-25", on(114, 22, 0), 23 * HOUR),
        ("Africa/Cairo", "2025-10-30", on(302, 21, 0), 25 * HOUR),
    ];
    // Each zone twice, so the process always sees that it has changed.
    for (zone, date, from, length) in zones.into_iter().chain(zones) {
        // SAFETY: nothing else runs in this process that reads or sets a variable.
        unsafe { std::env::set_var("TZ", zone) };
        let to = from + length;
        let expected = [from, to].map(|second| second as u64 * 1_000);
        let day_at = |ms: i64| {
            let Day { from_ms, to_ms } = Day::of(&db, ms as u64).unwrap();
            [from_ms, to_ms]
        };
        for ms in [
            from * 1_000,
            from * 1_000 + 1,
            (from + 7 * HOUR) * 1_000,
            to * 1_000 - 1,
        ] {
            assert_eq!(day_at(ms), expected, "{zone} {from} {ms}");
        }
        assert_eq!(day_at(from * 1_000 - 1)[1], expected[0], "{zone} {from}");
        assert_eq!(day_at(to * 1_000)[0], expected[1], "{zone} {from}");

        // A price that begins on this day does so at its midnight. Without a date it is the same day.
        let today = Day::of(&db, expected[0]).unwrap();
        for date in [Some(date), None] {
            db.execute_batch("DELETE FROM settings").unwrap();
            price::set(&db, "0.20", Some("2024-12-31"), today).unwrap();
            price::set(&db, "0.25", date, today).unwrap();
            let cents = [from * 1_000 - 1, from * 1_000, to * 1_000 - 1].map(|ms| {
                let day = Day::of(&db, ms as u64).unwrap();
                price::on(&db, day)
                    .unwrap()
                    .map(|price| price.cents_per_kwh)
            });
            let expected = [Some(20.0), Some(25.0), Some(25.0)];
            assert_eq!(cents, expected, "{zone} {from}");
        }
        assert_eq!(price::all(&db).unwrap()[1].0, date, "{zone} {from}");

        // The tokens of a day count from the next midnight on, here and in UTC. There is never a second row for them,
        // and none goes away if it gets earlier again.
        for ms in [from * 1_000, to * 1_000 - 1] {
            assert_eq!(date_at(&db, ms as u64).unwrap().to_string(), date, "{zone}");
        }
        let answer = format!(
            r#"{{"version":1,"source":"codex","is_on":true,"days":[{{"day":"{date}","tokens":5}}]}}"#
        );
        let answer = UsageReport::read(answer.as_bytes()).unwrap();
        db.execute_batch("DELETE FROM token_days").unwrap();
        let midnight_in_utc = (date.parse::<Date>().unwrap().0 + 1) * 24 * HOUR;
        let over = to.max(midnight_in_utc) * 1_000;
        for (ms, stored, rows) in [
            (over - 1, 0, 0),
            (over, 1, 1),
            (over - 1, 0, 1),
            (over, 1, 1),
        ] {
            let said = usage::store(&mut db, 1, ms as u64, &answer).unwrap();
            assert_eq!(said.unwrap().stored, stored, "{zone} {ms}");
            let count = "SELECT count(*) FROM token_days";
            let count: i64 = db.query_row(count, [], |row| row.get(0)).unwrap();
            assert_eq!(count, rows, "{zone} {ms}");
        }
        // It is in the year as soon as it is over, and only once.
        for (ms, count) in [(to * 1_000 - 1, 0), (to * 1_000, 1)] {
            let year = usage::year(&mut db, ms as u64).unwrap();
            assert_eq!(year.days.len(), count, "{zone} {ms}");
            assert_eq!(year.today.0 - year.from.0 - 364, (year.today.0 + 4) % 7);
        }
    }
    unsafe { std::env::remove_var("TZ") };

    let day = Day {
        from_ms: 5,
        to_ms: 7,
    };
    assert_eq!(
        [4, 5, 6, 7].map(|ms| day.has(ms)),
        [false, true, true, false]
    );
}
