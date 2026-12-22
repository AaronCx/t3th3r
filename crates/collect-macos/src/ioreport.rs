//! Optional, read-only Apple Silicon IOReport access. This is private SPI.
//! Keep the ABI here. A missing symbol or channel costs only its own metric.

use crate::energy::{ChipEnergy, GpuEnergy};
use crate::report::{ELEMENT_BYTES, Timebase};
use crate::residency::{Frame, STATE_COUNT};

mod chip;
mod power;
use chip::ChipSource;
use power::{EnergyInfo, EnergySource};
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
    fn array(&self, dictionary: &Owned) -> Option<Object> {
        // SAFETY: Both arguments are live owned CF objects.
        unsafe {
            if !is(dictionary.0, CFDictionaryGetTypeID) {
                return None;
            }
            let array = CFDictionaryGetValue(dictionary.0, self.array_key.0);
            is(array, CFArrayGetTypeID).then_some(array)
        }
    }

    fn single(&self, dictionary: &Owned) -> Option<Object> {
        let array = self.array(dictionary)?;
        // SAFETY: Check count before looking up the sole borrowed entry.
        unsafe {
            if CFArrayGetCount(array) != 1 {
                return None;
            }
            let channel = CFArrayGetValueAtIndex(array, 0);
            is(channel, CFDictionaryGetTypeID).then_some(channel)
        }
    }

    fn gpu_channel(&self, dictionary: &Owned) -> Option<Object> {
        // SAFETY: The caller retains the dictionary while its borrowed
        // channel is in use. Accept one exact channel at all three stages.
        unsafe {
            let channel = self.single(dictionary)?;
            (matches_label((self.name)(channel), "GPUPH")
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
            Self::checked(Owned(requested), subscribe, |d| {
                info.gpu_channel(d).is_some()
            })
        }
    }

    fn checked(
        requested: Owned,
        subscribe: Subscribe,
        valid: impl Fn(&Owned) -> bool,
    ) -> Option<Self> {
        // A changed channel set must not expand a subscription.
        if !valid(&requested) {
            return None;
        }
        // SAFETY: The request was validated, and both outputs are owned.
        unsafe {
            let mut actual = ptr::null();
            let handle = subscribe(ptr::null(), requested.0, &mut actual, 0, ptr::null());
            let channels = (!actual.is_null()).then(|| Owned(actual));
            let subscription = (!handle.is_null()).then(|| Owned(handle))?;
            let channels = channels?;
            if !valid(&channels) {
                return None;
            }
            Some(Self {
                subscription,
                channels,
                _requested: requested,
            })
        }
    }
}

struct ResidencySource {
    group: Group,
    states: Count,
    state_name: StateName,
}

pub(crate) struct IoReport {
    gpu: Option<ResidencySource>,
    energy: Option<EnergySource>,
    chip: Option<ChipSource>,
    info: ChannelInfo,
    data_key: Owned,
    samples: Samples,
    unit: Unit,
    timebase: Timebase,
    // Drop subscriptions before closing the SPI image.
    _library: Library,
}

impl IoReport {
    #[allow(deprecated)] // libc recommends mach2 for Darwin clock interfaces.
    pub fn open() -> Option<Self> {
        let library = Library::open()?;
        let mut clock = libc::mach_timebase_info { numer: 0, denom: 0 };
        // SAFETY: The output buffer matches mach_timebase_info_data_t.
        if unsafe { libc::mach_timebase_info(&mut clock) } != libc::KERN_SUCCESS {
            return None;
        }
        let timebase = Timebase {
            numer: clock.numer,
            denom: clock.denom,
        };
        let samples = library.symbol(c"IOReportCreateSamples").map(|address| {
            // SAFETY: Verified system symbol with the Darwin Samples ABI.
            // The library moves into the session on successful discovery.
            unsafe { std::mem::transmute::<*mut c_void, Samples>(address) }
        });
        Self::when_ready(timebase, samples, |samples, data_key| {
            Self::discover(library, timebase, samples, data_key)
        })
    }

    fn when_ready(
        timebase: Timebase,
        samples: Option<Samples>,
        discover: impl FnOnce(Samples, Owned) -> Option<Self>,
    ) -> Option<Self> {
        // Check shared prerequisites before paying for either group lookup.
        if !timebase.valid() {
            return None;
        }
        discover(samples?, Owned::string(c"RawElements")?)
    }

