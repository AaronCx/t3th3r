use std::ffi::{CStr, c_void};
use std::mem::{MaybeUninit, size_of};
use std::ptr;
use std::time::{Duration, Instant};
use t3th3r_proto::v1::{
    Collector, Metric, Metrics, Platform, SAMPLE_INTERVAL, SampleWindow, Snapshot, Source, Unit,
    unix_ms,
};

#[cfg(target_arch = "aarch64")]
use crate::{
    energy::{ChipEnergy, ChipPower},
    ioreport::{IoReport, ReportSource},
};

#[derive(Default)]
pub struct MacosCollector {
    #[cfg(target_arch = "aarch64")]
    report: std::cell::OnceCell<Option<IoReport>>,
}

#[cfg(target_arch = "aarch64")]
impl MacosCollector {
    fn gpu_report(&self, open: impl FnOnce() -> Option<IoReport>) -> Option<&dyn ReportSource> {
        // Cache the setup result, including failure, for this command only.
        // The rate windows themselves always start with fresh baselines.
        self.report
            .get_or_init(open)
            .as_ref()
            .map(|report| report as &dyn ReportSource)
    }
}

unsafe extern "C" {
    fn host_page_size(host: libc::mach_port_t, size: *mut libc::vm_size_t) -> libc::kern_return_t;
    fn mach_port_deallocate(
        task: libc::mach_port_t,
        name: libc::mach_port_t,
    ) -> libc::kern_return_t;
}

struct HostPort(libc::mach_port_t);

struct CpuTicks {
    per_cpu: Vec<[u32; 4]>,
    at: Instant,
}

impl HostPort {
    #[allow(deprecated)] // libc recommends mach2. These are supported Darwin interfaces.
    fn open() -> Option<Self> {
        // SAFETY: Takes no parameters and returns one owned send right on success.
        let port = unsafe { libc::mach_host_self() };
        (port != 0).then(|| Self(port))
    }

    fn cpu_ticks(&self) -> Option<CpuTicks> {
        // host_statistics returns the same totals, but macOS limits how often
        // all processes together may refresh them and then repeats old values
        // as a success. The per-CPU call has no such limit.
        let mut cpus = 0;
        let mut info = ptr::null_mut();
        let mut count = 0;
        // SAFETY: The host port is live and each output points to writable storage.
        let result = unsafe {
            libc::host_processor_info(
                self.0,
                libc::PROCESSOR_CPU_LOAD_INFO,
                &mut cpus,
                &mut info,
                &mut count,
            )
        };
        let at = Instant::now();
        if result != libc::KERN_SUCCESS || info.is_null() {
            return None;
        }
        let words = count as usize;
        // SAFETY: Success returns count initialized 32-bit words, owned by this task.
        let raw = unsafe { std::slice::from_raw_parts(info.cast::<u32>(), words) };
        let per_cpu: Vec<[u32; 4]> = raw
            .chunks(libc::CPU_STATE_MAX as usize)
            .filter_map(|ticks| ticks.try_into().ok())
            .collect();
        // SAFETY: Releases the reply once, with its full size, after the last use.
        unsafe {
            libc::vm_deallocate(
                current_task(),
                info as libc::vm_address_t,
                words * size_of::<libc::integer_t>(),
            )
        };
        (per_cpu.len() == cpus as usize).then_some(CpuTicks { per_cpu, at })
    }

    fn memory(&self) -> Option<libc::vm_statistics64> {
        let mut data = MaybeUninit::<libc::vm_statistics64>::uninit();
        let mut count = libc::HOST_VM_INFO64_COUNT;
        // SAFETY: The flavor and count agree with the writable output buffer.
        let result = unsafe {
            libc::host_statistics64(
                self.0,
                libc::HOST_VM_INFO64,
                data.as_mut_ptr().cast(),
                &mut count,
            )
        };
        if result == libc::KERN_SUCCESS && count == libc::HOST_VM_INFO64_COUNT {
            // SAFETY: Successful full output initialized the structure.
            Some(unsafe { data.assume_init() })
        } else {
            None
        }
    }

