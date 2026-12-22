use crate::registry::{Service, known_text};
use std::cell::OnceCell;
use std::ffi::{CStr, c_void};
use std::mem::{MaybeUninit, size_of};
use std::ptr;
use std::time::{Duration, Instant};
use t3th3r_proto::v2::{
    Clocks, Collected, Collector, DeviceFacts, Fact, FormFactor, Metric, Metrics, Number, Platform,
    Reason, SAMPLE_INTERVAL, SampleWindow, Source, Unit, unix_ms,
};

#[cfg(target_arch = "aarch64")]
use crate::{
    energy::{ChipEnergy, ChipPower},
    ioreport::{IoReport, ReportSource, has_chip_counters},
};
#[cfg(target_arch = "aarch64")]
use t3th3r_proto::v2::{Gpu, GpuMetrics};

#[derive(Default)]
pub struct MacosCollector {
    device: OnceCell<DeviceFacts>,
    #[cfg(target_arch = "aarch64")]
    report: OnceCell<Option<IoReport>>,
    #[cfg(target_arch = "aarch64")]
    has_chip_counters: OnceCell<bool>,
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
        calculate: impl FnOnce(T, T, u64, u64) -> Result<Metric<f64>, Reason>,
    ) -> Metric<f64> {
        let (metric, at) = match self.pair(read, now) {
            Ok((first, last, start, end)) => (calculate(first, last, start, end), end),
            Err(at) => (Err(Reason::NO_WINDOW), at),
        };
        metric.unwrap_or_else(|reason| Metric::unavailable(unit, source, at, reason))
    }
}

fn window(start: u64, end: u64, elapsed: Duration) -> Result<SampleWindow, Reason> {
    SampleWindow::new(start, end, elapsed).ok_or(Reason::NO_WINDOW)
}

// The rate sources bracket one wait, with separate observation times and
// failure paths. No counter data survives the end of this sample.
fn rates(
    metrics: &mut Metrics,
    host: Option<&HostPort>,
    #[cfg(target_arch = "aarch64")] gpu_metrics: &mut GpuMetrics,
    #[cfg(target_arch = "aarch64")] report: Option<&dyn ReportSource>,
    #[cfg(target_arch = "aarch64")] has_chip_counters: bool,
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
    metrics.cpu_usage = Some(cpu.finish(
        ticks,
        &now,
        Unit::Percent,
        Source::MACH_CPU,
        |first, last, start, end| {
            let elapsed = last.at.checked_duration_since(first.at);
            let elapsed = elapsed.ok_or(Reason::NO_WINDOW)?;
            let window = window(start, end, elapsed)?;
            let running = logical_cpus().ok_or(Reason::READ_FAILED)?;
            let value = super::cpu_percent(&first.per_cpu, &last.per_cpu, running, elapsed)?;
            Ok(Metric::measured_over(
                value,
                Unit::Percent,
                Source::MACH_CPU,
                window,
            ))
        },
    ));
    #[cfg(target_arch = "aarch64")]
    {
        let core_power = energy.finish(
            gpu_energy,
            &now,
            Unit::Watts,
            Source::MACOS_IOREPORT,
            |first, last, start, end| {
                let (value, elapsed) = first.watts(&last)?;
                let window = window(start, end, elapsed)?;
                Ok(Metric::estimated_over(
                    value,
                    Unit::Watts,
                    Source::MACOS_IOREPORT,
                    window,
                ))
            },
        );
        if has_chip_counters {
            chip_power(metrics, &core_power, chip.pair(chip_energy, &now));
        }
        gpu_metrics.core_power = Some(core_power);
        gpu_metrics.active_residency = Some(gpu.finish(
            residency,
            &now,
            Unit::Percent,
            Source::MACOS_IOREPORT,
            |first, last, start, end| {
                let (value, elapsed) = first.percent(&last)?;
                let window = window(start, end, elapsed)?;
                Ok(Metric::measured_over(
                    value,
                    Unit::Percent,
                    Source::MACOS_IOREPORT,
                    window,
                ))
            },
        ));
    }
}

