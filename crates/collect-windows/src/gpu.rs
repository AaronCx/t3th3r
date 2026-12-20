use std::collections::{HashMap, HashSet};
use std::str::Split;

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
struct Adapter {
    luid_high: u32,
    luid_low: u32,
    physical_index: u32,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
struct Engine {
    adapter: Adapter,
    index: u32,
}

fn parse_luid_part(part: &str) -> Option<u32> {
    let hex = part
        .strip_prefix("0x")
        .or_else(|| part.strip_prefix("0X"))?;
    u32::from_str_radix(hex, 16).ok()
}

fn parse_adapter(parts: &mut Split<'_, char>) -> Option<Adapter> {
    if parts.next()? != "luid" {
        return None;
    }
    let luid_high = parse_luid_part(parts.next()?)?;
    let luid_low = parse_luid_part(parts.next()?)?;
    if parts.next()? != "phys" {
        return None;
    }
    let physical_index = parts.next()?.parse().ok()?;
    Some(Adapter {
        luid_high,
        luid_low,
        physical_index,
    })
}

fn parse_engine(name: &str) -> Option<(u32, Engine)> {
    let mut parts = name.split('_');
    if parts.next()? != "pid" {
        return None;
    }
    let process_id = parts.next()?.parse().ok()?;
    let adapter = parse_adapter(&mut parts)?;
    if parts.next()? != "eng" {
        return None;
    }
    let index = parts.next()?.parse().ok()?;
    if parts.next()? != "engtype" || parts.next()?.is_empty() {
        return None;
    }
    Some((process_id, Engine { adapter, index }))
}

pub(super) fn busiest_engine<'a>(
    readings: impl IntoIterator<Item = (&'a str, Option<f64>)>,
) -> Option<f64> {
    let mut contributions = HashSet::new();
    let mut engine_usage = HashMap::new();
    for (name, usage) in readings {
        if name == "_Total" {
            continue;
        }
        let (process_id, engine) = parse_engine(name)?;
        if !contributions.insert((process_id, engine)) {
            return None;
        }
        let usage = usage.filter(|usage| (0.0..=100.0).contains(usage))?;
        *engine_usage.entry(engine).or_insert(0.0) += usage;
    }
    // Processes share each engine. Different engines can run in parallel.
    // Allow only floating-point summation noise above 100 percentage points.
    const ROUNDING_EPSILON: f64 = 1e-9;
    engine_usage
        .into_values()
        .reduce(f64::max)
        .filter(|&usage| usage <= 100.0 + ROUNDING_EPSILON)
        .map(|usage| usage.min(100.0))
}

pub(super) fn dedicated_memory<'a>(
    readings: impl IntoIterator<Item = (&'a str, Option<i64>)>,
) -> Option<u64> {
    let mut adapters = HashSet::new();
    let mut total = 0_u64;
    for (name, bytes) in readings {
        let mut parts = name.split('_');
        let adapter = parse_adapter(&mut parts)?;
        if parts.next().is_some() || !adapters.insert(adapter) {
            return None;
        }
        total = total.checked_add(u64::try_from(bytes?).ok()?)?;
    }
    (!adapters.is_empty()).then_some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_combines_processes_on_one_engine_and_keeps_other_engines_separate() {
        let readings = [
            (
                "pid_1_luid_0x00000000_0x000000AA_phys_0_eng_0_engtype_3D",
                Some(20.0),
            ),
            (
                "pid_2_luid_0x00000000_0x000000aa_phys_0_eng_0_engtype_3D",
                Some(40.0),
            ),
            (
                "pid_1_luid_0x00000000_0x000000aa_phys_0_eng_1_engtype_Copy",
                Some(30.0),
            ),
            (
                "pid_1_luid_0x00000000_0x000000aa_phys_1_eng_0_engtype_3D",
                Some(50.0),
            ),
            (
                "pid_1_luid_0x00000001_0x000000aa_phys_0_eng_0_engtype_3D",
                Some(55.0),
            ),
        ];
        assert_eq!(busiest_engine(readings), Some(60.0));
    }

    #[test]
    fn load_rejects_duplicate_process_contributions_even_under_aliases() {
        let engine = "pid_1_luid_0x00000000_0x000000aa_phys_0_eng_0_engtype_Compute_0";
        for (alias, duplicate) in [
            ("identical", engine),
            (
                "numeric formatting",
                "pid_01_luid_0X0_0xAA_phys_00_eng_00_engtype_Compute_0",
            ),
            (
                "instance suffix",
                "pid_1_luid_0x00000000_0x000000aa_phys_0_eng_0_engtype_Compute_0#1",
            ),
            (
                "engine type",
                "pid_1_luid_0x00000000_0x000000aa_phys_0_eng_0_engtype_3D",
            ),
        ] {
            assert_eq!(
                busiest_engine([(engine, Some(20.0)), (duplicate, Some(40.0))]),
                None,
                "{alias}"
            );
        }
    }

    #[test]
    fn load_accepts_idle_but_rejects_partial_readings() {
        let engine = "pid_1_luid_0x00000000_0x00000001_phys_0_eng_0_engtype_Compute_0";
        let other = "pid_2_luid_0x00000000_0x00000001_phys_0_eng_0_engtype_Compute_0";
        assert_eq!(busiest_engine([(engine, Some(0.0))]), Some(0.0));
        for invalid in [None, Some(f64::NAN), Some(-2.0), Some(120.0)] {
            assert_eq!(
                busiest_engine([(engine, Some(40.0)), (other, invalid)]),
                None
            );
        }
        assert_eq!(busiest_engine([("_Total", Some(100.0))]), None);
        assert_eq!(
            busiest_engine([(engine, Some(40.0)), ("unknown", Some(75.0))]),
            None
        );
    }

    #[test]
    fn load_rejects_impossible_totals_beyond_rounding_noise() {
        let first = "pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D";
        let second = "pid_2_luid_0x0_0x1_phys_0_eng_0_engtype_3D";
        let sum = |other| busiest_engine([(first, Some(80.0)), (second, Some(other))]);
        assert_eq!(sum(20.0), Some(100.0));
        assert_eq!(sum(20.0 + 1e-12), Some(100.0));
        assert_eq!(sum(20.0 + 1e-6), None);
        assert_eq!(sum(60.0), None);
    }

    #[test]
    fn dedicated_memory_sums_distinct_physical_adapters_and_preserves_zero() {
        let adapter = "luid_0x00000000_0x00000001_phys_0";
        let linked_adapter = "luid_0x00000000_0x00000001_phys_1";
        let separate_adapter = "luid_0x00000000_0x00000002_phys_0";
        assert_eq!(dedicated_memory([(adapter, Some(0))]), Some(0));
        assert_eq!(
            dedicated_memory([
                (adapter, Some(4096)),
                (linked_adapter, Some(1024)),
                (separate_adapter, Some(2048)),
            ]),
            Some(7168)
        );
    }

    #[test]
    fn dedicated_memory_requires_complete_distinct_nonnegative_rows_without_overflow() {
        let adapter = "luid_0x00000000_0x00000001_phys_0";
        let other = "luid_0x00000000_0x00000002_phys_0";
        assert_eq!(dedicated_memory([]), None);
        assert_eq!(dedicated_memory([(adapter, Some(1)), (other, None)]), None);
        assert_eq!(dedicated_memory([(adapter, Some(-1))]), None);
        assert_eq!(
            dedicated_memory([(adapter, Some(1)), (adapter, Some(1))]),
            None
        );
        assert_eq!(
            dedicated_memory([(adapter, Some(1)), ("_Total", Some(1))]),
            None
        );
        assert_eq!(
            dedicated_memory([
                (adapter, Some(i64::MAX)),
                (other, Some(i64::MAX)),
                ("luid_0x00000000_0x00000003_phys_0", Some(2)),
            ]),
            None
        );
    }
}
