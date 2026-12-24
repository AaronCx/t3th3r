use crate::registry::{Service, known_text};
use std::cell::OnceCell;
use std::ffi::{CStr, c_void};
use std::mem::{MaybeUninit, size_of};
use std::ptr;
use std::time::Duration;
use t3th3r_proto::v2::{
    Clocks, Collected, Collector, DeviceFacts, Fact, FormFactor, Metric, Metrics, Moment, Number,
    Platform, Previous, Reason, SampleWindow, Source, Unit, unix_ms,
};

#[cfg(target_arch = "aarch64")]
use crate::{
    energy::{ChipEnergy, ChipPower, GpuEnergy},
    ioreport::{IoReport, ReportSource, has_chip_counters},
    programs::AccountPrograms,
    report::Timebase,
    residency::Frame,
};
#[cfg(target_arch = "aarch64")]
use std::time::Instant;
#[cfg(target_arch = "aarch64")]
use t3th3r_proto::v2::{Gpu, GpuMetrics, Held, Programs};

#[derive(Default)]
pub struct MacosCollector {
    device: OnceCell<DeviceFacts>,
    cpu: Previous<Vec<[u32; 4]>>,
    #[cfg(target_arch = "aarch64")]
    report: ReportRates,
    #[cfg(target_arch = "aarch64")]
    programs: AccountPrograms,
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