// One read gives all three values, so they share a window and succeed or fail
// together. Without the known GPU power there is nothing to check them against.
#[cfg(target_arch = "aarch64")]
fn chip_power(
    metrics: &mut Metrics,
    gpu_power: &Metric<f64>,
    pair: Result<(ChipEnergy, ChipEnergy, u64, u64), u64>,
) {
    let (power, at) = match pair {
        Ok((first, last, start, end)) => {
            let power = match gpu_power {
                Metric::Estimated { value, .. } => first
                    .watts(&last, *value)
                    .and_then(|(power, elapsed)| Ok((power, window(start, end, elapsed)?))),
                _ => Err(Reason::INCOMPLETE),
            };
            (power, end)
        }
        Err(at) => (Err(Reason::NO_WINDOW), at),
    };
    let metric = |pick: fn(&ChipPower) -> f64| {
        let (unit, source) = (Unit::Watts, Source::MACOS_IOREPORT);
        Some(match &power {
            Ok((power, window)) => Metric::estimated_over(pick(power), unit, source, *window),
            Err(reason) => Metric::unavailable(unit, source, at, reason.clone()),
        })
    };
    metrics.cpu_power = metric(|power| power.cpu);
    metrics.ane_power = metric(|power| power.ane);
    metrics.chip_power = metric(|power| power.package);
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

fn physical_cpus() -> Option<u32> {
    // SAFETY: This fixed sysctl returns a 32-bit scalar.
    unsafe { sysctl::<u32>(c"hw.physicalcpu") }.filter(|&value| value > 0)
}

fn sysctl_text(name: &CStr) -> Option<String> {
    let mut text = [0u8; 256];
    let mut len = text.len();
    // SAFETY: The name is terminated, the writable buffer is len bytes, and
    // null newp makes this a read. A longer text fails instead of being cut.
    let result = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            text.as_mut_ptr().cast(),
            &mut len,
            ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return None;
    }
    known_text(text.get(..len)?)
}

pub(super) fn cpu_name() -> Option<String> {
    sysctl_text(c"machdep.cpu.brand_string")
}

// The outer None means that this Mac has no battery driver, the inner one that
// the driver does not say whether there is a battery.
fn form_factor(battery_installed: Option<Option<bool>>) -> Option<FormFactor> {
    match battery_installed {
        Some(Some(true)) => Some(FormFactor::LAPTOP),
        Some(Some(false)) | None => Some(FormFactor::DESKTOP),
        Some(None) => None,
    }
}

fn device_facts() -> DeviceFacts {
    // A desktop Mac can list the battery driver too, without a battery.
    let battery = Service::find(c"AppleSmartBattery")
        .map(|battery| battery.property(c"BatteryInstalled")?.flag());
    let fact = |value: Option<String>| {
        value.map(|value| Fact {
            value,
            source: Source::MACOS_SYSCTL,
        })
    };
    DeviceFacts {
        os_version: fact(sysctl_text(c"kern.osproductversion")),
        model: fact(sysctl_text(c"hw.model")),
        cpu_name: fact(cpu_name()),
        form_factor: form_factor(battery).map(|value| Fact {
            value,
            source: Source::MACOS_IOREGISTRY,
        }),
    }
}

/// What the registry says about the GPU of an Apple chip.
#[cfg(target_arch = "aarch64")]
struct Accelerator {
    cores: Option<i64>,
    name: Option<String>,
}

#[cfg(target_arch = "aarch64")]
fn accelerator() -> Option<Accelerator> {
    // kIOAcceleratorClassName in IOKit/graphics/IOAccelClientConnect.h.
    let service = Service::find(c"IOAccelerator")?;
    let cores = service.property(c"gpu-core-count");
    let name = service.property(c"model");
    Some(Accelerator {
        cores: cores.and_then(|cores| cores.number()),
        name: name.and_then(|name| name.text()),
    })
}

