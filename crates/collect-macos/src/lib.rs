#[cfg(target_os = "macos")]
mod native;

#[cfg(target_os = "macos")]
pub use native::MacosCollector;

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
