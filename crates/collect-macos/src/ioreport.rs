//! Optional, read-only Apple Silicon IOReport access. This is private SPI.
//! Keep the ABI here. A missing symbol or channel costs only its own metric.

use crate::residency::{ELEMENT_BYTES, Frame, STATE_COUNT, Timebase};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::mem::MaybeUninit;
use std::ptr::{self, NonNull};

#[cfg(test)]
mod tests;

type Object = *const c_void;
type TypeId = unsafe extern "C" fn() -> usize;
type Property = unsafe extern "C" fn(Object) -> Object;
type CopyChannels = unsafe extern "C" fn(Object, Object, u64, u64, u64) -> Object;
type Subscribe = unsafe extern "C" fn(Object, Object, *mut Object, u64, Object) -> Object;
type Samples = unsafe extern "C" fn(Object, Object, Object) -> Object;
type Unit = unsafe extern "C" fn(Object) -> u64;
type Count = unsafe extern "C" fn(Object) -> c_int;
type StateName = unsafe extern "C" fn(Object, c_int) -> Object;

const LIBRARY: &CStr = c"/usr/lib/libIOReport.dylib";
const ASCII: u32 = 0x0600;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFGetTypeID(object: Object) -> usize;
    fn CFRelease(object: Object);
    fn CFArrayGetTypeID() -> usize;
    fn CFArrayGetCount(array: Object) -> isize;
    fn CFArrayGetValueAtIndex(array: Object, index: isize) -> Object;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFDictionaryGetValue(dictionary: Object, key: Object) -> Object;
    fn CFDataGetTypeID() -> usize;
    fn CFDataGetLength(data: Object) -> isize;
    fn CFDataGetBytePtr(data: Object) -> *const u8;
    fn CFStringGetTypeID() -> usize;
    fn CFStringCreateWithCString(allocator: Object, string: *const c_char, encoding: u32)
    -> Object;
    fn CFStringGetLength(string: Object) -> isize;
    fn CFStringGetCString(string: Object, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
}

unsafe extern "C" {
    fn _dyld_shared_cache_contains_path(path: *const c_char) -> bool;
}

struct Library(NonNull<c_void>);

impl Library {
    fn open() -> Option<Self> {
        // Absolute paths can still be redirected by dyld overrides. Do not
        // search the application directory or load a third-party replacement.
        if [
            "DYLD_LIBRARY_PATH",
            "DYLD_VERSIONED_LIBRARY_PATH",
            "DYLD_ROOT_PATH",
            "DYLD_IMAGE_SUFFIX",
        ]
        .iter()
        .any(|name| std::env::var_os(name).is_some())
        {
            return None;
        }
        // SAFETY: Fixed, terminated install name. Only the first image may
        // supply symbols. Its handle stays live until the session is dropped.
        unsafe {
            if !_dyld_shared_cache_contains_path(LIBRARY.as_ptr()) {
                return None;
            }
            let flags = libc::RTLD_LOCAL | libc::RTLD_FIRST | libc::RTLD_NOW;
            NonNull::new(libc::dlopen(LIBRARY.as_ptr(), flags)).map(Self)
        }
    }

    fn symbol(&self, name: &CStr) -> Option<*mut c_void> {
        let mut image = MaybeUninit::<libc::Dl_info>::uninit();
        // SAFETY: Live handle, terminated symbol, writable image record.
        // dladdr supplies a borrowed image name on success.
        unsafe {
            let address = libc::dlsym(self.0.as_ptr(), name.as_ptr());
            if address.is_null() || libc::dladdr(address, image.as_mut_ptr()) == 0 {
                return None;
            }
            let path = image.assume_init().dli_fname;
            (!path.is_null() && CStr::from_ptr(path) == LIBRARY).then_some(address)
        }
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: Balances one successful dlopen after the last SPI call.
        unsafe { libc::dlclose(self.0.as_ptr()) };
    }
}

struct Owned(Object);

impl Owned {
    fn string(value: &CStr) -> Option<Self> {
        // SAFETY: Fixed ASCII string, default allocator. Create transfers ownership.
        let s = unsafe { CFStringCreateWithCString(ptr::null(), value.as_ptr(), ASCII) };
        (!s.is_null()).then(|| Self(s))
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: Each non-null Create/Copy result owns one reference.
        unsafe { CFRelease(self.0) };
    }
}

// SAFETY: These helpers receive only borrowed Core Foundation results from
// the system library and require the owning object to still be live.
unsafe fn is(object: Object, kind: TypeId) -> bool {
    !object.is_null() && unsafe { CFGetTypeID(object) == kind() }
}

unsafe fn matches_label(object: Object, expected: &str) -> bool {
    let mut buffer = [0u8; 64];
    // SAFETY: Verify type and full ASCII length before using the bounded
    // conversion. Compare all bytes, including any embedded NUL.
    unsafe {
        expected.len() < buffer.len()
            && is(object, CFStringGetTypeID)
            && CFStringGetLength(object) == expected.len() as isize
            && CFStringGetCString(
                object,
                buffer.as_mut_ptr().cast(),
                buffer.len() as isize,
                ASCII,
            ) != 0
            && &buffer[..expected.len()] == expected.as_bytes()
    }
}

struct ChannelInfo {
    array_key: Owned,
    group: Property,
    subgroup: Property,
    name: Property,
}

