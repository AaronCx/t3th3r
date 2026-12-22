use std::cell::RefCell;
use std::time::{Duration, Instant};
use t3th3r_proto::v2::{Clocks, Held, Moment, Previous, Reason, SampleWindow};

/// A read with the wall clock and both others `wall`, `boot` and `awake` ms after the first read.
fn read(wall: i64, boot: i64, awake: i64) -> Moment {
    let after = |base: u64, ms| base.checked_add_signed(ms).unwrap();
    Moment {
        unix_ms: after(1_700_000_000_000, wall),
        clocks: Clocks {
            boot_ms: after(900_000, boot),
            awake_ms: after(300_000, awake),
        },
    }
}

/// A read this long after the first one, without sleep or a clock change.
fn after(ms: i64) -> Moment {
    read(ms, ms, ms)
}

#[test]
fn a_window_is_half_a_second_to_ten_seconds_awake_without_sleep_or_a_clock_step() {
    let window = |end| SampleWindow::between(after(0), end);
    for ms in [500, 1_000, 10_000] {
        assert_eq!(
            window(after(ms)).unwrap().length(),
            Duration::from_millis(ms as u64)
        );
    }
    for (wall, boot, awake) in [
        // The two clocks are read one after the other and round down.
        (1_000, 999, 1_000),
        // At most 100 ms of sleep, and at most 100 ms between wall and awake time.
        (1_000, 1_100, 1_000),
        (1_100, 1_000, 1_000),
        (900, 1_000, 1_000),
        (1_100, 1_100, 1_000),
    ] {
        let window = window(read(wall, boot, awake)).unwrap();
        assert_eq!(window.length(), Duration::from_secs(1), "{wall} {boot}");
        // A source with a clock of its own gets the same tolerance.
        for (ms, agrees) in [(899, false), (900, true), (1_100, true), (1_101, false)] {
            assert_eq!(window.agrees(Duration::from_millis(ms)), agrees, "{ms}");
        }
    }
    for (wall, boot, awake) in [
        (0, 0, 0),
        (499, 499, 499),
        (10_001, 10_001, 10_001),
        (1_000, 1_101, 1_000),
        (1_101, 1_000, 1_000),
        (899, 1_000, 1_000),
        (1_101, 1_100, 1_000),
        // A sleep of 5 s, also when someone sets the clock back by the same time.
        (6_000, 6_000, 1_000),
        (1_000, 6_000, 1_000),
        // A clock that runs back.
        (-1_000, 1_000, 1_000),
        (1_000, -1_000, 1_000),
        (1_000, 1_000, -1_000),
    ] {
        assert_eq!(
            window(read(wall, boot, awake)),
            None,
            "{wall} {boot} {awake}"
        );
    }
    // A wall clock before 1970 reads as zero.
    let mut start = after(0);
    start.unix_ms = 0;
    let mut end = after(1_000);
    end.unix_ms = 1_000;
    assert_eq!(SampleWindow::between(start, end), None);
}

#[test]
fn a_failed_read_costs_two_samples_and_the_windows_then_touch() {
    let mut previous = Previous::default();
    let mut sample = |new: Result<(u32, i64), Reason>| {
        let new = new.map(|(count, ms)| (count, after(ms)));
        previous.rate(new, |first, last, window| {
            assert_eq!(window.length(), Duration::from_secs(1));
            last.checked_sub(*first).ok_or(Reason::OUT_OF_RANGE)
        })
    };
    let over = |value, start, end| {
        let window = SampleWindow::between(after(start), after(end)).unwrap();
        Ok((value, window))
    };
    let no_window = Err(Reason::NO_WINDOW);

    assert_eq!(sample(Ok((10, 0))), no_window);
    assert_eq!(sample(Ok((15, 1_000))), over(5, 0, 1_000));
    assert_eq!(
        sample(Err(Reason::ACCESS_DENIED)),
        Err(Reason::ACCESS_DENIED)
    );
    assert_eq!(sample(Ok((40, 3_000))), no_window);
    assert_eq!(sample(Ok((47, 4_000))), over(7, 3_000, 4_000));
    assert_eq!(sample(Ok((50, 5_000))), over(3, 4_000, 5_000));
    // A good read starts the next window, even if this pair gives nothing.
    assert_eq!(sample(Ok((60, 20_000))), no_window);
    assert_eq!(sample(Ok((8, 21_000))), Err(Reason::OUT_OF_RANGE));
    assert_eq!(sample(Ok((9, 22_000))), over(1, 21_000, 22_000));
}