// An Apple chip always has one GPU. Its entry stays even when the registry does
// not list it, because its other readings do not depend on the registry.
#[cfg(target_arch = "aarch64")]
fn apple_gpu(
    metrics: &mut Metrics,
    mut gpu: GpuMetrics,
    accelerator: Option<Accelerator>,
    at: u64,
) -> Gpu {
    let count = |value| Some(point(value, Unit::Count, Source::MACOS_IOREGISTRY, at));
    metrics.gpu_count = count(accelerator.as_ref().map(|_| 1).ok_or(Reason::NOT_PRESENT));
    let (cores, name) = accelerator.map_or((None, None), |found| (found.cores, found.name));
    gpu.cores = count(match cores {
        Some(cores @ 1..) => Ok(cores as u64),
        Some(_) => Err(Reason::OUT_OF_RANGE),
        None => Err(Reason::NOT_PRESENT),
    });
    Gpu {
        key: "apple".into(),
        name: name.map(|value| Fact {
            value,
            source: Source::MACOS_IOREGISTRY,
        }),
        metrics: gpu,
    }
}

// Time since boot. Darwin's CLOCK_MONOTONIC_RAW includes sleep, unlike Instant
// and NSProcessInfo.systemUptime. The fan pass relies on that too: a read begun
// before sleep must not appear fresh after wake.
pub(super) fn continuous_time() -> Option<Duration> {
    clock(libc::CLOCK_MONOTONIC_RAW)
}

fn clock(id: libc::clockid_t) -> Option<Duration> {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: The clock writes to a live, correctly sized timespec.
    if unsafe { libc::clock_gettime(id, &mut now) } != 0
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

fn thermal_state() -> Result<u64, Reason> {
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
        match reading {
            Some(level @ 0..=3) => Ok(level as u64),
            Some(_) => Err(Reason::OUT_OF_RANGE),
            None => Err(Reason::READ_FAILED),
        }
    }
}

fn measured<T: Number>(
    read: impl FnOnce() -> Option<T>,
    unit: Unit,
    source: Source,
) -> Option<Metric<T>> {
    checked(|| read().ok_or(Reason::READ_FAILED), unit, source)
}

fn checked<T: Number>(
    read: impl FnOnce() -> Result<T, Reason>,
    unit: Unit,
    source: Source,
) -> Option<Metric<T>> {
    let value = read();
    Some(point(value, unit, source, unix_ms()))
}

fn point<T: Number>(value: Result<T, Reason>, unit: Unit, source: Source, at: u64) -> Metric<T> {
    match value {
        Ok(value) => Metric::measured(value, unit, source, at),
        Err(reason) => Metric::unavailable(unit, source, at, reason),
    }
}

#[cfg(target_arch = "aarch64")]
fn controller<T: Number>(reading: Result<(T, u64), Reason>, unit: Unit) -> Metric<T> {
    match reading {
        Ok((value, at)) => Metric::measured(value, unit, Source::MACOS_SMC, at),
        Err(reason) => Metric::unavailable(unit, Source::MACOS_SMC, unix_ms(), reason),
    }
}

#[cfg(target_arch = "aarch64")]
fn configured_wired_limit(setting: Option<i32>, at: u64) -> Metric<u64> {
    use super::{WiredLimit, wired_limit};

    let value = match setting.map(wired_limit) {
        Some(Some(WiredLimit::ConfiguredBytes(value))) => Ok(value),
        Some(Some(WiredLimit::SystemDefault)) => Err(Reason::SYSTEM_DEFAULT),
        Some(None) => Err(Reason::OUT_OF_RANGE),
        None => Err(Reason::READ_FAILED),
    };
    point(value, Unit::Bytes, Source::MACOS_SYSCTL, at)
}

impl Collector for MacosCollector {
    const PLATFORM: Platform = Platform::Macos;

    fn clocks(&self) -> Option<Clocks> {
        Clocks::read(|| clock(libc::CLOCK_UPTIME_RAW), continuous_time)
    }

