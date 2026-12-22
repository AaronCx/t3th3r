use crate::thermals::{Sensor, Thermals};
use std::collections::{HashMap, HashSet};
use std::str::Split;

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
struct Adapter {
    luid: u64,
    physical_index: u32,
}

pub(super) fn luid(high: u32, low: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

#[derive(Default)]
pub(super) struct Readings {
    pub capacity: Option<u64>,
    pub thermals: Thermals,
}

// A linked display adapter has one LUID and several physical devices. Keep
// the keys private to this sample. Only aggregate values enter the snapshot.
#[derive(Default)]
pub(super) struct Inventory {
    excluded: HashSet<u64>,
    devices: HashMap<Adapter, Readings>,
}

impl Inventory {
    pub(super) fn add(
        &mut self,
        luid: u64,
        flags: u32,
        count: impl FnOnce() -> Option<u32>,
        mut sample: impl FnMut(u32) -> Readings,
    ) -> Option<()> {
        // D3DKMT_ADAPTERTYPE. Render-only GPUs can have no display outputs.
        const RENDER: u32 = 1;
        const SOFTWARE: u32 = 1 << 2;
        // Neural processors, and graphics cards in a mode without graphics.
        const COMPUTE_ONLY: u32 = 1 << 11;
        const MAX_PHYSICAL: usize = 256;
        let key = |physical_index| Adapter {
            luid,
            physical_index,
        };
        if self.excluded.contains(&luid) || self.devices.contains_key(&key(0)) {
            return None;
        }
        if flags & (RENDER | SOFTWARE | COMPUTE_ONLY) != RENDER {
            self.excluded.insert(luid);
            return Some(());
        }
        let count = count()?;
        if count == 0 || count as usize > MAX_PHYSICAL - self.devices.len() {
            return None;
        }
        for index in 0..count {
            // Keep the physical scope even when a particular query failed.
            self.devices.insert(key(index), sample(index));
        }
        Some(())
    }

    // The performance counters also list excluded adapters, and can list some
    // that the adapter list leaves out.
    fn has_gpu(&self, luid: u64) -> bool {
        self.devices.contains_key(&Adapter {
            luid,
            physical_index: 0,
        })
    }

    pub(super) fn total(&self) -> Option<u64> {
        if self.devices.is_empty() {
            return None;
        }
        self.devices
            .values()
            .try_fold(0_u64, |sum, device| sum.checked_add(device.capacity?))
    }

    // A failed query could hide the hottest GPU, so it makes the maximum
    // unknown. A GPU without the sensor has nothing to hide. The fan and
    // temperature maxima are independent and can come from different GPUs.
    fn maximum(&self, field: impl Fn(Thermals) -> Sensor) -> Option<u32> {
        let mut highest = None;
        for device in self.devices.values() {
            match field(device.thermals) {
                Sensor::Unknown => return None,
                Sensor::Absent => {}
                Sensor::Reading(value) => highest = highest.max(Some(value)),
            }
        }
        highest
    }

    pub(super) fn temperature(&self) -> Option<f64> {
        self.maximum(|t| t.temperature_deci_c)
            .map(|tenths| f64::from(tenths) / 10.0)
    }

    pub(super) fn fan_speed(&self) -> Option<u64> {
        self.maximum(|t| t.fan_rpm).map(u64::from)
    }

    #[cfg(all(windows, test))]
    pub(super) fn has_hardware(&self) -> bool {
        !self.devices.is_empty()
    }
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
        luid: luid(luid_high, luid_low),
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
    // Some drivers leave the type empty. Only the index identifies an engine.
    if parts.next()? != "engtype" {
        return None;
    }
    parts.next()?;
    Some((process_id, Engine { adapter, index }))
}

/// How long one process has kept one GPU engine busy, and when that was read.
/// Both are in units of 100 ns.
#[derive(Clone, Copy)]
pub(super) struct EngineTime {
    pub running: i64,
    pub at: i64,
}

pub(super) type EngineTimes = Vec<(String, Option<EngineTime>)>;

/// The percentage of the time between two refreshes that each row was busy.
pub(super) fn engine_shares<'a>(
    before: &EngineTimes,
    after: &'a EngineTimes,
) -> Option<Vec<(&'a str, Option<f64>)>> {
    let earlier: HashMap<&str, Option<EngineTime>> = before
        .iter()
        .map(|(name, time)| (name.as_str(), *time))
        .collect();
    let started = before
        .iter()
        .filter_map(|(_, time)| Some(time.as_ref()?.at));
    let started = started.min()?;
    let share = |name: &str, now: EngineTime| {
        let then = match earlier.get(name) {
            Some(time) => Some((*time)?),
            None => None,
        };
        // A smaller total belongs to a new process that got the same number.
        let known = then.filter(|then| then.running <= now.running);
        let at = then.map_or(started, |then| then.at);
        let elapsed = now.at.checked_sub(at).filter(|&time| time > 0)?;
        let busy = match known {
            Some(then) => now.running.checked_sub(then.running)?,
            // The process began to use the GPU after the first refresh.
            None => Some(now.running).filter(|&busy| busy <= elapsed)?,
        };
        Some(busy as f64 / elapsed as f64 * 100.0)
    };
    Some(
        after
            .iter()
            .map(|(name, now)| (name.as_str(), now.and_then(|now| share(name, now))))
            .collect(),
    )
}

