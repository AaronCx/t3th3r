use std::ffi::c_void;
use std::mem::{MaybeUninit, align_of, offset_of, size_of};
use std::ptr::{NonNull, null, null_mut};
use std::time::{Duration, Instant, SystemTime};

use t3th3r_proto::v2::{Clocks, Gpu, Held, Metric, Metrics, Moment, Reason, Source, Unit, unix_ms};

use crate::entries::{entries, read_boards};
use crate::nvml::Nvml;
use crate::pdh::Rows;
use crate::{device, kmt, metric, page_file_bytes, pdh, pdh_array, physical_memory};

const ALL_PROCESSOR_GROUPS: u16 = 0xffff;
const PDH_VALID_DATA: u32 = 0;
const PDH_NEW_DATA: u32 = 1;
const PDH_MORE_DATA: u32 = 0x8000_07d2;
const PDH_FMT_DOUBLE: u32 = 0x0000_0200;
const PDH_FMT_NOCAP100: u32 = 0x0000_8000;
const MAX_ARRAY_BYTES: usize = 8 * 1024 * 1024;

#[repr(C)]
#[derive(Default)]
struct MemoryStatus {
    length: u32,
    load: u32,
    total_physical: u64,
    available_physical: u64,
    total_page_file: u64,
    available_page_file: u64,
    total_virtual: u64,
    available_virtual: u64,
    available_extended_virtual: u64,
}

#[repr(C)]
struct SystemInfo {
    architecture: u32,
    page_size: u32,
    minimum_address: *mut c_void,
    maximum_address: *mut c_void,
    active_processors: usize,
    processors: u32,
    processor_type: u32,
    allocation_granularity: u32,
    level_and_revision: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
union PdhData {
    as_double: f64,
    as_large: i64,
}

#[repr(C)]
struct PdhValue {
    status: u32,
    data: PdhData,
}

fn valid(status: u32) -> bool {
    matches!(status, PDH_VALID_DATA | PDH_NEW_DATA)
}

#[repr(C)]
struct RawCounter {
    status: u32,
    local_time: [u32; 2],
    first: i64,
    second: i64,
    multi_count: u32,
}

#[repr(C)]
struct RawItem {
    name: *const u16,
    counter: RawCounter,
}

// The Windows CI SDK check verifies this layout.
const _: () = {
    assert!(size_of::<RawCounter>() == 40);
    assert!(offset_of!(RawCounter, first) == 16);
    assert!(offset_of!(RawCounter, second) == 24);
    assert!(offset_of!(SystemInfo, page_size) == 4);
    #[cfg(target_pointer_width = "64")]
    {
        assert!(size_of::<RawItem>() == 48);
        assert!(offset_of!(RawItem, counter) == 8);
        assert!(size_of::<SystemInfo>() == 48);
        assert!(size_of::<PageFile>() == 32);
        assert!(offset_of!(PageFile, total) == 8);
        assert!(offset_of!(PageFile, in_use) == 16);
    }
    // The wildcard output buffer uses u64 storage for both C records and UTF-16 names.
    assert!(align_of::<u64>() >= align_of::<RawItem>());
};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetActiveProcessorCount(group_number: u16) -> u32;
    fn GetTickCount64() -> u64;
    fn QueryUnbiasedInterruptTime(time: *mut u64) -> i32;
    fn GlobalMemoryStatusEx(status: *mut MemoryStatus) -> i32;
    fn GetSystemInfo(info: *mut SystemInfo);
    fn K32EnumPageFilesW(
        callback: unsafe extern "system" fn(*mut c_void, *const PageFile, *const u16) -> i32,
        context: *mut c_void,
    ) -> i32;
}

// The documented mincore.lib would also take over functions from the other
// libraries here, so name the one DLL behind it.
#[link(name = "api-ms-win-core-realtime-l1-1-1", kind = "raw-dylib")]
unsafe extern "system" {
    fn QueryInterruptTime(time: *mut u64);
}