impl ChannelInfo {
    fn gpu_channel(&self, dictionary: &Owned) -> Option<Object> {
        // SAFETY: The caller retains the dictionary while its borrowed
        // channel is in use. Accept one exact channel at all three stages.
        unsafe {
            if !is(dictionary.0, CFDictionaryGetTypeID) {
                return None;
            }
            let array = CFDictionaryGetValue(dictionary.0, self.array_key.0);
            if !is(array, CFArrayGetTypeID) || CFArrayGetCount(array) != 1 {
                return None;
            }
            let channel = CFArrayGetValueAtIndex(array, 0);
            (is(channel, CFDictionaryGetTypeID)
                && matches_label((self.name)(channel), "GPUPH")
                && matches_label((self.group)(channel), "GPU Stats")
                && matches_label((self.subgroup)(channel), "GPU Performance States"))
            .then_some(channel)
        }
    }
}

struct Group {
    subscription: Owned,
    channels: Owned,
    _requested: Owned,
}

impl Group {
    fn open(
        copy: CopyChannels,
        subscribe: Subscribe,
        group: &CStr,
        subgroup: &CStr,
        info: &ChannelInfo,
    ) -> Option<Self> {
        let group = Owned::string(group)?;
        let subgroup = Owned::string(subgroup)?;
        // SAFETY: As in Apple's PowerManagement pmset client, the request,
        // subscription and actual subscribed channels are separately owned.
        // Pass only valid strings, default options and a writable out pointer.
        unsafe {
            let requested = copy(group.0, subgroup.0, 0, 0, 0);
            if requested.is_null() {
                return None;
            }
            let requested = Owned(requested);
            // A changed subgroup must not expand the subscription.
            info.gpu_channel(&requested)?;
            let mut actual = ptr::null();
            let handle = subscribe(ptr::null(), requested.0, &mut actual, 0, ptr::null());
            let channels = (!actual.is_null()).then(|| Owned(actual));
            let subscription = (!handle.is_null()).then(|| Owned(handle))?;
            let channels = channels?;
            info.gpu_channel(&channels)?;
            Some(Self {
                subscription,
                channels,
                _requested: requested,
            })
        }
    }
}

pub(crate) struct IoReport {
    gpu: Group,
    info: ChannelInfo,
    data_key: Owned,
    samples: Samples,
    unit: Unit,
    states: Count,
    state_name: StateName,
    timebase: Timebase,
    // Drop subscriptions before closing the SPI image.
    _library: Library,
}

impl IoReport {
    #[allow(deprecated)] // libc recommends mach2 for Darwin clock interfaces.
    pub fn open() -> Option<Self> {
        let library = Library::open()?;
        macro_rules! load {
            ($name:expr, $ty:ty) => {{
                // SAFETY: Fixed symbol and corresponding Darwin ABI below.
                // IOReport retains the library for the signature's lifetime.
                unsafe { std::mem::transmute::<*mut c_void, $ty>(library.symbol($name)?) }
            }};
        }
        let mut clock = libc::mach_timebase_info { numer: 0, denom: 0 };
        // SAFETY: The output buffer matches mach_timebase_info_data_t.
        if unsafe { libc::mach_timebase_info(&mut clock) } != libc::KERN_SUCCESS {
            return None;
        }
        let info = ChannelInfo {
            array_key: Owned::string(c"IOReportChannels")?,
            group: load!(c"IOReportChannelGetGroup", Property),
            subgroup: load!(c"IOReportChannelGetSubGroup", Property),
            name: load!(c"IOReportChannelGetChannelName", Property),
        };
        let gpu = Group::open(
            load!(c"IOReportCopyChannelsInGroup", CopyChannels),
            load!(c"IOReportCreateSubscription", Subscribe),
            c"GPU Stats",
            c"GPU Performance States",
            &info,
        )?;
        Some(Self {
            gpu,
            info,
            data_key: Owned::string(c"RawElements")?,
            samples: load!(c"IOReportCreateSamples", Samples),
            unit: load!(c"IOReportChannelGetUnit", Unit),
            states: load!(c"IOReportStateGetCount", Count),
            state_name: load!(c"IOReportStateGetNameForIndex", StateName),
            timebase: Timebase {
                numer: clock.numer,
                denom: clock.denom,
            },
            _library: library,
        })
    }
}

pub(crate) trait ReportSource {
    fn residency(&self) -> Option<Frame>;
}

impl ReportSource for IoReport {
    #[allow(deprecated)]
    fn residency(&self) -> Option<Frame> {
        // SAFETY: Subscription and channel array belong to the same group.
        // All borrowed objects and data stay within the live sample. Bound
        // every CF length and state index before indexing the system data.
        unsafe {
            let sample = (self.samples)(self.gpu.subscription.0, self.gpu.channels.0, ptr::null());
            let observed = libc::mach_absolute_time();
            if sample.is_null() {
                return None;
            }
            let sample = Owned(sample);
            let channel = self.info.gpu_channel(&sample)?;
            let data = CFDictionaryGetValue(channel, self.data_key.0);
            if !is(data, CFDataGetTypeID) {
                return None;
            }
            let len = usize::try_from(CFDataGetLength(data)).ok()?;
            let bytes = CFDataGetBytePtr(data);
            if bytes.is_null() || len != STATE_COUNT * ELEMENT_BYTES {
                return None;
            }
            let raw = std::slice::from_raw_parts(bytes, len);
            if raw[16] != 2 || usize::try_from((self.states)(channel)).ok()? != len / ELEMENT_BYTES
            {
                return None;
            }
            Frame::decode(
                raw,
                (self.unit)(channel),
                self.timebase,
                observed,
                |i, expected| matches_label((self.state_name)(channel, i as c_int), expected),
            )
        }
    }
}
