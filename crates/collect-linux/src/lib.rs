#![cfg(target_os = "linux")]
//! Linux has no readings yet. A snapshot from here holds only its header.

use std::time::Duration;
use t3th3r_proto::v2::{Clocks, Collected, Collector, Platform};

pub struct LinuxCollector;

impl Collector for LinuxCollector {
    const PLATFORM: Platform = Platform::Linux;

    fn clocks(&self) -> Option<Clocks> {
        // CLOCK_MONOTONIC stops while the machine sleeps, CLOCK_BOOTTIME does not.
        Clocks::read(
            || clock(libc::CLOCK_MONOTONIC),
            || clock(libc::CLOCK_BOOTTIME),
        )
    }

    fn collect(&mut self) -> Collected {
        Collected::default()
    }
}

fn clock(id: libc::clockid_t) -> Option<Duration> {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: The clock writes to a live, correctly sized timespec.
    if unsafe { libc::clock_gettime(id, &mut now) } != 0 {
        return None;
    }
    Some(Duration::new(
        now.tv_sec.try_into().ok()?,
        now.tv_nsec.try_into().ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_boot_clock_is_the_uptime_of_the_kernel() {
        // The kernel gives seconds since the start, sleep included, cut to hundredths.
        let uptime = || {
            let text = std::fs::read_to_string("/proc/uptime").unwrap();
            let seconds: f64 = text.split(' ').next().unwrap().parse().unwrap();
            (seconds * 1000.0).round() as u64
        };
        let before = uptime();
        let clocks = LinuxCollector.clocks().unwrap();
        assert!((before..=uptime() + 10).contains(&clocks.boot_ms));
        assert!(clocks.awake_ms > 0 && clocks.awake_ms <= clocks.boot_ms);
    }
}