pub(super) fn busiest_engine<'a>(
    inventory: &Inventory,
    readings: impl IntoIterator<Item = (&'a str, Option<f64>)>,
) -> Option<f64> {
    let mut contributions = HashSet::new();
    let mut engine_usage = HashMap::new();
    let mut adapters = HashSet::new();
    for (name, usage) in readings {
        if name == "_Total" {
            continue;
        }
        let (process_id, engine) = parse_engine(name)?;
        if !inventory.has_gpu(engine.adapter.luid) {
            continue;
        }
        inventory.devices.get(&engine.adapter)?;
        adapters.insert(engine.adapter);
        if !contributions.insert((process_id, engine)) {
            return None;
        }
        let usage = usage.filter(|usage| usage.is_finite() && *usage >= 0.0)?;
        *engine_usage.entry(engine).or_insert(0.0) += usage;
    }
    if adapters.len() != inventory.devices.len() {
        return None;
    }
    // Processes share each engine. Different engines can run in parallel.
    // Windows books work when it ends, so a busy engine can pass 100% for one
    // window. By default it resets a GPU after two seconds without progress.
    // Work of that length ending in a one-second window is the credible limit.
    const LONGEST_CREDIBLE: f64 = 300.0;
    engine_usage
        .into_values()
        .reduce(f64::max)
        .filter(|&usage| usage <= LONGEST_CREDIBLE)
        .map(|usage| usage.min(100.0))
}

pub(super) fn dedicated_memory<'a>(
    inventory: &Inventory,
    readings: impl IntoIterator<Item = (&'a str, Option<i64>)>,
) -> Option<u64> {
    let mut adapters = HashSet::new();
    let mut total = 0_u64;
    for (name, bytes) in readings {
        let mut parts = name.split('_');
        let adapter = parse_adapter(&mut parts)?;
        if !inventory.has_gpu(adapter.luid) {
            continue;
        }
        if parts.next().is_some() || !adapters.insert(adapter) {
            return None;
        }
        let capacity = inventory.devices.get(&adapter)?.capacity;
        let used = u64::try_from(bytes?).ok()?;
        if capacity.is_some_and(|limit| used > limit) {
            return None;
        }
        total = total.checked_add(used)?;
    }
    (!adapters.is_empty() && adapters.len() == inventory.devices.len()).then_some(total)
}

#[cfg(test)]
mod tests {
    use super::Sensor::{Absent, Reading, Unknown};
    use super::*;

    fn memory(capacity: Option<u64>) -> Readings {
        Readings {
            capacity,
            ..Readings::default()
        }
    }

    fn inventory(groups: &[(u64, u32)]) -> Inventory {
        let mut result = Inventory::default();
        for &(id, count) in groups {
            result
                .add(id, 1, || Some(count), |_| Readings::default())
                .unwrap();
        }
        result
    }

    fn sensors(readings: &[(Sensor, Sensor)]) -> Inventory {
        let mut result = Inventory::default();
        for (id, &(temperature_deci_c, fan_rpm)) in (1..).zip(readings) {
            let thermals = Thermals {
                temperature_deci_c,
                fan_rpm,
            };
            result
                .add(
                    id,
                    1,
                    || Some(1),
                    |_| Readings {
                        thermals,
                        ..Readings::default()
                    },
                )
                .unwrap();
        }
        result
    }

