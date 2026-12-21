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
mod pdh;
#[cfg(any(windows, test))]
mod pdh_array;
#[cfg(any(windows, test))]
mod thermals;

#[cfg(any(windows, test))]
fn filetime_to_unix_ms(ticks: i64) -> Option<u64> {
    // FILETIME counts 100 ns ticks since 1601-01-01 UTC.
    const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
    const TICKS_PER_MILLISECOND: u64 = 10_000;

    let since_unix_epoch = u64::try_from(ticks).ok()?.checked_sub(UNIX_EPOCH_TICKS)?;
    Some(since_unix_epoch / TICKS_PER_MILLISECOND)
}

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
pub struct WindowsCollector;

impl Collector for WindowsCollector {
    fn collect(&self) -> Snapshot {
        let snapshot = Snapshot::new(Platform::Windows);
        #[cfg(windows)]
        let snapshot = native::collect(snapshot);
        snapshot
    }
}

#[cfg(test)]
mod tests {
    use super::{filetime_to_unix_ms, physical_memory};

    #[test]
    fn filetime_converts_nonnegative_unix_times_and_truncates_fractional_milliseconds() {
        assert_eq!(filetime_to_unix_ms(116_444_736_000_000_000), Some(0));
        assert_eq!(filetime_to_unix_ms(116_444_736_000_009_999), Some(0));
        assert_eq!(filetime_to_unix_ms(116_444_736_000_010_000), Some(1));
        assert_eq!(
            filetime_to_unix_ms(133_485_408_012_345_678),
            Some(1_704_067_201_234)
        );
        assert_eq!(filetime_to_unix_ms(i64::MAX), Some(910_692_730_085_477));
        assert_eq!(filetime_to_unix_ms(116_444_735_999_999_999), None);
        assert_eq!(filetime_to_unix_ms(0), None);
        assert_eq!(filetime_to_unix_ms(i64::MIN), None);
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
