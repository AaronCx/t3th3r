//! The Energy Model's GPU Energy channel reports cumulative nanojoules.
//! Its timestamps describe counter publication, independent of the other rails.
//! The counters of the performance controller have no timestamps.

use crate::report::{ELEMENT_BYTES, Span, Timebase, identity, word};
use std::time::Duration;
use t3th3r_proto::v2::Reason;

// XNU kIOReportQuantityEnergy with SI exponent -9 (bias 127).
pub(crate) const NANOJOULES: u64 = (3 << 56) | (118 << 32);

// One Simple element at index zero. Its signed value must be nonnegative and
// the remaining three words are reserved.
fn total(raw: &[u8], channel: [u64; 2]) -> Option<([u8; 22], u64)> {
    let layout = identity(raw, 1, 1)?;
    let nanojoules = word(raw, 32)?;
    (channel == [word(raw, 0)?, word(raw, 8)?]
        && raw[22..24] == [0, 0]
        && nanojoules <= i64::MAX as u64
        && raw[40..].iter().all(|byte| *byte == 0))
    .then_some((layout, nanojoules))
}

// Preserve the integer delta before converting. A counter never runs back.
fn gained(first: u64, last: u64) -> Result<f64, Reason> {
    last.checked_sub(first)
        .filter(|&delta| delta <= 1 << f64::MANTISSA_DIGITS)
        .map(|delta| delta as f64)
        .ok_or(Reason::READ_FAILED)
}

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
        read: Span,
    ) -> Result<Self, Reason> {
        let (layout, nanojoules) = total(raw, channel).ok_or(Reason::READ_FAILED)?;
        let published = word(raw, 24).ok_or(Reason::READ_FAILED)?;
        if unit != NANOJOULES {
            return Err(Reason::READ_FAILED);
        }
        timebase.fresh(read, published)?;
        Ok(Self {
            layout,
            timebase,
            published,
            observed: read.end,
            nanojoules,
        })
    }

    pub fn watts(&self, end: &Self) -> Result<(f64, Duration), Reason> {
        if self.layout != end.layout || self.timebase != end.timebase {
            return Err(Reason::READ_FAILED);
        }
        let observed = self.timebase.window(self.observed, end.observed)?;
        let published = self.timebase.window(self.published, end.published)?;
        // A stale timestamp cannot produce a zero. Both time and energy have
        // a nano scale.
        let energy = gained(self.nanojoules, end.nanojoules)?;
        Ok((energy / published.as_nanos() as f64, observed))
    }
}

/// CPU, GPU, Neural Engine and package totals from one read.
pub(crate) struct ChipEnergy {
    layouts: [[u8; 22]; 4],
    timebase: Timebase,
    observed: u64,
    nanojoules: [u64; 4],
}

pub(crate) struct ChipPower {
    pub cpu: f64,
    pub ane: f64,
    pub package: f64,
}

// On an M4 the GPU counter refreshes about every 33 ms and the others about
// every 13 ms. So a burst at the edge of the window can be in one counter and
// not yet in another.
const EDGE_WATTS: f64 = 0.5;

// Wide limits for a base chip that is running. Far outside them the unit is
// wrong, or a counter stood still and then caught up.
const PACKAGE_WATTS: std::ops::RangeInclusive<f64> = 0.01..=200.0;

impl ChipEnergy {
    pub fn decode(
        raw: &[[u8; ELEMENT_BYTES]; 4],
        channels: [[u64; 2]; 4],
        timebase: Timebase,
        read: Span,
    ) -> Result<Self, Reason> {
        let mut layouts = [[0; 22]; 4];
        let mut nanojoules = [0; 4];
        for n in 0..4 {
            let total = total(&raw[n], channels[n]);
            (layouts[n], nanojoules[n]) = total.ok_or(Reason::READ_FAILED)?;
        }
        // Without a time of their own they can be from any moment of the read. If it took long, the
        // time between two reads is not the time that the energy covers.
        timebase.fresh(read, read.begin)?;
        Ok(Self {
            layouts,
            timebase,
            observed: read.end,
            nanojoules,
        })
    }