    fn collect(&self) -> Collected {
        let device = self.device.get_or_init(device_facts).clone();
        let mut metrics = Metrics::default();
        #[cfg(target_arch = "aarch64")]
        let mut gpu = GpuMetrics::default();
        let host = HostPort::open();
        rates(
            &mut metrics,
            host.as_ref(),
            #[cfg(target_arch = "aarch64")]
            &mut gpu,
            #[cfg(target_arch = "aarch64")]
            self.gpu_report(IoReport::open),
            #[cfg(target_arch = "aarch64")]
            *self.has_chip_counters.get_or_init(has_chip_counters),
            unix_ms,
            std::thread::sleep,
        );
        // SAFETY: These fixed sysctls return the corresponding SDK scalar/structure types.
        let total = || unsafe { sysctl::<u64>(c"hw.memsize") }.filter(|&value| value > 0);
        metrics.memory_total = measured(total, Unit::Bytes, Source::MACOS_SYSCTL);
        metrics.cpu_logical_cores = measured(
            || logical_cpus().map(u64::from),
            Unit::Count,
            Source::MACOS_SYSCTL,
        );
        metrics.cpu_physical_cores = measured(
            || physical_cpus().map(u64::from),
            Unit::Count,
            Source::MACOS_SYSCTL,
        );
        metrics.swap_used = measured(
            || unsafe { sysctl::<libc::xsw_usage>(c"vm.swapusage") }.map(|swap| swap.xsu_used),
            Unit::Bytes,
            Source::MACOS_SYSCTL,
        );
        metrics.memory_pressure = checked(
            || {
                // SAFETY: XNU returns a uint32_t dispatch pressure flag.
                let flags = unsafe { sysctl::<u32>(c"kern.memorystatus_vm_pressure_level") };
                super::pressure_level(flags.ok_or(Reason::READ_FAILED)?).ok_or(Reason::OUT_OF_RANGE)
            },
            Unit::Level,
            Source::MACOS_SYSCTL,
        );
        #[cfg(target_arch = "aarch64")]
        {
            // SAFETY: Accept only the observed 32-bit scalar layout for this
            // driver setting. No write is requested.
            let setting = unsafe { sysctl::<i32>(c"iogpu.wired_limit_mb") };
            metrics.gpu_wired_limit = Some(configured_wired_limit(setting, unix_ms()));
        }
        let pages = host
            .as_ref()
            .and_then(|host| Some((total()?, host.page_size()?, host.memory()?)));
        let used = pages
            .ok_or(Reason::READ_FAILED)
            .and_then(|(total, page_size, vm)| {
                super::used_bytes(
                    total,
                    vm.free_count,
                    vm.speculative_count,
                    vm.external_page_count,
                    page_size,
                )
                .ok_or(Reason::OUT_OF_RANGE)
            });
        let at = unix_ms();
        metrics.memory_used = Some(match used {
            Ok(value) => Metric::estimated(value, Unit::Bytes, Source::MACH_VM, at),
            Err(reason) => Metric::unavailable(Unit::Bytes, Source::MACH_VM, at, reason),
        });
        metrics.thermal_state = checked(thermal_state, Unit::Level, Source::MACOS_PROCESS_INFO);
        // The source name predates this clock, which also counts sleep.
        metrics.uptime = measured(uptime, Unit::Seconds, Source::MACOS_PROCESS_INFO);
        #[cfg(target_arch = "aarch64")]
        {
            metrics.system_power = Some(controller(crate::smc::system_power(), Unit::Watts));
            metrics.die_temperature =
                crate::smc::temperature().map(|reading| controller(reading, Unit::Celsius));
            metrics.system_fan_speed =
                crate::smc::fan_speed().map(|reading| controller(reading, Unit::Rpm));
        }
        #[cfg(target_arch = "aarch64")]
        let gpus = vec![apple_gpu(&mut metrics, gpu, accelerator(), unix_ms())];
        #[cfg(not(target_arch = "aarch64"))]
        let gpus = Vec::new();
        Collected {
            device,
            metrics,
            gpus,
        }
    }
}

