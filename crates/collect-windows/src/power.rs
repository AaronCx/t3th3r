//! Processor power from the energy counters that Windows publishes itself.

use std::collections::BTreeMap;
use t3th3r_proto::v2::Reason;

/// The energy that one part of a processor has used, and the clock of that
/// count. Windows chooses the units so that their ratio is in milliwatts.
#[derive(Clone, Copy)]
pub(super) struct Energy {
    pub used: i64,
    pub clock: i64,
}

pub(super) type EnergyRows = Vec<(String, Option<Energy>)>;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ProcessorWatts {
    pub package: Result<f64, Reason>,
    pub cores: Result<f64, Reason>,
}

/// A part of a processor package that has its own energy counter.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Package,
    AllCores,
    Core(u32),
}

/// Reads the package number and the part from names such as
/// `RAPL_Package0_PKG`, `RAPL_Package0_PP0` and `RAPL_Package0_Core1_CORE`.
/// Other rows of a package, such as its memory, have no part here.
fn parse(name: &str) -> Option<(u32, Option<Part>)> {
    let name = name.to_ascii_lowercase();
    let (package, part) = name.strip_prefix("rapl_package")?.split_once('_')?;
    let core = || {
        let number = part.strip_prefix("core")?.strip_suffix("_core")?;
        Some(Part::Core(number.parse().ok()?))
    };
    let part = match part {
        "pkg" => Some(Part::Package),
        "pp0" => Some(Part::AllCores),
        _ => core(),
    };
    Some((package.parse().ok()?, part))
}

/// The wanted rows of every package that has any row at all.
type Packages = BTreeMap<u32, BTreeMap<Part, Energy>>;

fn select(rows: &EnergyRows, wanted: fn(Part) -> bool) -> Result<Packages, Reason> {
    let mut packages = Packages::new();
    for (name, energy) in rows {
        let Some((package, part)) = parse(name) else {
            continue;
        };
        let parts = packages.entry(package).or_default();
        if let Some(part) = part.filter(|&part| wanted(part))
            && parts
                .insert(part, energy.ok_or(Reason::INCOMPLETE)?)
                .is_some()
        {
            return Err(Reason::READ_FAILED);
        }
    }
    Ok(packages)
}

/// The average power between two refreshes, added over all processors.
pub(super) fn processor_watts(before: &EnergyRows, after: &EnergyRows) -> ProcessorWatts {
    let sum = |wanted| {
        let before = select(before, wanted)?;
        let after = select(after, wanted)?;
        // No processor has such a counter.
        if before
            .values()
            .chain(after.values())
            .all(BTreeMap::is_empty)
        {
            return Err(Reason::NOT_PRESENT);
        }
        // Without the same rows in both refreshes the sum would miss a part.
        if !before.keys().eq(after.keys()) {
            return Err(Reason::INCOMPLETE);
        }
        let mut milliwatts = 0.0;
        for (start, end) in before.values().zip(after.values()) {
            milliwatts += package_milliwatts(start, end)?;
        }
        Ok(milliwatts / 1000.0)
    };
    ProcessorWatts {
        package: sum(|part| part == Part::Package),
        cores: sum(|part| part != Part::Package),
    }
}