    fn cpu_ticks(&self) -> Option<Vec<[u32; 4]>> {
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
        (per_cpu.len() == cpus as usize).then_some(per_cpu)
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

/// One read for a rate, with its time.
struct Reading<T> {
    value: Result<(T, Moment), Reason>,
    /// Also there if the read failed.
    at: u64,
}

impl<T> Reading<T> {
    /// Take the time right after the read. None means that the read gave nothing.
    fn new(value: Option<Result<T, Reason>>, now: Option<Moment>) -> Self {
        let value = value.zip(now).ok_or(Reason::READ_FAILED);
        Self {
            value: value.and_then(|(value, now)| Ok((value?, now))),
            at: now.map_or_else(unix_ms, |now| now.unix_ms),
        }
    }

    /// Whether the source gave nothing. A read that only took too long came from a good source.
    #[cfg(target_arch = "aarch64")]
    fn failed(&self) -> bool {
        matches!(&self.value, Err(reason) if *reason != Reason::NO_WINDOW)
    }
}

fn moment() -> Option<Moment> {
    let unix_ms = unix_ms();
    clocks().map(|clocks| Moment { unix_ms, clocks })
}

/// A rate as a reading. `new` says whether it is measured or estimated.
fn over(
    rate: Result<(f64, SampleWindow), Reason>,
    new: fn(f64, Unit, Source, SampleWindow) -> Metric<f64>,
    unit: Unit,
    source: Source,
    at: u64,
) -> Metric<f64> {
    match rate {
        Ok((value, window)) => new(value, unit, source, window),
        Err(reason) => Metric::unavailable(unit, source, at, reason),
    }
}

fn cpu_usage(previous: &mut Previous<Vec<[u32; 4]>>, ticks: Reading<Vec<[u32; 4]>>) -> Metric<f64> {
    let rate = previous.rate(ticks.value, |first, last, window| {
        let running = logical_cpus().ok_or(Reason::READ_FAILED)?;
        super::cpu_percent(first, last, running, window.length())
    });
    let source = Source::MACH_CPU;
    over(rate, Metric::measured_over, Unit::Percent, source, ticks.at)
}

/// A value with the time that the counters themselves measured. The agent can stand still between a
/// read and its `Moment`. Then the window is not the time that the value covers.
#[cfg(target_arch = "aarch64")]
fn in_window<T>((value, elapsed): (T, Duration), window: SampleWindow) -> Result<T, Reason> {
    let agrees = window.agrees(elapsed);
    agrees.then_some(value).ok_or(Reason::NO_WINDOW)
}

/// What opening IOReport gives: the source, or None, and whether this chip has the counters of
/// `ReportSource::chip_energy`.
#[cfg(target_arch = "aarch64")]
type Opened = (Option<Box<dyn ReportSource>>, bool);

#[cfg(target_arch = "aarch64")]
fn open_report() -> Opened {
    let report = IoReport::open().map(|report| Box::new(report) as Box<dyn ReportSource>);
    (report, has_chip_counters())
}

/// The rates of the IOReport counters. The readings before stay when the source is opened again,
/// so the parts that work lose no window.
#[cfg(target_arch = "aarch64")]
#[derive(Default)]
struct ReportRates {
    session: Held<Box<dyn ReportSource>>,
    /// As the last opening found. It counts even if IOReport itself did not open.
    has_chip_counters: bool,
    gpu_energy: Previous<GpuEnergy>,
    chip_energy: Previous<ChipEnergy>,
    residency: Previous<Frame>,
}

#[cfg(target_arch = "aarch64")]
impl ReportRates {
    fn source(
        &mut self,
        sample: Instant,
        open: impl FnOnce() -> Opened,
    ) -> Option<&dyn ReportSource> {
        let session = self.session.get(sample, || {
            let (source, has_chip_counters) = open();
            self.has_chip_counters = has_chip_counters;
            source.ok_or(Reason::READ_FAILED)
        });
        session.ok().map(|source| &**source)
    }

    fn collect(
        &mut self,
        metrics: &mut Metrics,
        gpu: &mut GpuMetrics,
        sample: Instant,
        open: impl FnOnce() -> Opened,
        now: impl Fn() -> Option<Moment>,
    ) {
        let source = self.source(sample, open);
        // Both energies one after the other, because one checks the other.
        let energy = Reading::new(source.and_then(ReportSource::gpu_energy), now());
        let chip = Reading::new(source.and_then(ReportSource::chip_energy), now());
        let residency = Reading::new(source.and_then(ReportSource::residency), now());
        let failed =
            energy.failed() || residency.failed() || (self.has_chip_counters && chip.failed());
        self.session.report(sample, failed);

        let gpu_power = self.gpu_energy.rate(energy.value, |first, last, window| {
            in_window(first.watts(last)?, window)
        });
        // One read gives all three values, so they share a window and succeed or fail together.
        // Without the known GPU power there is nothing to check them against.
        let chip_power = self.chip_energy.rate(chip.value, |first, last, window| {
            let (gpu_power, _) = gpu_power.as_ref().map_err(|_| Reason::INCOMPLETE)?;
            in_window(first.watts(last, *gpu_power)?, window)
        });
        let active = self.residency.rate(residency.value, |first, last, window| {
            in_window(first.percent(last)?, window)
        });

        let watts = |rate, at| {
            let source = Source::MACOS_IOREPORT;
            Some(over(rate, Metric::estimated_over, Unit::Watts, source, at))
        };
        if self.has_chip_counters {
            let part = |pick: fn(&ChipPower) -> f64| {
                let rate = chip_power.as_ref().map_err(Reason::clone);
                watts(rate.map(|(power, window)| (pick(power), *window)), chip.at)
            };
            metrics.cpu_power = part(|power| power.cpu);
            metrics.ane_power = part(|power| power.ane);
            metrics.chip_power = part(|power| power.package);
        }
        gpu.core_power = watts(gpu_power, energy.at);
        gpu.active_residency = Some(over(
            active,
            Metric::measured_over,
            Unit::Percent,
            Source::MACOS_IOREPORT,
            residency.at,
        ));
    }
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

pub(super) fn logical_cpus() -> Option<u32> {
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

fn clocks() -> Option<Clocks> {
    Clocks::read(|| clock(libc::CLOCK_UPTIME_RAW), continuous_time)
}

/// How long a tick of the Mach clocks is.
#[cfg(target_arch = "aarch64")]
#[allow(deprecated)] // libc recommends mach2 for Darwin clock interfaces.
pub(super) fn timebase() -> Option<Timebase> {
    let mut clock = libc::mach_timebase_info { numer: 0, denom: 0 };
    // SAFETY: The output buffer matches mach_timebase_info_data_t.
    let result = unsafe { libc::mach_timebase_info(&mut clock) };
    (result == libc::KERN_SUCCESS).then_some(Timebase {
        numer: clock.numer,
        denom: clock.denom,
    })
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
        clocks()
    }

    #[cfg(target_arch = "aarch64")]
    fn open(&mut self) {
        self.report.source(Instant::now(), open_report);
    }

    fn collect(&mut self) -> Collected {
        let device = self.device.get_or_init(device_facts).clone();
        let mut metrics = Metrics::default();
        let host = HostPort::open();
        let ticks = host.as_ref().and_then(HostPort::cpu_ticks).map(Ok);
        let ticks = Reading::new(ticks, moment());
        metrics.cpu_usage = Some(cpu_usage(&mut self.cpu, ticks));
        #[cfg(target_arch = "aarch64")]
        let mut gpu = GpuMetrics::default();
        #[cfg(target_arch = "aarch64")]
        self.report
            .collect(&mut metrics, &mut gpu, Instant::now(), open_report, moment);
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

    /// Only on Apple chips. Nobody has checked the unit of the CPU times on an Intel Mac.
    #[cfg(target_arch = "aarch64")]
    fn programs(&mut self, now: Moment, wanted: bool) -> Option<Programs> {
        Some(self.programs.sample(now, wanted))
    }
}

#[cfg(all(test, target_arch = "aarch64"))]
mod tests {
    use super::*;
    use crate::energy::NANOJOULES;
    use crate::report::{ELEMENT_BYTES, Span};
    use crate::residency::STATE_COUNT;
    use std::cell::Cell;
    use std::rc::Rc;

    fn missing<T>(unit: Unit, source: Source, at: u64, reason: Reason) -> Option<Metric<T>> {
        Some(Metric::unavailable(unit, source, at, reason))
    }

    /// The time of a read `ms` after the start of a test.
    fn time(ms: u64) -> Moment {
        let clocks = Clocks {
            boot_ms: 9_000 + ms,
            awake_ms: 5_000 + ms,
        };
        Moment {
            unix_ms: 1_000 + ms,
            clocks,
        }
    }

    /// The parts of the synthetic source, in the order in which they must be read.
    const GPU_ENERGY: usize = 0;
    const CHIP_ENERGY: usize = 1;
    const RESIDENCY: usize = 2;

    /// Counters that run on with the clock of the test. Each read takes one millisecond.
    struct Synthetic {
        clock: Rc<Cell<u64>>,
        works: [bool; 3],
        /// How long each read then waits for a processor before it can take the time.
        waits_ms: [u64; 3],
    }

    impl Synthetic {
        fn new(clock: &Rc<Cell<u64>>, works: [bool; 3]) -> Self {
            Self {
                clock: clock.clone(),
                works,
                waits_ms: [0; 3],
            }
        }

        /// The times of the read in nanoseconds, or None for a part that is missing. The counters
        /// are from its begin.
        fn read(&self, part: usize) -> Option<Span> {
            let at = self.clock.get() + 1;
            let after = at + self.waits_ms[part];
            self.clock.set(after);
            let [begin, end] = [at, after].map(|ms| (1_000 + ms) * 1_000_000);
            self.works[part].then_some(Span { begin, end })
        }
    }

    const CLOCK: Timebase = Timebase { numer: 1, denom: 1 };

    fn element(at: u64, nanojoules: u64) -> [u8; ELEMENT_BYTES] {
        let mut raw = [0; ELEMENT_BYTES];
        raw[16] = 1;
        raw[20] = 1;
        raw[24..32].copy_from_slice(&at.to_le_bytes());
        raw[32..40].copy_from_slice(&nanojoules.to_le_bytes());
        raw
    }

    impl ReportSource for Synthetic {
        /// 2 W.
        fn gpu_energy(&self) -> Option<Result<GpuEnergy, Reason>> {
            let read = self.read(GPU_ENERGY)?;
            let raw = element(read.begin, read.begin * 2);
            Some(GpuEnergy::decode(&raw, NANOJOULES, [0, 0], CLOCK, read))
        }

        /// CPU 5 W, GPU 2 W as above, Neural Engine off, package 9 W.
        fn chip_energy(&self) -> Option<Result<ChipEnergy, Reason>> {
            let read = self.read(CHIP_ENERGY)?;
            let raw = [5, 2, 0, 9].map(|watts| element(0, read.begin * watts));
            Some(ChipEnergy::decode(&raw, [[0, 0]; 4], CLOCK, read))
        }

        /// Half of the time in OFF, the other half in P1.
        fn residency(&self) -> Option<Result<Frame, Reason>> {
            let read = self.read(RESIDENCY)?;
            let at = read.begin;
            let mut raw = [0; ELEMENT_BYTES * STATE_COUNT];
            for (i, entry) in raw.chunks_mut(ELEMENT_BYTES).enumerate() {
                entry[16] = 2;
                entry[20] = STATE_COUNT as u8;
                entry[22] = i as u8;
                entry[24..32].copy_from_slice(&at.to_le_bytes());
                entry[32] = i as u8;
                if i < 2 {
                    entry[48..56].copy_from_slice(&(at / 2).to_le_bytes());
                }
            }
            let unit = (1 << 56) | (1 << 48);
            Some(Frame::decode(&raw, unit, CLOCK, read, |_, _| true))
        }
    }

    /// Takes 200 samples, one each second, and gives the seconds in which the source was opened.
    /// `open` gets the second and says which parts work from then on, None if IOReport does not
    /// open, and whether the chip has the chip counters.
    fn sample_each_second(
        open: impl Fn(u64) -> (Option<[bool; 3]>, bool),
        check: impl Fn(u64, &Metrics, &GpuMetrics),
    ) -> Vec<u64> {
        let mut rates = ReportRates::default();
        let clock = Rc::new(Cell::new(0));
        let (start, mut opened) = (Instant::now(), Vec::new());
        for second in 0..200 {
            clock.set(second * 1_000);
            let (mut metrics, mut gpu) = Default::default();
            rates.collect(
                &mut metrics,
                &mut gpu,
                start + Duration::from_secs(second),
                || {
                    opened.push(second);
                    let (works, has_chip_counters) = open(second);
                    let source = works.map(|works| {
                        Box::new(Synthetic::new(&clock, works)) as Box<dyn ReportSource>
                    });
                    (source, has_chip_counters)
                },
                || Some(time(clock.get())),
            );
            check(second, &metrics, &gpu);
        }
        opened
    }

    /// Checks the readings of one second if each part works from the given second on.
    fn assert_rates(second: u64, metrics: &Metrics, gpu: &GpuMetrics, works_from: [u64; 3]) {
        let rate = |part| {
            let read = |second| time(second * 1_000 + part as u64 + 1);
            let reason = match second.checked_sub(works_from[part]) {
                None => Reason::READ_FAILED,
                Some(0) => Reason::NO_WINDOW,
                // The GPU power checks the chip power.
                Some(_) if part == CHIP_ENERGY && second <= works_from[GPU_ENERGY] => {
                    Reason::INCOMPLETE
                }
                Some(_) => {
                    return Ok(SampleWindow::between(read(second - 1), read(second)).unwrap());
                }
            };
            Err((read(second).unix_ms, reason))
        };
        let watts = |part, value| match rate(part) {
            Ok(window) => {
                let source = Source::MACOS_IOREPORT;
                Some(Metric::estimated_over(value, Unit::Watts, source, window))
            }
            Err((at, reason)) => missing(Unit::Watts, Source::MACOS_IOREPORT, at, reason),
        };
        assert_eq!(gpu.core_power, watts(GPU_ENERGY, 2.0), "{second}");
        assert_eq!(metrics.cpu_power, watts(CHIP_ENERGY, 5.0), "{second}");
        assert_eq!(metrics.ane_power, watts(CHIP_ENERGY, 0.0), "{second}");
        assert_eq!(metrics.chip_power, watts(CHIP_ENERGY, 9.0), "{second}");
        let half = match rate(RESIDENCY) {
            Ok(window) => {
                let source = Source::MACOS_IOREPORT;
                Some(Metric::measured_over(50.0, Unit::Percent, source, window))
            }
            Err((at, reason)) => missing(Unit::Percent, Source::MACOS_IOREPORT, at, reason),
        };
        assert_eq!(gpu.active_residency, half, "{second}");
    }

    #[test]
    fn a_missing_part_heals_or_stays_away_and_the_others_keep_touching_windows() {
        let healthy = sample_each_second(
            |_| (Some([true; 3]), true),
            |second, metrics, gpu| assert_rates(second, metrics, gpu, [0; 3]),
        );
        assert_eq!(healthy, [0]);
        for part in [GPU_ENERGY, CHIP_ENERGY, RESIDENCY] {
            for (works_from, openings) in [(60, &[0, 60][..]), (u64::MAX, &[0, 60, 180])] {
                let mut from = [0; 3];
                from[part] = works_from;
                let opened = sample_each_second(
                    |second| (Some(from.map(|from| from <= second)), true),
                    |second, metrics, gpu| assert_rates(second, metrics, gpu, from),
                );
                assert_eq!(opened, openings, "part {part}");
            }
        }
    }

    #[test]
    fn a_standstill_between_a_read_and_its_time_gives_no_window() {
        for late in [GPU_ENERGY, CHIP_ENERGY, RESIDENCY] {
            let mut rates = ReportRates::default();
            let clock = Rc::new(Cell::new(0));
            let source = Box::new(Synthetic::new(&clock, [true; 3]));
            let mut source = Some(source as Box<dyn ReportSource>);
            for second in 0..5 {
                clock.set(second * 1_000);
                let part = Cell::new(0);
                let now = || {
                    if part.replace(part.get() + 1) == late && second == 2 {
                        clock.set(clock.get() + 150);
                    }
                    Some(time(clock.get()))
                };
                let (mut metrics, mut gpu) = Default::default();
                let sample = Instant::now();
                rates.collect(
                    &mut metrics,
                    &mut gpu,
                    sample,
                    || (source.take(), true),
                    now,
                );
                let readings = [gpu.core_power, metrics.chip_power, gpu.active_residency];
                for (part, reading) in readings.into_iter().enumerate() {
                    let expected = match second {
                        0 => Some(Reason::NO_WINDOW),
                        // The late time ends one window and begins the next.
                        2 | 3 if part == late => Some(Reason::NO_WINDOW),
                        2 | 3 if (late, part) == (GPU_ENERGY, CHIP_ENERGY) => {
                            Some(Reason::INCOMPLETE)
                        }
                        _ => None,
                    };
                    let reason = match reading.unwrap() {
                        Metric::Unavailable { reason, .. } => Some(reason),
                        _ => None,
                    };
                    assert_eq!(
                        reason, expected,
                        "late {late}, second {second}, part {part}"
                    );
                }
            }
        }
    }

    /// Opening takes 0.2 s of computing. On a computer whose processors are all busy that can be
    /// several seconds without a sample. So a wait for a processor must not lead to it. It must not
    /// give a wrong value either.
    #[test]
    fn a_read_that_waits_for_a_processor_gives_no_value_and_opens_nothing_again() {
        for late in [GPU_ENERGY, CHIP_ENERGY, RESIDENCY] {
            let mut rates = ReportRates::default();
            let clock = Rc::new(Cell::new(0));
            let (start, mut opened) = (Instant::now(), Vec::new());
            for second in 0..200 {
                clock.set(second * 1_000);
                let (mut metrics, mut gpu) = Default::default();
                let open = || {
                    opened.push(second);
                    let mut source = Synthetic::new(&clock, [true; 3]);
                    source.waits_ms[late] = 50;
                    (Some(Box::new(source) as Box<dyn ReportSource>), true)
                };
                let now = || Some(time(clock.get()));
                let sample = start + Duration::from_secs(second);
                rates.collect(&mut metrics, &mut gpu, sample, open, now);
                let readings = [gpu.core_power, metrics.chip_power, gpu.active_residency];
                for (part, reading) in readings.into_iter().enumerate() {
                    let expected = match second {
                        _ if part == late => Some(Reason::NO_WINDOW),
                        0 => Some(Reason::NO_WINDOW),
                        _ if (late, part) == (GPU_ENERGY, CHIP_ENERGY) => Some(Reason::INCOMPLETE),
                        _ => None,
                    };
                    let reason = match reading.unwrap() {
                        Metric::Unavailable { reason, .. } => Some(reason),
                        _ => None,
                    };
                    assert_eq!(reason, expected, "late {late}, {second}, part {part}");
                }
            }
            assert_eq!(opened, [0], "late {late}");
        }
    }

    #[test]
    fn a_chip_without_the_chip_counters_has_no_such_readings() {
        let chip = |metrics: &Metrics| {
            [&metrics.cpu_power, &metrics.ane_power, &metrics.chip_power].map(Option::is_some)
        };
        // They are not expected, so the source stays open.
        let opened = sample_each_second(
            |_| (Some([true, false, true]), false),
            |second, metrics, gpu| {
                assert_eq!(chip(metrics), [false; 3]);
                let measured = matches!(gpu.active_residency, Some(Metric::Measured { .. }));
                assert_eq!(measured, second > 0);
            },
        );
        assert_eq!(opened, [0]);
        // A lookup that fails once says nothing about the chip. The next one does.
        let opened = sample_each_second(
            |second| (Some([true, false, true]), second == 0),
            |second, metrics, _| assert_eq!(chip(metrics), [second < 60; 3]),
        );
        assert_eq!(opened, [0, 60]);
    }

    #[test]
    fn blocked_sources_never_invent_a_zero() {
        for (works, has_chip_counters) in [
            (None, true),
            (None, false),
            (Some([false; 3]), true),
            (Some([false; 3]), false),
        ] {
            let opened = sample_each_second(
                |_| (works, has_chip_counters),
                |second, metrics, gpu| {
                    // Nothing takes time if there is no source.
                    let at = |part| match works {
                        Some(_) => time(second * 1_000 + part as u64 + 1).unix_ms,
                        None => time(second * 1_000).unix_ms,
                    };
                    let failed = |unit, part| {
                        missing(unit, Source::MACOS_IOREPORT, at(part), Reason::READ_FAILED)
                    };
                    assert_eq!(gpu.core_power, failed(Unit::Watts, GPU_ENERGY));
                    assert_eq!(gpu.active_residency, failed(Unit::Percent, RESIDENCY));
                    // A chip outside the table has no such counter at all.
                    let chip = failed(Unit::Watts, CHIP_ENERGY).filter(|_| has_chip_counters);
                    for power in [&metrics.cpu_power, &metrics.ane_power, &metrics.chip_power] {
                        assert_eq!(*power, chip);
                    }
                },
            );
            assert_eq!(opened, [0, 60, 180]);
        }
        let no_ticks = Reading::new(None, Some(time(0)));
        assert_eq!(
            Some(cpu_usage(&mut Previous::default(), no_ticks)),
            missing(Unit::Percent, Source::MACH_CPU, 1_000, Reason::READ_FAILED)
        );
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
            assert!(host.cpu_ticks().unwrap().len() >= online as usize);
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