    fn page_size(&self) -> Option<u64> {
        let mut size = 0;
        // SAFETY: The host port is live and size points to writable vm_size_t storage.
        let result = unsafe { host_page_size(self.0, &mut size) };
        (result == libc::KERN_SUCCESS && size > 0).then_some(size as u64)
    }
}

// Record the end of every attempt, including a failed baseline. A missing
// baseline skips only this source's second read.
struct Baseline<T> {
    value: Option<T>,
    at: u64,
}

impl<T> Baseline<T> {
    // Both readings with the window between them, or the time of the attempt
    // that failed.
    fn pair(
        self,
        read: impl FnOnce() -> Option<T>,
        now: &impl Fn() -> u64,
    ) -> Result<(T, T, u64, u64), u64> {
        let first = self.value.ok_or(self.at)?;
        let last = read();
        let end = now();
        Ok((first, last.ok_or(end)?, self.at, end))
    }

    fn finish(
        self,
        read: impl FnOnce() -> Option<T>,
        now: &impl Fn() -> u64,
        unit: Unit,
        source: Source,
        calculate: impl FnOnce(T, T, u64, u64) -> Option<Metric<f64>>,
    ) -> Metric<f64> {
        match self.pair(read, now) {
            Ok((first, last, start, end)) => calculate(first, last, start, end)
                .unwrap_or_else(|| Metric::unavailable(unit, source, end)),
            Err(at) => Metric::unavailable(unit, source, at),
        }
    }
}

// The rate sources bracket one wait, with separate observation times and
// failure paths. No counter data survives the end of this sample.
fn rates(
    metrics: &mut Metrics,
    host: Option<&HostPort>,
    #[cfg(target_arch = "aarch64")] report: Option<&dyn ReportSource>,
    now: impl Fn() -> u64,
    wait: impl FnOnce(Duration),
) {
    #[cfg(target_arch = "aarch64")]
    let residency = || report.and_then(ReportSource::residency);
    #[cfg(target_arch = "aarch64")]
    let gpu = Baseline {
        value: residency(),
        at: now(),
    };
    #[cfg(target_arch = "aarch64")]
    let gpu_energy = || report.and_then(ReportSource::gpu_energy);
    #[cfg(target_arch = "aarch64")]
    let energy = Baseline {
        value: gpu_energy(),
        at: now(),
    };
    #[cfg(target_arch = "aarch64")]
    let chip_energy = || report.and_then(ReportSource::chip_energy);
    #[cfg(target_arch = "aarch64")]
    let chip = Baseline {
        value: chip_energy(),
        at: now(),
    };
    let ticks = || host.and_then(HostPort::cpu_ticks);
    let cpu = Baseline {
        value: ticks(),
        at: now(),
    };
    wait(SAMPLE_INTERVAL);
    metrics.cpu_usage = cpu.finish(
        ticks,
        &now,
        Unit::Percent,
        Source::MachCpu,
        |first, last, start, end| {
            let elapsed = last.at.checked_duration_since(first.at)?;
            let window = SampleWindow::new(start, end, elapsed)?;
            let running = logical_cpus()?;
            let value = super::cpu_percent(&first.per_cpu, &last.per_cpu, running, elapsed)?;
            Some(Metric::measured_over(
                value,
                Unit::Percent,
                Source::MachCpu,
                window,
            ))
        },
    );
    #[cfg(target_arch = "aarch64")]
    {
        metrics.gpu_power = energy.finish(
            gpu_energy,
            &now,
            Unit::Watts,
            Source::MacosIoreport,
            |first, last, start, end| {
                let (value, elapsed) = first.watts(&last)?;
                let window = SampleWindow::new(start, end, elapsed)?;
                Some(Metric::estimated_over(
                    value,
                    Unit::Watts,
                    Source::MacosIoreport,
                    window,
                ))
            },
        );
        chip_power(metrics, chip.pair(chip_energy, &now));
        metrics.gpu_usage = gpu.finish(
            residency,
            &now,
            Unit::Percent,
            Source::MacosIoreport,
            |first, last, start, end| {
                let (value, elapsed) = first.percent(&last)?;
                let window = SampleWindow::new(start, end, elapsed)?;
                Some(Metric::measured_over(
                    value,
                    Unit::Percent,
                    Source::MacosIoreport,
                    window,
                ))
            },
        );
    }
}

