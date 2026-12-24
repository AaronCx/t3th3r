//! Decoding for a single Apple GPU performance-state channel. The element
//! layout and time units come from XNU's IOKit/IOReportTypes.h.

use crate::report::{ELEMENT_BYTES, Span, Timebase, identity, word};
use std::time::Duration;
use t3th3r_proto::v2::Reason;

pub(crate) const STATE_COUNT: usize = 16;
// Only the complete, verified GPUPH layout. A shorter list could omit active states.
const LABELS: [&str; STATE_COUNT] = [
    "OFF", "P1", "P2", "P3", "P4", "P5", "P6", "P7", "P8", "P9", "P10", "P11", "P12", "P13", "P14",
    "P15",
];
const TIME: u64 = 1 << 56;
const MACH_TICKS: u64 = TIME | (1 << 48);
const TICKS_24_MHZ: u64 = TIME | (121 << 32) | (1 << 31) | 24;
const TICKS_1_GHZ: u64 = TIME | (118 << 32) | 1;

#[derive(Clone, Copy, Default)]
struct State {
    id: u64,
    timestamp: u64,
    ticks: u64,
}

pub(crate) struct Frame {
    // Only used to reject changes of channel, provider or layout within a pair.
    identity: [u8; 22],
    unit: u64,
    timebase: Timebase,
    observed: u64,
    newest: u64,
    states: [State; STATE_COUNT],
}

impl Frame {
    pub fn decode(
        raw: &[u8],
        unit: u64,
        timebase: Timebase,
        read: Span,
        label_matches: impl FnMut(usize, &str) -> bool,
    ) -> Result<Self, Reason> {
        let frame = Self::parse(raw, unit, timebase, read.end, label_matches);
        let frame = frame.ok_or(Reason::READ_FAILED)?;
        // IOStateReporter refreshes the current state. States not visited
        // since the previous sample can keep their earlier timestamps.
        timebase.fresh(read, frame.newest)?;
        Ok(frame)
    }

    fn parse(
        raw: &[u8],
        unit: u64,
        timebase: Timebase,
        observed: u64,
        mut label_matches: impl FnMut(usize, &str) -> bool,
    ) -> Option<Self> {
        if !matches!(unit, MACH_TICKS | TICKS_24_MHZ | TICKS_1_GHZ) {
            return None;
        }
        let identity = identity(raw, 2, STATE_COUNT)?;
        let mut states = [State::default(); STATE_COUNT];
        let mut newest = 0;
        let mut remaining = raw;
        for (index, expected) in LABELS.iter().enumerate() {
            let (element, tail) = remaining.split_first_chunk::<ELEMENT_BYTES>()?;
            remaining = tail;
            if element[..22] != identity
                || usize::from(u16::from_le_bytes([element[22], element[23]])) != index
                || !label_matches(index, expected)
            {
                return None;
            }
            let timestamp = word(element, 24)?;
            let id = word(element, 32)?;
            let ticks = word(element, 48)?;
            if timestamp > observed
                || ticks > i64::MAX as u64
                || (ticks != 0 && timestamp == 0)
                || states[..index].iter().any(|state| state.id == id)
            {
                return None;
            }
            newest = newest.max(timestamp);
            states[index] = State {
                id,
                timestamp,
                ticks,
            };
        }
        Some(Self {
            identity,
            unit,
            timebase,
            observed,
            newest,
            states,
        })
    }

    fn accounted(&self, total: u64) -> Option<Duration> {
        match self.unit {
            MACH_TICKS => self.timebase.duration(total),
            TICKS_24_MHZ => Timebase {
                numer: 125,
                denom: 3,
            }
            .duration(total),
            TICKS_1_GHZ => Some(Duration::from_nanos(total)),
            _ => None,
        }
    }

    pub fn percent(&self, end: &Self) -> Result<(f64, Duration), Reason> {
        if self.identity != end.identity || self.unit != end.unit || self.timebase != end.timebase {
            return Err(Reason::READ_FAILED);
        }
        let elapsed = self.timebase.window(self.observed, end.observed)?;
        let percent = self.active(end, elapsed).ok_or(Reason::READ_FAILED)?;
        Ok((percent, elapsed))
    }

