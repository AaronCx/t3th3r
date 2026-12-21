use t3th3r_proto::v1::{Collector, Platform, Snapshot};
#[cfg(any(windows, test))]
use t3th3r_proto::v1::{Metric, Source, Unit};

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
mod thermals;

#[cfg(any(windows, test))]
fn physical_memory(read_ok: bool, total: u64, available: u64) -> (Option<u64>, Option<u64>) {
    if !read_ok || total == 0 {
        return (None, None);
    }
    (Some(total), total.checked_sub(available))
}

#[cfg(any(windows, test))]
fn metric<T>(value: Option<T>, unit: Unit, source: Source, sampled_at_ms: u64) -> Metric<T> {
    match value {
        Some(value) => Metric::measured(value, unit, source, sampled_at_ms),
        None => Metric::unavailable(unit, source, sampled_at_ms),
    }
}

#[derive(Default)]
pub struct WindowsCollector {
    // Set up once for all samples of a run, even when setup fails.
    #[cfg(windows)]
    nvml: std::cell::OnceCell<Option<nvml::Nvml>>,
}

#[cfg(windows)]
impl WindowsCollector {
    /// Open this snapshot's counters, then wait for the caller before the
    /// first refresh. An aborted observation drops the queries without a sample.
    pub fn collect_after<E>(&self, start: impl FnOnce() -> Result<(), E>) -> Result<Snapshot, E> {
        native::collect(Snapshot::new(Platform::Windows), &self.nvml, start)
    }
}

impl Collector for WindowsCollector {
    fn collect(&self) -> Snapshot {
        #[cfg(windows)]
        let Ok(snapshot) = self.collect_after::<std::convert::Infallible>(|| Ok(()));
        #[cfg(not(windows))]
        let snapshot = Snapshot::new(Platform::Windows);
        snapshot
    }
}

#[cfg(test)]
mod tests {
    use super::physical_memory;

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
