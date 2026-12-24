#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), test))]
mod energy;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod ioreport;

#[cfg(target_os = "macos")]
mod native;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod programs;

#[cfg(target_os = "macos")]
mod registry;

#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), test))]
mod report;

#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), test))]
mod residency;

#[cfg(any(all(target_os = "macos", target_arch = "aarch64"), test))]
mod smc;

#[cfg(target_os = "macos")]
pub use native::MacosCollector;

#[cfg(any(target_os = "macos", test))]
use std::time::Duration;
#[cfg(any(target_os = "macos", test))]
use t3th3r_proto::v2::Reason;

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

// Every CPU gains 100 ticks per second in total, whatever it is doing.
#[cfg(any(target_os = "macos", test))]
const TICKS_PER_SECOND: f64 = 100.0;

#[cfg(any(target_os = "macos", test))]
fn cpu_percent(
    start: &[[u32; 4]],
    end: &[[u32; 4]],
    running: u32,
    elapsed: Duration,
) -> Result<f64, Reason> {
    if start.len() != end.len() {
        return Err(Reason::INCOMPLETE);
    }
    let (mut busy, mut total, mut counted) = (0, 0, 0);
    for (start, end) in start.iter().zip(end) {
        // Mach exposes cumulative 32-bit tick counts in user, system, idle, nice order.
        let [user, system, idle, nice] =
            std::array::from_fn(|i| u64::from(end[i].wrapping_sub(start[i])));
        let ticks = user + system + nice + idle;
        busy += ticks - idle;
        total += ticks;
        counted += u32::from(ticks > 0);
    }
    // The kernel also lists switched-off CPUs. One that never started gains no
    // ticks, but one that ran before can keep gaining idle ticks. More CPUs than
    // are running may therefore count, but fewer means that a counter is frozen.
    if counted < running {
        return Err(Reason::INCOMPLETE);
    }
    // Rounding to whole ticks moves the total by about 1%. A larger gap means
    // that the counters do not describe this window.
    let expected = f64::from(counted) * TICKS_PER_SECOND * elapsed.as_secs_f64();
    (total > 0 && (total as f64 - expected).abs() <= expected * 0.05)
        .then_some(100.0 * busy as f64 / total as f64)
        .ok_or(Reason::READ_FAILED)
}