    fn active(&self, end: &Self, elapsed: Duration) -> Option<f64> {
        let reported = self
            .timebase
            .duration(end.newest.checked_sub(self.newest)?)?;
        let mut updates = [(0, 0); STATE_COUNT];
        let mut active = 0u64;
        for (i, (old, new)) in self.states.iter().zip(&end.states).enumerate() {
            let delta = new.ticks.checked_sub(old.ticks)?;
            if old.id != new.id
                || new.timestamp < old.timestamp
                || (delta != 0 && new.timestamp <= self.newest)
            {
                return None;
            }
            updates[i] = (new.timestamp, delta);
            if i != 0 {
                active = active.checked_add(delta)?;
            }
        }
        // Residency can use a different clock from the Mach sample times.
        // Incomplete or duplicated accounting must not look like a valid rate.
        // Sort by update time. The states updated by each cutoff cannot
        // have accumulated more time than has passed since the start.
        updates.sort_unstable();
        let tolerance = elapsed / 50;
        let mut total = 0u64;
        for (at, delta) in updates {
            if delta == 0 {
                continue;
            }
            total = total.checked_add(delta)?;
            let until_update = self.timebase.duration(at.checked_sub(self.newest)?)?;
            if self.accounted(total)? > until_update + tolerance {
                return None;
            }
        }
        let accounted = self.accounted(total)?;
        if total == 0
            || accounted.abs_diff(elapsed) > tolerance
            || accounted.abs_diff(reported) > tolerance
        {
            return None;
        }
        Some(100.0 * active as f64 / total as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: Timebase = Timebase { numer: 1, denom: 1 };
    const SECOND: u64 = 1_000_000_000;
    const NAMES: [&str; 3] = ["OFF", "P1", "P2"];

    fn elements(time: u64, counts: &[u64]) -> Vec<u8> {
        let mut padded = [0; STATE_COUNT];
        padded[..counts.len()].copy_from_slice(counts);
        variable_elements(time, &padded)
    }

    fn variable_elements(time: u64, counts: &[u64]) -> Vec<u8> {
        let mut raw = Vec::with_capacity(counts.len() * ELEMENT_BYTES);
        for (i, ticks) in counts.iter().enumerate() {
            let mut element = [0; ELEMENT_BYTES];
            element[16] = 2;
            element[20..22].copy_from_slice(&(counts.len() as u16).to_le_bytes());
            element[22..24].copy_from_slice(&(i as u16).to_le_bytes());
            element[24..32].copy_from_slice(&time.to_le_bytes());
            element[32..40].copy_from_slice(&(100 + i as u64).to_le_bytes());
            element[48..56].copy_from_slice(&ticks.to_le_bytes());
            raw.extend_from_slice(&element);
        }
        raw
    }

    fn at(time: u64) -> Span {
        Span {
            begin: time,
            end: time,
        }
    }

    /// None is a failure and never just a late read.
    fn read(raw: &[u8], unit: u64, observed: u64, names: &[&str]) -> Option<Frame> {
        let frame = Frame::decode(raw, unit, NS, at(observed), |i, expected| {
            if i < 3 {
                names.get(i) == Some(&expected)
            } else {
                expected == format!("P{i}")
            }
        });
        let failed = |reason| assert_eq!(reason, Reason::READ_FAILED);
        frame.map_err(failed).ok()
    }

    fn frame(time: u64, counts: &[u64]) -> Frame {
        read(&elements(time, counts), TICKS_24_MHZ, time, &NAMES).unwrap()
    }

    #[test]
    fn percent_counts_residency_without_frequency_weighting() {
        let start = frame(SECOND, &[10, 20, 30]);
        for (deltas, expected) in [
            ([24, 0, 0], 0.0),
            ([18, 2, 4], 25.0),
            ([0, 24, 0], 100.0),
            ([0, 0, 24], 100.0),
        ] {
            let counts =
                std::array::from_fn::<_, 3, _>(|i| (i as u64 + 1) * 10 + deltas[i] * 1_000_000);
            let end = frame(2 * SECOND, &counts);
            assert_eq!(start.percent(&end), Ok((expected, Duration::from_secs(1))));
        }
    }

    #[test]
    fn validates_clock_scales_and_total_ticks() {
        for unit in [MACH_TICKS, TICKS_1_GHZ] {
            let a = read(&elements(SECOND, &[0; 3]), unit, SECOND, &NAMES).unwrap();
            let b = read(
                &elements(2 * SECOND, &[0, SECOND, 0]),
                unit,
                2 * SECOND,
                &NAMES,
            )
            .unwrap();
            assert_eq!(a.percent(&b).unwrap().0, 100.0);
        }
        assert_eq!(
            Timebase {
                numer: 125,
                denom: 3
            }
            .duration(24_000_000),
            Some(Duration::from_secs(1))
        );
        for (numer, denom) in [(0, 1), (1, 0), (u32::MAX, 1)] {
            assert!(Timebase { numer, denom }.duration(u64::MAX).is_none());
        }
        let a = frame(SECOND, &[0; 3]);
        for delta in [0, 23_519_999, 24_480_001, 48_000_000, SECOND] {
            let end = frame(2 * SECOND, &[delta, 0, 0]);
            assert_eq!(a.percent(&end), Err(Reason::READ_FAILED));
        }
        for delta in [23_520_000, 24_480_000] {
            assert!(a.percent(&frame(2 * SECOND, &[delta, 0, 0])).is_ok());
        }
    }

    #[test]
    fn exact_length_is_required_before_decoding_states() {
        let valid = elements(SECOND, &[1, 2, 3]);
        assert!(read(&valid, TICKS_24_MHZ, SECOND, &NAMES).is_some());
        for size in 1..=ELEMENT_BYTES {
            let short = &valid[..valid.len() - size];
            let mut extra = valid.clone();
            extra.resize(valid.len() + size, 0);
            for raw in [short, extra.as_slice()] {
                let frame = Frame::decode(raw, TICKS_24_MHZ, NS, at(SECOND), |_, _| {
                    panic!("a malformed length must be rejected before querying a state name")
                });
                assert_eq!(frame.err(), Some(Reason::READ_FAILED));
            }
        }
    }

    #[test]
    fn rejects_malformed_missing_duplicate_or_ambiguous_states() {
        let valid = elements(SECOND, &[10, 20, 30]);
        let parse = |raw: &[u8]| read(raw, TICKS_24_MHZ, SECOND, &NAMES);
        for names in [
            ["IDLE", "P1", "P2"],
            ["OFF", "P0", "P1"],
            ["OFF", "P1", "P1"],
            ["OFF", "P1", "OFF"],
            ["OFF", "P1", "P3"],
            ["OFF", "P1", "P2\0x"],
        ] {
            assert!(read(&valid, TICKS_24_MHZ, SECOND, &names).is_none());
        }
        assert!(read(&valid, 0, SECOND, &NAMES).is_none());
        for bad in [
            vec![],
            variable_elements(SECOND, &[0]),
            variable_elements(SECOND, &[0; STATE_COUNT - 1]),
            valid[..191].to_vec(),
            valid[..128].to_vec(),
            variable_elements(SECOND, &[0; STATE_COUNT + 1]),
        ] {
            assert!(parse(&bad).is_none());
        }
        for (index, value) in [(17, &[1u8][..]), (18, &[255u8, 255][..])] {
            let mut bad = valid.clone();
            for offset in (index..bad.len()).step_by(ELEMENT_BYTES) {
                bad[offset..offset + value.len()].copy_from_slice(value);
            }
            assert!(parse(&bad).is_none());
        }
        for (index, byte) in [(16, 1), (20, 2), (64, 9), (86, 0), (96, 100), (55, 128)] {
            let mut bad = valid.clone();
            bad[index] = byte;
            assert!(parse(&bad).is_none());
        }
    }

    #[test]
    fn a_state_can_be_updated_during_the_read() {
        let raw = elements(2 * SECOND, &[24_000_000, 0, 0]);
        let read = Span {
            begin: SECOND,
            end: 2 * SECOND,
        };
        let end = Frame::decode(&raw, TICKS_24_MHZ, NS, read, |_, _| true);
        let percent = frame(SECOND, &[0; 3]).percent(&end.ok().unwrap());
        // The window ends with the read, not with its begin.
        assert_eq!(percent, Ok((0.0, Duration::from_secs(1))));
    }

    #[test]
    fn only_updated_states_require_fresh_timestamps() {
        let a = frame(SECOND, &[0; 3]);
        let mut bytes = elements(2 * SECOND, &[24_000_000, 0, 0]);
        for i in [1, 2] {
            let pos = i * ELEMENT_BYTES + 24;
            bytes[pos..pos + 8].copy_from_slice(&SECOND.to_le_bytes());
        }
        let b = read(&bytes, TICKS_24_MHZ, 2 * SECOND, &NAMES).unwrap();
        assert_eq!(a.percent(&b).unwrap().0, 0.0);
        for observed in [SECOND, 2 * SECOND + 20_000_001] {
            assert!(read(&bytes, TICKS_24_MHZ, observed, &NAMES).is_none());
        }
        let mut changed = b;
        changed.states[1].ticks = 1;
        assert_eq!(a.percent(&changed), Err(Reason::READ_FAILED));
    }

    #[test]
    fn rejects_impossible_early_updates_even_when_total_is_exact() {
        let mut a = frame(SECOND, &[0; 3]);
        a.states[1].timestamp -= 1;
        let mut b = frame(2 * SECOND, &[0, 24_000_000, 0]);
        b.states[1].timestamp = SECOND + 1_000_000;
        assert_eq!(a.percent(&b), Err(Reason::READ_FAILED));
        let mut b = frame(2 * SECOND, &[23_999_999, 1, 0]);
        b.states[1].timestamp = SECOND;
        assert_eq!(a.percent(&b), Err(Reason::READ_FAILED));

        // Each state fits alone, but both cannot have accrued half a
        // second each before the three-quarter-second point.
        let mut b = frame(2 * SECOND, &[0, 12_000_000, 12_000_000]);
        b.states[1].timestamp = SECOND + 3 * SECOND / 4;
        b.states[2].timestamp = SECOND + SECOND / 2;
        assert_eq!(a.percent(&b), Err(Reason::READ_FAILED));
        b.states[1].timestamp = 2 * SECOND;
        assert_eq!(a.percent(&b).unwrap().0, 100.0);
    }

    #[test]
    fn rejects_counter_resets_changes_and_discontinuities() {
        let a = frame(SECOND, &[1; 3]);
        let end = || frame(2 * SECOND, &[6_000_001, 18_000_001, 1]);
        assert!(a.percent(&end()).is_ok());
        for mutate in [
            |b: &mut Frame| b.identity[0] = 9,
            |b: &mut Frame| b.unit = MACH_TICKS,
            |b: &mut Frame| b.timebase.denom = 2,
            |b: &mut Frame| b.states[1].id += 10,
            |b: &mut Frame| b.states[2].ticks = 0,
            |b: &mut Frame| b.states[2].timestamp = SECOND - 1,
            |b: &mut Frame| b.newest = SECOND,
        ] {
            let mut b = end();
            mutate(&mut b);
            assert_eq!(a.percent(&b), Err(Reason::READ_FAILED));
        }
        for counts in [[1, 24_000_001, 0], [i64::MAX as u64; 3]] {
            let end = frame(2 * SECOND, &counts);
            assert_eq!(a.percent(&end), Err(Reason::READ_FAILED));
        }
        for observed in [SECOND, 11 * SECOND + 1] {
            let mut late = end();
            late.observed = observed;
            assert_eq!(a.percent(&late), Err(Reason::NO_WINDOW));
        }
    }
}