// One read gives all three values, so they share a window and succeed or fail
// together. Without gpu_power there is nothing to check the counters against.
#[cfg(target_arch = "aarch64")]
fn chip_power(metrics: &mut Metrics, pair: Result<(ChipEnergy, ChipEnergy, u64, u64), u64>) {
    let (power, at) = match pair {
        Ok((first, last, start, end)) => {
            let known = match metrics.gpu_power {
                Metric::Estimated { value, .. } => Some(value),
                _ => None,
            };
            let power = known.and_then(|known| {
                let (power, elapsed) = first.watts(&last, known)?;
                Some((power, SampleWindow::new(start, end, elapsed)?))
            });
            (power, end)
        }
        Err(at) => (None, at),
    };
    let metric = |pick: fn(&ChipPower) -> f64| match &power {
        Some((power, window)) => {
            Metric::estimated_over(pick(power), Unit::Watts, Source::MacosIoreport, *window)
        }
        None => Metric::unavailable(Unit::Watts, Source::MacosIoreport, at),
    };
    metrics.cpu_power = metric(|power| power.cpu);
    metrics.ane_power = metric(|power| power.ane);
    metrics.package_power = metric(|power| power.package);
}

#[allow(deprecated)] // libc recommends mach2. This remains a supported Darwin task handle.
pub(super) fn current_task() -> libc::mach_port_t {
    // SAFETY: Borrow the current task's port, which the caller must not release.
    unsafe { libc::mach_task_self() }
}

impl Drop for HostPort {
    fn drop(&mut self) {
        // SAFETY: Releases the send right obtained in open from the current task.
        unsafe { mach_port_deallocate(current_task(), self.0) };
    }
}

// SAFETY: The caller supplies a fixed sysctl name whose successful full result is a valid T.
unsafe fn sysctl<T>(name: &CStr) -> Option<T> {
    let mut data = MaybeUninit::<T>::uninit();
    let mut len = size_of::<T>();
    // SAFETY: The name is NUL-terminated, the writable buffer is len bytes,
    // and null newp makes this a read.
    let result = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            data.as_mut_ptr().cast(),
            &mut len,
            ptr::null_mut(),
            0,
        )
    };
    if result == 0 && len == size_of::<T>() {
        // SAFETY: The caller's name/type pairing and the successful full write establish validity.
        Some(unsafe { data.assume_init() })
    } else {
        None
    }
}

fn logical_cpus() -> Option<u32> {
    // SAFETY: This fixed sysctl returns a 32-bit scalar.
    unsafe { sysctl::<u32>(c"hw.logicalcpu") }.filter(|&value| value > 0)
}

// The chip name when it is exactly eight characters long, such as "Apple M4".
// The call fails for a longer name because the buffer is too small.
#[cfg(target_arch = "aarch64")]
pub(super) fn cpu_brand() -> Option<[u8; 9]> {
    // SAFETY: This fixed sysctl returns text, and every byte is a valid u8.
    unsafe { sysctl::<[u8; 9]>(c"machdep.cpu.brand_string") }
}

// Time since boot. Darwin's CLOCK_MONOTONIC_RAW includes sleep, unlike Instant
// and NSProcessInfo.systemUptime. The fan pass relies on that too: a read begun
// before sleep must not appear fresh after wake.
pub(super) fn continuous_time() -> Option<Duration> {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: The clock writes to a live, correctly sized timespec.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC_RAW, &mut now) } != 0
        || !(0..1_000_000_000).contains(&now.tv_nsec)
    {
        return None;
    }
    Some(Duration::new(
        now.tv_sec.try_into().ok()?,
        now.tv_nsec as u32,
    ))
}

