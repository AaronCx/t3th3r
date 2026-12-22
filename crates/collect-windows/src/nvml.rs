//! Power of NVIDIA GPUs, read from the display driver's own NVML library.

/// The sum over all devices in watts. One missing device would make the sum
/// too low, so it makes the reading unavailable.
fn total_watts(devices: u32, mut milliwatts: impl FnMut(u32) -> Option<u32>) -> Option<f64> {
    const MAX_DEVICES: u32 = 256;
    if !(1..=MAX_DEVICES).contains(&devices) {
        return None;
    }
    let mut total = 0_u64;
    for index in 0..devices {
        let reading = milliwatts(index).filter(|&value| value != u32::MAX)?;
        total += u64::from(reading);
    }
    Some(total as f64 / 1000.0)
}

#[cfg(windows)]
pub(super) use native::Nvml;

#[cfg(windows)]
mod native {
    use std::ffi::{CStr, c_char, c_void};
    use std::ptr::{NonNull, null_mut};

    type Device = *mut c_void;
    // nvmlReturn_t. Zero is NVML_SUCCESS.
    type Status = i32;
    type Lifecycle = unsafe extern "C" fn() -> Status;
    type DeviceCount = unsafe extern "C" fn(*mut u32) -> Status;
    type DeviceByIndex = unsafe extern "C" fn(u32, *mut Device) -> Status;
    type PowerUsage = unsafe extern "C" fn(Device, *mut u32) -> Status;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
        fn SetDefaultDllDirectories(flags: u32) -> i32;
        fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
        fn FreeLibrary(module: *mut c_void) -> i32;
    }

    struct Library(NonNull<c_void>);

    impl Library {
        /// Load a library by its full path in System32, where only an
        /// administrator can place files. From then on the whole process looks
        /// for further libraries only there, not in the current folder or PATH.
        fn from_system32(name: &str) -> Option<Self> {
            const SEARCH_SYSTEM32: u32 = 0x0800;
            let mut path = [0_u16; 260];
            // SAFETY: The buffer is writable for the size given.
            let length =
                unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
            // A return value beyond the buffer is the size that it would need.
            let directory = path.get(..length).filter(|path| !path.is_empty())?;
            let path: Vec<u16> = directory
                .iter()
                .copied()
                .chain(format!("\\{name}\0").encode_utf16())
                .collect();
            // SAFETY: The call takes a documented flag and no pointers.
            if unsafe { SetDefaultDllDirectories(SEARCH_SYSTEM32) } == 0 {
                return None;
            }
            // SAFETY: The path is terminated and lives through the call.
            let module = unsafe { LoadLibraryExW(path.as_ptr(), null_mut(), SEARCH_SYSTEM32) };
            NonNull::new(module).map(Self)
        }

        fn symbol(&self, name: &CStr) -> Option<NonNull<c_void>> {
            // SAFETY: The module is loaded and the name is terminated.
            NonNull::new(unsafe { GetProcAddress(self.0.as_ptr(), name.as_ptr()) })
        }
    }

    impl Drop for Library {
        fn drop(&mut self) {
            // SAFETY: This is the unique owner of one successful load.
            unsafe { FreeLibrary(self.0.as_ptr()) };
        }
    }

    /// One initialized NVML session. It loads the driver library once and keeps
    /// it for all samples of a run.
    pub(crate) struct Nvml {
        shutdown: Lifecycle,
        device_count: DeviceCount,
        device_by_index: DeviceByIndex,
        power_usage: PowerUsage,
        _library: Library,
    }

    impl Nvml {
        /// Returns nothing if no NVIDIA display driver put NVML in System32.
        /// Older standard drivers keep it under Program Files instead.
        pub(crate) fn open() -> Option<Self> {
            let library = Library::from_system32("nvml.dll")?;
            macro_rules! function {
                ($name:expr, $type:ty) => {
                    // SAFETY: The type matches the documented NVML prototype.
                    unsafe { std::mem::transmute::<NonNull<c_void>, $type>(library.symbol($name)?) }
                };
            }
            let init = function!(c"nvmlInit_v2", Lifecycle);
            let shutdown = function!(c"nvmlShutdown", Lifecycle);
            let device_count = function!(c"nvmlDeviceGetCount_v2", DeviceCount);
            let device_by_index = function!(c"nvmlDeviceGetHandleByIndex_v2", DeviceByIndex);
            let power_usage = function!(c"nvmlDeviceGetPowerUsage", PowerUsage);
            // SAFETY: The library is loaded. Only a started session is shut down.
            (unsafe { init() } == 0).then(|| Self {
                shutdown,
                device_count,
                device_by_index,
                power_usage,
                _library: library,
            })
        }

        /// Watts of every NVIDIA GPU together.
        pub(crate) fn watts(&self) -> Option<f64> {
            let mut devices = 0;
            // SAFETY: The session is initialized. All pointers are valid for writes.
            if unsafe { (self.device_count)(&mut devices) } != 0 {
                return None;
            }
            super::total_watts(devices, |index| {
                let mut device = null_mut();
                let mut milliwatts = u32::MAX;
                // SAFETY: As above. The handle is used only if the call succeeded.
                let read = unsafe {
                    (self.device_by_index)(index, &mut device) == 0
                        && !device.is_null()
                        && (self.power_usage)(device, &mut milliwatts) == 0
                };
                read.then_some(milliwatts)
            })
        }
    }

    impl Drop for Nvml {
        fn drop(&mut self) {
            // SAFETY: The session was started once. The library is a field, so
            // it is unloaded after this call.
            unsafe { (self.shutdown)() };
        }
    }

    #[cfg(test)]
    mod tests {
        use crate::WindowsCollector;
        use std::ptr;
        use t3th3r_proto::v1::{Collector, Metric};

        #[test]
        #[ignore = "requires an NVIDIA display driver"]
        fn installed_driver_reports_power_twice_in_one_session() {
            let collector = WindowsCollector::default();
            let mut sessions = Vec::new();
            for _ in 0..2 {
                let power = collector.collect().metrics.gpu_power;
                assert!(
                    matches!(power, Metric::Measured { value, .. } if (0.5..5_000.0).contains(&value))
                );
                let session = collector.nvml.get().and_then(Option::as_ref);
                sessions.push(ptr::from_ref(session.expect("one session per run")));
            }
            assert_eq!(sessions[0], sessions[1]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::total_watts;

    #[test]
    fn power_is_the_sum_over_all_devices_in_watts() {
        let readings = [8_253, 224_800, 0];
        let read = |index: u32| Some(readings[index as usize]);
        assert_eq!(total_watts(1, read), Some(8.253));
        assert_eq!(total_watts(3, read), Some(233.053));
        // The sum of two cards can pass the 32-bit range of one reading.
        assert_eq!(total_watts(2, |_| Some(u32::MAX - 1)), Some(8_589_934.588));
    }

    #[test]
    fn one_device_without_a_reading_makes_the_sum_unknown() {
        assert_eq!(total_watts(3, |index| (index != 1).then_some(9_000)), None);
        assert_eq!(total_watts(2, |index| (index != 1).then_some(9_000)), None);
        // The value that a call leaves behind when it writes nothing.
        assert_eq!(total_watts(1, |_| Some(u32::MAX)), None);
    }

    #[test]
    fn no_device_is_not_zero_watts_and_a_broken_count_is_not_followed() {
        assert_eq!(total_watts(0, |_| panic!("no device")), None);
        assert_eq!(total_watts(u32::MAX, |_| panic!("too many devices")), None);
    }
}
