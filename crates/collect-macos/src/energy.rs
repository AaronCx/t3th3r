//! The Energy Model's GPU Energy channel reports cumulative nanojoules.
//! Its timestamps describe counter publication, independent of the other rails.

use crate::report::{Timebase, identity, in_range, word};
use std::time::Duration;

// XNU kIOReportQuantityEnergy with SI exponent -9 (bias 127).
pub(crate) const NANOJOULES: u64 = (3 << 56) | (118 << 32);

pub(crate) struct GpuEnergy {
    layout: [u8; 22],
    timebase: Timebase,
    published: u64,
    observed: u64,
    nanojoules: u64,
}

impl GpuEnergy {
    pub fn decode(
        raw: &[u8],
        unit: u64,
        channel: [u64; 2],
        timebase: Timebase,
        observed: u64,
    ) -> Option<Self> {
        let layout = identity(raw, 1, 1)?;
        let published = word(raw, 24)?;
        let nanojoules = word(raw, 32)?;
        // One Simple element at index zero. Its signed value must be
        // nonnegative and the remaining three words are reserved.
        if unit != NANOJOULES
            || channel != [word(raw, 0)?, word(raw, 8)?]
            || raw[22..24] != [0, 0]
            || nanojoules > i64::MAX as u64
            || raw[40..].iter().any(|byte| *byte != 0)
            || !timebase.recent(observed, published)
        {
            return None;
        }
        Some(Self {
            layout,
            timebase,
            published,
            observed,
            nanojoules,
        })
    }

    pub fn watts(&self, end: &Self) -> Option<(f64, Duration)> {
        if self.layout != end.layout || self.timebase != end.timebase {
            return None;
        }
        let observed = self
            .timebase
            .duration(end.observed.checked_sub(self.observed)?)?;
        let published = self
            .timebase
            .duration(end.published.checked_sub(self.published)?)?;
        if !in_range(observed) || !in_range(published) {
            return None;
        }
        let delta = end.nanojoules.checked_sub(self.nanojoules)?;
        // Preserve the integer delta before converting. A stale timestamp
        // cannot produce a zero. Both time and energy have a nano scale.
        if delta > 1 << f64::MANTISSA_DIGITS {
            return None;
        }
        Some((delta as f64 / published.as_nanos() as f64, observed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::ELEMENT_BYTES;

    const CLOCK: Timebase = Timebase {
        numer: 125,
        denom: 3,
    };
    const SECOND: u64 = 24_000_000;
    const CHANNEL: [u64; 2] = [8, 12];

    fn element(at: u64, value: u64) -> [u8; ELEMENT_BYTES] {
        let mut data = [0; ELEMENT_BYTES];
        data[..8].copy_from_slice(&CHANNEL[0].to_le_bytes());
        data[8..16].copy_from_slice(&CHANNEL[1].to_le_bytes());
        data[16] = 1;
        data[20] = 1;
        data[24..32].copy_from_slice(&at.to_le_bytes());
        data[32..40].copy_from_slice(&value.to_le_bytes());
        data
    }

    fn reading(at: u64, value: u64) -> GpuEnergy {
        GpuEnergy::decode(&element(at, value), NANOJOULES, CHANNEL, CLOCK, at).unwrap()
    }

    #[test]
    fn uses_publication_time_and_a_fresh_pair_for_each_estimate() {
        let baseline = 1 << 56;
        let first = reading(SECOND, baseline);
        let last = GpuEnergy::decode(
            &element(2 * SECOND - 240_000, baseline + 1_980_000_000),
            NANOJOULES,
            CHANNEL,
            CLOCK,
            2 * SECOND,
        )
        .unwrap();
        assert_eq!(first.watts(&last), Some((2.0, Duration::from_secs(1))));
        assert_eq!(first.watts(&reading(2 * SECOND, baseline)).unwrap().0, 0.0);
        assert_eq!(
            first.watts(&reading(2 * SECOND, baseline + 1)).unwrap().0,
            1e-9
        );
        assert!(first.watts(&first).is_none());
        assert!(last.watts(&first).is_none());
        assert!(first.watts(&reading(2 * SECOND, baseline - 1)).is_none());
        assert!(first.watts(&reading(2 * SECOND, i64::MAX as u64)).is_none());
    }

    #[test]
    fn rejects_unpublished_late_and_out_of_range_intervals() {
        let read =
            |at, observed| GpuEnergy::decode(&element(at, 0), NANOJOULES, CHANNEL, CLOCK, observed);
        assert!(read(0, 0).is_none());
        assert!(read(SECOND + 1, SECOND).is_none());
        assert!(read(SECOND, SECOND + 480_000).is_some());
        assert!(read(SECOND, SECOND + 480_001).is_none());
        assert!(read(SECOND, 2 * SECOND).is_none());
        let a = reading(SECOND, 500);
        for elapsed in [0, 17_999_999, 36_000_001, 2 * SECOND] {
            assert!(a.watts(&reading(SECOND + elapsed, 10_000)).is_none());
        }
        for elapsed in [18_000_000, 36_000_000] {
            assert!(a.watts(&reading(SECOND + elapsed, 10_000)).is_some());
        }
        let slow = read(SECOND, SECOND + 480_000).unwrap();
        assert!(slow.watts(&reading(SECOND + 36_000_001, 50)).is_none());
    }

    #[test]
    fn rejects_wrong_scale_shape_sentinels_or_identity() {
        let good = element(SECOND, 5);
        let parse = |raw: &[u8]| GpuEnergy::decode(raw, NANOJOULES, CHANNEL, CLOCK, SECOND);
        assert!(parse(&good).is_some());
        for unit in [0, (3 << 56) | (124 << 32), NANOJOULES + 1] {
            assert!(GpuEnergy::decode(&good, unit, CHANNEL, CLOCK, SECOND).is_none());
        }
        for size in 1..=ELEMENT_BYTES {
            assert!(parse(&good[..ELEMENT_BYTES - size]).is_none());
            let mut extra = good.to_vec();
            extra.resize(ELEMENT_BYTES + size, 0);
            assert!(parse(&extra).is_none());
        }
        for offset in [0, 8, 16, 17, 20, 22, 23, 40, 63] {
            let mut bad = good;
            bad[offset] += 1;
            assert!(parse(&bad).is_none());
        }
        for sentinel in [1 << 63, u64::MAX] {
            assert!(parse(&element(SECOND, sentinel)).is_none());
        }
        let first = reading(SECOND, 0);
        let mut last = reading(2 * SECOND, 1_000_000_000);
        last.layout[0] += 1;
        assert!(first.watts(&last).is_none());
        last.layout[0] -= 1;
        last.timebase.denom += 1;
        assert!(first.watts(&last).is_none());
    }
}
