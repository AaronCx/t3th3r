#[cfg(windows)]
use std::cell::OnceCell;
#[cfg(windows)]
use std::time::Instant;
#[cfg(windows)]
use t3th3r_proto::v2::{Clocks, Collected, Collector, DeviceFacts, Held, Platform};
#[cfg(any(windows, test))]
use t3th3r_proto::v2::{Metric, Number, Reason, Source, Unit};
#[cfg(all(windows, target_pointer_width = "64"))]
use t3th3r_proto::v2::{Moment, Programs};

#[cfg(any(windows, test))]
mod device;
#[cfg(any(windows, test))]
mod entries;
#[cfg(any(windows, test))]
mod gpu;
#[cfg(windows)]
mod kmt;
#[cfg(windows)]
mod library;
#[cfg(windows)]
mod native;
#[cfg(any(windows, test))]
mod nvml;
#[cfg(any(windows, test))]
mod pdh;
#[cfg(any(windows, test))]
mod pdh_array;
#[cfg(any(windows, test))]
mod power;
// The places in the list are those of 64-bit Windows.
#[cfg(all(any(windows, test), target_pointer_width = "64"))]
mod programs;
#[cfg(any(windows, test))]
mod thermals;

#[cfg(any(windows, test))]
fn physical_memory(read_ok: bool, total: u64, available: u64) -> (Option<u64>, Option<u64>) {
    if !read_ok || total == 0 {
        return (None, None);
    }
    (Some(total), total.checked_sub(available))
}

/// The bytes in use in all page files together, from pairs of size and use in
/// memory pages. A PC without a page file uses none.
#[cfg(any(windows, test))]
fn page_file_bytes(files: &[(usize, usize)], page: u64) -> Option<u64> {
    let mut used = 0_u64;
    for &(size, in_use) in files {
        if in_use > size {
            return None;
        }
        used = used.checked_add(in_use as u64)?;
    }
    used.checked_mul(page).filter(|_| page > 0)
}

#[cfg(any(windows, test))]
fn metric<T: Number>(
    value: Result<T, Reason>,
    unit: Unit,
    source: Source,
    sampled_at_ms: u64,
) -> Metric<T> {
    match value {
        Ok(value) => Metric::measured(value, unit, source, sampled_at_ms),
        Err(reason) => Metric::unavailable(unit, source, sampled_at_ms, reason),
    }
}

#[cfg(windows)]
#[derive(Default)]
pub struct WindowsCollector {
    // Read once for all samples of a run.
    device: OnceCell<DeviceFacts>,
    counters: pdh::Counters<native::Counter>,
    nvml: Held<nvml::Nvml>,
    #[cfg(target_pointer_width = "64")]
    programs: programs::MachinePrograms,
}

#[cfg(windows)]
impl Collector for WindowsCollector {
    const PLATFORM: Platform = Platform::Windows;

    fn clocks(&self) -> Option<Clocks> {
        native::clocks()
    }

    fn open(&mut self) {
        self.counters.open(Instant::now(), native::Counter::open);
    }

    fn collect(&mut self) -> Collected {
        let (metrics, gpus) = native::collect(&mut self.counters, &mut self.nvml);
        Collected {
            // Afterwards, so that they do not delay the first refresh.
            device: self.device.get_or_init(device::facts).clone(),
            metrics,
            gpus,
        }
    }

    #[cfg(target_pointer_width = "64")]
    fn programs(&mut self, now: Moment, wanted: bool) -> Option<Programs> {
        Some(self.programs.sample(now, wanted))
    }
}

#[cfg(test)]
mod tests {
    use super::{page_file_bytes, physical_memory};

    #[test]
    fn page_file_use_is_the_sum_over_all_files_in_bytes() {
        assert_eq!(
            page_file_bytes(&[(100, 25), (50, 50)], 4096),
            Some(75 * 4096)
        );
        assert_eq!(page_file_bytes(&[], 4096), Some(0));
        assert_eq!(page_file_bytes(&[(100, 25), (50, 51)], 4096), None);
        assert_eq!(page_file_bytes(&[(100, 25)], 0), None);
        assert_eq!(page_file_bytes(&[(usize::MAX, usize::MAX)], 4096), None);
        assert_eq!(
            page_file_bytes(&[(usize::MAX, usize::MAX), (1, 1)], 1),
            None
        );
    }

    #[test]
    fn physical_memory_validates_total_and_available_independently() {
        assert_eq!(physical_memory(true, 100, 25), (Some(100), Some(75)));
        assert_eq!(physical_memory(true, 100, 100), (Some(100), Some(0)));
        assert_eq!(physical_memory(true, 100, 0), (Some(100), Some(100)));
        assert_eq!(physical_memory(true, 100, 101), (Some(100), None));
        assert_eq!(physical_memory(true, 0, 0), (None, None));
        assert_eq!(physical_memory(false, 100, 25), (None, None));
    }
}
