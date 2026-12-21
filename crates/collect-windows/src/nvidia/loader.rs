//! Native x64 desktop Windows only. Trust the running agent and its local
//! directory, Windows, System32 and the installed driver. Never search for a
//! vendor library, accept a path argument or relax the policy after failure.
use super::authenticode;
use std::ffi::{CStr, c_char, c_void};
use std::process::Command;
use std::ptr::{null_mut, without_provenance_mut};
use t3th3r_proto::nvidia::Reason;

pub(super) type Handle = *mut c_void;
const INVALID_HANDLE: Handle = without_provenance_mut(usize::MAX);
const FILE_NOT_FOUND: u32 = 2;
const MOD_NOT_FOUND: u32 = 126;
const SYSTEM32: u32 = 0x800; // LOAD_LIBRARY_SEARCH_SYSTEM32
const SIGNED_TARGET: u32 = 0x80; // LOAD_LIBRARY_REQUIRE_SIGNED_TARGET

#[repr(C)]
#[derive(Default)]
struct AttributeTag {
    attributes: u32,
    tag: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLastError() -> u32;
    fn GetCurrentProcess() -> Handle;
    fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
    fn GetSystemWindowsDirectoryW(buffer: *mut u16, size: u32) -> u32;
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn GetModuleFileNameW(module: Handle, buffer: *mut u16, size: u32) -> u32;
    fn GetModuleHandleW(name: *const u16) -> Handle;
    fn GetModuleHandleExW(flags: u32, name: *const u16, module: *mut Handle) -> i32;
    fn GetProcAddress(module: Handle, name: *const c_char) -> Handle;
    fn SetDefaultDllDirectories(flags: u32) -> i32;
    fn SetErrorMode(mode: u32) -> u32;
    fn LoadLibraryExW(name: *const u16, reserved: Handle, flags: u32) -> Handle;
    fn FreeLibrary(module: Handle) -> i32;
    fn GetFileAttributesW(name: *const u16) -> u32;
    fn CreateFileW(
        path: *const u16,
        access: u32,
        share: u32,
        security: Handle,
        creation: u32,
        flags: u32,
        template: Handle,
    ) -> Handle;
    fn GetFileInformationByHandleEx(
        file: Handle,
        class: i32,
        info: *mut AttributeTag,
        size: u32,
    ) -> i32;
    fn GetFinalPathNameByHandleW(file: Handle, buffer: *mut u16, size: u32, flags: u32) -> u32;
    fn GetFileType(file: Handle) -> u32;
    fn CloseHandle(file: Handle) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn path_from(read: impl FnOnce(*mut u16, u32) -> u32) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let n = read(buffer.as_mut_ptr(), buffer.len() as u32) as usize;
    if n == 0 || n >= buffer.len() || buffer[n] != 0 || buffer[..n].contains(&0) {
        return None;
    }
    String::from_utf16(&buffer[..n]).ok()
}

fn module_path(module: Handle) -> Option<String> {
    path_from(|buf, len| {
        let n = unsafe { GetModuleFileNameW(module, buf, len) };
        #[cfg(test)]
        if n == 0 {
            let error = unsafe { GetLastError() };
            eprintln!("Module name unavailable (Win32 {error})");
        } else if n >= len {
            eprintln!("Module name truncated");
        }
        n
    })
}

fn fixed_local(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() > 3
        && bytes[0].is_ascii_alphabetic()
        && &bytes[1..3] == b":\\"
        && !path[3..].contains(['/', ':'])
        && path[3..]
            .split('\\')
            .all(|p| !p.is_empty() && !p.ends_with([' ', '.']))
        && unsafe { GetDriveTypeW(wide(&path[..3]).as_ptr()) == 3 } // DRIVE_FIXED
}

