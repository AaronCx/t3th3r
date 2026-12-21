#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), test))]
mod energy;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod ioreport;

#[cfg(target_os = "macos")]
mod native;

#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), test))]
mod report;

#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), test))]
mod residency;

#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), test))]
mod smc;

#[cfg(target_os = "macos")]
pub use native::MacosCollector;

#[cfg(any(target_os = "macos", test))]
fn pressure_level(flags: u32) -> Option<u64> {
    // XNU exposes one NOTE_MEMORYSTATUS_PRESSURE_* flag, not an ordinal.
    match flags {
        0x01 => Some(0), // normal
        0x02 => Some(1), // warning, including internal urgent pressure
        0x04 => Some(2), // critical
        _ => None,
    }
}

#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), test))]
#[derive(Debug, PartialEq)]
enum WiredLimit {
    SystemDefault,
    ConfiguredBytes(u64),
}

#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), test))]
fn wired_limit(mib: i32) -> Option<WiredLimit> {
    match u64::try_from(mib).ok()? {
        0 => Some(WiredLimit::SystemDefault),
        n => Some(WiredLimit::ConfiguredBytes(n.checked_mul(1 << 20)?)),
    }
}

#[cfg(any(target_os = "macos", test))]
fn cpu_percent(start: [u32; 4], end: [u32; 4]) -> Option<f64> {
    // Mach exposes cumulative 32-bit tick counts in user, system, idle, nice order.
    let [user, system, idle, nice] =
        std::array::from_fn(|i| u64::from(end[i].wrapping_sub(start[i])));
    let busy = user + system + nice;
    let total = busy + idle;
    (total > 0).then(|| 100.0 * busy as f64 / total as f64)
}

#[cfg(any(target_os = "macos", test))]
fn used_bytes(
    internal: u32,
    purgeable: u32,
    wired: u32,
    compressed: u32,
    page_size: u64,
) -> Option<u64> {
    if page_size == 0 {
        return None;
    }
    let app = u64::from(internal.checked_sub(purgeable)?);
    (app + u64::from(wired) + u64::from(compressed)).checked_mul(page_size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pressure_requires_a_single_known_flag() {
        assert_eq!(pressure_level(1), Some(0));
        assert_eq!(pressure_level(2), Some(1));
        assert_eq!(pressure_level(4), Some(2));
        for invalid in [0, 3, 5, 6, 7, 8, u32::MAX] {
            assert_eq!(pressure_level(invalid), None);
        }
    }

    #[test]
    fn wired_limit_distinguishes_default_invalid_and_explicit_mib() {
        assert_eq!(wired_limit(0), Some(WiredLimit::SystemDefault));
        assert_eq!(wired_limit(-1), None);
        assert_eq!(wired_limit(i32::MIN), None);
        assert_eq!(wired_limit(1), Some(WiredLimit::ConfiguredBytes(1_048_576)));
        assert_eq!(
            wired_limit(8192),
            Some(WiredLimit::ConfiguredBytes(1 << 33))
        );
        assert_eq!(
            wired_limit(i32::MAX),
            Some(WiredLimit::ConfiguredBytes((1 << 51) - (1 << 20)))
        );
    }

    #[test]
    fn cpu_combines_busy_ticks_and_preserves_idle_zero() {
        assert_eq!(cpu_percent([0; 4], [12, 5, 80, 3]), Some(20.0));
        assert_eq!(cpu_percent([10; 4], [10, 10, 40, 10]), Some(0.0));
        assert_eq!(cpu_percent([100; 4], [100; 4]), None);
    }

    #[test]
    fn cpu_counter_can_wrap() {
        assert_eq!(cpu_percent([u32::MAX, 0, 0, 0], [4, 0, 5, 0]), Some(50.0));
    }

    #[test]
    fn memory_excludes_purgeable_and_counts_physical_compressor_pages() {
        assert_eq!(used_bytes(120, 20, 10, 15, 16384), Some(125 * 16384));
        assert_eq!(used_bytes(120, 20, 10, 15, 4096), Some(125 * 4096));
        assert_eq!(used_bytes(20, 20, 0, 0, 16384), Some(0));
        assert_eq!(used_bytes(120, 20, 10, 15, 0), None);
        assert_eq!(used_bytes(1, 2, 0, 0, 4096), None);
        assert_eq!(used_bytes(2, 0, 0, 0, u64::MAX), None);
    }
}