fn uptime() -> Option<u64> {
    continuous_time().map(|elapsed| elapsed.as_secs())
}

fn thermal_state() -> Option<u64> {
    #[link(name = "Foundation", kind = "framework")]
    unsafe extern "C" {}
    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const libc::c_char) -> *mut c_void;
        fn sel_registerName(name: *const libc::c_char) -> *const c_void;
        fn objc_msgSend();
    }

    // SAFETY: The public Foundation methods below take no explicit arguments.
    // Each objc_msgSend cast matches the return type of its selected method.
    // Draining the autorelease pool follows the last use of processInfo.
    unsafe {
        let process_class = objc_getClass(c"NSProcessInfo".as_ptr());
        let state = sel_registerName(c"thermalState".as_ptr());
        let pool_class = objc_getClass(c"NSAutoreleasePool".as_ptr());
        let send_object: unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let send_integer: unsafe extern "C" fn(*mut c_void, *const c_void) -> isize =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let send_void: unsafe extern "C" fn(*mut c_void, *const c_void) =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());

        let pool = send_object(pool_class, sel_registerName(c"new".as_ptr()));
        let process = send_object(process_class, sel_registerName(c"processInfo".as_ptr()));
        let responds = sel_registerName(c"respondsToSelector:".as_ptr());
        #[cfg(target_arch = "aarch64")]
        type ObjcBool = bool;
        #[cfg(not(target_arch = "aarch64"))]
        type ObjcBool = i8;
        let responds_to: unsafe extern "C" fn(
            *mut c_void,
            *const c_void,
            *const c_void,
        ) -> ObjcBool = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        #[cfg(target_arch = "aarch64")]
        let available = responds_to(process, responds, state);
        #[cfg(not(target_arch = "aarch64"))]
        let available = responds_to(process, responds, state) != 0;
        let reading = available.then(|| send_integer(process, state));
        send_void(pool, sel_registerName(c"drain".as_ptr()));
        reading
            .filter(|level| (0..=3).contains(level))
            .map(|level| level as u64)
    }
}

fn measured<T>(read: impl FnOnce() -> Option<T>, unit: Unit, source: Source) -> Metric<T> {
    let value = read();
    let at = unix_ms();
    match value {
        Some(value) => Metric::measured(value, unit, source, at),
        None => Metric::unavailable(unit, source, at),
    }
}

#[cfg(target_arch = "aarch64")]
fn controller<T>(reading: Option<(T, u64)>, unit: Unit) -> Metric<T> {
    match reading {
        Some((value, at)) => Metric::measured(value, unit, Source::MacosSmc, at),
        None => Metric::unavailable(unit, Source::MacosSmc, unix_ms()),
    }
}

#[cfg(target_arch = "aarch64")]
fn configured_wired_limit(setting: Option<i32>, at: u64) -> Metric<u64> {
    use super::{WiredLimit, wired_limit};
    use t3th3r_proto::v1::UnavailableReason;

    match setting.and_then(wired_limit) {
        Some(WiredLimit::ConfiguredBytes(value)) => {
            Metric::measured(value, Unit::Bytes, Source::MacosSysctl, at)
        }
        Some(WiredLimit::SystemDefault) => Metric::Unavailable {
            unit: Unit::Bytes,
            source: Source::MacosSysctl,
            attempted_at_unix_ms: at,
            reason: Some(UnavailableReason::SystemDefault),
        },
        None => Metric::unavailable(Unit::Bytes, Source::MacosSysctl, at),
    }
}

