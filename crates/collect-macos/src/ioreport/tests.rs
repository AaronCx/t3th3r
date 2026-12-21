//! Exercise the real Core Foundation shape checks with synthetic request
//! and subscription dictionaries. No IOReport library or hardware is used.

use super::*;
use std::cell::Cell;

unsafe extern "C" {
    fn CFDataCreate(allocator: Object, data: *const u8, size: isize) -> Object;
    fn CFPropertyListCreateWithData(
        allocator: Object,
        data: Object,
        options: usize,
        format: *mut isize,
        error: *mut Object,
    ) -> Object;
    fn CFRetain(value: Object) -> Object;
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
    // SAFETY: CFData copies the constant fixture data. The created dictionary
    // transfers to the callback's caller independently of the data buffer.
    unsafe {
        let data = CFDataCreate(ptr::null(), xml.as_ptr(), xml.len() as isize);
        if data.is_null() {
            return ptr::null();
        }
        let data = Owned(data);
        CFPropertyListCreateWithData(ptr::null(), data.0, 0, ptr::null_mut(), ptr::null_mut())
    }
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