fn package_milliwatts(
    before: &BTreeMap<Part, Energy>,
    after: &BTreeMap<Part, Energy>,
) -> Result<f64, Reason> {
    if after.is_empty() || !before.keys().eq(after.keys()) {
        return Err(Reason::INCOMPLETE);
    }
    let mut milliwatts = 0.0;
    for ((part, start), end) in before.iter().zip(after.values()) {
        // One row for all cores already contains the single ones.
        if matches!(part, Part::Core(_)) && after.contains_key(&Part::AllCores) {
            continue;
        }
        let used = end.used.checked_sub(start.used);
        let elapsed = end.clock.checked_sub(start.clock);
        match (used, elapsed) {
            (Some(used @ 0..), Some(elapsed @ 1..)) => milliwatts += used as f64 / elapsed as f64,
            _ => return Err(Reason::READ_FAILED),
        }
    }
    // A running processor always uses energy. Zero means that its counters
    // stand still.
    if milliwatts > 0.0 {
        Ok(milliwatts)
    } else {
        Err(Reason::READ_FAILED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(clock: i64, rows: &[(&str, i64)]) -> EnergyRows {
        rows.iter()
            .map(|&(name, used)| (name.to_owned(), Some(Energy { used, clock })))
            .collect()
    }

    fn known(watts: ProcessorWatts) -> (Option<f64>, Option<f64>) {
        (watts.package.ok(), watts.cores.ok())
    }

    fn watts(before: &[(&str, i64)], after: &[(&str, i64)]) -> (Option<f64>, Option<f64>) {
        known(processor_watts(&rows(500, before), &rows(1_500, after)))
    }

    #[test]
    fn package_and_core_power_are_energy_over_time_in_watts() {
        let before = [
            ("RAPL_Package0_Core0_CORE", 7),
            ("RAPL_Package0_Core1_CORE", 100),
            ("RAPL_Package0_PKG", 1_000),
            ("_Total", 0),
        ];
        let after = [
            ("RAPL_Package0_Core0_CORE", 7 + 2_500_000),
            ("RAPL_Package0_Core1_CORE", 100),
            ("RAPL_Package0_PKG", 1_000 + 30_250_000),
            ("_Total", 0),
        ];
        // The clock advances by 1,000, so 1,000,000 units are 1,000 mW.
        assert_eq!(watts(&before, &after), (Some(30.25), Some(2.5)));
    }

    #[test]
    fn processors_add_up_and_one_row_for_all_cores_is_not_counted_twice() {
        let after = [
            ("rapl_package0_pkg", 40_000_000),
            ("rapl_package0_pp0", 20_000_000),
            ("rapl_package0_core0_core", 19_000_000),
            ("rapl_package0_pp1", 3_000_000),
            ("rapl_package0_dram", 5_000_000),
            ("rapl_package1_pkg", 10_000_000),
            ("rapl_package1_core0_core", 1_000_000),
            ("rapl_package1_core1_core", 1_500_000),
        ];
        let before = after.map(|(name, _)| (name, 0));
        assert_eq!(watts(&before, &after), (Some(50.0), Some(22.5)));
    }

    #[test]
    fn a_missing_or_invalid_row_makes_only_its_own_sum_unknown() {
        let before = [
            ("rapl_package0_core0_core", 0),
            ("rapl_package0_core1_core", 0),
            ("rapl_package0_pkg", 0),
        ];
        let after = before.map(|(name, _)| (name, 5_000_000));
        assert_eq!(watts(&before, &after), (Some(5.0), Some(10.0)));
        // A core that only one refresh contains.
        assert_eq!(watts(&before[1..], &after), (Some(5.0), None));
        assert_eq!(watts(&before, &after[1..]), (Some(5.0), None));
        // A package that only one refresh contains.
        assert_eq!(watts(&before[..2], &after), (None, Some(10.0)));
        assert_eq!(watts(&before, &after[..2]), (None, Some(10.0)));
        let mut unread = rows(1_500, &after);
        unread[0].1 = None;
        let watts = processor_watts(&rows(500, &before), &unread);
        assert_eq!(known(watts), (Some(5.0), None));
    }

    #[test]
    fn every_processor_must_be_part_of_both_sums() {
        let all = [
            ("rapl_package0_pkg", 40_000_000),
            ("rapl_package0_pp0", 20_000_000),
            ("rapl_package1_pkg", 30_000_000),
            ("rapl_package1_core0_core", 10_000_000),
            ("rapl_package1_dram", 1_000_000),
        ];
        let from_zero = |after: &[(&str, i64)]| {
            let before: Vec<_> = after.iter().map(|&(name, _)| (name, 0)).collect();
            watts(&before, after)
        };
        assert_eq!(from_zero(&all), (Some(70.0), Some(30.0)));
        let without = |name| {
            let rows: Vec<_> = all.into_iter().filter(|row| row.0 != name).collect();
            from_zero(&rows)
        };
        assert_eq!(without("rapl_package1_pkg"), (None, Some(30.0)));
        assert_eq!(without("rapl_package1_core0_core"), (Some(70.0), None));
        // Only the memory row shows that there is a second processor.
        assert_eq!(from_zero(&[all[0], all[1], all[4]]), (None, None));
        // The counters of one processor stand still.
        let still = |name| {
            let rows = all.map(|row| if row.0 == name { (name, 0) } else { row });
            from_zero(&rows)
        };
        assert_eq!(still("rapl_package1_pkg"), (None, Some(30.0)));
        assert_eq!(still("rapl_package0_pp0"), (Some(70.0), None));
    }

    #[test]
    fn counters_that_stand_still_or_run_backwards_are_not_power() {
        let row = |used| [("rapl_package0_pkg", used), ("rapl_package0_pp0", used)];
        // A running processor always uses energy.
        assert_eq!(watts(&row(9), &row(9)), (None, None));
        assert_eq!(watts(&row(9), &row(8)), (None, None));
        for clock in [500, 499] {
            let watts = processor_watts(&rows(500, &row(0)), &rows(clock, &row(5)));
            assert_eq!(known(watts), (None, None));
        }
        let wide = processor_watts(&rows(0, &row(i64::MIN)), &rows(1_000, &row(i64::MAX)));
        assert_eq!(known(wide), (None, None));
    }

    #[test]
    fn an_idle_core_may_use_no_energy_while_others_do() {
        let before = [
            ("rapl_package0_core0_core", 5),
            ("rapl_package0_core1_core", 5),
        ];
        let after = [
            ("rapl_package0_core0_core", 5),
            ("rapl_package0_core1_core", 1_000_005),
        ];
        assert_eq!(watts(&before, &after), (None, Some(1.0)));
    }

    #[test]
    fn other_meters_are_not_the_processor() {
        let after = [
            ("_Total", 9_000_000),
            ("rapl_package0_dram", 9_000_000),
            ("rapl_packagex_pkg", 9_000_000),
            ("rapl_package_pkg", 9_000_000),
            ("battery", 9_000_000),
            ("rapl_package0_corex_core", 9_000_000),
        ];
        let before = after.map(|(name, _)| (name, 0));
        assert_eq!(watts(&before, &after), (None, None));
        assert_eq!(watts(&[], &[]), (None, None));
    }

    #[test]
    fn a_repeated_name_is_ambiguous() {
        let before = [("rapl_package0_pkg", 0), ("rapl_package0_pkg", 0)];
        let after = before.map(|(name, _)| (name, 5_000_000));
        assert_eq!(watts(&before, &after), (None, None));
    }
    #[test]
    fn a_missing_value_says_why() {
        let reasons = |before: &EnergyRows, after: &EnergyRows| {
            let watts = processor_watts(before, after);
            (watts.package.unwrap_err(), watts.cores.unwrap_err())
        };
        let both = |reason: Reason| (reason.clone(), reason);
        let row = |used| [("rapl_package0_pkg", used), ("rapl_package0_pp0", used)];
        let (start, end) = (rows(500, &row(0)), rows(1_500, &row(5)));

        // A PC without energy meters, or with others only.
        let other = rows(500, &[("_Total", 0), ("rapl_package0_dram", 0)]);
        assert_eq!(reasons(&vec![], &vec![]), both(Reason::NOT_PRESENT));
        assert_eq!(reasons(&other, &other), both(Reason::NOT_PRESENT));
        // Rows that one refresh does not contain, or that have no value.
        assert_eq!(reasons(&start, &vec![]), both(Reason::INCOMPLETE));
        let mut unread = end.clone();
        unread.iter_mut().for_each(|row| row.1 = None);
        assert_eq!(reasons(&start, &unread), both(Reason::INCOMPLETE));
        // Rows that contradict each other or time.
        let twice = [end.clone(), end.clone()].concat();
        assert_eq!(reasons(&start, &twice), both(Reason::READ_FAILED));
        assert_eq!(reasons(&end, &start), both(Reason::READ_FAILED));
        assert_eq!(reasons(&start, &start), both(Reason::READ_FAILED));
    }
}