    fn discover(
        library: Library,
        timebase: Timebase,
        samples: Samples,
        data_key: Owned,
    ) -> Option<Self> {
        macro_rules! load {
            ($name:expr, $ty:ty) => {{
                // SAFETY: Fixed symbol and corresponding Darwin ABI below.
                // IOReport retains the library for the signature's lifetime.
                unsafe { std::mem::transmute::<*mut c_void, $ty>(library.symbol($name)?) }
            }};
        }
        let info = ChannelInfo {
            array_key: Owned::string(c"IOReportChannels")?,
            group: load!(c"IOReportChannelGetGroup", Property),
            subgroup: load!(c"IOReportChannelGetSubGroup", Property),
            name: load!(c"IOReportChannelGetChannelName", Property),
        };
        let copy = load!(c"IOReportCopyChannelsInGroup", CopyChannels);
        let subscribe = load!(c"IOReportCreateSubscription", Subscribe);
        let unit = load!(c"IOReportChannelGetUnit", Unit);
        // Resolve the optional sources independently. Losing a state symbol
        // or an energy counter must not disable the other subscription.
        let gpu = (|| {
            Some(ResidencySource {
                states: load!(c"IOReportStateGetCount", Count),
                state_name: load!(c"IOReportStateGetNameForIndex", StateName),
                group: Group::open(
                    copy,
                    subscribe,
                    c"GPU Stats",
                    c"GPU Performance States",
                    &info,
                )?,
            })
        })();
        let energy = (|| {
            let properties = EnergyInfo {
                unit,
                label: load!(c"IOReportChannelGetUnitLabel", Property),
                driver: load!(c"IOReportChannelGetDriverID", power::Identifier),
                channel: load!(c"IOReportChannelGetChannelID", power::Identifier),
            };
            EnergySource::open(copy, subscribe, &info, properties)
        })();
        let chip = (|| {
            let driver = load!(c"IOReportChannelGetDriverID", power::Identifier);
            let channel = load!(c"IOReportChannelGetChannelID", power::Identifier);
            ChipSource::open(subscribe, &info, driver, channel)
        })();
        Some(Self {
            gpu,
            energy,
            chip,
            info,
            data_key,
            samples,
            unit,
            timebase,
            _library: library,
        })
    }

    #[allow(deprecated)]
    fn sample(&self, group: &Group) -> Option<(Owned, u64)> {
        // SAFETY: The live subscription and its actual channels form a pair.
        let sample = unsafe { (self.samples)(group.subscription.0, group.channels.0, ptr::null()) };
        let observed = unsafe { libc::mach_absolute_time() };
        (!sample.is_null()).then(|| (Owned(sample), observed))
    }

    // SAFETY: The channel must belong to a sample held by the caller.
    unsafe fn data<const N: usize>(&self, channel: Object) -> Option<[u8; N]> {
        // SAFETY: Check type and exact length before copying into a fixed array.
        unsafe {
            let data = CFDictionaryGetValue(channel, self.data_key.0);
            if !is(data, CFDataGetTypeID) || usize::try_from(CFDataGetLength(data)).ok()? != N {
                return None;
            }
            let bytes = CFDataGetBytePtr(data);
            if bytes.is_null() {
                return None;
            }
            Some(bytes.cast::<[u8; N]>().read())
        }
    }
}

pub(crate) trait ReportSource {
    fn residency(&self) -> Option<Frame>;
    fn gpu_energy(&self) -> Option<GpuEnergy>;
    fn chip_energy(&self) -> Option<ChipEnergy>;
}

impl ReportSource for IoReport {
    fn residency(&self) -> Option<Frame> {
        let gpu = self.gpu.as_ref()?;
        let (sample, observed) = self.sample(&gpu.group)?;
        let channel = self.info.gpu_channel(&sample)?;
        // SAFETY: The channel stays live within the sample. Require the
        // expected shape and state count before indexing state names.
        unsafe {
            let raw = self.data::<{ STATE_COUNT * ELEMENT_BYTES }>(channel)?;
            if raw[16] != 2 || usize::try_from((gpu.states)(channel)).ok()? != STATE_COUNT {
                return None;
            }
            Frame::decode(
                &raw,
                (self.unit)(channel),
                self.timebase,
                observed,
                |i, expected| matches_label((gpu.state_name)(channel, i as c_int), expected),
            )
        }
    }

    fn gpu_energy(&self) -> Option<GpuEnergy> {
        let energy = self.energy.as_ref()?;
        let (sample, observed) = self.sample(&energy.group)?;
        let channel = energy.channel(&self.info, &sample)?;
        // SAFETY: Only the verified energy channel, while the sample is live.
        unsafe {
            let raw = self.data::<ELEMENT_BYTES>(channel)?;
            GpuEnergy::decode(
                &raw,
                (self.unit)(channel),
                energy.identity,
                self.timebase,
                observed,
            )
        }
    }

    fn chip_energy(&self) -> Option<ChipEnergy> {
        let chip = self.chip.as_ref()?;
        let (sample, observed) = self.sample(&chip.group)?;
        let channels = chip.counters.find(&self.info, &sample)?;
        let mut raw = [[0; ELEMENT_BYTES]; 4];
        for (raw, channel) in raw.iter_mut().zip(channels) {
            // SAFETY: The four counters stay live within the sample.
            *raw = unsafe { self.data(channel)? };
        }
        let ids = chip.counters.ids.map(|id| [chip.counters.driver, id]);
        ChipEnergy::decode(&raw, ids, self.timebase, observed)
    }
}