#[link(name = "pdh")]
unsafe extern "system" {
    fn PdhOpenQueryW(data_source: *const u16, user_data: usize, query: *mut *mut c_void) -> u32;
    fn PdhCloseQuery(query: *mut c_void) -> u32;
    fn PdhAddEnglishCounterW(
        query: *mut c_void,
        path: *const u16,
        user_data: usize,
        counter: *mut *mut c_void,
    ) -> u32;
    fn PdhCollectQueryData(query: *mut c_void) -> u32;
    fn PdhGetFormattedCounterValue(
        counter: *mut c_void,
        format: u32,
        counter_type: *mut u32,
        value: *mut PdhValue,
    ) -> u32;
    fn PdhGetRawCounterArrayW(
        counter: *mut c_void,
        buffer_size: *mut u32,
        item_count: *mut u32,
        items: *mut RawItem,
    ) -> u32;
}

struct Query(NonNull<c_void>);

impl Drop for Query {
    fn drop(&mut self) {
        // SAFETY: This is the unique owning handle. Closing the query releases its counters.
        unsafe { PdhCloseQuery(self.0.as_ptr()) };
    }
}

/// One counter in a query of its own, so that each refresh has its own time.
pub(super) struct Counter {
    path: &'static str,
    query: Query,
    handle: NonNull<c_void>,
}

impl Counter {
    pub(super) fn open(path: &'static str) -> Result<Self, Reason> {
        let opened = |status, handle| match status {
            0 => NonNull::new(handle).ok_or(Reason::READ_FAILED),
            status => Err(pdh::reason(path, status)),
        };
        let mut query = null_mut();
        // SAFETY: A null data source selects local, real-time counters. The out pointer is valid.
        let status = unsafe { PdhOpenQueryW(null(), 0, &mut query) };
        let query = Query(opened(status, query)?);
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let mut handle = null_mut();
        // SAFETY: The query remains live, and the path is a terminated local counter path.
        let add =
            || unsafe { PdhAddEnglishCounterW(query.0.as_ptr(), wide.as_ptr(), 0, &mut handle) };
        let status = pdh::add(add);
        Ok(Self {
            path,
            query,
            handle: opened(status, handle)?,
        })
    }

    fn collect_data(&self) -> u32 {
        // SAFETY: The query is live and local through the call.
        unsafe { PdhCollectQueryData(self.query.0.as_ptr()) }
    }
}

impl pdh::Counter for Counter {
    fn refresh(&self) -> Result<Moment, Reason> {
        // The FILETIME from PdhCollectQueryDataWithTime can encode local
        // wall time. Bracket this synchronous real-time refresh in UTC.
        let refresh = || match self.collect_data() {
            0 => Ok(()),
            status => Err(pdh::reason(self.path, status)),
        };
        pdh::capture(refresh, SystemTime::now, clocks)
    }

    fn percent(&self) -> Result<f64, Reason> {
        let mut value = PdhValue {
            status: PDH_VALID_DATA,
            data: PdhData { as_double: 0.0 },
        };
        // SAFETY: The query of this counter is live. The output is valid.
        let status = unsafe {
            PdhGetFormattedCounterValue(
                self.handle.as_ptr(),
                PDH_FMT_DOUBLE | PDH_FMT_NOCAP100,
                null_mut(),
                &mut value,
            )
        };
        if status != 0 {
            return Err(pdh::reason(self.path, status));
        }
        if !valid(value.status) {
            return Err(pdh::reason(self.path, value.status));
        }
        // SAFETY: PDH_FMT_DOUBLE selected this union field.
        let percent = unsafe { value.data.as_double };
        (0.0..=100.0)
            .contains(&percent)
            .then_some(percent)
            .ok_or(Reason::OUT_OF_RANGE)
    }

