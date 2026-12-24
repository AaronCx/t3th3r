//! Exercise the real Core Foundation shape checks with synthetic request
//! and subscription dictionaries. No IOReport library or hardware is used.

use super::*;
use std::cell::Cell;

unsafe extern "C" {
    fn CFRetain(value: Object) -> Object;
    fn CFNumberGetValue(number: Object, kind: isize, value: *mut i64) -> u8;
}

thread_local! {
    static SUBSCRIBED: Cell<bool> = const { Cell::new(false) };
}

#[test]
fn skip_discovery_without_shared_sampling_prerequisites() {
    unsafe extern "C" fn samples(_: Object, _: Object, _: Object) -> Object {
        ptr::null()
    }

    let calls = Cell::new(0);
    let discover = |_: Samples, _: Owned| {
        calls.set(calls.get() + 1);
        None
    };
    let clock = Timebase {
        numer: 125,
        denom: 3,
    };
    for invalid in [
        Timebase { numer: 0, ..clock },
        Timebase { denom: 0, ..clock },
    ] {
        assert!(IoReport::when_ready(invalid, Some(samples), discover).is_none());
    }
    assert!(IoReport::when_ready(clock, None, discover).is_none());
    assert_eq!(calls.get(), 0);
    assert!(IoReport::when_ready(clock, Some(samples), discover).is_none());
    assert_eq!(calls.get(), 1);
}

#[test]
#[allow(deprecated)] // The clock of the reads.
fn the_times_of_a_read_are_before_and_after_it() {
    let now = || unsafe { libc::mach_absolute_time() };
    let next = || {
        let start = now();
        while now() == start {}
    };
    let (during, read) = timed(|| {
        next();
        let during = now();
        next();
        during
    });
    assert!(read.begin < during && during < read.end);
}

fn fixture(duplicate: bool) -> Object {
    let channel = "<dict><key>name</key><string>GPUPH</string>\
                   <key>group</key><string>GPU Stats</string>\
                   <key>subgroup</key><string>GPU Performance States</string></dict>";
    let entries = if duplicate {
        channel.repeat(2)
    } else {
        channel.to_owned()
    };
    catalog(&entries)
}

fn catalog(entries: &str) -> Object {
    let xml = format!(
        "<plist version=\"1.0\"><dict><key>IOReportChannels</key>\
                       <array>{entries}</array></dict></plist>"
    );
    let Some(list) = chip::property_list(&xml) else {
        return ptr::null();
    };
    // SAFETY: The created list is live. Its reference moves to the caller.
    unsafe { CFRetain(list.0) }
}

unsafe extern "C" fn request(group: Object, _: Object, _: u64, _: u64, _: u64) -> Object {
    // SAFETY: Group::open provides a live CFString.
    fixture(unsafe { matches_label(group, "duplicate") })
}

unsafe extern "C" fn subscribe(
    _: Object,
    requested: Object,
    actual: *mut Object,
    _: u64,
    _: Object,
) -> Object {
    SUBSCRIBED.set(true);
    // SAFETY: Group::open passes an owned dictionary and a writable out
    // pointer. Use two separate references for the simulated SPI outputs.
    unsafe {
        *actual = CFRetain(requested);
        CFRetain(requested)
    }
}

unsafe extern "C" fn wrong_subscription(
    _: Object,
    requested: Object,
    actual: *mut Object,
    _: u64,
    _: Object,
) -> Object {
    SUBSCRIBED.set(true);
    // SAFETY: Same contract as subscribe, but a different actual channel set.
    unsafe {
        *actual = fixture(true);
        CFRetain(requested)
    }
}

unsafe fn property(channel: Object, name: &CStr) -> Object {
    let Some(key) = Owned::string(name) else {
        return ptr::null();
    };
    // SAFETY: The channel is a live dictionary that owns the borrowed value.
    unsafe { CFDictionaryGetValue(channel, key.0) }
}

unsafe extern "C" fn group(channel: Object) -> Object {
    unsafe { property(channel, c"group") }
}

unsafe extern "C" fn subgroup(channel: Object) -> Object {
    unsafe { property(channel, c"subgroup") }
}

unsafe extern "C" fn name(channel: Object) -> Object {
    unsafe { property(channel, c"name") }
}

