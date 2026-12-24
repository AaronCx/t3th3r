//! A library of Windows or of a driver that is opened at run time.

use std::ffi::{CStr, c_char, c_void};
use std::ptr::{NonNull, null_mut};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
    fn SetDefaultDllDirectories(flags: u32) -> i32;
    fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
    fn FreeLibrary(module: *mut c_void) -> i32;
}

pub(super) struct Library(NonNull<c_void>);

impl Library {
    /// Load a library by its full path in System32, where only an
    /// administrator can place files. From then on the whole process looks
    /// for further libraries only there, not in the current folder or PATH.
    pub(super) fn from_system32(name: &str) -> Option<Self> {
        const SEARCH_SYSTEM32: u32 = 0x0800;
        let mut path = [0_u16; 260];
        // SAFETY: The buffer is writable for the size given.
        let length = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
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

    pub(super) fn symbol(&self, name: &CStr) -> Option<NonNull<c_void>> {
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
