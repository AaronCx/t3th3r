use crate::thermals::Thermals;
use std::collections::{HashMap, HashSet};
use std::str::Split;
use std::time::Duration;
use t3th3r_proto::v2::{MAX_GPUS, Reason};

/// One physical device. A linked display adapter has one LUID and several of
/// them. LUIDs change at every restart, so keep them out of the snapshot.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct Adapter {
    pub luid: u64,
    pub physical_index: u32,
}

pub(super) fn luid(high: u32, low: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

/// A place on the PCI bus. WDDM and the key know no other PCI domain than 0.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Address {
    bus: u32,
    device: u32,
    function: u32,
}

impl Address {
    /// None if a number is too large for PCI, such as the one that an
    /// unanswered query leaves behind.
    pub(super) fn new(bus: u32, device: u32, function: u32) -> Option<Self> {
        (bus <= 0xff && device <= 0x1f && function <= 7).then_some(Self {
            bus,
            device,
            function,
        })
    }

    fn key(self, physical_index: u32) -> String {
        let Self {
            bus,
            device,
            function,
        } = self;
        let key = format!("0000:{bus:02x}:{device:02x}.{function:x}");
        match physical_index {
            0 => key,
            further => format!("{key}#{further}"),
        }
    }
}

/// What WDDM says about one physical device.
#[derive(Default)]
pub(super) struct Readings {
    /// The place of the whole adapter, also for a further device in it.
    pub address: Option<Address>,
    pub name: Option<String>,
    pub vendor: Option<u32>,
    pub capacity: Option<u64>,
    pub thermals: Thermals,
}

#[derive(Default)]
pub(super) struct Inventory {
    excluded: HashSet<u64>,
    devices: HashMap<Adapter, Readings>,
    /// Set if something that could be a GPU is missing here.
    pub partial: bool,
}

/// A GPU that has a key of its own.
pub(super) struct Listed<'a> {
    pub key: String,
    pub adapter: Adapter,
    pub device: &'a Readings,
}

/// One result for every GPU of the inventory.
pub(super) type PerGpu<T> = HashMap<Adapter, Result<T, Reason>>;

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

    /// The GPUs in the order of their keys, and how many the machine has. The
    /// number is unknown if a GPU is missing in the list.
    pub(super) fn listed(&self) -> (Vec<Listed<'_>>, Result<u64, Reason>) {
        // Two adapters at one address: the key would not say which one it is.
        let unique = |adapter: &Adapter, address| {
            !self
                .devices
                .iter()
                .any(|(other, device)| other.luid != adapter.luid && device.address == address)
        };
        let gpus = self.devices.iter().filter_map(|(&adapter, device)| {
            unique(&adapter, device.address).then_some(Listed {
                key: device.address?.key(adapter.physical_index),
                adapter,
                device,
            })
        });
        let mut gpus: Vec<_> = gpus.collect();
        gpus.sort_by(|a, b| a.key.cmp(&b.key));
        let complete = !self.partial && gpus.len() == self.devices.len() && gpus.len() <= MAX_GPUS;
        let count = complete.then_some(gpus.len() as u64);
        gpus.truncate(MAX_GPUS);
        (gpus, count.ok_or(Reason::INCOMPLETE))
    }
}