impl Collector for MacosCollector {
    fn collect(&self) -> Snapshot {
        let mut snapshot = Snapshot::new(Platform::Macos);
        let metrics = &mut snapshot.metrics;
        let host = HostPort::open();
        rates(
            metrics,
            host.as_ref(),
            #[cfg(target_arch = "aarch64")]
            self.gpu_report(IoReport::open),
            unix_ms,
            std::thread::sleep,
        );
        // SAFETY: These fixed sysctls return the corresponding SDK scalar/structure types.
        let total = || unsafe { sysctl::<u64>(c"hw.memsize") }.filter(|&value| value > 0);
        metrics.memory_total = measured(total, Unit::Bytes, Source::MacosSysctl);
        metrics.cpu_logical_cores = measured(
            || logical_cpus().map(u64::from),
            Unit::Count,
            Source::MacosSysctl,
        );
        metrics.swap_used = measured(
            || unsafe { sysctl::<libc::xsw_usage>(c"vm.swapusage") }.map(|swap| swap.xsu_used),
            Unit::Bytes,
            Source::MacosSysctl,
        );
        metrics.memory_pressure = measured(
            // SAFETY: XNU returns a uint32_t dispatch pressure flag.
            || {
                unsafe { sysctl::<u32>(c"kern.memorystatus_vm_pressure_level") }
                    .and_then(super::pressure_level)
            },
            Unit::Level,
            Source::MacosSysctl,
        );
        #[cfg(target_arch = "aarch64")]
        {
            // SAFETY: Accept only the observed 32-bit scalar layout for this
            // driver setting. No write is requested.
            let setting = unsafe { sysctl::<i32>(c"iogpu.wired_limit_mb") };
            metrics.gpu_wired_limit = configured_wired_limit(setting, unix_ms());
        }
        let used = host.as_ref().and_then(|host| {
            let total = total()?;
            let page_size = host.page_size()?;
            let vm = host.memory()?;
            super::used_bytes(
                total,
                vm.free_count,
                vm.speculative_count,
                vm.external_page_count,
                page_size,
            )
        });
        let at = unix_ms();
        metrics.memory_used = match used {
            Some(value) => Metric::estimated(value, Unit::Bytes, Source::MachVm, at),
            None => Metric::unavailable(Unit::Bytes, Source::MachVm, at),
        };
        metrics.thermal_state = measured(thermal_state, Unit::Level, Source::MacosProcessInfo);
        // The v1 source name predates this clock, which also counts sleep.
        metrics.uptime = measured(uptime, Unit::Seconds, Source::MacosProcessInfo);
        #[cfg(target_arch = "aarch64")]
        {
            metrics.system_power = controller(crate::smc::system_power(), Unit::Watts);
            metrics.temperature = controller(crate::smc::temperature(), Unit::Celsius);
            metrics.fan_speed = controller(crate::smc::fan_speed(), Unit::Rpm);
        }
        snapshot
    }
}

#[cfg(all(test, target_arch = "aarch64"))]
mod tests {
    use super::*;
    use t3th3r_proto::v1::UnavailableReason;

    #[test]
    fn failed_setup_is_attempted_only_once_per_command() {
        let attempts = std::cell::Cell::new(0);
        for expected in 1..=2 {
            let collector = MacosCollector::default();
            for _ in 0..3 {
                let missing = collector.gpu_report(|| {
                    attempts.set(attempts.get() + 1);
                    None
                });
                assert!(missing.is_none());
                assert_eq!(attempts.get(), expected);
            }
        }
    }

    #[test]
    fn blocked_sources_share_one_wait_and_never_invent_a_zero() {
        struct Missing;
        impl ReportSource for Missing {
            fn residency(&self) -> Option<crate::residency::Frame> {
                None
            }
            fn gpu_energy(&self) -> Option<crate::energy::GpuEnergy> {
                None
            }
            fn chip_energy(&self) -> Option<ChipEnergy> {
                None
            }
        }
        for source in [None, Some(&Missing as &dyn ReportSource)] {
            let mut metrics = Metrics::default();
            let clock = std::cell::Cell::new(1000);
            rates(
                &mut metrics,
                None,
                source,
                || clock.get(),
                |d| {
                    assert_eq!(d, SAMPLE_INTERVAL);
                    clock.set(2000);
                },
            );
            assert_eq!(clock.get(), 2000);
            for power in [
                metrics.gpu_power,
                metrics.cpu_power,
                metrics.ane_power,
                metrics.package_power,
            ] {
                assert!(matches!(
                    power,
                    Metric::Unavailable {
                        attempted_at_unix_ms: 1000,
                        unit: Unit::Watts,
                        source: Source::MacosIoreport,
                        ..
                    }
                ));
            }
            assert!(matches!(
                metrics.cpu_usage,
                Metric::Unavailable {
                    attempted_at_unix_ms: 1000,
                    source: Source::MachCpu,
                    ..
                }
            ));
            assert!(matches!(
                metrics.gpu_usage,
                Metric::Unavailable {
                    attempted_at_unix_ms: 1000,
                    source: Source::MacosIoreport,
                    ..
                }
            ));
        }
    }

