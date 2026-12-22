//! CPU, GPU, Neural Engine and package energy from the performance controller
//! (AppleCLPC). The CPU and Neural Engine totals of the Energy Model stand
//! still on macOS 27, these do not. macOS never lists these counters, so their
//! numbers and meaning come from macmon's analysis of Apple's kernel:
//! https://github.com/vladkens/macmon/blob/main/docs/clpc-discovery.md
//! The kernel returns nothing for a number that it does not know.

use super::*;
use crate::energy::NANOJOULES;
use power::Identifier;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    fn IOServiceGetMatchingService(
        main: libc::mach_port_t,
        matching: *mut c_void,
    ) -> libc::mach_port_t;
    fn IOObjectRelease(object: libc::mach_port_t) -> libc::kern_return_t;
    fn IORegistryEntryGetRegistryEntryID(
        entry: libc::mach_port_t,
        id: *mut u64,
    ) -> libc::kern_return_t;
    fn IORegistryEntryCreateCFProperty(
        entry: libc::mach_port_t,
        key: Object,
        allocator: Object,
        options: u32,
    ) -> Object;
}

unsafe extern "C" {
    fn CFDataCreate(allocator: Object, data: *const u8, size: isize) -> Object;
    fn CFPropertyListCreateWithData(
        allocator: Object,
        data: Object,
        options: usize,
        format: *mut isize,
        error: *mut Object,
    ) -> Object;
}

// CPU, GPU, Neural Engine and package. The position is the same on every chip
// but belongs to macOS 27. The key belongs to the driver: M1, M2, M3 and M4.
const POSITIONS: [u64; 4] = [16, 25, 24, 9];
const DRIVERS: [(&str, [u32; 4]); 4] = [
    (
        "com.apple.driver.AppleT8103CLPCv3",
        [0x2cdd_31f2, 0x21be_cf42, 0x0667_fb81, 0xd685_8d06],
    ),
    (
        "com.apple.driver.AppleT8112CLPC",
        [0xb543_5137, 0x638d_9d52, 0xea08_9c36, 0x824b_cad4],
    ),
    (
        "com.apple.driver.AppleT8122CLPC",
        [0x54b5_1c99, 0xce2d_d9dc, 0x960a_fe2f, 0x9709_cb31],
    ),
    (
        "com.apple.driver.AppleT8132CLPC",
        [0x4a85_4d94, 0x3b3e_3b79, 0x1ff4_a9ec, 0x6ab9_90d0],
    ),
];

/// The kernel of macOS 27 has a release that starts with 27 too.
pub(super) fn counters(release: &[u8], driver: &Owned) -> Option<[u64; 4]> {
    if !release.starts_with(b"27.") {
        return None;
    }
    // SAFETY: The driver name is a live Core Foundation object.
    let (_, keys) = DRIVERS
        .iter()
        .find(|(name, _)| unsafe { matches_label(driver.0, name) })?;
    Some(std::array::from_fn(|n| {
        POSITIONS[n] << 32 | u64::from(keys[n])
    }))
}

fn running_driver() -> Option<(u64, Owned)> {
    let key = Owned::string(c"CFBundleIdentifier")?;
    let mut id = 0;
    // SAFETY: GetMatchingService consumes the non-null matching dictionary and
    // returns one owned service, which is released after its last use. Create
    // transfers ownership of the property.
    unsafe {
        let matching = IOServiceMatching(c"AppleCLPC".as_ptr());
        if matching.is_null() {
            return None;
        }
        let service = IOServiceGetMatchingService(0, matching);
        if service == 0 {
            return None;
        }
        let result = IORegistryEntryGetRegistryEntryID(service, &mut id);
        let name = IORegistryEntryCreateCFProperty(service, key.0, ptr::null(), 0);
        IOObjectRelease(service);
        let name = (!name.is_null()).then(|| Owned(name))?;
        (result == 0 && id != 0).then_some((id, name))
    }
}

