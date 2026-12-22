//! What the machine is, and how many CPU cores it has.

use t3th3r_proto::v2::FormFactor;

/// The meaning of a POWER_PLATFORM_ROLE from winnt.h.
fn form_factor(role: i32) -> Option<FormFactor> {
    match role {
        // Mobile and slate.
        2 | 8 => Some(FormFactor::LAPTOP),
        // Desktop, workstation, and the three kinds of server.
        1 | 3 | 4 | 5 | 7 => Some(FormFactor::DESKTOP),
        _ => None,
    }
}

/// The text up to the first zero. Empty text says nothing, so it is unknown too.
pub(super) fn known_text(text: &[u16]) -> Option<String> {
    let end = text.iter().position(|&unit| unit == 0)?;
    let text = String::from_utf16(&text[..end]).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The number of SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX records, one for each
/// CPU core. Each begins with its kind and its own size.
fn core_records(mut records: &[u8]) -> Option<u64> {
    const PROCESSOR_CORE: u32 = 0;
    let mut cores = 0;
    while !records.is_empty() {
        let (kind, rest) = records.split_first_chunk()?;
        let size = u32::from_ne_bytes(*rest.first_chunk()?) as usize;
        if u32::from_ne_bytes(*kind) != PROCESSOR_CORE || size < 8 {
            return None;
        }
        records = records.get(size..)?;
        cores += 1;
    }
    (cores > 0).then_some(cores)
}

#[cfg(windows)]
pub(super) use native::{facts, physical_cores};

#[cfg(windows)]
mod native {
    use super::{core_records, form_factor, known_text};
    use std::ffi::c_void;
    use std::mem::{offset_of, size_of, size_of_val};
    use std::ptr::{null_mut, without_provenance_mut};
    use t3th3r_proto::v2::{DeviceFacts, Fact, Source};

    const POWER_PLATFORM_ROLE_V2: u32 = 2;
    const RELATION_PROCESSOR_CORE: i32 = 0;
    const RRF_RT_REG_SZ: u32 = 2;
    // winreg.h extends the sign of this 32-bit number.
    const HKEY_LOCAL_MACHINE: usize = 0x8000_0002_u32 as i32 as usize;

    /// RTL_OSVERSIONINFOW
    #[repr(C)]
    struct Version {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        service_pack: [u16; 128],
    }

    // The Windows CI SDK check verifies this layout.
    const _: () = {
        assert!(size_of::<Version>() == 276);
        assert!(offset_of!(Version, major) == 4);
        assert!(offset_of!(Version, minor) == 8);
        assert!(offset_of!(Version, build) == 12);
    };

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(version: *mut Version) -> i32;
    }

    #[link(name = "powrprof")]
    unsafe extern "system" {
        fn PowerDeterminePlatformRoleEx(version: u32) -> i32;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegGetValueW(
            key: *mut c_void,
            subkey: *const u16,
            value: *const u16,
            flags: u32,
            kind: *mut u32,
            data: *mut c_void,
            size: *mut u32,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLogicalProcessorInformationEx(
            relationship: i32,
            records: *mut c_void,
            size: *mut u32,
        ) -> i32;
    }

    pub(crate) fn facts() -> DeviceFacts {
        // SAFETY: The call takes a documented version number and no pointers.
        let role = unsafe { PowerDeterminePlatformRoleEx(POWER_PLATFORM_ROLE_V2) };
        DeviceFacts {
            os_version: os_version().map(|value| Fact {
                value,
                source: Source::WINDOWS_SYSTEM_INFO,
            }),
            model: registry_text(r"HARDWARE\DESCRIPTION\System\BIOS", "SystemProductName"),
            cpu_name: registry_text(
                r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
                "ProcessorNameString",
            ),
            form_factor: form_factor(role).map(|value| Fact {
                value,
                source: Source::WINDOWS_POWER,
            }),
        }
    }

    // GetVersionEx reports Windows 8 to a program without a manifest.
    fn os_version() -> Option<String> {
        let mut version = Version {
            size: size_of::<Version>() as u32,
            major: 0,
            minor: 0,
            build: 0,
            platform: 0,
            service_pack: [0; 128],
        };
        // SAFETY: The structure is writable and says its own size.
        let read = unsafe { RtlGetVersion(&mut version) } == 0;
        let Version {
            major,
            minor,
            build,
            ..
        } = version;
        read.then(|| format!("{major}.{minor}.{build}"))
    }

    fn registry_text(key: &str, value: &str) -> Option<Fact<String>> {
        let terminated = |name: &str| name.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (key, value) = (terminated(key), terminated(value));
        let mut text = [0_u16; 256];
        let mut size = size_of_val(&text) as u32;
        // SAFETY: Both names are terminated, and the buffer is writable for the
        // size given. The call only reads text. A longer one fails instead of
        // being cut.
        let status = unsafe {
            RegGetValueW(
                without_provenance_mut(HKEY_LOCAL_MACHINE),
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                text.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status != 0 {
            return None;
        }
        Some(Fact {
            value: known_text(&text)?,
            source: Source::WINDOWS_REGISTRY,
        })
    }

    pub(crate) fn physical_cores() -> Option<u64> {
        const MAX_BYTES: u32 = 1024 * 1024;
        let mut size = 0;
        // SAFETY: Without a buffer the call only returns the size that it needs.
        unsafe { GetLogicalProcessorInformationEx(RELATION_PROCESSOR_CORE, null_mut(), &mut size) };
        if !(1..=MAX_BYTES).contains(&size) {
            return None;
        }
        // The records hold values of 8 bytes, so align the buffer for them.
        let mut records = vec![0_u64; (size as usize).div_ceil(size_of::<u64>())];
        // SAFETY: The buffer is aligned and writable for at least size bytes.
        let read = unsafe {
            GetLogicalProcessorInformationEx(
                RELATION_PROCESSOR_CORE,
                records.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if read == 0 {
            return None;
        }
        let bytes: Vec<u8> = records.into_iter().flat_map(u64::to_ne_bytes).collect();
        core_records(bytes.get(..size as usize)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_form_factor_is_known_only_for_a_laptop_or_a_desktop() {
        for (role, expected) in [
            (0, None), // unspecified
            (1, Some(FormFactor::DESKTOP)),
            (2, Some(FormFactor::LAPTOP)),  // mobile
            (3, Some(FormFactor::DESKTOP)), // workstation
            (4, Some(FormFactor::DESKTOP)), // enterprise server
            (5, Some(FormFactor::DESKTOP)), // small office server
            (6, None),                      // appliance
            (7, Some(FormFactor::DESKTOP)), // performance server
            (8, Some(FormFactor::LAPTOP)),  // slate
            (9, None),
            (-1, None),
        ] {
            assert_eq!(form_factor(role), expected, "{role}");
        }
    }

    #[test]
    fn text_ends_at_the_first_zero_and_is_trimmed_and_not_empty() {
        let text = |value: &str| known_text(&value.encode_utf16().collect::<Vec<_>>());
        assert_eq!(
            text("Example CPU   \0old\0").as_deref(),
            Some("Example CPU")
        );
        assert_eq!(text("\0"), None);
        assert_eq!(text("  \0"), None);
        assert_eq!(text("no end"), None);
        assert_eq!(known_text(&[0xd800, 0]), None);
    }

    #[test]
    fn every_record_is_one_core_whatever_its_size() {
        let record = |kind: u32, size: u32| {
            let mut bytes = vec![0xff; size.max(8) as usize];
            bytes[..4].copy_from_slice(&kind.to_ne_bytes());
            bytes[4..8].copy_from_slice(&size.to_ne_bytes());
            bytes
        };
        assert_eq!(core_records(&record(0, 48)), Some(1));
        let mixed = [record(0, 48), record(0, 64), record(0, 48)].concat();
        assert_eq!(core_records(&mixed), Some(3));
        // No core, a cut record, another kind and a size that leads nowhere.
        assert_eq!(core_records(&[]), None);
        assert_eq!(core_records(&mixed[..mixed.len() - 1]), None);
        assert_eq!(core_records(&mixed[..52]), None);
        assert_eq!(core_records(&record(2, 48)), None);
        assert_eq!(core_records(&record(0, 0)), None);
        assert_eq!(core_records(&record(0, 7)), None);
    }
}
