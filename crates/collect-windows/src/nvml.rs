//! Power of NVIDIA GPUs, read from the display driver's own NVML library.

use crate::gpu::Address;
use t3th3r_proto::v2::Reason;

/// One device that NVML lists.
pub(super) struct Board {
    /// Unknown if NVML did not say it, or if the key cannot hold its PCI domain.
    pub address: Option<Address>,
    pub watts: Result<f64, Reason>,
}

/// The power of the GPU at this address.
pub(super) fn board_power(boards: &[Board], address: Address) -> Result<f64, Reason> {
    let mut found = boards.iter().filter(|board| board.address == Some(address));
    match (found.next(), found.next()) {
        (Some(board), None) => board.watts.clone(),
        (Some(_), Some(_)) => Err(Reason::READ_FAILED),
        // It could be the one that did not say its address.
        _ if boards.iter().any(|board| board.address.is_none()) => Err(Reason::INCOMPLETE),
        _ => Err(Reason::NOT_PRESENT),
    }
}

fn boards(devices: u32, board: impl FnMut(u32) -> Board) -> Result<Vec<Board>, Reason> {
    const MAX_DEVICES: u32 = 256;
    if devices > MAX_DEVICES {
        return Err(Reason::OUT_OF_RANGE);
    }
    Ok((0..devices).map(board).collect())
}

fn address(domain: u32, bus: u32, device: u32) -> Option<Address> {
    // NVML always writes function 0 in its bus ID and has no field for it.
    Address::new(bus, device, 0).filter(|_| domain == 0)
}

fn watts(status: i32, milliwatts: u32) -> Result<f64, Reason> {
    if status != 0 || milliwatts == u32::MAX {
        return Err(reason(status));
    }
    Ok(f64::from(milliwatts) / 1000.0)
}

/// The reason behind an nvmlReturn_t.
fn reason(status: i32) -> Reason {
    const NOT_SUPPORTED: i32 = 3;
    const NO_PERMISSION: i32 = 4;
    const DRIVER_NOT_LOADED: i32 = 9;
    match status {
        NOT_SUPPORTED => Reason::NOT_PRESENT,
        NO_PERMISSION => Reason::ACCESS_DENIED,
        DRIVER_NOT_LOADED => Reason::NO_DRIVER,
        _ => Reason::READ_FAILED,
    }
}

#[cfg(windows)]
pub(super) use native::Nvml;

#[cfg(windows)]
mod native {
    use super::{Board, address, boards, reason, watts};
    use std::ffi::{CStr, c_char, c_void};
    use std::mem::{offset_of, size_of};
    use std::ptr::{NonNull, null_mut};
    use t3th3r_proto::v2::Reason;

    type Device = *mut c_void;
    // nvmlReturn_t. Zero is NVML_SUCCESS.
    type Status = i32;
    type Lifecycle = unsafe extern "C" fn() -> Status;
    type DeviceCount = unsafe extern "C" fn(*mut u32) -> Status;
    type DeviceByIndex = unsafe extern "C" fn(u32, *mut Device) -> Status;
    type PciInfoV3 = unsafe extern "C" fn(Device, *mut PciInfo) -> Status;
    type PowerUsage = unsafe extern "C" fn(Device, *mut u32) -> Status;

    /// nvmlPciInfo_t in nvml.h.
    #[repr(C)]
    #[derive(Default)]
    struct PciInfo {
        bus_id_legacy: [u8; 16],
        domain: u32,
        bus: u32,
        device: u32,
        device_id: u32,
        subsystem_id: u32,
        bus_id: [u8; 32],
    }

