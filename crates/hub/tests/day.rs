//! When a day begins and ends in the time zone of the hub computer. This test sets the time zone of its own
//! process, so it is alone in here. Windows does not read the names of these zones.
#![cfg(unix)]

use rusqlite::Connection;
use t3th3r_hub::history::energy::Day;

/// 2025-01-01 00:00 UTC.
const YEAR: i64 = 1_735_689_600;
const HOUR: i64 = 3_600;

/// The time after so many days of this year, in UTC.
fn on(day: i64, hour: i64, minute: i64) -> i64 {
    YEAR + ((day - 1) * 24 + hour) * HOUR + minute * 60
}

#[test]
fn a_day_goes_from_midnight_to_midnight_in_every_time_zone() {
    let db = Connection::open_in_memory().unwrap();
    // The number of a day in this year: 9 March is 68, 30 March 89, 25 April 115, 26 October 299,
    // 30 October 303 and 2 November 306.
    let zones = [
        ("UTC", on(100, 0, 0), 24 * HOUR),
        // The two days of the year in which the clock changes.
        ("America/New_York", on(68, 5, 0), 23 * HOUR),
        ("America/New_York", on(306, 4, 0), 25 * HOUR),
        ("Europe/Berlin", on(88, 23, 0), 23 * HOUR),
        ("Europe/Berlin", on(298, 22, 0), 25 * HOUR),
        ("Asia/Kolkata", on(99, 18, 30), 24 * HOUR),
        ("Australia/Lord_Howe", on(95, 13, 0), 24 * HOUR + HOUR / 2),
        // Here the clock changes at midnight. In spring the day begins at 1, and the hour before midnight
        // comes twice in autumn.
        ("Asia/Beirut", on(88, 22, 0), 23 * HOUR),
        ("Asia/Beirut", on(87, 22, 0), 24 * HOUR),
        ("Asia/Beirut", on(297, 21, 0), 25 * HOUR),
        ("Asia/Beirut", on(298, 22, 0), 24 * HOUR),
        ("Africa/Cairo", on(114, 22, 0), 23 * HOUR),
        ("Africa/Cairo", on(302, 21, 0), 25 * HOUR),
    ];
    // Each zone twice, so the process always sees that it has changed.
    for (zone, from, length) in zones.into_iter().chain(zones) {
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