    fn rows<T>(&self, decode: fn(i64, i64) -> T) -> Result<Rows<T>, Reason> {
        // Repeat the size query once on insufficient space. PDH does not guarantee
        // a usable output size when given a too-small non-null buffer.
        for _ in 0..2 {
            let (mut bytes, mut count) = (0, 0);
            let counter = self.handle.as_ptr();
            // SAFETY: A null buffer with zero size is the documented size query. The counter is live.
            let status =
                unsafe { PdhGetRawCounterArrayW(counter, &mut bytes, &mut count, null_mut()) };
            if status != PDH_MORE_DATA {
                return Err(pdh::reason(self.path, status));
            }
            let supplied = bytes as usize;
            if !(size_of::<RawItem>()..=MAX_ARRAY_BYTES).contains(&supplied) {
                return Err(Reason::READ_FAILED);
            }
            let mut buffer = vec![0_u64; supplied.div_ceil(size_of::<u64>())];
            let items = buffer.as_mut_ptr().cast::<RawItem>();
            // SAFETY: The buffer is aligned and holds at least bytes bytes. The counter remains live.
            let status = unsafe { PdhGetRawCounterArrayW(counter, &mut bytes, &mut count, items) };
            if status == PDH_MORE_DATA {
                continue;
            }
            if status != 0 {
                return Err(pdh::reason(self.path, status));
            }
            let count = count as usize;
            let names = pdh_array::name_bytes::<RawItem>(supplied, bytes as usize, count)
                .ok_or(Reason::READ_FAILED)?;
            // SAFETY: PDH filled the aligned items in zeroed storage. Both regions fit
            // within the supplied bytes. The item array ends on a u16 boundary.
            let (items, names) = unsafe {
                let start = items.cast::<u8>().add(names.start).cast::<u16>();
                (
                    std::slice::from_raw_parts(items, count),
                    std::slice::from_raw_parts(start, names.len() / size_of::<u16>()),
                )
            };
            let row = |item: &RawItem| {
                let raw = &item.counter;
                let value = valid(raw.status).then(|| decode(raw.first, raw.second));
                Some((pdh_array::item_name(names, item.name)?, value))
            };
            let rows: Option<Rows<T>> = items.iter().map(row).collect();
            return rows.ok_or(Reason::READ_FAILED);
        }
        Err(Reason::READ_FAILED)
    }
}

#[repr(C)]
struct PageFile {
    size: u32,
    reserved: u32,
    total: usize,
    in_use: usize,
    peak: usize,
}

fn page_file_use() -> Option<u64> {
    unsafe extern "system" fn add(
        files: *mut c_void,
        file: *const PageFile,
        _name: *const u16,
    ) -> i32 {
        // SAFETY: Windows passes the vector given below and a valid record.
        let (files, file) = unsafe { (&mut *files.cast::<Vec<(usize, usize)>>(), &*file) };
        files.push((file.total, file.in_use));
        1
    }
    let mut files: Vec<(usize, usize)> = Vec::new();
    // SAFETY: The callback matches the documented prototype and runs only
    // during this call, while the vector is not used otherwise.
    if unsafe { K32EnumPageFilesW(add, (&raw mut files).cast()) } == 0 {
        return None;
    }
    let mut system = MaybeUninit::<SystemInfo>::uninit();
    // SAFETY: The call fills the whole structure and cannot fail.
    let page = unsafe {
        GetSystemInfo(system.as_mut_ptr());
        system.assume_init().page_size
    };
    page_file_bytes(&files, page.into())
}

pub(super) fn clocks() -> Option<Clocks> {
    // Both count in units of 100 ns. A clock that says zero did not answer.
    let duration = |time: u64| (time > 0).then(|| Duration::from_micros(time / 10));
    Clocks::read(
        || {
            let mut time = 0;
            // SAFETY: The call writes one u64 to a live variable.
            let read = unsafe { QueryUnbiasedInterruptTime(&mut time) } != 0;
            duration(time).filter(|_| read)
        },
        || {
            let mut time = 0;
            // SAFETY: As above. This call cannot fail.
            unsafe { QueryInterruptTime(&mut time) };
            duration(time)
        },
    )
}

/// One reading of the machine that is taken now.
fn now(value: impl FnOnce() -> Option<u64>, unit: Unit, source: Source) -> Option<Metric<u64>> {
    let value = value().ok_or(Reason::READ_FAILED);
    Some(metric(value, unit, source, unix_ms()))
}

pub(super) fn logical_cpus() -> Option<u32> {
    // SAFETY: This uses the documented system-wide group selector and takes no pointers.
    let count = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
    (count > 0).then_some(count)
}