    #[test]
    fn independent_power_and_residency_share_the_wait() {
        use crate::{
            energy::{GpuEnergy, NANOJOULES},
            report::{ELEMENT_BYTES, Timebase},
            residency::{Frame, STATE_COUNT},
        };
        use std::cell::Cell;
        const CLOCK: Timebase = Timebase { numer: 1, denom: 1 };

        struct Synthetic {
            time: Cell<u64>,
            fail_power: bool,
        }
        impl ReportSource for Synthetic {
            fn residency(&self) -> Option<Frame> {
                let at = self.time.get() * 1_000_000;
                if !self.fail_power && at > 1_000_000_000 {
                    return None;
                }
                let mut raw = [0u8; ELEMENT_BYTES * STATE_COUNT];
                for i in 0..STATE_COUNT {
                    let entry = &mut raw[i * ELEMENT_BYTES..][..ELEMENT_BYTES];
                    entry[16] = 2;
                    entry[20] = STATE_COUNT as u8;
                    entry[22] = i as u8;
                    entry[24..32].copy_from_slice(&at.to_le_bytes());
                    entry[32] = i as u8;
                }
                raw[48..56].copy_from_slice(&at.to_le_bytes());
                Frame::decode(&raw, (1 << 56) | (1 << 48), CLOCK, at, |_, _| true)
            }
            fn gpu_energy(&self) -> Option<GpuEnergy> {
                let at = self.time.get() * 1_000_000;
                if self.fail_power && at > 1_000_000_000 {
                    return None;
                }
                let mut raw = [0; ELEMENT_BYTES];
                raw[16] = 1;
                raw[20] = 1;
                raw[24..32].copy_from_slice(&at.to_le_bytes());
                raw[32..40].copy_from_slice(&(at * 2).to_le_bytes());
                GpuEnergy::decode(&raw, NANOJOULES, [0, 0], CLOCK, at)
            }
            fn chip_energy(&self) -> Option<ChipEnergy> {
                let at = self.time.get() * 1_000_000;
                // CPU 5 W, GPU 2 W as above, Neural Engine off, package 9 W.
                let raw = [5, 2, 0, 9].map(|watts| {
                    let mut raw = [0; ELEMENT_BYTES];
                    raw[16] = 1;
                    raw[20] = 1;
                    raw[32..40].copy_from_slice(&(at * watts).to_le_bytes());
                    raw
                });
                ChipEnergy::decode(&raw, [[0, 0]; 4], CLOCK, at)
            }
        }
        for fail_power in [true, false] {
            let source = Synthetic {
                time: Cell::new(1000),
                fail_power,
            };
            let mut metrics = Metrics::default();
            rates(
                &mut metrics,
                None,
                Some(&source),
                || source.time.get(),
                |wait| {
                    assert_eq!(wait, SAMPLE_INTERVAL);
                    source.time.set(2000);
                },
            );
            if fail_power {
                assert!(matches!(
                    metrics.gpu_power,
                    Metric::Unavailable {
                        attempted_at_unix_ms: 2000,
                        ..
                    }
                ));
                assert!(matches!(
                    metrics.gpu_usage,
                    Metric::Measured { value: 0.0, .. }
                ));
                // Nothing left to check the other counters against.
                for power in [metrics.cpu_power, metrics.ane_power, metrics.package_power] {
                    assert!(matches!(
                        power,
                        Metric::Unavailable {
                            attempted_at_unix_ms: 2000,
                            ..
                        }
                    ));
                }
            } else {
                for (power, expected) in [
                    (metrics.cpu_power, 5.0),
                    (metrics.ane_power, 0.0),
                    (metrics.package_power, 9.0),
                ] {
                    assert!(matches!(
                        power,
                        Metric::Estimated {
                            value,
                            unit: Unit::Watts,
                            source: Source::MacosIoreport,
                            window_start_unix_ms: Some(1000),
                            observed_at_unix_ms: 2000,
                        } if value == expected
                    ));
                }
                assert!(matches!(
                    metrics.gpu_usage,
                    Metric::Unavailable {
                        attempted_at_unix_ms: 2000,
                        ..
                    }
                ));
                assert!(matches!(
                    metrics.gpu_power,
                    Metric::Estimated {
                        value: 2.0,
                        window_start_unix_ms: Some(1000),
                        observed_at_unix_ms: 2000,
                        ..
                    }
                ));
            }
        }
    }

