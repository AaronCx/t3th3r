#[cfg(windows)]
use std::cell::OnceCell;
#[cfg(windows)]
use t3th3r_proto::v2::{Clocks, Collected, Collector, DeviceFacts, Platform};
#[cfg(any(windows, test))]
use t3th3r_proto::v2::{Metric, Number, Reason, Source, Unit};

#[cfg(any(windows, test))]
mod device;
#[cfg(any(windows, test))]
mod entries;
#[cfg(any(windows, test))]
mod gpu;
#[cfg(windows)]
mod kmt;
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
    // Set up once for all samples of a run, even when setup fails.
    device: OnceCell<DeviceFacts>,
    nvml: OnceCell<Result<nvml::Nvml, Reason>>,
}

#[cfg(windows)]
impl WindowsCollector {
    /// Open this snapshot's counters, then wait for the caller before the
    /// first refresh. An aborted observation drops the queries without a sample.
    pub fn collect_after<E>(&self, start: impl FnOnce() -> Result<(), E>) -> Result<Collected, E> {
        let device = self.device.get_or_init(device::facts).clone();
        native::collect(device, &self.nvml, start)
    }
}

#[cfg(windows)]
impl Collector for WindowsCollector {
    const PLATFORM: Platform = Platform::Windows;

    fn clocks(&self) -> Option<Clocks> {
        native::clocks()
    }

    fn collect(&self) -> Collected {
        let Ok(collected) = self.collect_after::<std::convert::Infallible>(|| Ok(()));
        collected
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