#[cfg(all(test, target_arch = "aarch64"))]
mod tests {
    use super::*;

    fn missing<T>(unit: Unit, source: Source, at: u64, reason: Reason) -> Option<Metric<T>> {
        Some(Metric::unavailable(unit, source, at, reason))
    }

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
            for has_chip_counters in [true, false] {
                let mut metrics = Metrics::default();
                let mut gpu = GpuMetrics::default();
                let clock = std::cell::Cell::new(1000);
                rates(
                    &mut metrics,
                    None,
                    &mut gpu,
                    source,
                    has_chip_counters,
                    || clock.get(),
                    |d| {
                        assert_eq!(d, SAMPLE_INTERVAL);
                        clock.set(2000);
                    },
                );
                assert_eq!(clock.get(), 2000);
                let no_window =
                    |unit, source: &Source| missing(unit, source.clone(), 1000, Reason::NO_WINDOW);
                let watts = no_window(Unit::Watts, &Source::MACOS_IOREPORT);
                assert_eq!(gpu.core_power, watts);
                // A chip outside the table has no such counter at all.
                let chip = watts.filter(|_| has_chip_counters);
                for power in [&metrics.cpu_power, &metrics.ane_power, &metrics.chip_power] {
                    assert_eq!(*power, chip);
                }
                assert_eq!(
                    metrics.cpu_usage,
                    no_window(Unit::Percent, &Source::MACH_CPU)
                );
                assert_eq!(
                    gpu.active_residency,
                    no_window(Unit::Percent, &Source::MACOS_IOREPORT)
                );
            }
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
            let mut gpu = GpuMetrics::default();
            rates(
                &mut metrics,
                None,
                &mut gpu,
                Some(&source),
                true,
                || source.time.get(),
                |wait| {
                    assert_eq!(wait, SAMPLE_INTERVAL);
                    source.time.set(2000);
                },
            );
            let window = SampleWindow::new(1000, 2000, SAMPLE_INTERVAL).unwrap();
            let report = Source::MACOS_IOREPORT;
            let unread = |unit, reason| missing(unit, Source::MACOS_IOREPORT, 2000, reason);
            let watts = |value| {
                let source = Source::MACOS_IOREPORT;
                Some(Metric::estimated_over(value, Unit::Watts, source, window))
            };
            let chip = [metrics.cpu_power, metrics.ane_power, metrics.chip_power];
            if fail_power {
                assert_eq!(gpu.core_power, unread(Unit::Watts, Reason::NO_WINDOW));
                let idle = Metric::measured_over(0.0, Unit::Percent, report, window);
                assert_eq!(gpu.active_residency, Some(idle));
                // Nothing left to check the other counters against.
                for power in chip {
                    assert_eq!(power, unread(Unit::Watts, Reason::INCOMPLETE));
                }
            } else {
                assert_eq!(chip, [5.0, 0.0, 9.0].map(watts));
                assert_eq!(
                    gpu.active_residency,
                    unread(Unit::Percent, Reason::NO_WINDOW)
                );
                assert_eq!(gpu.core_power, watts(2.0));
            }
        }
    }

    #[test]
    fn only_an_installed_battery_makes_a_laptop() {
        assert!(form_factor(Some(Some(true))) == Some(FormFactor::LAPTOP));
        // Some desktops list the battery driver too, others do not.
        for battery in [Some(Some(false)), None] {
            assert!(form_factor(battery) == Some(FormFactor::DESKTOP));
        }
        // A driver that does not say is not a desktop, but unknown.
        assert!(form_factor(Some(None)).is_none());
    }

    #[test]
    fn a_clock_change_leaves_no_window() {
        let (second, no_window) = (SAMPLE_INTERVAL, Err(Reason::NO_WINDOW));
        assert!(window(1_000, 2_000, second).is_ok());
        // Asleep for a minute, and a wall clock that was set back.
        for end in [62_000, 500] {
            assert_eq!(window(1_000, end, second).map(|_| ()), no_window);
        }
    }

    #[test]
    fn the_gpu_keeps_its_entry_without_its_registry_values() {
        let count = |value| Metric::measured(value, Unit::Count, Source::MACOS_IOREGISTRY, 100);
        let missing =
            |reason| Metric::unavailable(Unit::Count, Source::MACOS_IOREGISTRY, 100, reason);
        let listed = |cores| Some(Accelerator { cores, name: None });
        for (accelerator, gpus, cores) in [
            (
                None,
                missing(Reason::NOT_PRESENT),
                missing(Reason::NOT_PRESENT),
            ),
            (listed(None), count(1), missing(Reason::NOT_PRESENT)),
            (listed(Some(0)), count(1), missing(Reason::OUT_OF_RANGE)),
            (listed(Some(-1)), count(1), missing(Reason::OUT_OF_RANGE)),
            (listed(Some(20)), count(1), count(20)),
        ] {
            let mut metrics = Metrics::default();
            let gpu = apple_gpu(&mut metrics, GpuMetrics::default(), accelerator, 100);
            assert_eq!((gpu.key.as_str(), gpu.name), ("apple", None));
            assert_eq!(metrics.gpu_count, Some(gpus));
            assert_eq!(gpu.metrics.cores, Some(cores));
        }
        let named = Accelerator {
            cores: None,
            name: Some("Example GPU".into()),
        };
        let gpu = apple_gpu(
            &mut Metrics::default(),
            GpuMetrics::default(),
            Some(named),
            100,
        );
        let name = gpu.name.unwrap();
        assert_eq!(name.value, "Example GPU");
        assert_eq!(name.source, Source::MACOS_IOREGISTRY);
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

    unsafe extern "C" {
        safe fn mach_absolute_time() -> u64;
        safe fn mach_continuous_time() -> u64;
        fn mach_timebase_info(info: *mut [u32; 2]) -> libc::kern_return_t;
    }

    fn mach_ms(ticks: u64) -> u64 {
        let mut ratio = [0; 2];
        // SAFETY: The call fills in the numerator and denominator, two u32 fields.
        assert_eq!(unsafe { mach_timebase_info(&mut ratio) }, 0);
        let nanoseconds = u128::from(ticks) * u128::from(ratio[0]) / u128::from(ratio[1]);
        (nanoseconds / 1_000_000) as u64
    }

    // The Mach clocks are defined to count sleep and to leave it out. These two
    // comparisons can only expose a wrong clock on a Mac that has slept.
    #[test]
    fn uptime_matches_the_continuous_clock() {
        let since_boot = || mach_ms(mach_continuous_time()) / 1_000;
        let before = since_boot();
        let reported = uptime().unwrap();
        assert!((before..=since_boot()).contains(&reported));
    }

    #[test]
    fn the_clocks_count_time_with_and_without_sleep() {
        let now = || {
            (
                mach_ms(mach_absolute_time()),
                mach_ms(mach_continuous_time()),
            )
        };
        let before = now();
        let clocks = MacosCollector::default().clocks().unwrap();
        let after = now();
        assert!((before.0..=after.0).contains(&clocks.awake_ms));
        assert!((before.1..=after.1).contains(&clocks.boot_ms));
        assert!(clocks.awake_ms <= clocks.boot_ms);
    }

    #[test]
    fn only_the_default_setting_gets_a_default_reason() {
        let missing = |at, reason| missing(Unit::Bytes, Source::MACOS_SYSCTL, at, reason);
        for (setting, reason) in [
            (None, Reason::READ_FAILED),
            (Some(-1), Reason::OUT_OF_RANGE),
            (Some(0), Reason::SYSTEM_DEFAULT),
        ] {
            let limit = configured_wired_limit(setting, 100);
            assert_eq!(Some(limit), missing(100, reason));
        }
        assert_eq!(
            configured_wired_limit(Some(2), 102),
            Metric::measured(2_097_152, Unit::Bytes, Source::MACOS_SYSCTL, 102)
        );
    }
}
