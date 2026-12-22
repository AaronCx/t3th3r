//! Read-only user-mode GDI32 adapter queries. The Windows CI SDK check
//! verifies these layouts and selectors against d3dkmthk.h.

use crate::device::known_text;
use crate::gpu::{Address, Inventory, Readings, luid};
use crate::thermals::{Caps, Performance, Thermals};
use std::ffi::c_void;
use std::mem::{offset_of, size_of};
use std::ptr::null_mut;
use t3th3r_proto::v2::Reason;

const ADAPTER_ADDRESS: i32 = 6;
const ADAPTER_REGISTRY_INFO: i32 = 8;
const ADAPTER_TYPE: i32 = 15;
const PHYSICAL_COUNT: i32 = 30;
const DEVICE_IDS: i32 = 31;
const SEGMENT_GROUP_SIZE: i32 = 42;
const ADAPTER_PERFDATA: i32 = 62;
const ADAPTER_PERFDATA_CAPS: i32 = 63;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct AdapterInfo {
    handle: u32,
    luid_low: u32,
    luid_high: i32,
    sources: u32,
    precise_present_regions: i32,
}

#[repr(C)]
struct Enumeration {
    count: u32,
    entries: *mut AdapterInfo,
}

#[repr(C)]
struct Query {
    handle: u32,
    kind: i32,
    data: *mut c_void,
    size: u32,
}

#[repr(C)]
struct AdapterAddress {
    bus: u32,
    device: u32,
    function: u32,
}

impl AdapterAddress {
    // An untouched output must not look like a valid address.
    const REQUEST: Self = Self {
        bus: u32::MAX,
        device: u32::MAX,
        function: u32::MAX,
    };
}

#[repr(C)]
struct RegistryInfo {
    adapter: [u16; 260],
    bios: [u16; 260],
    dac: [u16; 260],
    chip: [u16; 260],
}

impl RegistryInfo {
    const REQUEST: Self = Self {
        adapter: [0; 260],
        bios: [0; 260],
        dac: [0; 260],
        chip: [0; 260],
    };
}

/// D3DKMT_QUERY_DEVICE_IDS
#[repr(C)]
#[derive(Default)]
struct DeviceIds {
    physical_index: u32,
    vendor: u32,
    device: u32,
    subsystem_vendor: u32,
    subsystem: u32,
    revision: u32,
    bus_type: u32,
}

impl DeviceIds {
    fn request(physical_index: u32) -> Self {
        Self {
            physical_index,
            ..Self::default()
        }
    }

    fn vendor(&self, expected_index: u32) -> Option<u32> {
        // No vendor has the number of an untouched output.
        (self.physical_index == expected_index && self.vendor != 0).then_some(self.vendor)
    }
}

#[repr(C)]
#[derive(Default)]
struct SegmentGroup {
    physical_index: u32,
    // LegacyInfo is D3DKMT_SEGMENTSIZEINFO.
    dedicated_video: u64,
    dedicated_system: u64,
    shared_system: u64,
    local: u64,
    non_local: u64,
    non_budget: u64,
}

impl SegmentGroup {
    fn dedicated_bytes(&self, expected_index: u32) -> Option<u64> {
        if self.physical_index != expected_index
            || self.dedicated_video == u64::MAX
            || self.dedicated_system == u64::MAX
        {
            return None;
        }
        // Shared memory, budgets and local memory overlap or have a different scope.
        self.dedicated_video.checked_add(self.dedicated_system)
    }
}

const _: () = {
    assert!(size_of::<AdapterInfo>() == 20);
    assert!(size_of::<AdapterAddress>() == 12);
    assert!(size_of::<RegistryInfo>() == 2080);
    assert!(size_of::<DeviceIds>() == 28);
    assert!(offset_of!(DeviceIds, vendor) == 4);
    assert!(size_of::<SegmentGroup>() == 56);
    assert!(offset_of!(SegmentGroup, dedicated_video) == 8);
    assert!(offset_of!(SegmentGroup, dedicated_system) == 16);
    #[cfg(target_pointer_width = "64")]
    {
        assert!(size_of::<Enumeration>() == 16);
        assert!(size_of::<Query>() == 24);
        assert!(offset_of!(Query, size) == 16);
    }
};

#[link(name = "gdi32")]
unsafe extern "system" {
    fn D3DKMTEnumAdapters2(request: *mut Enumeration) -> i32;
    fn D3DKMTQueryAdapterInfo(request: *const Query) -> i32;
    fn D3DKMTCloseAdapter(handle: *const u32) -> i32;
}

