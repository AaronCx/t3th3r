//! One snapshot entry for each GPU, from WDDM, the counters and NVML.

use crate::gpu::Listed;
use crate::metric;
use crate::nvml::{Board, board_power};
use crate::pdh::GpuCounters;
use std::time::Instant;
use t3th3r_proto::v2::{Fact, Gpu, GpuMetrics, Held, Metric, Number, Reason, Source, Unit};

/// The PCI vendor ID.
const NVIDIA: u32 = 0x10de;

fn is_nvidia(gpu: &Listed) -> bool {
    gpu.device.vendor == Some(NVIDIA)
}

/// Every board of NVIDIA. The library is used only while such a GPU is listed. It stays open when
/// the list fails, because loading it takes a while.
pub(super) fn read_boards<N>(
    gpus: &[Listed],
    nvml: &mut Held<N>,
    now: Instant,
    open: impl FnOnce() -> Result<N, Reason>,
    read: impl FnOnce(&N) -> Result<Vec<Board>, Reason>,
) -> Result<Vec<Board>, Reason> {
    if !gpus.iter().any(is_nvidia) {
        return Ok(Vec::new());
    }
    let boards = nvml.get(now, open).and_then(|nvml| read(nvml));
    let any_watts = |boards: &Vec<Board>| boards.iter().any(|board| board.watts.is_ok());
    nvml.report(now, !boards.as_ref().is_ok_and(any_watts));
    boards
}

/// The power of one GPU, or None if no driver of its vendor reports it.
fn power(gpu: &Listed, boards: &Result<Vec<Board>, Reason>) -> Option<Result<f64, Reason>> {
    if gpu.device.vendor.is_none() {
        // It could be an NVIDIA GPU.
        return Some(Err(Reason::READ_FAILED));
    }
    is_nvidia(gpu).then(|| {
        let boards = boards.as_ref().map_err(Reason::clone)?;
        // The address belongs to the first device of a linked adapter. Windows
        // does not say where a further one is.
        let address = gpu
            .device
            .address
            .filter(|_| gpu.adapter.physical_index == 0);
        board_power(boards, address.ok_or(Reason::INCOMPLETE)?)
    })
}