fn native_x64() -> bool {
    // Dynamic lookup keeps older Windows versions able to use the normal CLI.
    type IsWow64Process2 = unsafe extern "system" fn(Handle, *mut u16, *mut u16) -> i32;
    unsafe {
        let module = GetModuleHandleW(wide("kernel32.dll").as_ptr());
        if module.is_null() {
            return false;
        }
        let address = GetProcAddress(module, c"IsWow64Process2".as_ptr());
        if address.is_null() {
            return false;
        }
        let query = std::mem::transmute::<Handle, IsWow64Process2>(address);
        let (mut process, mut native) = (u16::MAX, 0);
        query(GetCurrentProcess(), &mut process, &mut native) != 0
            && process == 0
            && native == 0x8664
    }
}

struct SystemDirectory {
    root: String,
    system32: String,
}

fn plain_directory(attributes: u32) -> bool {
    attributes != u32::MAX && attributes & (0x10 | 0x400) == 0x10
}

fn expected_system32(root: &str, system32: &str) -> bool {
    system32.eq_ignore_ascii_case(&format!(r"{root}\System32"))
}

impl SystemDirectory {
    fn native() -> Option<Self> {
        let root = path_from(|buf, size| unsafe { GetSystemWindowsDirectoryW(buf, size) })?;
        let system32 = path_from(|buf, size| unsafe { GetSystemDirectoryW(buf, size) })?;
        if !native_x64()
            || !fixed_local(&root)
            || !expected_system32(&root, &system32)
            || ![&root, &system32]
                .into_iter()
                .all(|path| plain_directory(unsafe { GetFileAttributesW(wide(path).as_ptr()) }))
        {
            return None;
        }
        Some(Self { root, system32 })
    }
}