fn running_counters() -> Option<(u64, [u64; 4])> {
    let mut system = MaybeUninit::<libc::utsname>::zeroed();
    // SAFETY: Zero bytes are valid text. Success writes terminated text and
    // can leave the rest of each field as it was.
    let system = unsafe {
        if libc::uname(system.as_mut_ptr()) != 0 {
            return None;
        }
        system.assume_init()
    };
    // SAFETY: The release is terminated and lives as long as system.
    let release = unsafe { CStr::from_ptr(system.release.as_ptr()) };
    let (driver, name) = running_driver()?;
    Some((driver, counters(release.to_bytes(), &name)?))
}

pub(super) fn property_list(xml: &str) -> Option<Owned> {
    const MUTABLE_CONTAINERS: usize = 1;
    // SAFETY: CFData copies the text. Both results are owned.
    unsafe {
        let data = CFDataCreate(ptr::null(), xml.as_ptr(), xml.len() as isize);
        let data = (!data.is_null()).then(|| Owned(data))?;
        let list = CFPropertyListCreateWithData(
            ptr::null(),
            data.0,
            MUTABLE_CONTAINERS,
            ptr::null_mut(),
            ptr::null_mut(),
        );
        (!list.is_null()).then(|| Owned(list))
    }
}

/// One channel as IOReport describes it: a Simple counter with one element in
/// the power category. The unit is a claim of ours that the kernel does not
/// check, so the energy decoder compares the GPU counter with a known one.
pub(super) fn entry(driver: u64, channel: u64) -> String {
    const SIMPLE_POWER: u64 = 1 << 32 | 2 << 16 | 1;
    format!(
        "<dict><key>DriverID</key><integer>{driver}</integer>\
         <key>LegendChannel</key><array><integer>{channel}</integer>\
         <integer>{SIMPLE_POWER}</integer><string></string></array>\
         <key>IOReportChannelInfo</key><dict><key>IOReportChannelUnit</key>\
         <integer>{NANOJOULES}</integer></dict></dict>"
    )
}

pub(super) struct Counters {
    pub driver: u64,
    pub ids: [u64; 4],
    pub driver_id: Identifier,
    pub channel_id: Identifier,
}

impl Counters {
    pub fn request(&self) -> Option<Owned> {
        let entries = self.ids.map(|id| entry(self.driver, id)).concat();
        property_list(&format!(
            "<plist version=\"1.0\"><dict><key>IOReportChannels</key>\
             <array>{entries}</array></dict></plist>"
        ))
    }

    /// Exactly the four counters, in our order. A refused number is missing
    /// from the samples even when the subscription lists it.
    pub fn find(&self, info: &ChannelInfo, set: &Owned) -> Option<[Object; 4]> {
        let array = info.array(set)?;
        let mut found = [ptr::null(); 4];
        // SAFETY: The set keeps its borrowed entries live. Check each type
        // before asking for its numbers.
        unsafe {
            if CFArrayGetCount(array) != 4 {
                return None;
            }
            for (slot, id) in found.iter_mut().zip(self.ids) {
                *slot = (0..4)
                    .map(|i| CFArrayGetValueAtIndex(array, i))
                    .find(|&channel| {
                        is(channel, CFDictionaryGetTypeID)
                            && (self.driver_id)(channel) == self.driver
                            && (self.channel_id)(channel) == id
                    })?;
            }
        }
        Some(found)
    }
}

pub(super) struct ChipSource {
    pub group: Group,
    pub counters: Counters,
}

impl ChipSource {
    pub fn open(
        subscribe: Subscribe,
        info: &ChannelInfo,
        driver_id: Identifier,
        channel_id: Identifier,
    ) -> Option<Self> {
        let (driver, ids) = running_counters()?;
        let counters = Counters {
            driver,
            ids,
            driver_id,
            channel_id,
        };
        let group = Group::checked(counters.request()?, subscribe, |set| {
            counters.find(info, set).is_some()
        })?;
        Some(Self { group, counters })
    }
}