    #[test]
    fn cpu_ticks_cover_each_cpu_and_release_every_reply() {
        let peak = || {
            let mut usage = MaybeUninit::<libc::rusage>::zeroed();
            // SAFETY: The call writes one rusage structure for this process.
            assert_eq!(
                unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) },
                0
            );
            // SAFETY: Zeroed storage is valid and the call succeeded.
            unsafe { usage.assume_init() }.ru_maxrss
        };
        let host = HostPort::open().unwrap();
        // SAFETY: This fixed sysctl returns a 32-bit scalar.
        let online = unsafe { sysctl::<u32>(c"hw.logicalcpu") }.unwrap();
        let before = peak();
        for _ in 0..4000 {
            assert!(host.cpu_ticks().unwrap().per_cpu.len() >= online as usize);
        }
        // Each reply occupies at least one page, so leaking them would add
        // 16 MB or more. macOS reports the peak in bytes.
        assert!(peak() - before < 8_000_000);
    }

    #[test]
    fn uptime_matches_the_continuous_clock() {
        unsafe extern "C" {
            fn mach_continuous_time() -> u64;
            fn mach_timebase_info(info: *mut [u32; 2]) -> libc::kern_return_t;
        }
        // This Mach clock is defined to advance during sleep. The comparison
        // can only expose an awake-only clock on a Mac that has slept.
        let since_boot = || {
            let mut ratio = [0; 2];
            // SAFETY: The call fills in the numerator and denominator, two u32 fields.
            assert_eq!(unsafe { mach_timebase_info(&mut ratio) }, 0);
            // SAFETY: Takes no parameters and only reads a clock.
            let ticks = u128::from(unsafe { mach_continuous_time() });
            let nanoseconds = ticks * u128::from(ratio[0]) / u128::from(ratio[1]);
            (nanoseconds / 1_000_000_000) as u64
        };
        let before = since_boot();
        let reported = uptime().unwrap();
        assert!((before..=since_boot()).contains(&reported));
    }

    #[test]
    fn only_the_default_setting_gets_a_default_reason() {
        for raw in [None, Some(-1)] {
            assert!(matches!(
                configured_wired_limit(raw, 100),
                Metric::Unavailable {
                    reason: None,
                    attempted_at_unix_ms: 100,
                    ..
                }
            ));
        }
        assert!(matches!(
            configured_wired_limit(Some(0), 101),
            Metric::Unavailable {
                unit: Unit::Bytes,
                source: Source::MacosSysctl,
                reason: Some(UnavailableReason::SystemDefault),
                attempted_at_unix_ms: 101,
            }
        ));
        assert!(matches!(
            configured_wired_limit(Some(2), 102),
            Metric::Measured {
                unit: Unit::Bytes,
                source: Source::MacosSysctl,
                value: 2_097_152,
                observed_at_unix_ms: 102,
                window_start_unix_ms: None,
            }
        ));
    }
}
