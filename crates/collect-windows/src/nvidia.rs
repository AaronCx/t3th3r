//! Separate, one-shot readings for the sole device visible through NVML v2.
//! NVML indices do not identify DXGI adapters. Never feed these into v1.

use std::ffi::{CStr, c_void};
use std::ptr::null_mut;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use t3th3r_proto::nvidia::{Reading, Readings, Reason};

#[cfg(all(windows, target_arch = "x86_64"))]
mod authenticode;
#[cfg(all(windows, target_arch = "x86_64"))]
mod loader;
#[cfg(all(windows, target_arch = "x86_64"))]
pub use loader::worker_command;
#[cfg(all(windows, target_arch = "x86_64"))]
use loader::{Handle, Module};

type Device = *mut c_void;
type Status = i32;
const SUCCESS: Status = 0;
const NOT_SUPPORTED: Status = 3;
const GPU_DIE: i32 = 0;

// nvmlTemperature_v1_t. NVML_STRUCT_VERSION packs the size and major version.
#[repr(C)]
struct Temperature {
    version: u32,
    sensor: i32,
    degrees: i32,
}
const _: () = assert!(size_of::<Temperature>() == 12);
const TEMPERATURE_V1: u32 = (1 << 24) | size_of::<Temperature>() as u32;

type Lifecycle = unsafe extern "C" fn() -> Status;
type Count = unsafe extern "C" fn(*mut u32) -> Status;
type ByIndex = unsafe extern "C" fn(u32, *mut Device) -> Status;
type TemperatureV = unsafe extern "C" fn(Device, *mut Temperature) -> Status;
type LegacyTemperature = unsafe extern "C" fn(Device, i32, *mut u32) -> Status;
type PowerUsage = unsafe extern "C" fn(Device, *mut u32) -> Status;

struct Api {
    init: Lifecycle,
    shutdown: Lifecycle,
    count: Count,
    by_index: ByIndex,
    temperature: Option<TemperatureV>,
    legacy: Option<LegacyTemperature>,
    power: Option<PowerUsage>,
}

impl Api {
    // SAFETY: resolve only these documented function signatures in the
    // verified driver. The caller keeps the module loaded through shutdown.
    unsafe fn resolve(symbol: impl Fn(&CStr) -> Option<*mut c_void>) -> Option<Self> {
        macro_rules! export {
            ($name:expr, $ty:ty) => {
                symbol($name).map(|ptr| unsafe { std::mem::transmute::<*mut c_void, $ty>(ptr) })
            };
        }
        Some(Self {
            init: export!(c"nvmlInit_v2", Lifecycle)?,
            shutdown: export!(c"nvmlShutdown", Lifecycle)?,
            count: export!(c"nvmlDeviceGetCount_v2", Count)?,
            by_index: export!(c"nvmlDeviceGetHandleByIndex_v2", ByIndex)?,
            temperature: export!(c"nvmlDeviceGetTemperatureV", TemperatureV),
            legacy: export!(c"nvmlDeviceGetTemperature", LegacyTemperature),
            power: export!(c"nvmlDeviceGetPowerUsage", PowerUsage),
        })
    }
}

// Bound the *retrieval* time. Neither the age of a sensor update nor the
// start of a vendor-internal averaging interval is known.
fn timestamp(before: SystemTime, after: SystemTime, elapsed: Duration) -> Option<u64> {
    let span = after.duration_since(before).ok()?;
    if span.max(elapsed) > Duration::from_millis(100)
        || span.abs_diff(elapsed) > Duration::from_millis(20)
    {
        return None;
    }
    let midpoint = before
        .duration_since(UNIX_EPOCH)
        .ok()?
        .checked_add(span / 2)?;
    u64::try_from(midpoint.as_millis())
        .ok()
        .filter(|&time| time > 0)
}

fn sensor(call: impl FnOnce() -> (Status, u32)) -> Result<Reading, Reason> {
    let started = Instant::now();
    let before = SystemTime::now();
    let (status, raw) = call();
    let after = SystemTime::now();
    let elapsed = started.elapsed();
    match status {
        SUCCESS => Ok(match timestamp(before, after, elapsed) {
            Some(observed_at_unix_ms) => Reading::Measured {
                raw,
                observed_at_unix_ms,
            },
            None => Reading::Unavailable(Reason::Timing),
        }),
        NOT_SUPPORTED => Ok(Reading::Unavailable(Reason::SensorUnavailable)),
        // A lost GPU, invalid handle or other driver failure invalidates
        // the whole request, including any earlier successful call.
        _ => Err(Reason::DriverError),
    }
}

impl Api {
    fn require_one(&self) -> Result<(), Reason> {
        let mut count = 0;
        // v2 includes entries that the current user cannot access.
        if unsafe { (self.count)(&mut count) } != SUCCESS {
            return Err(Reason::DriverError);
        }
        if count != 1 {
            return Err(Reason::DeviceScope);
        }
        Ok(())
    }

    fn sample(&self) -> Result<Readings, Reason> {
        self.require_one()?;
        let mut device = null_mut();
        if unsafe { (self.by_index)(0, &mut device) } != SUCCESS || device.is_null() {
            return Err(Reason::DriverError);
        }
        // Only this handle is used. The legacy entry is for drivers predating
        // GetTemperatureV. Never retry a failed query via another API.
        let temperature = sensor(|| {
            let mut value = u32::MAX;
            let status = if let Some(read) = self.temperature {
                let mut data = Temperature {
                    version: TEMPERATURE_V1,
                    sensor: GPU_DIE,
                    degrees: i32::MIN,
                };
                let status = unsafe { read(device, &mut data) };
                if data.version == TEMPERATURE_V1 && data.sensor == GPU_DIE {
                    value = u32::try_from(data.degrees).unwrap_or(u32::MAX);
                }
                status
            } else if let Some(read) = self.legacy {
                unsafe { read(device, GPU_DIE, &mut value) }
            } else {
                NOT_SUPPORTED
            };
            (status, value)
        })?;
        let power = sensor(|| {
            let mut milliwatts = u32::MAX;
            let status = self.power.map_or(NOT_SUPPORTED, |read| unsafe {
                read(device, &mut milliwatts)
            });
            (status, milliwatts)
        })?;
        self.require_one()?;
        Ok(Readings { temperature, power })
    }

    fn collect(&self) -> Result<Readings, Reason> {
        if self.temperature.is_none() && self.legacy.is_none() && self.power.is_none() {
            return Err(Reason::SensorUnavailable);
        }
        if unsafe { (self.init)() } != SUCCESS {
            return Err(Reason::DriverError);
        }
        // Exactly one shutdown on every normal exit after successful init,
        // even after a count, permission, handle or sensor error.
        let result = self.sample();
        if unsafe { (self.shutdown)() } != SUCCESS {
            return Err(Reason::DriverError);
        }
        result
    }
}

/// Run only in the CLI's isolated one-shot child. The loader restricts the
/// DLL search policy for the lifetime of the calling process.
#[cfg(all(windows, target_arch = "x86_64"))]
pub fn collect_in_worker() -> Readings {
    loader::with_verified_driver(|module| {
        let api = unsafe { Api::resolve(|name| module.symbol(name)) }.ok_or(Reason::DriverError)?;
        api.collect()
    })
    .unwrap_or_else(Readings::failed)
}

#[cfg(test)]
mod tests;