    #[test]
    fn the_two_sensor_maxima_can_come_from_different_gpus() {
        let scope = sensors(&[
            (Reading(657), Reading(1200)),
            (Reading(521), Reading(1500)),
            (Reading(400), Reading(0)),
        ]);
        assert_eq!(scope.temperature(), Some(65.7));
        assert_eq!(scope.fan_speed(), Some(1500));
    }

    #[test]
    fn a_gpu_without_a_sensor_does_not_hide_the_others() {
        // An integrated GPU without a fan beside a graphics card.
        let scope = sensors(&[(Reading(370), Absent), (Reading(327), Reading(0))]);
        assert_eq!(scope.temperature(), Some(37.0));
        assert_eq!(scope.fan_speed(), Some(0));
        let scope = sensors(&[(Absent, Absent), (Reading(571), Reading(701))]);
        assert_eq!(scope.temperature(), Some(57.1));
        assert_eq!(scope.fan_speed(), Some(701));
    }

    #[test]
    fn every_device_of_a_linked_adapter_counts_for_the_maxima() {
        let linked = |second: Sensor| {
            let mut scope = Inventory::default();
            scope
                .add(
                    9,
                    1,
                    || Some(2),
                    |index| Readings {
                        thermals: Thermals {
                            temperature_deci_c: [Reading(521), second][index as usize],
                            fan_rpm: Reading(900 + index),
                        },
                        ..Readings::default()
                    },
                )
                .unwrap();
            scope
        };
        assert_eq!(linked(Reading(657)).temperature(), Some(65.7));
        assert_eq!(linked(Unknown).temperature(), None);
        assert_eq!(linked(Unknown).fan_speed(), Some(901));
    }

    #[test]
    fn a_failed_sensor_hides_only_its_own_maximum() {
        let scope = sensors(&[(Reading(657), Unknown), (Reading(521), Reading(1500))]);
        assert_eq!(scope.temperature(), Some(65.7));
        assert_eq!(scope.fan_speed(), None);
        let scope = sensors(&[(Unknown, Reading(900)), (Reading(521), Reading(1200))]);
        assert_eq!(scope.temperature(), None);
        assert_eq!(scope.fan_speed(), Some(1200));
    }

    #[test]
    fn no_sensor_at_all_is_not_a_zero_reading() {
        for scope in [
            sensors(&[]),
            sensors(&[(Absent, Absent)]),
            sensors(&[(Absent, Absent), (Absent, Absent)]),
        ] {
            assert_eq!(scope.temperature(), None);
            assert_eq!(scope.fan_speed(), None);
        }
    }

    #[test]
    fn excluded_adapters_are_never_sampled_for_sensors() {
        let mut scope = Inventory::default();
        scope
            .add(4, 5, || panic!("software"), |_| panic!("software"))
            .unwrap();
        assert_eq!(scope.temperature(), None);
        assert_eq!(scope.fan_speed(), None);
    }

    #[test]
    fn linked_capacity_counts_each_node_once_and_checks_each_usage() {
        let mut scope = Inventory::default();
        scope
            .add(
                luid(0xffff_ffff, 7),
                3,
                || Some(2),
                |i| memory(Some([0, 1 << 34][i as usize])),
            )
            .unwrap();
        scope.add(2, 1, || Some(1), |_| memory(Some(128))).unwrap();
        assert_eq!(scope.total(), Some((1 << 34) + 128));
        let a = "luid_0xFFFFFFFF_0x7_phys_0";
        let b = "luid_0xffffffff_0x7_phys_1";
        let c = "luid_0x0_0x02_phys_0";
        let sample =
            |used| dedicated_memory(&scope, [(a, Some(used)), (b, Some(8)), (c, Some(16))]);
        assert_eq!(sample(0), Some(24));
        assert_eq!(sample(1), None); // Over the first node's limit, even if the sum fits.
        assert_eq!(dedicated_memory(&scope, [(a, Some(0)), (c, Some(0))]), None);
        assert_eq!(dedicated_memory(&scope, [(a, Some(0)), (b, Some(0))]), None);
        assert!(scope.add(2, 1, || Some(1), |_| memory(Some(128))).is_none());
    }