    const _: () = {
        assert!(size_of::<PciInfo>() == 68);
        assert!(offset_of!(PciInfo, domain) == 16);
        assert!(offset_of!(PciInfo, bus) == 20);
        assert!(offset_of!(PciInfo, device) == 24);
        assert!(offset_of!(PciInfo, bus_id) == 36);
    };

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
        pci_info: PciInfoV3,
        power_usage: PowerUsage,
        _library: Library,
    }

    impl Nvml {
        /// `no_driver` if no NVIDIA display driver put NVML in System32. Older
        /// standard drivers keep it under Program Files instead.
        pub(crate) fn open() -> Result<Self, Reason> {
            let library = Library::from_system32("nvml.dll").ok_or(Reason::NO_DRIVER)?;
            macro_rules! function {
                ($name:expr, $type:ty) => {{
                    let symbol = library.symbol($name).ok_or(Reason::READ_FAILED)?;
                    // SAFETY: The type matches the documented NVML prototype.
                    unsafe { std::mem::transmute::<NonNull<c_void>, $type>(symbol) }
                }};
            }
            let init = function!(c"nvmlInit_v2", Lifecycle);
            let shutdown = function!(c"nvmlShutdown", Lifecycle);
            let device_count = function!(c"nvmlDeviceGetCount_v2", DeviceCount);
            let device_by_index = function!(c"nvmlDeviceGetHandleByIndex_v2", DeviceByIndex);
            let pci_info = function!(c"nvmlDeviceGetPciInfo_v3", PciInfoV3);
            let power_usage = function!(c"nvmlDeviceGetPowerUsage", PowerUsage);
            // SAFETY: The library is loaded. Only a started session is shut down.
            match unsafe { init() } {
                0 => Ok(Self {
                    shutdown,
                    device_count,
                    device_by_index,
                    pci_info,
                    power_usage,
                    _library: library,
                }),
                status => Err(reason(status)),
            }
        }

        /// The address and power of every NVIDIA GPU.
        pub(crate) fn boards(&self) -> Result<Vec<Board>, Reason> {
            let mut devices = 0;
            // SAFETY: The session is initialized and the pointer is valid for writes.
            match unsafe { (self.device_count)(&mut devices) } {
                0 => boards(devices, |index| self.board(index)),
                status => Err(reason(status)),
            }
        }

        fn board(&self, index: u32) -> Board {
            let mut device = null_mut();
            // SAFETY: The session is initialized and the pointer is valid for writes.
            let status = unsafe { (self.device_by_index)(index, &mut device) };
            if status != 0 || device.is_null() {
                return Board {
                    address: None,
                    watts: Err(reason(status)),
                };
            }
            let mut pci = PciInfo::default();
            let mut milliwatts = u32::MAX;
            // SAFETY: The handle is valid, and both outputs have the documented type.
            let (located, status) = unsafe {
                (
                    (self.pci_info)(device, &mut pci) == 0,
                    (self.power_usage)(device, &mut milliwatts),
                )
            };
            Board {
                address: address(pci.domain, pci.bus, pci.device).filter(|_| located),
                watts: watts(status, milliwatts),
            }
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
        use super::Nvml;
        use crate::WindowsCollector;
        use std::ptr;
        use t3th3r_proto::v2::{Collector, Metric, Reason};

        #[test]
        fn a_pc_without_the_library_says_so() {
            match Nvml::open() {
                Ok(session) => assert!(session.boards().is_ok()),
                Err(reason) => assert_eq!(reason, Reason::NO_DRIVER),
            }
        }

        #[test]
        #[ignore = "requires an NVIDIA display driver"]
        fn installed_driver_reports_power_twice_in_one_session() {
            let collector = WindowsCollector::default();
            let mut sessions = Vec::new();
            for _ in 0..2 {
                let gpus = collector.collect().gpus;
                assert!(gpus.iter().any(|gpu| matches!(
                    gpu.metrics.board_power,
                    Some(Metric::Measured { value, .. }) if (0.5..5_000.0).contains(&value)
                )));
                let session = collector.nvml.get().and_then(|nvml| nvml.as_ref().ok());
                sessions.push(ptr::from_ref(session.expect("one session per run")));
            }
            assert_eq!(sessions[0], sessions[1]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board(bus: u32, watts: Result<f64, Reason>) -> Board {
        Board {
            address: address(0, bus, 0),
            watts,
        }
    }

    #[test]
    fn power_belongs_to_the_gpu_at_the_same_address() {
        let at = |bus| Address::new(bus, 0, 0).unwrap();
        let listed = [
            board(1, Ok(8.25)),
            board(2, Err(Reason::NOT_PRESENT)),
            board(0x41, Ok(0.0)),
        ];
        assert_eq!(board_power(&listed, at(1)), Ok(8.25));
        assert_eq!(board_power(&listed, at(2)), Err(Reason::NOT_PRESENT));
        assert_eq!(board_power(&listed, at(0x41)), Ok(0.0));
        // A GPU that NVML does not list.
        assert_eq!(board_power(&listed, at(3)), Err(Reason::NOT_PRESENT));
        assert_eq!(board_power(&[], at(1)), Err(Reason::NOT_PRESENT));
        let other_function = Address::new(1, 0, 1).unwrap();
        assert!(board_power(&listed, other_function).is_err());
    }

    #[test]
    fn a_board_without_an_address_hides_only_the_gpu_that_is_missing() {
        let at = |bus| Address::new(bus, 0, 0).unwrap();
        let nameless = Board {
            address: None,
            watts: Ok(99.0),
        };
        let listed = [board(1, Ok(8.25)), nameless];
        assert_eq!(board_power(&listed, at(1)), Ok(8.25));
        assert_eq!(board_power(&listed, at(2)), Err(Reason::INCOMPLETE));
        let twice = [board(1, Ok(8.25)), board(1, Ok(9.25))];
        assert_eq!(board_power(&twice, at(1)), Err(Reason::READ_FAILED));
    }

    #[test]
    fn an_address_has_the_pci_domain_of_the_key() {
        assert_eq!(address(0, 0x41, 3), Address::new(0x41, 3, 0));
        assert!(address(0, 0x41, 3).is_some());
        assert_eq!(address(1, 0x41, 3), None);
        assert_eq!(address(0, 0x100, 0), None);
    }

    #[test]
    fn milliwatts_become_watts_and_a_failure_says_why() {
        assert_eq!(watts(0, 8_253), Ok(8.253));
        assert_eq!(watts(0, 0), Ok(0.0));
        // The value that a call leaves behind when it writes nothing.
        assert_eq!(watts(0, u32::MAX), Err(Reason::READ_FAILED));
        for (status, expected) in [
            (3, Reason::NOT_PRESENT),
            (4, Reason::ACCESS_DENIED),
            (9, Reason::NO_DRIVER),
            (15, Reason::READ_FAILED),
            (999, Reason::READ_FAILED),
        ] {
            assert_eq!(watts(status, 1_000), Err(expected), "{status}");
        }
    }

    #[test]
    fn every_device_is_read_and_a_broken_count_is_not_followed() {
        let list = |devices| {
            let mut indexes = Vec::new();
            let boards = boards(devices, |index| {
                indexes.push(index);
                board(index, Ok(1.0))
            });
            (boards.map(|boards| boards.len()), indexes)
        };
        assert_eq!(list(3), (Ok(3), vec![0, 1, 2]));
        assert_eq!(list(0), (Ok(0), vec![]));
        assert_eq!(list(u32::MAX), (Err(Reason::OUT_OF_RANGE), vec![]));
    }
}
