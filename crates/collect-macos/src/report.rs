//! Common IOReport element layout and Mach clock conversions. See the
//! installed IOKit/IOReportTypes.h for IOReportElement and IOReportChannelType.

use std::time::Duration;
use t3th3r_proto::v2::{Reason, SampleWindow};

pub(crate) const ELEMENT_BYTES: usize = 64;

/// The time right before and right after a read, in ticks.
#[derive(Clone, Copy)]
pub(crate) struct Span {
    pub begin: u64,
    pub end: u64,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct Timebase {
    pub numer: u32,
    pub denom: u32,
}

impl Timebase {
    pub fn valid(self) -> bool {
        self.numer != 0 && self.denom != 0
    }

    pub fn duration(self, ticks: u64) -> Option<Duration> {
        if !self.valid() {
            return None;
        }
        let ns = u128::from(ticks) * u128::from(self.numer) / u128::from(self.denom);
        Some(Duration::from_nanos(ns.try_into().ok()?))
    }

    /// The time between two reads, if it is good enough for a rate.
    pub fn window(self, start: u64, end: u64) -> Result<Duration, Reason> {
        end.checked_sub(start)
            .and_then(|ticks| self.duration(ticks))
            .filter(|elapsed| SampleWindow::LIMITS.contains(elapsed))
            .ok_or(Reason::NO_WINDOW)
    }

    /// Whether a counter with this timestamp was up to date in a read. One that was old before the
    /// read stands still, so the read failed. If it only became old during the read, the agent had
    /// to wait for a processor. That says nothing about the source.
    pub fn fresh(self, read: Span, timestamp: u64) -> Result<(), Reason> {
        const LIMIT: Duration = Duration::from_millis(20);
        let age = |ticks| self.duration(ticks).ok_or(Reason::READ_FAILED);
        let after = read.end.checked_sub(timestamp).ok_or(Reason::READ_FAILED)?;
        if timestamp == 0 || age(read.begin.saturating_sub(timestamp))? > LIMIT {
            return Err(Reason::READ_FAILED);
        }
        if age(after)? > LIMIT {
            return Err(Reason::NO_WINDOW);
        }
        Ok(())
    }
}

pub(crate) fn word(element: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        element.get(offset..offset + 8)?.try_into().ok()?,
    ))
}

// Bytes 0..16 hold opaque provider and channel identities. Include the
// common layout through the element count for equality checks between two reads.
pub(crate) fn identity(raw: &[u8], format: u8, count: usize) -> Option<[u8; 22]> {
    if raw.len() != count.checked_mul(ELEMENT_BYTES)? {
        return None;
    }
    let header = raw.first_chunk::<22>()?;
    (header[16] == format
        && header[17] == 0
        && u16::from_le_bytes([header[18], header[19]]) != u16::MAX
        && usize::from(u16::from_le_bytes([header[20], header[21]])) == count)
        .then_some(*header)
}

#[test]
fn setup_requires_a_usable_clock_ratio() {
    for (numer, denom) in [(0, 0), (0, 3), (125, 0)] {
        let clock = Timebase { numer, denom };
        assert!(!clock.valid());
        assert!(clock.duration(1).is_none());
        assert!(clock.fresh(Span { begin: 1, end: 1 }, 1).is_err());
    }
    let clock = Timebase {
        numer: 125,
        denom: 3,
    };
    assert!(clock.valid());
    assert_eq!(clock.duration(24_000_000), Some(Duration::from_secs(1)));
}

#[test]
fn only_a_counter_that_was_old_before_the_read_failed() {
    // Ticks of one millisecond.
    let clock = Timebase {
        numer: 1_000_000,
        denom: 1,
    };
    let fresh = |begin, end, timestamp| clock.fresh(Span { begin, end }, timestamp);
    // The source updates its counter in the read, or up to 20 ms before.
    for (begin, end, timestamp) in [
        (1_000, 1_000, 1_000),
        (1_000, 1_001, 1_001),
        (1_000, 1_000, 980),
    ] {
        assert_eq!(fresh(begin, end, timestamp), Ok(()));
    }
    // The counter was up to date, but the read took too long.
    for (begin, end, timestamp) in [
        (1_000, 1_021, 1_000),
        (1_000, 1_001, 980),
        (1_000, 9_000, 1_001),
    ] {
        assert_eq!(fresh(begin, end, timestamp), Err(Reason::NO_WINDOW));
    }
    // It never had a value, it stands still, or it is ahead of the clock.
    for (begin, end, timestamp) in [
        (10, 10, 0),
        (1_000, 1_000, 979),
        (1_000, 9_000, 979),
        (1_000, 1_001, 1_002),
    ] {
        assert_eq!(fresh(begin, end, timestamp), Err(Reason::READ_FAILED));
    }
}