pub(super) fn entries(
    gpus: Vec<Listed>,
    at_ms: u64,
    counters: &GpuCounters,
    boards: &Result<Vec<Board>, Reason>,
    boards_at_ms: u64,
) -> Vec<Gpu> {
    fn wddm<T: Number>(value: Result<T, Reason>, unit: Unit, at_ms: u64) -> Option<Metric<T>> {
        Some(metric(value, unit, Source::WINDOWS_D3DKMT, at_ms))
    }
    let entry = |gpu: Listed| {
        let device = gpu.device;
        let capacity = device.capacity.ok_or(Reason::READ_FAILED);
        let temperature = device.thermals.temperature_deci_c.clone();
        let fan_rpm = device.thermals.fan_rpm.clone();
        let power = power(&gpu, boards);
        Gpu {
            name: device.name.clone().map(|value| Fact {
                value,
                source: Source::WINDOWS_D3DKMT,
            }),
            metrics: GpuMetrics {
                busiest_engine_usage: Some(counters.usage(gpu.adapter)),
                vram_used: Some(counters.memory(gpu.adapter)),
                vram_total: wddm(capacity, Unit::Bytes, at_ms),
                temperature: wddm(
                    temperature.map(|tenths| f64::from(tenths) / 10.0),
                    Unit::Celsius,
                    at_ms,
                ),
                fan_speed: wddm(fan_rpm.map(u64::from), Unit::Rpm, at_ms),
                board_power: power
                    .map(|watts| metric(watts, Unit::Watts, Source::WINDOWS_NVML, boards_at_ms)),
                ..GpuMetrics::default()
            },
            key: gpu.key,
        }
    };
    gpus.into_iter().map(entry).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::{Adapter, Address, Inventory, Readings};
    use crate::thermals::Thermals;
    use std::time::Duration;
    use t3th3r_proto::v2::{
        Clocks, DeviceFacts, Metrics, Moment, Platform, SampleWindow, Snapshot, VERSION, violations,
    };

    const INTEL: u32 = 0x8086;

    fn device(bus: u32, vendor: Option<u32>) -> Readings {
        Readings {
            address: Address::new(bus, 0, 0),
            name: Some("Example GPU".into()),
            vendor,
            capacity: Some(8 << 30),
            thermals: Thermals {
                temperature_deci_c: Ok(657),
                fan_rpm: Ok(1_200),
            },
        }
    }

    fn inventory(devices: Vec<Vec<Readings>>) -> Inventory {
        let mut inventory = Inventory::default();
        for (luid, devices) in (1..).zip(devices) {
            let count = devices.len() as u32;
            let mut devices = devices.into_iter();
            inventory
                .add(luid, 1, || Some(count), |_| devices.next().unwrap())
                .unwrap();
        }
        inventory
    }

    fn window() -> SampleWindow {
        let at = |ms| Moment {
            unix_ms: ms,
            clocks: Clocks {
                boot_ms: ms,
                awake_ms: ms,
            },
        };
        SampleWindow::between(at(1_000), at(2_000)).unwrap()
    }

    /// Every GPU of the inventory at 40 % and with 4 GiB in use.
    fn counters(inventory: &Inventory) -> GpuCounters {
        let all: Vec<Adapter> = inventory.listed().0.iter().map(|gpu| gpu.adapter).collect();
        GpuCounters {
            usage: Ok((all.iter().map(|&gpu| (gpu, Ok(40.0))).collect(), window())),
            memory: Ok(all.iter().map(|&gpu| (gpu, Ok(4 << 30))).collect()),
            memory_at_ms: 2_010,
        }
    }

    fn board(bus: u32, watts: Result<f64, Reason>) -> Board {
        Board {
            address: Address::new(bus, 0, 0),
            watts,
        }
    }

    /// The entries, after a check against the rules of format 2.
    fn checked(
        inventory: &Inventory,
        counters: &GpuCounters,
        boards: Result<Vec<Board>, Reason>,
    ) -> Vec<Gpu> {
        let gpus = entries(inventory.listed().0, 2_020, counters, &boards, 2_030);
        let snapshot = Snapshot {
            version: VERSION,
            agent_version: "test".into(),
            platform: Platform::Windows,
            run_id: "test".into(),
            seq: 1,
            taken_at_unix_ms: 2_040,
            boot_ms: 2,
            awake_ms: 1,
            device: DeviceFacts::default(),
            metrics: Metrics::default(),
            gpus,
            programs: None,
            servers: None,
        };
        assert_eq!(violations(&snapshot), [""; 0]);
        snapshot.gpus
    }

    fn reason<T>(metric: &Option<Metric<T>>) -> Reason {
        match metric {
            Some(Metric::Unavailable { reason, .. }) => reason.clone(),
            _ => panic!("not unavailable"),
        }
    }

    #[test]
    fn an_entry_holds_every_reading_of_its_gpu() {
        let scope = inventory(vec![vec![device(1, Some(NVIDIA))]]);
        let gpus = checked(&scope, &counters(&scope), Ok(vec![board(1, Ok(120.125))]));
        let wddm = Source::WINDOWS_D3DKMT;
        let expected = Gpu {
            key: "0000:01:00.0".into(),
            name: Some(Fact {
                value: "Example GPU".into(),
                source: wddm.clone(),
            }),
            metrics: GpuMetrics {
                busiest_engine_usage: Some(Metric::measured_over(
                    40.0,
                    Unit::Percent,
                    Source::WINDOWS_PDH,
                    window(),
                )),
                vram_used: Some(Metric::measured(
                    4 << 30,
                    Unit::Bytes,
                    Source::WINDOWS_PDH,
                    2_010,
                )),
                vram_total: Some(Metric::measured(8 << 30, Unit::Bytes, wddm.clone(), 2_020)),
                temperature: Some(Metric::measured(65.7, Unit::Celsius, wddm.clone(), 2_020)),
                fan_speed: Some(Metric::measured(1_200, Unit::Rpm, wddm, 2_020)),
                board_power: Some(Metric::measured(
                    120.125,
                    Unit::Watts,
                    Source::WINDOWS_NVML,
                    2_030,
                )),
                ..GpuMetrics::default()
            },
        };
        assert_eq!(gpus, [expected]);
    }

    #[test]
    fn a_failing_gpu_does_not_blank_the_others() {
        let broken = Readings {
            address: Address::new(1, 0, 0),
            vendor: Some(NVIDIA),
            ..Readings::default()
        };
        let good = || device(2, Some(NVIDIA));
        let scope = inventory(vec![vec![broken], vec![good()]]);
        let mut counters = counters(&scope);
        let first = scope.listed().0[0].adapter;
        counters
            .usage
            .as_mut()
            .unwrap()
            .0
            .insert(first, Err(Reason::INCOMPLETE));
        counters
            .memory
            .as_mut()
            .unwrap()
            .insert(first, Err(Reason::READ_FAILED));
        let lost = || board(1, Err(Reason::READ_FAILED));
        let gpus = checked(&scope, &counters, Ok(vec![lost(), board(2, Ok(9.0))]));

        let metrics = &gpus[0].metrics;
        assert_eq!(gpus[0].name, None);
        assert_eq!(reason(&metrics.busiest_engine_usage), Reason::INCOMPLETE);
        assert_eq!(reason(&metrics.vram_used), Reason::READ_FAILED);
        assert_eq!(reason(&metrics.vram_total), Reason::READ_FAILED);
        assert_eq!(reason(&metrics.temperature), Reason::READ_FAILED);
        assert_eq!(reason(&metrics.fan_speed), Reason::READ_FAILED);
        assert_eq!(reason(&metrics.board_power), Reason::READ_FAILED);

        let alone = inventory(vec![vec![good()]]);
        let alone = checked(&alone, &self::counters(&alone), Ok(vec![board(2, Ok(9.0))]));
        assert_eq!(gpus[1..], alone);
    }

    #[test]
    fn a_missing_sensor_is_not_present() {
        let mut integrated = device(0, Some(INTEL));
        integrated.thermals.fan_rpm = Err(Reason::NOT_PRESENT);
        let scope = inventory(vec![vec![integrated]]);
        let gpus = checked(&scope, &counters(&scope), Ok(vec![]));
        assert_eq!(reason(&gpus[0].metrics.fan_speed), Reason::NOT_PRESENT);
        assert!(gpus[0].metrics.temperature.is_some());
    }

    #[test]
    fn only_an_nvidia_gpu_has_a_board_power() {
        let power = |vendor, boards| {
            let scope = inventory(vec![vec![device(1, vendor)]]);
            let mut gpus = checked(&scope, &counters(&scope), boards);
            gpus.remove(0).metrics.board_power
        };
        let listed = || Ok(vec![board(1, Ok(9.0))]);
        assert!(matches!(
            power(Some(NVIDIA), listed()),
            Some(Metric::Measured { value: 9.0, .. })
        ));
        assert_eq!(
            reason(&power(Some(NVIDIA), Err(Reason::NO_DRIVER))),
            Reason::NO_DRIVER
        );
        assert_eq!(
            reason(&power(Some(NVIDIA), Ok(vec![board(2, Ok(9.0))]))),
            Reason::NOT_PRESENT
        );
        assert_eq!(power(Some(INTEL), Err(Reason::NO_DRIVER)), None);
        // It could be an NVIDIA GPU.
        assert_eq!(reason(&power(None, listed())), Reason::READ_FAILED);
    }

    #[test]
    fn the_shared_address_of_a_linked_adapter_is_only_its_first_board() {
        let linked = || device(1, Some(NVIDIA));
        let scope = inventory(vec![vec![linked(), linked()]]);
        let boards = vec![board(1, Ok(9.0)), board(2, Ok(8.0))];
        let gpus = checked(&scope, &counters(&scope), Ok(boards));
        assert_eq!(gpus[1].key, "0000:01:00.0#1");
        assert!(matches!(
            gpus[0].metrics.board_power,
            Some(Metric::Measured { value: 9.0, .. })
        ));
        // NVML can list the second one, but nothing says at which address.
        assert_eq!(reason(&gpus[1].metrics.board_power), Reason::INCOMPLETE);
    }

    #[test]
    fn the_library_stays_open_while_no_nvidia_gpu_is_listed() {
        let start = Instant::now();
        let scope = inventory(vec![vec![device(1, Some(NVIDIA))]]);
        let other = inventory(vec![vec![device(1, Some(INTEL))]]);
        let mut nvml = Held::default();
        let (mut opened, mut reads) = (Vec::new(), 0);
        // The list fails for minutes, and for a while Windows shows another GPU.
        for second in 0..400 {
            let gpus = match second {
                0 | 300.. => scope.listed().0,
                1..200 => Vec::new(),
                200.. => other.listed().0,
            };
            let open = || {
                opened.push(second);
                Ok(())
            };
            let now = start + Duration::from_secs(second);
            let boards = read_boards(&gpus, &mut nvml, now, open, |()| {
                reads += 1;
                Ok(vec![board(1, Ok(9.0))])
            });
            let expected = usize::from(gpus.iter().any(is_nvidia));
            assert_eq!(boards.unwrap().len(), expected);
        }
        assert_eq!((opened, reads), (vec![0], 101));
    }

    #[test]
    fn the_library_is_opened_again_only_if_no_board_gives_watts() {
        type Read = fn() -> Result<Vec<Board>, Reason>;
        let scope = inventory(vec![vec![device(1, Some(NVIDIA))]]);
        let opened = |library: Result<(), Reason>, read: Read| {
            let start = Instant::now();
            let mut nvml = Held::default();
            let mut opened = Vec::new();
            for second in 0..=60 {
                let open = || {
                    opened.push(second);
                    library.clone()
                };
                let now = start + Duration::from_secs(second);
                let _ = read_boards(&scope.listed().0, &mut nvml, now, open, |()| read());
            }
            opened
        };
        let one_of_two = || Ok(vec![board(1, Ok(0.0)), board(2, Err(Reason::READ_FAILED))]);
        assert_eq!(opened(Ok(()), one_of_two), [0]);
        let broken: [(_, Read); 4] = [
            (Err(Reason::NO_DRIVER), || panic!("not open")),
            (Ok(()), || Err(Reason::READ_FAILED)),
            (Ok(()), || Ok(vec![])),
            (Ok(()), || Ok(vec![board(1, Err(Reason::NOT_PRESENT))])),
        ];
        for (case, (library, read)) in broken.into_iter().enumerate() {
            assert_eq!(opened(library, read), [0, 60], "{case}");
        }
    }
}
