//! Common IOReport element layout and Mach clock conversions. See the
//! installed IOKit/IOReportTypes.h for IOReportElement and IOReportChannelType.

use std::time::Duration;
use t3th3r_proto::v2::Reason;

pub(crate) const ELEMENT_BYTES: usize = 64;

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

    /// The time between two reads, if it is close enough to one second for a rate.
    pub fn window(self, start: u64, end: u64) -> Result<Duration, Reason> {
        let range = Duration::from_millis(750)..=Duration::from_millis(1500);
        end.checked_sub(start)
            .and_then(|ticks| self.duration(ticks))
            .filter(|elapsed| range.contains(elapsed))
            .ok_or(Reason::NO_WINDOW)
    }

    pub fn recent(self, observed: u64, timestamp: u64) -> bool {
        timestamp > 0
            && observed
                .checked_sub(timestamp)
                .and_then(|age| self.duration(age))
                .is_some_and(|age| age <= Duration::from_millis(20))
    }
}

pub(crate) fn word(element: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        element.get(offset..offset + 8)?.try_into().ok()?,
    ))
}

// Bytes 0..16 hold opaque provider and channel identities. Include the
// common layout through the element count for within-pair equality checks.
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
        assert!(!clock.recent(1, 1));
    }
    let clock = Timebase {
        numer: 125,
        denom: 3,
    };
    assert!(clock.valid());
    assert_eq!(clock.duration(24_000_000), Some(Duration::from_secs(1)));
}