#[test]
fn validates_before_and_after_subscription() {
    let info = ChannelInfo {
        array_key: Owned::string(c"IOReportChannels").unwrap(),
        group,
        subgroup,
        name,
    };
    let open = |which, callback| {
        SUBSCRIBED.set(false);
        Group::open(request, callback, which, c"GPU Performance States", &info)
    };
    assert!(open(c"single", subscribe).is_some());
    assert!(SUBSCRIBED.get());
    assert!(open(c"duplicate", subscribe).is_none());
    assert!(!SUBSCRIBED.get());
    assert!(open(c"single", wrong_subscription).is_none());
    assert!(SUBSCRIBED.get());
}

unsafe extern "C" fn unit_label(channel: Object) -> Object {
    unsafe { property(channel, c"unit") }
}

unsafe extern "C" fn unit(_: Object) -> u64 {
    crate::energy::NANOJOULES
}

unsafe extern "C" fn driver(_: Object) -> u64 {
    8
}

unsafe extern "C" fn identifier(_: Object) -> u64 {
    12
}

#[test]
fn selects_only_a_unique_gpu_total_and_verifies_its_identity() {
    let info = ChannelInfo {
        array_key: Owned::string(c"IOReportChannels").unwrap(),
        group,
        subgroup,
        name,
    };
    let energy = EnergyInfo {
        unit,
        label: unit_label,
        driver,
        channel: identifier,
    };
    let total = "<dict><key>name</key><string>GPU Energy</string>\
                 <key>group</key><string>Energy Model</string>\
                 <key>unit</key><string>nJ</string></dict>";
    let rail = total.replace("GPU Energy", "GPU SRAM");
    let fixture = |entries: &str| {
        let dict = catalog(entries);
        assert!(!dict.is_null());
        Owned(dict)
    };
    for invalid in [
        rail.clone(),
        total.repeat(2),
        total.replace("nJ", "mJ"),
        total.replace("Energy Model", "Unknown"),
        total.replace("</dict>", "<key>subgroup</key><string>sub</string></dict>"),
        total.replace("GPU Energy", "GPU Energy Extra"),
    ] {
        assert!(energy.select(&info, &fixture(&invalid)).is_none());
    }

    let (request, ids) = {
        let original = fixture(&format!("{rail}{total}{rail}"));
        let selected = energy.select(&info, &original).unwrap();
        assert!(info.single(&original).is_none());
        selected
    };
    assert!(energy.matching(&info, &request, [8, 13]).is_none());
    assert!(energy.matching(&info, &request, [9, 12]).is_none());
    let valid = |set: &Owned| energy.matching(&info, set, ids).is_some();
    assert!(valid(&request));
    assert!(Group::checked(request, subscribe, valid).is_some());
    assert!(Group::checked(fixture(total), wrong_subscription, valid).is_none());
}

#[test]
fn a_failed_lookup_is_not_an_unknown_chip() {
    let driver = |name| Some(Some((7, Owned::string(name).unwrap())));
    let known = || driver(c"com.apple.driver.AppleT8132CLPC");
    let macos = b"27.2.0";
    assert!(matches!(chip::lookup(macos, known), Ok(Some((7, _)))));
    // Another chip, a Mac without this driver and another macOS have no such counters.
    let other = || driver(c"com.apple.driver.AppleT8142CLPC");
    assert!(matches!(chip::lookup(macos, other), Ok(None)));
    assert!(matches!(chip::lookup(macos, || None), Ok(None)));
    let unasked = || panic!("the driver does not matter on another macOS");
    assert!(matches!(chip::lookup(b"26.0.0", unasked), Ok(None)));
    // A driver without a readable name or number.
    assert!(chip::lookup(macos, || Some(None)).is_err());
}