    /// These counters have neither a publication time nor a unit from macOS.
    /// So the CPU and the package must have moved, and the GPU counter must
    /// agree with the named one over the same window (`gpu_power`).
    pub fn watts(&self, end: &Self, gpu_power: f64) -> Result<(ChipPower, Duration), Reason> {
        if self.layouts != end.layouts || self.timebase != end.timebase {
            return Err(Reason::READ_FAILED);
        }
        let elapsed = self.timebase.window(self.observed, end.observed)?;
        let mut watts = [0.0; 4];
        for (n, value) in watts.iter_mut().enumerate() {
            let energy = gained(self.nanojoules[n], end.nanojoules[n])?;
            *value = energy / elapsed.as_nanos() as f64;
        }
        let [cpu, gpu, ane, package] = watts;
        let agrees = (gpu - gpu_power).abs() <= gpu.max(gpu_power) * 0.25 + EDGE_WATTS;
        // The CPU and package totals refresh together, the others do not.
        let covers = cpu > 0.0 && package >= cpu && package + EDGE_WATTS >= cpu + gpu + ane;
        if !agrees || !covers {
            return Err(Reason::READ_FAILED);
        }
        if !PACKAGE_WATTS.contains(&package) {
            return Err(Reason::OUT_OF_RANGE);
        }
        Ok((ChipPower { cpu, ane, package }, elapsed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn at(time: u64) -> Span {
        Span {
            begin: time,
            end: time,
        }
    }

    /// None is a failure and never just a late read.
    fn failed<T>(decoded: Result<T, Reason>) -> Option<T> {
        let check = |reason| assert_eq!(reason, Reason::READ_FAILED);
        decoded.map_err(check).ok()
    }

    fn reading(time: u64, value: u64) -> GpuEnergy {
        let raw = element(time, value);
        GpuEnergy::decode(&raw, NANOJOULES, CHANNEL, CLOCK, at(time)).unwrap()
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
            at(2 * SECOND),
        )
        .unwrap();
        assert_eq!(first.watts(&last), Ok((2.0, Duration::from_secs(1))));
        assert_eq!(first.watts(&reading(2 * SECOND, baseline)).unwrap().0, 0.0);
        assert_eq!(
            first.watts(&reading(2 * SECOND, baseline + 1)).unwrap().0,
            1e-9
        );
        assert_eq!(first.watts(&first), Err(Reason::NO_WINDOW));
        assert_eq!(last.watts(&first), Err(Reason::NO_WINDOW));
        for counter in [baseline - 1, i64::MAX as u64] {
            let end = reading(2 * SECOND, counter);
            assert_eq!(first.watts(&end), Err(Reason::READ_FAILED));
        }
    }

    #[test]
    fn a_counter_can_be_updated_during_the_read() {
        let read = Span {
            begin: SECOND,
            end: 2 * SECOND,
        };
        let raw = element(2 * SECOND, 2_000_000_000);
        let last = GpuEnergy::decode(&raw, NANOJOULES, CHANNEL, CLOCK, read);
        let watts = reading(SECOND, 0).watts(&last.ok().unwrap());
        // The window ends with the read, not with its begin.
        assert_eq!(watts, Ok((2.0, Duration::from_secs(1))));
    }

    #[test]
    fn rejects_unpublished_late_and_out_of_range_intervals() {
        let read = |time, observed| {
            let raw = element(time, 0);
            failed(GpuEnergy::decode(
                &raw,
                NANOJOULES,
                CHANNEL,
                CLOCK,
                at(observed),
            ))
        };
        assert!(read(0, 0).is_none());
        assert!(read(SECOND + 1, SECOND).is_none());
        assert!(read(SECOND, SECOND + 480_000).is_some());
        assert!(read(SECOND, SECOND + 480_001).is_none());
        assert!(read(SECOND, 2 * SECOND).is_none());
        let a = reading(SECOND, 500);
        for elapsed in [0, 11_999_999, 240_000_001] {
            let end = reading(SECOND + elapsed, 10_000);
            assert_eq!(a.watts(&end), Err(Reason::NO_WINDOW));
        }
        for elapsed in [12_000_000, 240_000_000] {
            assert!(a.watts(&reading(SECOND + elapsed, 10_000)).is_ok());
        }
        let slow = read(SECOND, SECOND + 480_000).unwrap();
        let end = reading(SECOND + 240_000_001, 50);
        assert_eq!(slow.watts(&end), Err(Reason::NO_WINDOW));
    }

    #[test]
    fn rejects_wrong_scale_shape_sentinels_or_identity() {
        let good = element(SECOND, 5);
        let parse = |raw: &[u8]| {
            failed(GpuEnergy::decode(
                raw,
                NANOJOULES,
                CHANNEL,
                CLOCK,
                at(SECOND),
            ))
        };
        assert!(parse(&good).is_some());
        for unit in [0, (3 << 56) | (124 << 32), NANOJOULES + 1] {
            let other = GpuEnergy::decode(&good, unit, CHANNEL, CLOCK, at(SECOND));
            assert!(failed(other).is_none());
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
        assert_eq!(first.watts(&last), Err(Reason::READ_FAILED));
        last.layout[0] -= 1;
        last.timebase.denom += 1;
        assert_eq!(first.watts(&last), Err(Reason::READ_FAILED));
    }

    const CHIP: [[u64; 2]; 4] = [[5, 10], [5, 11], [5, 12], [5, 13]];

    // CPU, GPU, Neural Engine and package in nanojoules. macOS writes no
    // publication time for these counters.
    fn chip_elements(totals: [u64; 4]) -> [[u8; ELEMENT_BYTES]; 4] {
        std::array::from_fn(|n| {
            let mut raw = element(0, totals[n]);
            raw[..8].copy_from_slice(&CHIP[n][0].to_le_bytes());
            raw[8..16].copy_from_slice(&CHIP[n][1].to_le_bytes());
            raw
        })
    }

    fn chip(observed: u64, totals: [u64; 4]) -> ChipEnergy {
        let decoded = ChipEnergy::decode(&chip_elements(totals), CHIP, CLOCK, at(observed));
        failed(decoded).unwrap()
    }

    // One second in which the counters gain these milliwatt seconds.
    fn chip_watts(gained: [u64; 4], gpu_power: f64) -> Result<[f64; 3], Reason> {
        let start = [7 << 50, 3, 0, 9 << 40];
        let end = std::array::from_fn(|n| start[n] + gained[n] * 1_000_000);
        let (power, elapsed) = chip(SECOND, start).watts(&chip(2 * SECOND, end), gpu_power)?;
        assert_eq!(elapsed, Duration::from_secs(1));
        Ok([power.cpu, power.ane, power.package])
    }

    #[test]
    fn chip_power_is_energy_over_the_time_between_the_two_reads() {
        let watts = chip_watts([6500, 2000, 1250, 11_000], 2.0);
        assert_eq!(watts, Ok([6.5, 1.25, 11.0]));
        // An idle Neural Engine reads zero while the others move.
        let idle = chip_watts([40, 0, 0, 90], 0.0);
        assert_eq!(idle, Ok([0.04, 0.0, 0.09]));
        let half = [SECOND + 18_000_000, SECOND + 36_000_000].map(|end| {
            let last = chip(end, [3_000_000_000, 0, 0, 6_000_000_000]);
            chip(SECOND, [0; 4]).watts(&last, 0.0).ok().unwrap().0.cpu
        });
        assert_eq!(half, [4.0, 2.0]);
    }

    #[test]
    fn a_frozen_cpu_or_package_counter_is_not_a_zero() {
        assert_eq!(chip_watts([0; 4], 0.0), Err(Reason::READ_FAILED));
        assert_eq!(chip_watts([0, 100, 0, 900], 0.1), Err(Reason::READ_FAILED));
        assert_eq!(chip_watts([300, 100, 0, 0], 0.1), Err(Reason::READ_FAILED));
        assert_eq!(chip_watts([300, 0, 0, 9000], 4.0), Err(Reason::READ_FAILED));
    }

    #[test]
    fn chip_power_requires_the_known_gpu_counter_to_agree() {
        // A burst at the edge of the window can reach one counter only.
        for (gpu, known) in [
            (9300, 9.4),
            (0, 0.45),
            (660, 0.0),
            (10_000, 13.9),
            (13_900, 10.0),
        ] {
            assert!(chip_watts([6000, gpu, 0, 30_000], known).is_ok());
        }
        // Another counter in its place, or millijoules read as nanojoules.
        for (gpu, known) in [
            (6000, 0.07),
            (9, 9.0),
            (10_000, 14.1),
            (14_100, 10.0),
            (670, 0.0),
        ] {
            assert_eq!(
                chip_watts([6000, gpu, 0, 30_000], known),
                Err(Reason::READ_FAILED)
            );
        }
        assert_eq!(
            chip_watts([6000, 0, 0, 30_000], f64::NAN),
            Err(Reason::READ_FAILED)
        );
    }

    #[test]
    fn package_power_must_be_possible_for_the_chip() {
        let watts = |cpu: u64, package: u64| {
            let end = chip(2 * SECOND, [cpu, 0, 0, package]);
            chip(SECOND, [0; 4]).watts(&end, 0.0).err()
        };
        // In nanojoules over one second, so 1,000,000 are 1 mW.
        assert_eq!(watts(5_000_000, 10_000_000), None);
        assert_eq!(watts(100_000_000_000, 200_000_000_000), None);
        // Millijoules read as nanojoules while the GPU is idle.
        assert_eq!(watts(6_500, 11_000), Some(Reason::OUT_OF_RANGE));
        assert_eq!(watts(5_000_000, 9_999_999), Some(Reason::OUT_OF_RANGE));
        // A counter that stood still for a minute and then caught up.
        assert_eq!(
            watts(600_000_000_000, 720_000_000_000),
            Some(Reason::OUT_OF_RANGE)
        );
        assert_eq!(
            watts(100_000_000_000, 200_000_000_001),
            Some(Reason::OUT_OF_RANGE)
        );
    }

    #[test]
    fn package_power_covers_its_parts() {
        assert!(chip_watts([6000, 5000, 1000, 11_600], 5.0).is_ok());
        assert_eq!(
            chip_watts([6000, 5000, 1000, 11_400], 5.0),
            Err(Reason::READ_FAILED)
        );
        assert_eq!(
            chip_watts([6000, 0, 0, 5999], 0.0),
            Err(Reason::READ_FAILED)
        );
    }

    #[test]
    fn chip_energy_rejects_bad_intervals_resets_and_other_counters() {
        let first = chip(SECOND, [500; 4]);
        for end in [SECOND, SECOND + 11_999_999, SECOND + 240_000_001] {
            let refused = first.watts(&chip(end, [900; 4]), 0.0).err();
            assert_eq!(refused, Some(Reason::NO_WINDOW));
        }
        let backwards = chip(2 * SECOND, [500; 4]).watts(&chip(SECOND, [900; 4]), 0.0);
        assert_eq!(backwards.err(), Some(Reason::NO_WINDOW));
        for n in 0..4 {
            let mut reset = [9_000_000; 4];
            reset[n] = 499;
            let refused = first.watts(&chip(2 * SECOND, reset), 0.0).err();
            assert_eq!(refused, Some(Reason::READ_FAILED));

            let decode = |raw: &_| failed(ChipEnergy::decode(raw, CHIP, CLOCK, at(SECOND)));
            let good = chip_elements([5; 4]);
            assert!(decode(&good).is_some());
            for offset in [0, 8, 16, 17, 20, 22, 40, 63] {
                let mut bad = good;
                bad[n][offset] += 1;
                assert!(decode(&bad).is_none());
            }
            let mut sentinel = [5; 4];
            sentinel[n] = 1 << 63;
            assert!(decode(&chip_elements(sentinel)).is_none());
        }
    }

    #[test]
    fn a_read_of_the_chip_counters_that_took_long_gives_no_value() {
        let raw = chip_elements([5_000_000_000, 0, 0, 9_000_000_000]);
        let decode = |ticks| {
            let end = 2 * SECOND;
            let begin = end - ticks;
            ChipEnergy::decode(&raw, CHIP, CLOCK, Span { begin, end })
        };
        // 20 ms. The window ends with the read, not with its begin.
        let last = failed(decode(480_000)).unwrap();
        let (power, elapsed) = chip(SECOND, [0; 4]).watts(&last, 0.0).ok().unwrap();
        assert_eq!((power.package, elapsed), (9.0, Duration::from_secs(1)));
        assert_eq!(decode(480_001).err(), Some(Reason::NO_WINDOW));
    }

    #[test]
    fn chip_counters_of_two_drivers_never_give_a_number() {
        let first = chip(SECOND, [0; 4]);
        let raw = chip_elements([6_000_000_000, 0, 0, 9_000_000_000]);
        let watts = |raw: &_, channels, clock| {
            let last = failed(ChipEnergy::decode(raw, channels, clock, at(2 * SECOND))).unwrap();
            first.watts(&last, 0.0).map(|(power, _)| power.package)
        };
        assert_eq!(watts(&raw, CHIP, CLOCK), Ok(9.0));
        // The numbers fit, but one counter now belongs to a driver that started later.
        for n in 0..4 {
            let (mut raw, mut channels) = (raw, CHIP);
            raw[n][0] += 1;
            channels[n][0] += 1;
            assert_eq!(watts(&raw, channels, CLOCK), Err(Reason::READ_FAILED));
        }
        let mut clock = CLOCK;
        clock.numer += 1;
        assert_eq!(watts(&raw, CHIP, clock), Err(Reason::READ_FAILED));
    }
}
