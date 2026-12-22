//! Read-only I/O Registry lookups. They never open a connection to a driver.

use std::ffi::{CStr, c_char, c_void};
use std::ptr;

pub(crate) type Object = *const c_void;
pub(crate) type TypeId = unsafe extern "C" fn() -> usize;

const UTF8: u32 = 0x0800_0100;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFGetTypeID(object: Object) -> usize;
    fn CFRelease(object: Object);
    fn CFStringCreateWithCString(allocator: Object, string: *const c_char, encoding: u32)
    -> Object;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(boolean: Object) -> u8;
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    fn IOServiceGetMatchingService(
        main: libc::mach_port_t,
        matching: *mut c_void,
    ) -> libc::mach_port_t;
    fn IOObjectRelease(object: libc::mach_port_t) -> libc::kern_return_t;
    fn IORegistryEntryCreateCFProperty(
        entry: libc::mach_port_t,
        key: Object,
        allocator: Object,
        options: u32,
    ) -> Object;
}

/// One reference to a Core Foundation object, never null.
pub(crate) struct Owned(pub Object);

impl Owned {
    pub fn string(value: &CStr) -> Option<Self> {
        // SAFETY: Terminated string, default allocator. Create transfers ownership.
        let s = unsafe { CFStringCreateWithCString(ptr::null(), value.as_ptr(), UTF8) };
        (!s.is_null()).then(|| Self(s))
    }

    pub fn flag(&self) -> Option<bool> {
        // SAFETY: The object is live and its type is checked first.
        unsafe { is(self.0, CFBooleanGetTypeID).then(|| CFBooleanGetValue(self.0) != 0) }
    }
}

// Only the GPU entry of an Apple chip needs text and numbers.
#[cfg(any(target_arch = "aarch64", test))]
const SIGNED_64_BIT: isize = 4;

#[cfg(any(target_arch = "aarch64", test))]
unsafe extern "C" {
    fn CFStringGetTypeID() -> usize;
    fn CFStringGetCString(string: Object, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(number: Object, kind: isize, value: *mut i64) -> u8;
}

#[cfg(any(target_arch = "aarch64", test))]
impl Owned {
    pub fn text(&self) -> Option<String> {
        let mut buffer = [0u8; 256];
        // SAFETY: The object is live and its type is checked first. The call writes at most the
        // given size and fails when the text does not fit.
        let copied = unsafe {
            is(self.0, CFStringGetTypeID)
                && CFStringGetCString(
                    self.0,
                    buffer.as_mut_ptr().cast(),
                    buffer.len() as isize,
                    UTF8,
                ) != 0
        };
        copied.then(|| known_text(&buffer)).flatten()
    }

    pub fn number(&self) -> Option<i64> {
        let mut value = 0;
        // SAFETY: The object is live and its type is checked first. The output has the size of the
        // requested kind, and the call fails when the number does not fit.
        let exact = unsafe {
            is(self.0, CFNumberGetTypeID)
                && CFNumberGetValue(self.0, SIGNED_64_BIT, &mut value) != 0
        };
        exact.then_some(value)
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: Each non-null Create/Copy result owns one reference.
        unsafe { CFRelease(self.0) };
    }
}

/// SAFETY: A non-null object must be a live Core Foundation object.
pub(crate) unsafe fn is(object: Object, kind: TypeId) -> bool {
    !object.is_null() && unsafe { CFGetTypeID(object) == kind() }
}

/// The text up to the first zero byte. Empty text says nothing, so it is unknown too.
pub(crate) fn known_text(buffer: &[u8]) -> Option<String> {
    let text = CStr::from_bytes_until_nul(buffer).ok()?.to_str().ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

pub(crate) struct Service(pub libc::mach_port_t);

impl Service {
    /// One service of this class or of a class derived from it.
    pub fn find(class: &CStr) -> Option<Self> {
        // SAFETY: GetMatchingService consumes the non-null matching dictionary and returns one
        // owned service. The default main port is MACH_PORT_NULL.
        let service = unsafe {
            let matching = IOServiceMatching(class.as_ptr());
            if matching.is_null() {
                return None;
            }
            IOServiceGetMatchingService(0, matching)
        };
        (service != 0).then_some(Self(service))
    }

    pub fn property(&self, name: &CStr) -> Option<Owned> {
        let key = Owned::string(name)?;
        // SAFETY: The service and the key are live. Create transfers ownership.
        let value = unsafe { IORegistryEntryCreateCFProperty(self.0, key.0, ptr::null(), 0) };
        (!value.is_null()).then(|| Owned(value))
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        // SAFETY: Each service is owned exactly once.
        unsafe { IOObjectRelease(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" {
        static kCFBooleanTrue: Object;
        static kCFBooleanFalse: Object;
        fn CFRetain(object: Object) -> Object;
        fn CFNumberCreate(allocator: Object, kind: isize, value: *const c_void) -> Object;
    }

    fn number(value: i64) -> Owned {
        // SAFETY: The input has the size of the requested kind. Create transfers ownership.
        Owned(unsafe {
            CFNumberCreate(
                ptr::null(),
                SIGNED_64_BIT,
                ptr::from_ref(&value).cast::<c_void>(),
            )
        })
    }

    #[test]
    fn a_property_is_read_only_as_its_own_type() {
        // SAFETY: Both are constants of the framework. Retain gives each owner its reference.
        let [yes, no] = unsafe { [kCFBooleanTrue, kCFBooleanFalse].map(|b| Owned(CFRetain(b))) };
        let text = Owned::string(c"Example GPU").unwrap();
        let count = number(20);
        assert_eq!(text.text().as_deref(), Some("Example GPU"));
        assert_eq!((text.number(), text.flag()), (None, None));
        assert_eq!(count.number(), Some(20));
        assert_eq!((count.text(), count.flag()), (None, None));
        assert_eq!((yes.flag(), no.flag()), (Some(true), Some(false)));
        assert_eq!((yes.text(), yes.number()), (None, None));
        assert_eq!(number(-1).number(), Some(-1));
    }

    #[test]
    fn text_is_whole_trimmed_and_not_empty() {
        let text = |value: &CStr| Owned::string(value).unwrap().text();
        assert_eq!(text(c" Example Chip  ").as_deref(), Some("Example Chip"));
        assert_eq!(text(c""), None);
        assert_eq!(text(c"  "), None);
        let long = std::ffi::CString::new("x".repeat(256)).unwrap();
        assert_eq!(text(&long), None);
        assert_eq!(known_text(b"no end"), None);
        assert_eq!(known_text(b"\xff\0"), None);
    }

    #[test]
    fn a_service_is_found_by_class_and_a_missing_one_is_none() {
        let root = Service::find(c"IOPlatformExpertDevice").unwrap();
        assert!(root.property(c"T3TH3RMissing").is_none());
        assert!(Service::find(c"T3TH3RMissing").is_none());
    }
}
