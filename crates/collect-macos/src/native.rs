use std::ffi::{CStr, c_void};
use std::mem::{MaybeUninit, size_of};
use std::ptr;
use std::time::{Duration, Instant};
use t3th3r_proto::v1::{
    Collector, Metric, Metrics, Platform, SAMPLE_INTERVAL, SampleWindow, Snapshot, Source, Unit,
    unix_ms,
};

#[cfg(target_arch = "aarch64")]
use crate::ioreport::{IoReport, ReportSource};

#[derive(Default)]
pub struct MacosCollector {
    #[cfg(target_arch = "aarch64")]
    report: std::cell::OnceCell<Option<IoReport>>,
}

unsafe extern "C" {
    fn host_page_size(host: libc::mach_port_t, size: *mut libc::vm_size_t) -> libc::kern_return_t;
    fn mach_port_deallocate(
        task: libc::mach_port_t,
        name: libc::mach_port_t,
    ) -> libc::kern_return_t;
}

struct HostPort(libc::mach_port_t);

impl HostPort {
    #[allow(deprecated)] // libc recommends mach2. These are supported Darwin interfaces.
    fn open() -> Option<Self> {
        // SAFETY: Takes no parameters and returns one owned send right on success.
        let port = unsafe { libc::mach_host_self() };
        (port != 0).then(|| Self(port))
    }

    fn cpu_ticks(&self) -> Option<[u32; 4]> {
        let mut data = MaybeUninit::<libc::host_cpu_load_info>::uninit();
        let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
        // SAFETY: The flavor selects host_cpu_load_info, with count in natural_t words.
        let result = unsafe {
            libc::host_statistics(
                self.0,
                libc::HOST_CPU_LOAD_INFO,
                data.as_mut_ptr().cast(),
                &mut count,
            )
        };
        if result == libc::KERN_SUCCESS && count == libc::HOST_CPU_LOAD_INFO_COUNT {
            // SAFETY: Successful full output initialized the structure.
            Some(unsafe { data.assume_init() }.cpu_ticks)
        } else {
            None
        }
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

// The rate sources bracket one wait, with separate observation times and
// failure paths. No counter data survives the end of this sample.
fn rates(
    metrics: &mut Metrics,
    host: Option<&HostPort>,
    #[cfg(target_arch = "aarch64")] report: Option<&dyn ReportSource>,
    wait: impl FnOnce(Duration),
) {
    #[cfg(target_arch = "aarch64")]
    let gpu = report.and_then(|source| Some((source, source.residency()?, unix_ms())));
    let cpu = host.and_then(|host| Some((host, host.cpu_ticks()?, unix_ms(), Instant::now())));
    wait(SAMPLE_INTERVAL);
    metrics.cpu_usage = cpu
        .and_then(|(host, first, start, timer)| {
            let last = host.cpu_ticks()?;
            let window = SampleWindow::new(start, unix_ms(), timer.elapsed())?;
            let value = super::cpu_percent(first, last)?;
            Some(Metric::measured_over(
                value,
                Unit::Percent,
                Source::MachCpu,
                window,
            ))
        })
        .unwrap_or_else(|| Metric::unavailable(Unit::Percent, Source::MachCpu, unix_ms()));
    #[cfg(target_arch = "aarch64")]
    {
        metrics.gpu_usage = gpu
            .and_then(|(source, first, start)| {
                let last = source.residency()?;
                let end = unix_ms();
                let (value, elapsed) = first.percent(&last)?;
                let window = SampleWindow::new(start, end, elapsed)?;
                Some(Metric::measured_over(
                    value,
                    Unit::Percent,
                    Source::MacosIoreport,
                    window,
                ))
            })
            .unwrap_or_else(|| {
                Metric::unavailable(Unit::Percent, Source::MacosIoreport, unix_ms())
            });
    }
}

impl Drop for HostPort {
    #[allow(deprecated)]
    fn drop(&mut self) {
        // SAFETY: Releases the send right obtained in open from the current task.
        unsafe { mach_port_deallocate(libc::mach_task_self(), self.0) };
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

fn process_info() -> (Option<u64>, Option<u64>) {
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
        let send_double: unsafe extern "C" fn(*mut c_void, *const c_void) -> f64 =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let send_void: unsafe extern "C" fn(*mut c_void, *const c_void) =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());

        let pool = send_object(pool_class, sel_registerName(c"new".as_ptr()));
        let process = send_object(process_class, sel_registerName(c"processInfo".as_ptr()));
        let uptime = (!process.is_null())
            .then(|| send_double(process, sel_registerName(c"systemUptime".as_ptr())))
            .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
            .map(|duration| duration.as_secs());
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
        let thermal_state = reading
            .filter(|level| (0..=3).contains(level))
            .map(|level| level as u64);
        (thermal_state, uptime)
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
        #[cfg(target_arch = "aarch64")]
        let report = self.report.get_or_init(IoReport::open);
        rates(
            metrics,
            host.as_ref(),
            #[cfg(target_arch = "aarch64")]
            report.as_ref().map(|r| r as &dyn ReportSource),
            std::thread::sleep,
        );
        // SAFETY: These fixed sysctls return the corresponding SDK scalar/structure types.
        let total = || unsafe { sysctl::<u64>(c"hw.memsize") }.filter(|&value| value > 0);
        metrics.memory_total = measured(total, Unit::Bytes, Source::MacosSysctl);
        metrics.cpu_logical_cores = measured(
            || {
                unsafe { sysctl::<u32>(c"hw.logicalcpu") }
                    .filter(|&value| value > 0)
                    .map(u64::from)
            },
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
            let page_size = host.page_size()?;
            let vm = host.memory()?;
            let used = super::used_bytes(
                vm.internal_page_count,
                vm.purgeable_count,
                vm.wire_count,
                vm.compressor_page_count,
                page_size,
            )?;
            match &metrics.memory_total {
                Metric::Measured { value, .. } if used > *value => None,
                _ => Some(used),
            }
        });
        let at = unix_ms();
        metrics.memory_used = match used {
            Some(value) => Metric::estimated(value, Unit::Bytes, Source::MachVm, at),
            None => Metric::unavailable(Unit::Bytes, Source::MachVm, at),
        };
        let (thermal_state, uptime) = process_info();
        metrics.thermal_state = measured(|| thermal_state, Unit::Level, Source::MacosProcessInfo);
        metrics.uptime = measured(|| uptime, Unit::Seconds, Source::MacosProcessInfo);
        snapshot
    }
}

#[cfg(all(test, target_arch = "aarch64"))]
mod tests {
    use super::*;
    use t3th3r_proto::v1::UnavailableReason;

    #[test]
    fn blocked_sources_share_one_wait_and_never_invent_a_zero() {
        struct Missing;
        impl ReportSource for Missing {
            fn residency(&self) -> Option<crate::residency::Frame> {
                None
            }
        }
        for source in [None, Some(&Missing as &dyn ReportSource)] {
            let mut metrics = Metrics::default();
            let mut waited = None;
            rates(&mut metrics, None, source, |d| waited = Some(d));
            assert_eq!(waited, Some(SAMPLE_INTERVAL));
            assert!(matches!(
                metrics.cpu_usage,
                Metric::Unavailable {
                    source: Source::MachCpu,
                    ..
                }
            ));
            assert!(matches!(
                metrics.gpu_usage,
                Metric::Unavailable {
                    source: Source::MacosIoreport,
                    ..
                }
            ));
        }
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