// Successful enumeration transfers all handles to the caller. Own the whole
// array before processing the first entry so early returns cannot leak handles.
struct Adapters(Vec<AdapterInfo>);

impl Drop for Adapters {
    fn drop(&mut self) {
        for (i, adapter) in self.0.iter().enumerate() {
            if adapter.handle != 0 && !self.0[..i].iter().any(|a| a.handle == adapter.handle) {
                // SAFETY: D3DKMT_CLOSEADAPTER is a single UINT handle. This is its only close.
                unsafe { D3DKMTCloseAdapter(&adapter.handle) };
            }
        }
    }
}

impl AdapterInfo {
    // SAFETY: The caller must pair the selector with the exact SDK payload
    // layout and only use types for which all returned bit patterns are valid.
    unsafe fn query<T>(&self, kind: i32, mut data: T) -> Result<T, i32> {
        let mut request = Query {
            handle: self.handle,
            kind,
            data: (&raw mut data).cast(),
            size: size_of::<T>() as u32,
        };
        // SAFETY: The handle is live and this synchronous call borrows the
        // initialized, writable payload only for the duration of the query.
        match unsafe { D3DKMTQueryAdapterInfo(&raw mut request) } {
            0 => Ok(data),
            status => Err(status),
        }
    }

    fn address(&self) -> Option<Address> {
        // SAFETY: ADAPTERADDRESS takes D3DKMT_ADAPTERADDRESS.
        let place = unsafe { self.query(ADAPTER_ADDRESS, AdapterAddress::REQUEST) }.ok()?;
        Address::new(place.bus, place.device, place.function)
    }

    fn name(&self) -> Option<String> {
        // SAFETY: ADAPTERREGISTRYINFO takes D3DKMT_ADAPTERREGISTRYINFO.
        let info = unsafe { self.query(ADAPTER_REGISTRY_INFO, RegistryInfo::REQUEST) };
        known_text(&info.ok()?.adapter)
    }

    fn vendor(&self, physical_index: u32) -> Option<u32> {
        // SAFETY: PHYSICALADAPTERDEVICEIDS takes D3DKMT_QUERY_DEVICE_IDS.
        unsafe { self.query(DEVICE_IDS, DeviceIds::request(physical_index)) }
            .ok()?
            .vendor(physical_index)
    }

    fn capacity(&self, physical_index: u32) -> Option<u64> {
        let input = SegmentGroup {
            physical_index,
            // An untouched output must not look like a valid zero-capacity GPU.
            dedicated_video: u64::MAX,
            dedicated_system: u64::MAX,
            ..SegmentGroup::default()
        };
        // SAFETY: GETSEGMENTGROUPSIZE takes D3DKMT_SEGMENTGROUPSIZEINFO.
        unsafe { self.query(SEGMENT_GROUP_SIZE, input) }
            .ok()?
            .dedicated_bytes(physical_index)
    }

    /// None if it stays unknown whether this adapter is a GPU, or how many.
    fn add_to(&self, inventory: &mut Inventory) -> Option<()> {
        // SAFETY: ADAPTERTYPE is a 32-bit flag union.
        let flags = unsafe { self.query(ADAPTER_TYPE, 0_u32) }.ok()?;
        inventory.add(
            luid(self.luid_high as u32, self.luid_low),
            flags,
            // SAFETY: PHYSICALADAPTERCOUNT contains one UINT.
            || unsafe { self.query(PHYSICAL_COUNT, 0_u32) }.ok(),
            |index| Readings {
                address: self.address(),
                name: self.name(),
                vendor: self.vendor(index),
                capacity: self.capacity(index),
                thermals: self.thermals(index),
            },
        )
    }

    fn thermals(&self, index: u32) -> Thermals {
        // SAFETY: Both payloads match the respective WDDM 2.4 query layouts.
        // No vendor libraries, performance control or power-state requests.
        let caps = unsafe { self.query(ADAPTER_PERFDATA_CAPS, Caps::request(index)) };
        let data = unsafe { self.query(ADAPTER_PERFDATA, Performance::request(index)) };
        Thermals::from_queries(index, caps, data)
    }
}