// Activity Monitor's Memory Used: installed RAM without free or file-backed
// pages. RAM reserved before the kernel starts and purgeable memory count as
// used. XNU's free count includes speculative pages, which are also file
// backed, so take them out of it to subtract them once.
#[cfg(any(target_os = "macos", test))]
fn used_bytes(
    total_bytes: u64,
    free: u32,
    speculative: u32,
    file_backed: u32,
    page_size: u64,
) -> Option<u64> {
    if page_size == 0 {
        return None;
    }
    let unused = u64::from(free.checked_sub(speculative)?) + u64::from(file_backed);
    total_bytes.checked_sub(unused.checked_mul(page_size)?)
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
        let second = Duration::from_secs(1);
        let start = [[0; 4], [500; 4]];
        let end = [[12, 5, 80, 3], [500, 500, 600, 500]];
        assert_eq!(cpu_percent(&start, &end, 2, second), Ok(10.0));
        assert_eq!(cpu_percent(&start[..1], &end[..1], 1, second), Ok(20.0));
        assert_eq!(cpu_percent(&start[1..], &end[1..], 1, second), Ok(0.0));
    }

    #[test]
    fn each_cpu_counter_can_wrap() {
        let start = [[u32::MAX, 0, 0, 0], [0, 0, u32::MAX - 9, 0]];
        let end = [[49, 0, 50, 0], [0, 0, 90, 0]];
        assert_eq!(
            cpu_percent(&start, &end, 2, Duration::from_secs(1)),
            Ok(25.0)
        );
    }

    #[test]
    fn cpu_ticks_must_fill_the_elapsed_time() {
        let percent = |idle, ms| {
            cpu_percent(
                &[[0; 4]; 2],
                &[[50, 0, idle, 0], [50, 0, 50, 0]],
                2,
                Duration::from_millis(ms),
            )
        };
        // Two CPUs at 100 ticks per second each.
        assert_eq!(percent(50, 1000), Ok(50.0));
        assert!(percent(42, 1000).is_ok());
        assert!(percent(58, 1000).is_ok());
        assert_eq!(percent(38, 1000), Err(Reason::READ_FAILED));
        assert_eq!(percent(62, 1000), Err(Reason::READ_FAILED));
        assert_eq!(percent(50, 900), Err(Reason::READ_FAILED));
        assert_eq!(percent(50, 1100), Err(Reason::READ_FAILED));
    }

    #[test]
    fn a_switched_off_cpu_does_not_spoil_the_others() {
        let second = Duration::from_secs(1);
        let start = [[0; 4], [7; 4]];
        let no_ticks = [[20, 0, 80, 0], [7; 4]];
        assert_eq!(cpu_percent(&start, &no_ticks, 1, second), Ok(20.0));
        let only_idle = [[20, 0, 80, 0], [7, 7, 107, 7]];
        assert_eq!(cpu_percent(&start, &only_idle, 1, second), Ok(10.0));
    }

    #[test]
    fn every_running_cpu_must_gain_ticks() {
        let second = Duration::from_secs(1);
        let start = [[7; 4]; 10];
        for frozen in 0..=10 {
            let mut end = [[97, 7, 17, 7]; 10];
            end[..frozen].fill([7; 4]);
            let expected = if frozen == 0 {
                Ok(90.0)
            } else {
                Err(Reason::INCOMPLETE)
            };
            assert_eq!(cpu_percent(&start, &end, 10, second), expected);
        }
    }

    #[test]
    fn cpu_rejects_frozen_reversed_and_mismatched_counters() {
        let second = Duration::from_secs(1);
        let start = [[100; 4]; 2];
        let end = [[120, 100, 180, 100]; 2];
        assert_eq!(cpu_percent(&start, &end, 2, second), Ok(20.0));
        for (start, end, running, elapsed, reason) in [
            (&start[..], &start[..], 2, second, Reason::INCOMPLETE),
            (&start, &start, 2, Duration::ZERO, Reason::INCOMPLETE),
            (&end, &start, 2, second, Reason::READ_FAILED),
            (&start, &end[..1], 2, second, Reason::INCOMPLETE),
            (&start[..1], &end, 2, second, Reason::INCOMPLETE),
            (&[], &[], 0, second, Reason::READ_FAILED),
        ] {
            assert_eq!(cpu_percent(start, end, running, elapsed), Err(reason));
        }
    }

    #[test]
    fn memory_used_is_everything_except_free_and_file_backed_pages() {
        // 100 pages of RAM: 4 reserved before the kernel starts, 20 wired,
        // 15 in the compressor, 32 anonymous (2 of them purgeable), 22 file
        // backed and 7 free. The kernel's free count also includes the 3
        // speculative pages, which are file backed too.
        let page = 16384;
        assert_eq!(
            used_bytes(100 * page, 10, 3, 22, page),
            Some((4 + 20 + 15 + 32) * page)
        );
        assert_eq!(used_bytes(100 * 4096, 10, 3, 22, 4096), Some(71 * 4096));
        assert_eq!(used_bytes(100 * page, 0, 0, 0, page), Some(100 * page));
        assert_eq!(used_bytes(100 * page, 100, 0, 0, page), Some(0));
    }

    #[test]
    fn memory_rejects_impossible_page_counts() {
        assert_eq!(used_bytes(100 * 4096, 10, 3, 22, 0), None);
        assert_eq!(used_bytes(100 * 4096, 2, 3, 22, 4096), None);
        assert_eq!(used_bytes(100 * 4096, 80, 0, 21, 4096), None);
        assert_eq!(used_bytes(u64::MAX, 2, 0, 0, u64::MAX), None);
    }
}