/// Sorts the rows of a counter by GPU. A row without an adapter could belong to
/// any of them.
fn by_gpu<R>(
    inventory: &Inventory,
    rows: impl IntoIterator<Item = Option<(Adapter, R)>>,
) -> Result<PerGpu<Vec<R>>, Reason> {
    let gpus = inventory.devices.keys();
    let mut gpus: PerGpu<Vec<R>> = gpus.map(|&adapter| (adapter, Ok(Vec::new()))).collect();
    for row in rows {
        let (adapter, row) = row.ok_or(Reason::INCOMPLETE)?;
        if let Some(rows) = gpus.get_mut(&adapter) {
            if let Ok(rows) = rows {
                rows.push(row);
            }
            continue;
        }
        // The performance counters also list excluded adapters, and can list
        // some that the adapter list leaves out. But a further device of a
        // known adapter contradicts what the inventory says about it.
        for (known, rows) in &mut gpus {
            if known.luid == adapter.luid {
                *rows = Err(Reason::INCOMPLETE);
            }
        }
    }
    for rows in gpus.values_mut() {
        if rows.as_ref().is_ok_and(Vec::is_empty) {
            *rows = Err(Reason::INCOMPLETE);
        }
    }
    Ok(gpus)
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
    window: Duration,
    readings: impl IntoIterator<Item = (&'a str, Option<f64>)>,
) -> Result<PerGpu<f64>, Reason> {
    let rows = readings.into_iter().filter(|(name, _)| *name != "_Total");
    let rows = rows.map(|(name, usage)| {
        let (process_id, engine) = parse_engine(name)?;
        Some((engine.adapter, (process_id, engine.index, usage)))
    });
    let gpus = by_gpu(inventory, rows)?.into_iter();
    Ok(gpus
        .map(|(adapter, rows)| (adapter, rows.and_then(|rows| busiest(rows, window))))
        .collect())
}

/// The load of the busiest engine of one GPU, from rows of process, engine and
/// percentage.
fn busiest(rows: Vec<(u32, u32, Option<f64>)>, window: Duration) -> Result<f64, Reason> {
    let mut contributions = HashSet::new();
    let mut engine_usage = HashMap::new();
    for (process_id, engine, usage) in rows {
        if !contributions.insert((process_id, engine)) {
            return Err(Reason::READ_FAILED);
        }
        let usage = usage.filter(|usage| usage.is_finite() && *usage >= 0.0);
        *engine_usage.entry(engine).or_insert(0.0) += usage.ok_or(Reason::INCOMPLETE)?;
    }
    // Processes share each engine. Different engines can run in parallel.
    // Windows books work when it ends, so a busy engine can pass 100% for one
    // window. By default it resets a GPU after two seconds without progress.
    // Work of that length ending in the window is the credible limit.
    const LONGEST_WORK: Duration = Duration::from_secs(2);
    let credible = (window + LONGEST_WORK).div_duration_f64(window) * 100.0;
    let busiest = engine_usage.into_values().reduce(f64::max);
    let busiest = busiest.ok_or(Reason::INCOMPLETE)?;
    if busiest > credible {
        return Err(Reason::OUT_OF_RANGE);
    }
    Ok(busiest.min(100.0))
}

pub(super) fn dedicated_memory<'a>(
    inventory: &Inventory,
    readings: impl IntoIterator<Item = (&'a str, Option<i64>)>,
) -> Result<PerGpu<u64>, Reason> {
    let rows = readings.into_iter().map(|(name, bytes)| {
        let mut parts = name.split('_');
        let adapter = parse_adapter(&mut parts)?;
        Some((adapter, bytes.filter(|_| parts.next().is_none())))
    });
    let gpus = by_gpu(inventory, rows)?.into_iter();
    let used = |adapter: &Adapter, rows: Vec<Option<i64>>| {
        // Two rows for the same GPU contradict each other.
        let [Some(bytes)] = rows[..] else {
            return Err(Reason::READ_FAILED);
        };
        let capacity = inventory.devices.get(adapter).and_then(|gpu| gpu.capacity);
        u64::try_from(bytes)
            .ok()
            .filter(|&used| capacity.is_none_or(|limit| used <= limit))
            .ok_or(Reason::OUT_OF_RANGE)
    };
    Ok(gpus
        .map(|(adapter, rows)| (adapter, rows.and_then(|rows| used(&adapter, rows))))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory(capacity: Option<u64>) -> Readings {
        Readings {
            capacity,
            ..Readings::default()
        }
    }

    /// The load over one second.
    fn busiest_engine<'a>(
        inventory: &Inventory,
        rows: impl IntoIterator<Item = (&'a str, Option<f64>)>,
    ) -> Result<PerGpu<f64>, Reason> {
        super::busiest_engine(inventory, Duration::from_secs(1), rows)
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

    /// The value of the only GPU.
    fn only<T>(gpus: Result<PerGpu<T>, Reason>) -> Result<T, Reason> {
        let mut gpus = gpus?.into_values();
        let value = gpus.next().expect("one GPU");
        assert!(gpus.next().is_none(), "one GPU");
        value
    }

    /// The values in the order of LUID and physical index.
    fn each<T>(gpus: Result<PerGpu<T>, Reason>) -> Vec<Result<T, Reason>> {
        let mut gpus: Vec<_> = gpus.unwrap().into_iter().collect();
        gpus.sort_by_key(|(adapter, _)| (adapter.luid, adapter.physical_index));
        gpus.into_iter().map(|(_, value)| value).collect()
    }

    fn at(bus: u32) -> Readings {
        Readings {
            address: Address::new(bus, 0, 0),
            ..Readings::default()
        }
    }

    fn keys(inventory: &Inventory) -> (Vec<String>, Result<u64, Reason>) {
        let (gpus, count) = inventory.listed();
        (gpus.into_iter().map(|gpu| gpu.key).collect(), count)
    }

    #[test]
    fn a_key_is_the_pci_address_in_lower_case_hex() {
        let key = |bus, device, function, index| {
            Address::new(bus, device, function).map(|address| address.key(index))
        };
        assert_eq!(key(1, 0, 0, 0).as_deref(), Some("0000:01:00.0"));
        assert_eq!(key(0, 2, 0, 0).as_deref(), Some("0000:00:02.0"));
        assert_eq!(key(0xab, 0x1f, 7, 0).as_deref(), Some("0000:ab:1f.7"));
        // Further devices of a linked adapter share its address.
        assert_eq!(key(0xc, 0, 1, 1).as_deref(), Some("0000:0c:00.1#1"));
        assert_eq!(key(0xc, 0, 1, 12).as_deref(), Some("0000:0c:00.1#12"));
        for (bus, device, function) in [
            (0x100, 0, 0),
            (0, 0x20, 0),
            (0, 0, 8),
            // The value that a query leaves behind when it writes nothing.
            (u32::MAX, u32::MAX, u32::MAX),
        ] {
            assert_eq!(key(bus, device, function, 0), None);
        }
    }

    #[test]
    fn gpus_are_listed_by_key_and_linked_devices_have_their_own() {
        let mut scope = Inventory::default();
        scope.add(7, 1, || Some(1), |_| at(0x41)).unwrap();
        scope.add(3, 1, || Some(2), |_| at(0x0a)).unwrap();
        scope.add(5, 1, || Some(1), |_| at(0x01)).unwrap();
        scope
            .add(6, 5, || panic!("software"), |_| panic!())
            .unwrap();
        let expected = [
            "0000:01:00.0",
            "0000:0a:00.0",
            "0000:0a:00.0#1",
            "0000:41:00.0",
        ];
        assert_eq!(keys(&scope), (expected.map(String::from).into(), Ok(4)));
        let adapters: Vec<_> = scope.listed().0.iter().map(|gpu| gpu.adapter).collect();
        let ids = adapters.iter().map(|gpu| (gpu.luid, gpu.physical_index));
        assert!(ids.eq([(5, 0), (3, 0), (3, 1), (7, 0)]));
    }

    #[test]
    fn a_gpu_without_a_key_of_its_own_is_left_out_and_makes_the_count_unknown() {
        let incomplete = |keys: &[&str]| {
            let keys = keys.iter().map(|&key| key.into()).collect::<Vec<String>>();
            (keys, Err(Reason::INCOMPLETE))
        };
        let mut scope = Inventory::default();
        scope.add(1, 1, || Some(1), |_| at(1)).unwrap();
        scope
            .add(2, 1, || Some(1), |_| Readings::default())
            .unwrap();
        assert_eq!(keys(&scope), incomplete(&["0000:01:00.0"]));

        // The key would not say which of the two it is.
        let mut scope = Inventory::default();
        for (luid, bus) in [(1, 1), (2, 3), (3, 1)] {
            scope.add(luid, 1, || Some(1), |_| at(bus)).unwrap();
        }
        assert_eq!(keys(&scope), incomplete(&["0000:03:00.0"]));

        // An adapter that did not say what it is could be a GPU.
        let mut scope = Inventory::default();
        scope.add(1, 1, || Some(1), |_| at(1)).unwrap();
        scope.partial = true;
        assert_eq!(keys(&scope), incomplete(&["0000:01:00.0"]));
    }

    #[test]
    fn no_gpu_is_a_count_of_zero() {
        let mut scope = Inventory::default();
        assert_eq!(keys(&scope), (vec![], Ok(0)));
        scope
            .add(4, 5, || panic!("software"), |_| panic!())
            .unwrap();
        assert_eq!(keys(&scope), (vec![], Ok(0)));
    }

    #[test]
    fn only_the_first_64_keys_are_reported() {
        let many = |count| {
            let mut scope = Inventory::default();
            for bus in (0..count).rev() {
                let id = u64::from(bus) + 1;
                scope.add(id, 1, || Some(1), |_| at(bus)).unwrap();
            }
            keys(&scope)
        };
        let (listed, count) = many(64);
        assert_eq!((listed.len(), count), (64, Ok(64)));
        let (listed, count) = many(65);
        assert_eq!((listed.len(), count), (64, Err(Reason::INCOMPLETE)));
        assert_eq!(listed[0], "0000:00:00.0");
        assert_eq!(listed[63], "0000:3f:00.0");
    }

    #[test]
    fn each_node_of_a_linked_adapter_has_its_own_capacity_and_usage() {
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
        let a = "luid_0xFFFFFFFF_0x7_phys_0";
        let b = "luid_0xffffffff_0x7_phys_1";
        let c = "luid_0x0_0x02_phys_0";
        let sample =
            |used| dedicated_memory(&scope, [(a, Some(used)), (b, Some(8)), (c, Some(16))]);
        assert_eq!(each(sample(0)), [Ok(16), Ok(0), Ok(8)]);
        // Over the first node's limit, even if the sum fits.
        assert_eq!(each(sample(1)), [Ok(16), Err(Reason::OUT_OF_RANGE), Ok(8)]);
        // A GPU without a row does not hide the others.
        assert_eq!(
            each(dedicated_memory(&scope, [(a, Some(0)), (c, Some(0))])),
            [Ok(0), Ok(0), Err(Reason::INCOMPLETE)]
        );
        assert_eq!(
            each(dedicated_memory(&scope, [(a, Some(0)), (b, Some(0))])),
            [Err(Reason::INCOMPLETE), Ok(0), Ok(0)]
        );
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
        assert_eq!(only(busiest_engine(&scope, rows)), Ok(5.0));
    }

    #[test]
    fn software_and_display_only_devices_are_excluded_before_sampling() {
        let mut scope = Inventory::default();
        for (id, flags) in [(1, 5), (2, 2)] {
            scope
                .add(id, flags, || panic!("excluded"), |_| panic!("excluded"))
                .unwrap();
        }
        assert_eq!(
            dedicated_memory(&scope, [("luid_0x0_0x1_phys_0", Some(1))]),
            Ok(PerGpu::new())
        );
        scope.add(3, 1, || Some(1), |_| memory(Some(0))).unwrap();
        assert_eq!(
            only(dedicated_memory(
                &scope,
                [
                    ("luid_0x0_0x1_phys_0", Some(9)),
                    ("luid_0x0_0x2_phys_0", None),
                    ("luid_0x0_0x3_phys_0", Some(0))
                ]
            )),
            Ok(0)
        );
        assert_eq!(
            only(busiest_engine(
                &scope,
                [
                    ("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D", Some(95.0)),
                    ("pid_1_luid_0x0_0x3_phys_0_eng_0_engtype_3D", Some(10.0))
                ]
            )),
            Ok(10.0)
        );
        assert_eq!(
            only(busiest_engine(
                &scope,
                [("pid_1_luid_0x0_0x3_phys_1_eng_0_engtype_3D", Some(10.0))]
            )),
            Err(Reason::INCOMPLETE)
        );
    }

    #[test]
    fn an_implausible_device_count_is_not_followed() {
        for count in [None, Some(0), Some(257), Some(u32::MAX)] {
            assert!(
                Inventory::default()
                    .add(1, 1, || count, |_| panic!("unbounded count"))
                    .is_none()
            );
        }
    }

    #[test]
    fn an_unknown_capacity_does_not_hide_the_usage() {
        let mut scope = Inventory::default();
        scope
            .add(1, 1, || Some(2), |i| memory((i == 0).then_some(1)))
            .unwrap();
        assert_eq!(
            each(dedicated_memory(
                &scope,
                [
                    ("luid_0x0_0x1_phys_0", Some(1)),
                    ("luid_0x0_0x1_phys_1", Some(2))
                ]
            )),
            [Ok(1), Ok(2)]
        );
        assert_eq!(
            each(busiest_engine(
                &scope,
                [("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D", Some(10.0))]
            )),
            [Ok(10.0), Err(Reason::INCOMPLETE)]
        );
    }

    #[test]
    fn an_engine_without_a_type_name_still_counts() {
        // Intel drivers leave the type of some engines empty.
        let scope = inventory(&[(0xe7c4, 1)]);
        let unnamed = "pid_10092_luid_0x00000000_0x0000E7C4_phys_0_eng_11_engtype_";
        let named = "pid_10092_luid_0x00000000_0x0000E7C4_phys_0_eng_0_engtype_3D";
        assert_eq!(
            only(busiest_engine(
                &scope,
                [(unnamed, Some(18.0)), (named, Some(4.0))]
            )),
            Ok(18.0)
        );
        // The field itself is still part of the format.
        for broken in [
            "pid_1_luid_0x0_0xE7C4_phys_0_eng_11",
            "pid_1_luid_0x0_0xE7C4_phys_0_eng_11_type_3D",
        ] {
            let rows = [(named, Some(4.0)), (broken, Some(18.0))];
            assert_eq!(busiest_engine(&scope, rows), Err(Reason::INCOMPLETE));
        }
    }

    #[test]
    fn an_adapter_outside_the_gpu_inventory_does_not_hide_the_gpus() {
        // The counters list neural processors, which the adapter list omits.
        let scope = inventory(&[(1, 1)]);
        assert_eq!(
            only(busiest_engine(
                &scope,
                [
                    ("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D", Some(30.0)),
                    (
                        "pid_1_luid_0x0_0x2_phys_0_eng_0_engtype_Compute",
                        Some(90.0)
                    ),
                    ("pid_1_luid_0x0_0x2_phys_0_eng_1_engtype_Compute", None),
                ]
            )),
            Ok(30.0)
        );
        assert_eq!(
            only(dedicated_memory(
                &scope,
                [
                    ("luid_0x0_0x1_phys_0", Some(512)),
                    ("luid_0x0_0x2_phys_0", Some(64)),
                    ("luid_0x0_0x3_phys_0", None),
                ]
            )),
            Ok(512)
        );
    }

    #[test]
    fn an_unlisted_device_makes_only_its_own_adapter_unknown() {
        // It contradicts the inventory of this linked adapter, not of others.
        let scope = inventory(&[(1, 2), (2, 1)]);
        let unknown = || Err(Reason::INCOMPLETE);
        let rows = [
            ("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D", Some(30.0)),
            ("pid_1_luid_0x0_0x1_phys_2_eng_0_engtype_3D", Some(30.0)),
            ("pid_1_luid_0x0_0x1_phys_1_eng_0_engtype_3D", Some(30.0)),
            ("pid_1_luid_0x0_0x2_phys_0_eng_0_engtype_3D", Some(20.0)),
        ];
        assert_eq!(
            each(busiest_engine(&scope, rows)),
            [unknown(), unknown(), Ok(20.0)]
        );
        let rows = [
            ("luid_0x0_0x1_phys_0", Some(1)),
            ("luid_0x0_0x1_phys_1", Some(1)),
            ("luid_0x0_0x1_phys_2", Some(1)),
            ("luid_0x0_0x2_phys_0", Some(4)),
        ];
        assert_eq!(
            each(dedicated_memory(&scope, rows)),
            [Err(Reason::INCOMPLETE), Err(Reason::INCOMPLETE), Ok(4)]
        );
    }

    #[test]
    fn load_combines_processes_on_one_engine_and_keeps_other_engines_and_gpus_separate() {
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
            each(busiest_engine(
                &inventory(&[(0xaa, 2), (luid(1, 0xaa), 1)]),
                readings
            )),
            [Ok(60.0), Ok(50.0), Ok(55.0)]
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
                only(busiest_engine(
                    &inventory(&[(0xaa, 1)]),
                    [(engine, Some(20.0)), (duplicate, Some(40.0))]
                )),
                Err(Reason::READ_FAILED),
                "{alias}"
            );
        }
    }

    #[test]
    fn load_accepts_idle_but_rejects_partial_readings() {
        let engine = "pid_1_luid_0x00000000_0x00000001_phys_0_eng_0_engtype_Compute_0";
        let other = "pid_2_luid_0x00000000_0x00000001_phys_0_eng_0_engtype_Compute_0";
        assert_eq!(
            only(busiest_engine(&inventory(&[(1, 1)]), [(engine, Some(0.0))])),
            Ok(0.0)
        );
        for invalid in [None, Some(f64::NAN), Some(f64::INFINITY), Some(-2.0)] {
            assert_eq!(
                only(busiest_engine(
                    &inventory(&[(1, 1)]),
                    [(engine, Some(40.0)), (other, invalid)]
                )),
                Err(Reason::INCOMPLETE)
            );
        }
        assert_eq!(
            only(busiest_engine(
                &inventory(&[(1, 1)]),
                [("_Total", Some(100.0))]
            )),
            Err(Reason::INCOMPLETE)
        );
        assert_eq!(
            busiest_engine(
                &inventory(&[(1, 1), (2, 1)]),
                [(engine, Some(40.0)), ("unknown", Some(75.0))]
            ),
            Err(Reason::INCOMPLETE)
        );
    }

    #[test]
    fn a_broken_row_makes_only_its_own_gpu_unknown() {
        let scope = inventory(&[(1, 1), (2, 1), (3, 1)]);
        let rows = [
            ("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D", None),
            ("pid_2_luid_0x0_0x1_phys_0_eng_0_engtype_3D", Some(5.0)),
            ("pid_1_luid_0x0_0x2_phys_0_eng_0_engtype_3D", Some(301.0)),
            ("pid_1_luid_0x0_0x3_phys_0_eng_0_engtype_3D", Some(7.0)),
        ];
        assert_eq!(
            each(busiest_engine(&scope, rows)),
            [Err(Reason::INCOMPLETE), Err(Reason::OUT_OF_RANGE), Ok(7.0)]
        );
        let rows = [
            ("luid_0x0_0x1_phys_0", None),
            ("luid_0x0_0x2_phys_0", Some(-1)),
            ("luid_0x0_0x3_phys_0", Some(7)),
        ];
        assert_eq!(
            each(dedicated_memory(&scope, rows)),
            [Err(Reason::READ_FAILED), Err(Reason::OUT_OF_RANGE), Ok(7)]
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
        let sum = |a, b| {
            only(busiest_engine(
                &inventory(&[(1, 1)]),
                [(first, Some(a)), (second, Some(b))],
            ))
        };
        assert_eq!(sum(80.0, 19.5), Ok(99.5));
        assert_eq!(sum(80.0, 20.0), Ok(100.0));
        // Measured on a graphics card that ran a language model.
        assert_eq!(sum(99.9, 0.142537), Ok(100.0));
        // One process alone can pass 100, when long work ends in this window.
        assert_eq!(sum(120.0, 0.0), Ok(100.0));
        assert_eq!(sum(200.0, 100.0), Ok(100.0));
        // More than the longest work Windows allows is a broken counter.
        assert_eq!(sum(200.0, 100.1), Err(Reason::OUT_OF_RANGE));
        assert_eq!(sum(1e12, 0.0), Err(Reason::OUT_OF_RANGE));
    }

    #[test]
    fn work_of_two_seconds_can_end_in_a_window_of_any_length() {
        let engine = "pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D";
        for (ms, credible, broken) in [
            (600, 433.0, 434.0),
            (1_000, 300.0, 300.1),
            (2_000, 200.0, 200.1),
        ] {
            let load = |percent| {
                let window = Duration::from_millis(ms);
                let rows = [(engine, Some(percent))];
                only(super::busiest_engine(&inventory(&[(1, 1)]), window, rows))
            };
            assert_eq!(load(credible), Ok(100.0), "{ms}");
            assert_eq!(load(broken), Err(Reason::OUT_OF_RANGE), "{ms}");
        }
    }

    #[test]
    fn dedicated_memory_keeps_physical_adapters_apart_and_preserves_zero() {
        let adapter = "luid_0x00000000_0x00000001_phys_0";
        let linked_adapter = "luid_0x00000000_0x00000001_phys_1";
        let separate_adapter = "luid_0x00000000_0x00000002_phys_0";
        assert_eq!(
            only(dedicated_memory(
                &inventory(&[(1, 1)]),
                [(adapter, Some(0))]
            )),
            Ok(0)
        );
        assert_eq!(
            each(dedicated_memory(
                &inventory(&[(1, 2), (2, 1)]),
                [
                    (adapter, Some(4096)),
                    (linked_adapter, Some(1024)),
                    (separate_adapter, Some(2048)),
                ]
            )),
            [Ok(4096), Ok(1024), Ok(2048)]
        );
    }

    #[test]
    fn dedicated_memory_requires_one_understood_row_for_each_gpu() {
        let adapter = "luid_0x00000000_0x00000001_phys_0";
        let scope = inventory(&[(1, 1)]);
        let read = |rows: &[(&'static str, Option<i64>)]| {
            only(dedicated_memory(&scope, rows.iter().copied()))
        };
        assert_eq!(read(&[]), Err(Reason::INCOMPLETE));
        assert_eq!(
            read(&[(adapter, Some(1)), (adapter, Some(1))]),
            Err(Reason::READ_FAILED)
        );
        let longer = "luid_0x00000000_0x00000001_phys_0_more";
        assert_eq!(read(&[(longer, Some(1))]), Err(Reason::READ_FAILED));
        // This row could belong to any GPU.
        assert_eq!(
            dedicated_memory(
                &inventory(&[(1, 1), (2, 1)]),
                [(adapter, Some(1)), ("_Total", Some(1))]
            ),
            Err(Reason::INCOMPLETE)
        );
    }
}