fn adapters() -> Result<Adapters, Reason> {
    let mut request = Enumeration {
        count: 0,
        entries: null_mut(),
    };
    // SAFETY: The documented null-array form returns the maximum adapter count.
    if unsafe { D3DKMTEnumAdapters2(&mut request) } != 0 || request.count == 0 {
        return Err(Reason::READ_FAILED);
    }
    // Fail the second call on a short buffer instead of trusting an unbounded count.
    request.count = request.count.min(256);
    let mut entries = vec![AdapterInfo::default(); request.count as usize];
    request.entries = entries.as_mut_ptr();
    // SAFETY: The array has space for count entries and is live throughout.
    if unsafe { D3DKMTEnumAdapters2(&mut request) } != 0 {
        return Err(Reason::READ_FAILED);
    }
    let mut adapters = Adapters(entries);
    let count = request.count as usize;
    if count > adapters.0.len() {
        return Err(Reason::READ_FAILED);
    }
    // The rest never got a handle.
    adapters.0.truncate(count);
    Ok(adapters)
}

/// Err if Windows does not list its adapters at all. One adapter that fails
/// only makes the inventory partial.
pub(super) fn inventory() -> Result<Inventory, Reason> {
    let adapters = adapters()?;
    let mut inventory = Inventory::default();
    for (i, adapter) in adapters.0.iter().enumerate() {
        let known = adapter.handle != 0
            && !adapters.0[..i].iter().any(|a| a.handle == adapter.handle)
            && adapter.add_to(&mut inventory).is_some();
        inventory.partial |= !known;
    }
    Ok(inventory)
}

#[cfg(test)]
mod tests {
    use super::*;

    // The regular tests also run on machines without access to WDDM.
    // The Windows CI step requests this environment-specific check explicitly.
    #[test]
    #[ignore = "requires user-mode WDDM enumeration"]
    fn native_inventory() {
        let inventory = inventory().expect("WDDM enumeration failed");
        let (gpus, count) = inventory.listed();
        assert_eq!(count, Ok(gpus.len() as u64), "topology or address query");
        assert!(gpus.iter().all(|gpu| gpu.device.name.is_some()), "name");
        assert!(gpus.iter().all(|gpu| gpu.device.vendor.is_some()), "vendor");

        // A machine without a GPU still has a software adapter. A wrong selector
        // or size would give STATUS_INVALID_PARAMETER for that one too.
        const INVALID_PARAMETER: i32 = 0xC000_000D_u32 as i32;
        for adapter in &adapters().unwrap().0 {
            // SAFETY: Each selector comes with its own payload type, as above.
            let failures = unsafe {
                [
                    adapter
                        .query(ADAPTER_ADDRESS, AdapterAddress::REQUEST)
                        .err(),
                    adapter
                        .query(ADAPTER_REGISTRY_INFO, RegistryInfo::REQUEST)
                        .err(),
                    adapter.query(DEVICE_IDS, DeviceIds::request(0)).err(),
                ]
            };
            assert!(
                !failures.contains(&Some(INVALID_PARAMETER)),
                "{failures:x?}"
            );
        }
        let state = if gpus.is_empty() {
            "no eligible hardware"
        } else {
            "eligible hardware"
        };
        println!("WDDM inventory succeeded: {state}");
    }

    #[test]
    fn an_untouched_or_foreign_answer_has_no_vendor() {
        let mut ids = DeviceIds::request(1);
        assert_eq!(ids.vendor(1), None);
        ids.vendor = 0x10de;
        assert_eq!(ids.vendor(1), Some(0x10de));
        assert_eq!(ids.vendor(0), None);
    }

    #[test]
    fn counts_only_dedicated_segments_on_the_requested_physical_adapter() {
        let mut sizes = SegmentGroup {
            physical_index: 1,
            dedicated_video: 1 << 34,
            dedicated_system: 1 << 28,
            shared_system: 1 << 35,
            local: 1 << 34,
            non_local: 1 << 35,
            non_budget: 1 << 27,
        };
        assert_eq!(sizes.dedicated_bytes(1), Some((1 << 34) + (1 << 28)));
        assert_eq!(sizes.dedicated_bytes(0), None);
        for (video, system, expected) in [
            (0, 0, Some(0)),
            (u64::MAX, 0, None),
            (0, u64::MAX, None),
            (u64::MAX - 1, 2, None),
        ] {
            sizes.dedicated_video = video;
            sizes.dedicated_system = system;
            assert_eq!(sizes.dedicated_bytes(1), expected);
        }
    }
}