/// One sample each second from `first` to `last`. Gives the seconds at which the source was opened.
fn openings<T>(
    held: &mut Held<T>,
    start: Instant,
    (first, last): (u64, u64),
    mut open: impl FnMut() -> Result<T, Reason>,
    works: impl Fn(u64) -> bool,
) -> Vec<u64> {
    let mut opened = Vec::new();
    for second in first..=last {
        let now = start + Duration::from_secs(second);
        let source = held.get(now, || {
            opened.push(second);
            open()
        });
        let failed = source.is_err() || !works(second);
        held.report(now, failed);
    }
    opened
}

#[test]
fn a_source_that_fails_forever_is_opened_less_and_less_often() {
    let start = Instant::now();
    let expected = [0, 60, 180, 420, 900, 1_860, 3_780, 7_380, 10_980];
    let mut missing = Held::<()>::default();
    let opened = openings(
        &mut missing,
        start,
        (0, 11_000),
        || Err(Reason::NOT_PRESENT),
        |_| true,
    );
    assert_eq!(opened, expected);
    assert_eq!(
        missing.get(start + Duration::from_secs(11_001), || panic!("too early")),
        Err(Reason::NOT_PRESENT)
    );
    // The same for one that opens but never gives a reading.
    let mut silent = Held::default();
    let opened = openings(&mut silent, start, (0, 11_000), || Ok(()), |_| false);
    assert_eq!(opened, expected);
}

#[test]
fn a_source_that_is_missing_at_first_heals() {
    let start = Instant::now();
    let mut held = Held::default();
    let mut tries = 0;
    let opened = openings(
        &mut held,
        start,
        (0, 1_000),
        || {
            tries += 1;
            if tries < 3 {
                Err(Reason::NOT_PRESENT)
            } else {
                Ok("open")
            }
        },
        |_| true,
    );
    assert_eq!(opened, [0, 60, 180]);
    let now = start + Duration::from_secs(1_001);
    assert_eq!(held.get(now, || panic!("already open")), Ok(&mut "open"));
}

#[test]
fn only_three_failures_in_a_row_open_a_source_again() {
    let start = Instant::now();
    let mut held = Held::default();
    let now_and_then = |second| second % 3 == 0;
    let opened = openings(&mut held, start, (0, 8_000), || Ok(()), now_and_then);
    assert_eq!(opened, [0]);
    // Now it fails for good. The last opening is old enough for a new one at once, and its pauses
    // begin again at 60 s.
    let opened = openings(&mut held, start, (8_001, 8_300), || Ok(()), |_| false);
    assert_eq!(opened, [8_002, 8_062, 8_182]);
    // It works again, but not yet for an hour. So the next pause is still the doubled one.
    let opened = openings(&mut held, start, (8_301, 8_400), || Ok(()), |_| true);
    assert_eq!(opened, [0; 0]);
    let opened = openings(&mut held, start, (8_401, 8_500), || Ok(()), |_| false);
    assert_eq!(opened, [8_422]);

    // The failures before an opening do not count for the new source. Few samples can lie between
    // two openings, because the computer can sleep.
    let mut held = Held::default();
    let samples = [(0, 2), (60, 60), (200, 202)];
    let opened = samples.map(|span| openings(&mut held, start, span, || Ok(()), |_| false));
    assert_eq!(opened, [vec![0], vec![60], vec![202]]);
}

#[test]
fn a_source_is_closed_before_it_is_opened_again() {
    struct Source<'a>(&'a RefCell<Vec<&'static str>>);
    impl Drop for Source<'_> {
        fn drop(&mut self) {
            self.0.borrow_mut().push("close");
        }
    }
    let log = RefCell::new(Vec::new());
    let open = || {
        log.borrow_mut().push("open");
        Ok(Source(&log))
    };
    let mut held = Held::default();
    openings(&mut held, Instant::now(), (0, 60), open, |_| false);
    assert_eq!(*log.borrow(), ["open", "close", "open"]);
}