    #[test]
    fn a_neural_processor_is_not_a_gpu() {
        const RENDER_AND_COMPUTE_ONLY: u32 = 1 | 1 << 11;
        let mut scope = inventory(&[(1, 1)]);
        scope
            .add(
                2,
                RENDER_AND_COMPUTE_ONLY,
                || panic!("excluded"),
                |_| panic!("excluded"),
            )
            .unwrap();
        let rows = [
            ("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D", Some(5.0)),
            (
                "pid_1_luid_0x0_0x2_phys_0_eng_0_engtype_Compute",
                Some(90.0),
            ),
        ];
        assert_eq!(busiest_engine(&scope, rows), Some(5.0));
    }

    #[test]
    fn software_and_display_only_devices_are_excluded_before_sampling() {
        let mut scope = Inventory::default();
        for (id, flags) in [(1, 5), (2, 2)] {
            scope
                .add(id, flags, || panic!("excluded"), |_| panic!("excluded"))
                .unwrap();
        }
        assert_eq!(scope.total(), None);
        assert_eq!(
            dedicated_memory(&scope, [("luid_0x0_0x1_phys_0", Some(1))]),
            None
        );
        scope.add(3, 1, || Some(1), |_| memory(Some(0))).unwrap();
        assert_eq!(scope.total(), Some(0));
        assert_eq!(
            dedicated_memory(
                &scope,
                [
                    ("luid_0x0_0x1_phys_0", Some(9)),
                    ("luid_0x0_0x2_phys_0", None),
                    ("luid_0x0_0x3_phys_0", Some(0))
                ]
            ),
            Some(0)
        );
        assert_eq!(
            busiest_engine(
                &scope,
                [
                    ("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D", Some(95.0)),
                    ("pid_1_luid_0x0_0x3_phys_0_eng_0_engtype_3D", Some(10.0))
                ]
            ),
            Some(10.0)
        );
        assert_eq!(
            busiest_engine(
                &scope,
                [("pid_1_luid_0x0_0x3_phys_1_eng_0_engtype_3D", Some(10.0))]
            ),
            None
        );
    }

    #[test]
    fn incomplete_or_overflowing_capacity_does_not_become_a_partial_sum() {
        for count in [None, Some(0), Some(u32::MAX)] {
            assert!(
                Inventory::default()
                    .add(1, 1, || count, |_| panic!("unbounded count"))
                    .is_none()
            );
        }
        for other in [None, Some(u64::MAX)] {
            let mut scope = Inventory::default();
            scope
                .add(
                    1,
                    1,
                    || Some(2),
                    |i| memory(if i == 0 { Some(1) } else { other }),
                )
                .unwrap();
            assert_eq!(scope.total(), None);
            assert_eq!(
                dedicated_memory(
                    &scope,
                    [
                        ("luid_0x0_0x1_phys_0", Some(1)),
                        ("luid_0x0_0x1_phys_1", Some(2))
                    ]
                ),
                Some(3)
            );
            assert_eq!(
                busiest_engine(
                    &scope,
                    [("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D", Some(10.0))]
                ),
                None
            );
        }
    }

    #[test]
    fn an_engine_without_a_type_name_still_counts() {
        // Intel drivers leave the type of some engines empty.
        let scope = inventory(&[(0xe7c4, 1)]);
        let unnamed = "pid_10092_luid_0x00000000_0x0000E7C4_phys_0_eng_11_engtype_";
        let named = "pid_10092_luid_0x00000000_0x0000E7C4_phys_0_eng_0_engtype_3D";
        assert_eq!(
            busiest_engine(&scope, [(unnamed, Some(18.0)), (named, Some(4.0))]),
            Some(18.0)
        );
        // The field itself is still part of the format.
        for broken in [
            "pid_1_luid_0x0_0xE7C4_phys_0_eng_11",
            "pid_1_luid_0x0_0xE7C4_phys_0_eng_11_type_3D",
        ] {
            let rows = [(named, Some(4.0)), (broken, Some(18.0))];
            assert_eq!(busiest_engine(&scope, rows), None);
        }
    }