#[test]
fn chip_counters_are_known_for_four_drivers_on_macos_27_only() {
    let ids = |release: &str, driver: &str| {
        let driver = std::ffi::CString::new(driver).unwrap();
        let driver = || Some(Some((7, Owned::string(&driver).unwrap())));
        chip::lookup(release.as_bytes(), driver)
            .ok()
            .flatten()
            .map(|(_, ids)| ids)
    };
    // Full numbers for CPU, GPU, Neural Engine and package, written out again.
    for (driver, numbers) in [
        (
            "com.apple.driver.AppleT8103CLPCv3",
            [
                0x10_2cdd_31f2,
                0x19_21be_cf42,
                0x18_0667_fb81,
                0x09_d685_8d06,
            ],
        ),
        (
            "com.apple.driver.AppleT8112CLPC",
            [
                0x10_b543_5137,
                0x19_638d_9d52,
                0x18_ea08_9c36,
                0x09_824b_cad4,
            ],
        ),
        (
            "com.apple.driver.AppleT8122CLPC",
            [
                0x10_54b5_1c99,
                0x19_ce2d_d9dc,
                0x18_960a_fe2f,
                0x09_9709_cb31,
            ],
        ),
        (
            "com.apple.driver.AppleT8132CLPC",
            [
                0x10_4a85_4d94,
                0x19_3b3e_3b79,
                0x18_1ff4_a9ec,
                0x09_6ab9_90d0,
            ],
        ),
    ] {
        for release in ["27.0.0", "27.2.0", "27.10.1"] {
            assert_eq!(ids(release, driver), Some(numbers));
        }
        for release in [
            "", "25.6.0", "26.0.0", "28.0.0", "2", "27", "270.1.0", "127.0.0",
        ] {
            assert_eq!(ids(release, driver), None);
        }
    }
    for driver in [
        "",
        "AppleT8132CLPC",
        "com.apple.driver.AppleT8132CLPCv3",
        "com.apple.driver.AppleT6041CLPC",
    ] {
        assert_eq!(ids("27.2.0", driver), None);
    }
}

unsafe extern "C" fn listed_driver(channel: Object) -> u64 {
    // SAFETY: The channel is one of the synthetic dictionaries.
    unsafe { number(property(channel, c"DriverID")) }
}

unsafe extern "C" fn listed_channel(channel: Object) -> u64 {
    // SAFETY: Each legend holds the number, the type and the name.
    unsafe {
        number(CFArrayGetValueAtIndex(
            property(channel, c"LegendChannel"),
            0,
        ))
    }
}

unsafe fn number(value: Object) -> u64 {
    let mut result = 0;
    // SAFETY: Kind 4 is a signed 64-bit integer, as is the output.
    assert!(unsafe { CFNumberGetValue(value, 4, &mut result) } != 0);
    result as u64
}

#[test]
fn chip_counters_are_all_present_or_not_used() {
    let info = ChannelInfo {
        array_key: Owned::string(c"IOReportChannels").unwrap(),
        group,
        subgroup,
        name,
    };
    let ids = [
        0x10_0000_0005,
        0x19_0000_0006,
        0x18_0000_0007,
        0x09_0000_0008,
    ];
    let all = chip::Counters {
        driver: 0x1_0000_0001,
        ids,
        driver_id: listed_driver,
        channel_id: listed_channel,
    };
    let count = |set: &Owned| unsafe { CFArrayGetCount(info.array(set).unwrap()) };

    let request = all.request().unwrap();
    assert_eq!(count(&request), 4);
    let found = all.find(&info, &request).unwrap();
    // SAFETY: The request is live and holds the four dictionaries.
    assert_eq!(found.map(|c| unsafe { listed_channel(c) }), ids);
    let info_key = found.map(|c| unsafe { property(c, c"IOReportChannelInfo") });
    for unit in info_key.map(|c| unsafe { number(property(c, c"IOReportChannelUnit")) }) {
        assert_eq!(unit, crate::energy::NANOJOULES);
    }

    // The order does not matter, but another number, another driver, an extra
    // or a missing counter does. The kernel leaves out a number it refuses.
    let counters = |driver, ids: &[u64]| {
        let entries: String = ids.iter().map(|&id| chip::entry(driver, id)).collect();
        Owned(catalog(&entries))
    };
    let accepted = |set: &Owned| {
        let Some(found) = all.find(&info, set) else {
            return false;
        };
        // SAFETY: The set is still live.
        assert_eq!(found.map(|c| unsafe { listed_channel(c) }), ids);
        true
    };
    let mut other = ids;
    other.reverse();
    assert!(accepted(&counters(all.driver, &other)));
    other[0] += 1;
    assert!(!accepted(&counters(all.driver, &other)));
    assert!(!accepted(&counters(all.driver + 1, &ids)));
    assert!(!accepted(&counters(all.driver, &ids[..3])));
    assert!(!accepted(&counters(
        all.driver,
        &[ids[0], ids[1], ids[2], ids[3], ids[3]]
    )));
    assert!(!accepted(&counters(
        all.driver,
        &[ids[0], ids[1], ids[2], ids[2]]
    )));

    assert!(Group::checked(request, subscribe, accepted).is_some());
    assert!(Group::checked(all.request().unwrap(), wrong_subscription, accepted).is_none());
}
