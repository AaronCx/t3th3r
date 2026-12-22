//! Read-only user-mode GDI32 adapter queries. The Windows CI SDK check
//! verifies these layouts and selectors against d3dkmthk.h.

use crate::gpu::{Inventory, Readings, luid};
use crate::thermals::{Caps, Performance, Thermals};
use std::ffi::c_void;
use std::mem::{offset_of, size_of};
use std::ptr::null_mut;

const ADAPTER_TYPE: i32 = 15;
const PHYSICAL_COUNT: i32 = 30;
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

    fn thermals(&self, index: u32) -> Thermals {
        // SAFETY: Both payloads match the respective WDDM 2.4 query layouts.
        // No vendor libraries, performance control or power-state requests.
        let caps = unsafe { self.query(ADAPTER_PERFDATA_CAPS, Caps::request(index)) };
        let data = unsafe { self.query(ADAPTER_PERFDATA, Performance::request(index)) };
        Thermals::from_queries(index, caps, data)
    }
}

pub(super) fn inventory() -> Option<Inventory> {
    let mut request = Enumeration {
        count: 0,
        entries: null_mut(),
    };
    // SAFETY: The documented null-array form returns the maximum adapter count.
    if unsafe { D3DKMTEnumAdapters2(&mut request) } != 0 || request.count == 0 {
        return None;
    }
    // Fail the second call on a short buffer instead of trusting an unbounded count.
    request.count = request.count.min(256);
    let mut entries = vec![AdapterInfo::default(); request.count as usize];
    request.entries = entries.as_mut_ptr();
    // SAFETY: The array has space for count entries and is live throughout.
    if unsafe { D3DKMTEnumAdapters2(&mut request) } != 0 {
        return None;
    }
    let adapters = Adapters(entries);
    let mut inventory = Inventory::default();
    for (i, adapter) in adapters.0.get(..request.count as usize)?.iter().enumerate() {
        if adapter.handle == 0 || adapters.0[..i].iter().any(|a| a.handle == adapter.handle) {
            return None;
        }
        // SAFETY: ADAPTERTYPE is a 32-bit flag union. PHYSICALADAPTERCOUNT
        // contains one UINT. Both are queried on the live enumerated handle.
        let flags = unsafe { adapter.query(ADAPTER_TYPE, 0_u32) }.ok()?;
        inventory.add(
            luid(adapter.luid_high as u32, adapter.luid_low),
            flags,
            || unsafe { adapter.query(PHYSICAL_COUNT, 0_u32) }.ok(),
            |index| Readings {
                capacity: adapter.capacity(index),
                thermals: adapter.thermals(index),
            },
        )?;
    }
    Some(inventory)
}

#[cfg(test)]
mod tests {
    use super::SegmentGroup;

    // The regular tests also run on machines without access to WDDM.
    // The Windows CI step requests this environment-specific check explicitly.
    #[test]
    #[ignore = "requires user-mode WDDM enumeration"]
    fn native_inventory() {
        let devices = super::inventory().expect("WDDM enumeration or topology query failed");
        let state = if devices.has_hardware() {
            "eligible hardware"
        } else {
            "no eligible hardware"
        };
        println!("WDDM inventory succeeded: {state}");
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