    #[test]
    fn an_adapter_outside_the_gpu_inventory_does_not_hide_the_gpus() {
        // The counters list neural processors, which the adapter list omits.
        let scope = inventory(&[(1, 1)]);
        assert_eq!(
            busiest_engine(
                &scope,
                [
                    ("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D", Some(30.0)),
                    (
                        "pid_1_luid_0x0_0x2_phys_0_eng_0_engtype_Compute",
                        Some(90.0)
                    ),
                    ("pid_1_luid_0x0_0x2_phys_0_eng_1_engtype_Compute", None),
                ]
            ),
            Some(30.0)
        );
        assert_eq!(
            dedicated_memory(
                &scope,
                [
                    ("luid_0x0_0x1_phys_0", Some(512)),
                    ("luid_0x0_0x2_phys_0", Some(64)),
                    ("luid_0x0_0x3_phys_0", None),
                ]
            ),
            Some(512)
        );
        // An unlisted device of a known linked adapter is a contradiction.
        let rows = [
            ("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D", Some(30.0)),
            ("pid_1_luid_0x0_0x1_phys_1_eng_0_engtype_3D", Some(30.0)),
        ];
        assert_eq!(busiest_engine(&scope, rows), None);
        let rows = [
            ("luid_0x0_0x1_phys_0", Some(1)),
            ("luid_0x0_0x1_phys_1", Some(1)),
        ];
        assert_eq!(dedicated_memory(&scope, rows), None);
    }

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
        assert_eq!(
            busiest_engine(&inventory(&[(0xaa, 2), (luid(1, 0xaa), 1)]), readings),
            Some(60.0)
        );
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
                busiest_engine(
                    &inventory(&[(0xaa, 1)]),
                    [(engine, Some(20.0)), (duplicate, Some(40.0))]
                ),
                None,
                "{alias}"
            );
        }
    }

    #[test]
    fn load_accepts_idle_but_rejects_partial_readings() {
        let engine = "pid_1_luid_0x00000000_0x00000001_phys_0_eng_0_engtype_Compute_0";
        let other = "pid_2_luid_0x00000000_0x00000001_phys_0_eng_0_engtype_Compute_0";
        assert_eq!(
            busiest_engine(&inventory(&[(1, 1)]), [(engine, Some(0.0))]),
            Some(0.0)
        );
        for invalid in [None, Some(f64::NAN), Some(f64::INFINITY), Some(-2.0)] {
            assert_eq!(
                busiest_engine(
                    &inventory(&[(1, 1)]),
                    [(engine, Some(40.0)), (other, invalid)]
                ),
                None
            );
        }
        assert_eq!(
            busiest_engine(&inventory(&[(1, 1)]), [("_Total", Some(100.0))]),
            None
        );
        assert_eq!(
            busiest_engine(
                &inventory(&[(1, 1)]),
                [(engine, Some(40.0)), ("unknown", Some(75.0))]
            ),
            None
        );
    }

    const SECOND: i64 = 10_000_000;

    fn times(at: i64, rows: &[(&str, i64)]) -> EngineTimes {
        rows.iter()
            .map(|&(name, running)| (name.to_owned(), Some(EngineTime { running, at })))
            .collect()
    }

    #[test]
    fn a_share_is_busy_time_over_elapsed_time() {
        let before = times(5 * SECOND, &[("a", 100), ("b", 7), ("ended", 3)]);
        let after = times(7 * SECOND, &[("b", 7), ("a", SECOND + 100)]);
        assert_eq!(
            engine_shares(&before, &after),
            Some(vec![("b", Some(0.0)), ("a", Some(50.0))])
        );
    }

    #[test]
    fn a_process_that_starts_in_the_window_counts_from_zero() {
        let before = times(SECOND, &[("a", 40), ("reused", 9 * SECOND)]);
        let after = times(
            2 * SECOND,
            &[("a", 40), ("new", SECOND / 4), ("reused", SECOND / 2)],
        );
        assert_eq!(
            engine_shares(&before, &after),
            Some(vec![
                ("a", Some(0.0)),
                ("new", Some(25.0)),
                ("reused", Some(50.0))
            ])
        );
    }

    #[test]
    fn a_new_row_cannot_have_worked_longer_than_the_window() {
        let before = times(SECOND, &[("a", 1), ("back", 15 * SECOND / 10)]);
        let after = times(
            2 * SECOND,
            &[
                ("full", SECOND),
                ("older", 24 * SECOND / 10),
                ("back", 149 * SECOND / 100),
            ],
        );
        assert_eq!(
            engine_shares(&before, &after),
            Some(vec![("full", Some(100.0)), ("older", None), ("back", None)])
        );
        // Work booked late can exceed the window if the first value is known.
        let after = times(2 * SECOND, &[("a", 1 + 13 * SECOND / 10)]);
        assert_eq!(
            engine_shares(&before, &after),
            Some(vec![("a", Some(130.0))])
        );
    }

    #[test]
    fn a_row_that_failed_in_either_refresh_has_no_share() {
        let good = |at| times(at, &[("a", 1), ("b", 1)]);
        for broken in 0..2 {
            let mut refreshes = [good(SECOND), good(2 * SECOND)];
            refreshes[broken][1].1 = None;
            assert_eq!(
                engine_shares(&refreshes[0], &refreshes[1]),
                Some(vec![("a", Some(0.0)), ("b", None)])
            );
        }
    }

    #[test]
    fn shares_need_a_first_refresh_and_elapsed_time() {
        let rows = |at| times(at, &[("a", 1)]);
        assert_eq!(engine_shares(&times(0, &[]), &rows(SECOND)), None);
        for (start, end) in [(SECOND, SECOND), (SECOND, 1), (i64::MIN, i64::MAX)] {
            assert_eq!(
                engine_shares(&rows(start), &rows(end)),
                Some(vec![("a", None)])
            );
        }
    }

    #[test]
    fn a_saturated_engine_reads_100_instead_of_disappearing() {
        let first = "pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D";
        let second = "pid_2_luid_0x0_0x1_phys_0_eng_0_engtype_3D";
        let sum =
            |a, b| busiest_engine(&inventory(&[(1, 1)]), [(first, Some(a)), (second, Some(b))]);
        assert_eq!(sum(80.0, 19.5), Some(99.5));
        assert_eq!(sum(80.0, 20.0), Some(100.0));
        // Measured on a graphics card that ran a language model.
        assert_eq!(sum(99.9, 0.142537), Some(100.0));
        // One process alone can pass 100, when long work ends in this window.
        assert_eq!(sum(120.0, 0.0), Some(100.0));
        assert_eq!(sum(200.0, 100.0), Some(100.0));
        // More than the longest work Windows allows is a broken counter.
        assert_eq!(sum(200.0, 100.1), None);
        assert_eq!(sum(1e12, 0.0), None);
    }

    #[test]
    fn dedicated_memory_sums_distinct_physical_adapters_and_preserves_zero() {
        let adapter = "luid_0x00000000_0x00000001_phys_0";
        let linked_adapter = "luid_0x00000000_0x00000001_phys_1";
        let separate_adapter = "luid_0x00000000_0x00000002_phys_0";
        assert_eq!(
            dedicated_memory(&inventory(&[(1, 1)]), [(adapter, Some(0))]),
            Some(0)
        );
        assert_eq!(
            dedicated_memory(
                &inventory(&[(1, 2), (2, 1)]),
                [
                    (adapter, Some(4096)),
                    (linked_adapter, Some(1024)),
                    (separate_adapter, Some(2048)),
                ]
            ),
            Some(7168)
        );
    }

    #[test]
    fn dedicated_memory_requires_complete_distinct_nonnegative_rows_without_overflow() {
        let adapter = "luid_0x00000000_0x00000001_phys_0";
        let other = "luid_0x00000000_0x00000002_phys_0";
        assert_eq!(dedicated_memory(&inventory(&[(1, 1)]), []), None);
        assert_eq!(
            dedicated_memory(
                &inventory(&[(1, 1), (2, 1)]),
                [(adapter, Some(1)), (other, None)]
            ),
            None
        );
        assert_eq!(
            dedicated_memory(&inventory(&[(1, 1)]), [(adapter, Some(-1))]),
            None
        );
        assert_eq!(
            dedicated_memory(
                &inventory(&[(1, 1)]),
                [(adapter, Some(1)), (adapter, Some(1))]
            ),
            None
        );
        assert_eq!(
            dedicated_memory(
                &inventory(&[(1, 1)]),
                [(adapter, Some(1)), ("_Total", Some(1))]
            ),
            None
        );
        assert_eq!(
            dedicated_memory(
                &inventory(&[(1, 1), (2, 1), (3, 1)]),
                [
                    (adapter, Some(i64::MAX)),
                    (other, Some(i64::MAX)),
                    ("luid_0x00000000_0x00000003_phys_0", Some(2)),
                ]
            ),
            None
        );
    }
}