pub(super) fn collect(
    counters: &mut pdh::Counters<Counter>,
    nvml: &mut Held<Nvml>,
) -> (Metrics, Vec<Gpu>) {
    let begun = Instant::now();
    let mut metrics = Metrics::default();
    let sampled = counters.collect(begun, Counter::open);
    // List the GPUs after all PDH refreshes, once per sample. Never cache the list. The point
    // timestamp marks the end of this pass. Sensor refresh times are not exposed by WDDM.
    let inventory = kmt::inventory();
    let at_ms = unix_ms();
    let inventory = inventory.as_ref().map_err(Reason::clone);
    let counted = sampled.sort(&mut metrics, inventory.clone());
    let (gpus, count) = match inventory {
        Ok(inventory) => inventory.listed(),
        Err(reason) => (Vec::new(), Err(reason)),
    };
    metrics.gpu_count = Some(metric(count, Unit::Count, Source::WINDOWS_D3DKMT, at_ms));

    let mut memory = MemoryStatus {
        length: size_of::<MemoryStatus>() as u32,
        ..MemoryStatus::default()
    };
    // SAFETY: The caller initialized the structure size and supplies writable storage.
    let has_memory = unsafe { GlobalMemoryStatusEx(&mut memory) != 0 };
    let (total, used) =
        physical_memory(has_memory, memory.total_physical, memory.available_physical);
    metrics.memory_total = now(|| total, Unit::Bytes, Source::WINDOWS_MEMORY);
    metrics.memory_used = now(|| used, Unit::Bytes, Source::WINDOWS_MEMORY);
    metrics.page_file_used = now(page_file_use, Unit::Bytes, Source::WINDOWS_PAGE_FILE);

    metrics.cpu_logical_cores = now(
        || logical_cpus().map(u64::from),
        Unit::Count,
        Source::WINDOWS_SYSTEM_INFO,
    );
    metrics.cpu_physical_cores = now(
        device::physical_cores,
        Unit::Count,
        Source::WINDOWS_SYSTEM_INFO,
    );
    // SAFETY: This function takes no parameters and returns milliseconds since boot.
    let uptime = || Some(unsafe { GetTickCount64() } / 1000);
    metrics.uptime = now(uptime, Unit::Seconds, Source::WINDOWS_TICK_COUNT);

    // Last, because the first driver query can take a while and must not delay
    // the readings above. No other vendor needs the library.
    let boards = read_boards(&gpus, nvml, begun, Nvml::open, Nvml::boards);
    let gpus = entries(gpus, at_ms, &counted, &boards, unix_ms());
    (metrics, gpus)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_boot_clock_counts_milliseconds_since_the_start_with_sleep() {
        // SAFETY: This function takes no parameters.
        let ticks = || unsafe { GetTickCount64() };
        let before = ticks();
        let clocks = clocks().unwrap();
        let after = ticks();
        // The tick count includes sleep too, and moves in steps of up to 16 ms.
        assert!((before.saturating_sub(100)..=after + 100).contains(&clocks.boot_ms));
        assert!(clocks.awake_ms > 0 && clocks.awake_ms <= clocks.boot_ms);
    }

    // A virtual PC can list this counter without any row. The Windows CI step
    // requests this check explicitly.
    #[test]
    #[ignore = "requires a PC without energy meters"]
    fn an_energy_meter_without_rows_is_not_present() {
        let mut metrics = Metrics::default();
        let sampled = pdh::Counters::default().collect(Instant::now(), Counter::open);
        sampled.sort(&mut metrics, Err(Reason::READ_FAILED));
        let Some(Metric::Unavailable { reason, .. }) = metrics.processor_power else {
            panic!("this PC has energy meters");
        };
        // What Windows said, for the case that it is not what the agent expects.
        let answers = Counter::open(pdh::ENERGY_METER_POWER).map(|meter| {
            let (refresh, mut bytes, mut count) = (meter.collect_data(), 0, 0);
            let counter = meter.handle.as_ptr();
            // SAFETY: As in `rows`.
            let rows =
                unsafe { PdhGetRawCounterArrayW(counter, &mut bytes, &mut count, null_mut()) };
            format!("refresh {refresh:#x}, rows {rows:#x}")
        });
        assert_eq!(reason, Reason::NOT_PRESENT, "{answers:?}");
    }
}