fn paths() -> Option<(String, SystemDirectory)> {
    let exe = module_path(null_mut())?;
    let exe = exe.strip_prefix(r"\\?\").unwrap_or(&exe);
    let system = SystemDirectory::native()?;
    if !fixed_local(exe) || !exe.to_ascii_lowercase().ends_with(".exe") {
        return None;
    }
    // DotLocal redirection can override even an absolute LoadLibraryEx path.
    // Refuse adjacent external manifests too. Check before spawning and again
    // before the child dynamically loads any verification or vendor DLL.
    for suffix in [".local", ".manifest"] {
        let path = wide(&format!("{exe}{suffix}"));
        if unsafe {
            GetFileAttributesW(path.as_ptr()) != u32::MAX || GetLastError() != FILE_NOT_FOUND
        } {
            return None;
        }
    }
    Some((exe.to_owned(), system))
}

/// Only the trusted local executable, with a fixed system working directory
/// and no inherited search paths, vendor overrides or unrelated environment.
pub fn worker_command() -> Result<Command, Reason> {
    let (exe, system) = paths().ok_or(Reason::TrustRejected)?;
    let mut cmd = Command::new(exe);
    cmd.current_dir(&system.system32)
        .env_clear()
        .env("SystemRoot", system.root);
    Ok(cmd)
}

struct LockedFile(Handle);

impl Drop for LockedFile {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

impl LockedFile {
    fn open(path: &str) -> Result<Self, Reason> {
        let name = wide(path);
        // GENERIC_READ, FILE_SHARE_READ (deny writes and deletion), OPEN_EXISTING,
        // FILE_FLAG_OPEN_REPARSE_POINT. Never follow the last component.
        let raw = unsafe {
            CreateFileW(
                name.as_ptr(),
                0x8000_0000,
                1,
                null_mut(),
                3,
                0x0020_0000,
                null_mut(),
            )
        };
        if raw == INVALID_HANDLE {
            return Err(if unsafe { GetLastError() } == FILE_NOT_FOUND {
                Reason::LibraryUnavailable
            } else {
                Reason::TrustRejected
            });
        }
        let file = Self(raw);
        let mut info = AttributeTag::default();
        // Only an ordinary disk file. FileAttributeTagInfo must have
        // neither DIRECTORY nor REPARSE_POINT set.
        if unsafe { GetFileType(raw) } != 1
            || unsafe {
                GetFileInformationByHandleEx(raw, 9, &mut info, size_of::<AttributeTag>() as u32)
            } == 0
            || info.attributes & (0x10 | 0x400) != 0
        {
            return Err(Reason::TrustRejected);
        }
        let actual = path_from(|buf, size| unsafe { GetFinalPathNameByHandleW(raw, buf, size, 0) });
        if !actual.is_some_and(|s| s.eq_ignore_ascii_case(&format!(r"\\?\{path}"))) {
            return Err(Reason::TrustRejected);
        }
        Ok(file)
    }
}

pub(super) struct Module(Handle);

impl Drop for Module {
    fn drop(&mut self) {
        unsafe { FreeLibrary(self.0) };
    }
}

impl Module {
    // Take ownership of a new loader reference. Both loading paths must
    // prove which image Windows actually mapped before resolving any export.
    fn checked(handle: Handle, path: &str) -> Result<Self, Reason> {
        if handle.is_null() {
            // Capture the OS error before any other Win32 call. Only the
            // native test harness gets a code. Never print paths or messages.
            #[cfg(test)]
            {
                let error = unsafe { GetLastError() };
                eprintln!("System32 load failed (Win32 {error})");
            }
            return Err(Reason::TrustRejected);
        }
        let module = Self(handle);
        let loaded = module_path(handle);
        if !loaded
            .as_ref()
            .is_some_and(|s| s.eq_ignore_ascii_case(path))
        {
            #[cfg(test)]
            match loaded {
                Some(_) => eprintln!("Loaded module path mismatch"),
                None => eprintln!("No valid loaded module path"),
            }
            return Err(Reason::TrustRejected);
        }
        Ok(module)
    }

    // Retain the module while using the pointer. Reject forwarded exports.
    pub(super) fn symbol(&self, name: &CStr) -> Option<Handle> {
        let address = unsafe { GetProcAddress(self.0, name.as_ptr()) };
        let mut owner = null_mut();
        // FROM_ADDRESS | UNCHANGED_REFCOUNT
        if address.is_null()
            || unsafe { GetModuleHandleExW(6, address.cast(), &mut owner) } == 0
            || owner != self.0
        {
            return None;
        }
        Some(address)
    }
}

fn not_loaded(name: &[u16]) -> bool {
    unsafe { GetModuleHandleW(name.as_ptr()).is_null() && GetLastError() == MOD_NOT_FOUND }
}

// Only these two Windows APIs are part of the platform trust root. This
// boundary accepts neither caller-supplied DLL names nor selectable flags.
// Retain both file locks until after releasing both module references.
struct PlatformTrust {
    wintrust: Module,
    crypt32: Module,
    _locks: [LockedFile; 2],
}

impl PlatformTrust {
    fn open(system: &SystemDirectory) -> Result<Self, Reason> {
        let names = ["wintrust.dll", "crypt32.dll"];
        let paths = names.map(|name| format!(r"{}\{name}", system.system32));
        let lock = |path: &str| LockedFile::open(path).map_err(|_| Reason::TrustRejected);
        // WinTrust may itself depend on Crypt32. Lock and validate both
        // protected system files before loading either one.
        let locks = [lock(&paths[0])?, lock(&paths[1])?];
        let full = paths.each_ref().map(|path| wide(path));
        for i in 0..2 {
            let name = wide(names[i]);
            let existing = unsafe { GetModuleHandleW(name.as_ptr()) };
            if existing.is_null() {
                if unsafe { GetLastError() } != MOD_NOT_FOUND {
                    return Err(Reason::TrustRejected);
                }
            } else if unsafe { GetModuleHandleW(full[i].as_ptr()) } != existing
                || !module_path(existing).is_some_and(|s| s.eq_ignore_ascii_case(&paths[i]))
            {
                return Err(Reason::TrustRejected);
            }
        }
        // Microsoft requires run-time linking of the WTHelper exports.
        // Use the native Windows system directory, with no fallback search.
        let load = |i: usize| {
            let handle = unsafe { LoadLibraryExW(full[i].as_ptr(), null_mut(), SYSTEM32) };
            let module = Module::checked(handle, &paths[i])?;
            if unsafe { GetModuleHandleW(full[i].as_ptr()) } != handle
                || unsafe { GetModuleHandleW(wide(names[i]).as_ptr()) } != handle
            {
                return Err(Reason::TrustRejected);
            }
            Ok(module)
        };
        Ok(Self {
            wintrust: load(0)?,
            crypt32: load(1)?,
            _locks: locks,
        })
    }
}

pub(super) fn with_verified_driver<T>(
    read: impl FnOnce(&Module) -> Result<T, Reason>,
) -> Result<T, Reason> {
    // Child only. Suppress critical error, fault and missing-file dialogs.
    unsafe { SetErrorMode(0x0001 | 0x0002 | 0x8000) };
    let (_, system) = paths().ok_or(Reason::TrustRejected)?;
    let name = wide("nvml.dll");
    if unsafe { SetDefaultDllDirectories(SYSTEM32) } == 0 || !not_loaded(&name) {
        return Err(Reason::TrustRejected);
    }
    let path = format!(r"{}\nvml.dll", system.system32);
    let full = wide(&path);
    let file = LockedFile::open(&path)?;
    let platform = PlatformTrust::open(&system)?;
    if !authenticode::verified(&platform.wintrust, &platform.crypt32, &full, file.0) {
        return Err(Reason::SignatureUnverified);
    }
    if !not_loaded(&name) {
        return Err(Reason::TrustRejected);
    }
    // The third-party file additionally requires a verified NVIDIA publisher
    // and OS load-time signature enforcement. No alternate load on failure.
    let handle = unsafe { LoadLibraryExW(full.as_ptr(), null_mut(), SYSTEM32 | SIGNED_TARGET) };
    let driver = Module::checked(handle, &path).map_err(|_| Reason::DriverLoadRejected)?;
    read(&driver)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_ambiguous_paths_before_opening_files() {
        for path in [
            "nvml.dll",
            r"\\remote\share\nvml.dll",
            r"\\?\C:\nvml.dll",
            r"C:relative",
            r"C:\dir\..\nvml.dll",
            r"C:\dir.\nvml.dll",
            r"C:\nvml.dll:stream",
            "C:/dir/nvml.dll",
            r"C:\\nvml.dll",
        ] {
            assert!(!fixed_local(path));
        }
        assert!(path_from(|_, size| size).is_none());
        assert!(path_from(|_, _| 0).is_none());
        assert!(path_from(|_, _| 2).is_none());
        assert!(plain_directory(0x10));
        for invalid in [0, 0x80, 0x400, 0x410, u32::MAX] {
            assert!(!plain_directory(invalid));
        }
        let root = r"C:\Windows";
        assert!(expected_system32(root, r"C:\WINDOWS\system32"));
        for path in [
            r"C:\System32",
            r"C:\Windows\SysWOW64",
            r"C:\Windows\System32\sub",
            r"D:\Windows\System32",
        ] {
            assert!(!expected_system32(root, path));
        }
    }

    #[test]
    fn system_verification_exports_reject_our_own_test_executable() {
        // No driver lookup, DLL fixture or certificate installation. The
        // local test executable must never pass the NVIDIA publisher check.
        let (exe, system) = paths().expect("trusted local test directory required");
        let file = LockedFile::open(&exe).unwrap();
        let platform = PlatformTrust::open(&system).unwrap();
        let trust = &platform.wintrust;
        let crypto = &platform.crypt32;
        for (module, name) in [(trust, "wintrust.dll"), (crypto, "crypt32.dll")] {
            let path = format!(r"{}\{name}", system.system32);
            assert!(module_path(module.0).is_some_and(|s| s.eq_ignore_ascii_case(&path)));
        }
        for name in [
            c"WinVerifyTrust",
            c"WTHelperProvDataFromStateData",
            c"WTHelperGetProvSignerFromChain",
            c"WTHelperGetProvCertFromChain",
        ] {
            assert!(trust.symbol(name).is_some());
        }
        assert!(crypto.symbol(c"CertGetNameStringW").is_some());
        assert!(crypto.symbol(c"T3TH3R_MissingExport").is_none());
        assert!(!authenticode::verified(trust, crypto, &wide(&exe), file.0));
    }
}
