use std::cell::{OnceCell, RefCell};
use std::ffi::c_void;
use std::mem::{MaybeUninit, align_of, offset_of, size_of};
use std::ptr::{NonNull, null, null_mut};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use t3th3r_proto::v2::{
    Clocks, Collected, DeviceFacts, Metric, Metrics, Reason, Source, Unit, unix_ms,
};

use crate::entries::{entries, is_nvidia};
use crate::gpu::{EngineTime, Inventory, PerGpu, busiest_engine, dedicated_memory, engine_shares};
use crate::nvml::Nvml;
use crate::power::{Energy, processor_watts};
use crate::{device, kmt, metric, page_file_bytes, pdh, pdh_array, physical_memory};

const ALL_PROCESSOR_GROUPS: u16 = 0xffff;
const PDH_VALID_DATA: u32 = 0;
const PDH_NEW_DATA: u32 = 1;
const PDH_MORE_DATA: u32 = 0x8000_07d2;
const PDH_FMT_DOUBLE: u32 = 0x0000_0200;
const PDH_FMT_NOCAP100: u32 = 0x0000_8000;
const MAX_ARRAY_BYTES: usize = 8 * 1024 * 1024;
const CPU_TIME: &str = r"\Processor Information(_Total)\% Processor Time";
const GPU_ENGINE_TIME: &str = r"\GPU Engine(*)\Utilization Percentage";
const ENERGY_METER_POWER: &str = r"\Energy Meter(*)\Power";
const GPU_DEDICATED_USAGE: &str = r"\GPU Adapter Memory(*)\Dedicated Usage";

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

impl Query {
    fn open() -> Result<Self, Reason> {
        let mut query = null_mut();
        // SAFETY: A null data source selects local, real-time counters. The out pointer is valid.
        let status = unsafe { PdhOpenQueryW(null(), 0, &mut query) };
        if status != 0 {
            return Err(pdh::reason(status));
        }
        NonNull::new(query).map(Self).ok_or(Reason::READ_FAILED)
    }

    fn add(&self, path: &str) -> Result<NonNull<c_void>, Reason> {
        let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let mut counter = null_mut();
        // SAFETY: The query remains live, and the path is a terminated local counter path.
        let status =
            unsafe { PdhAddEnglishCounterW(self.0.as_ptr(), path.as_ptr(), 0, &mut counter) };
        if status != 0 {
            return Err(pdh::reason(status));
        }
        NonNull::new(counter).ok_or(Reason::READ_FAILED)
    }
}

impl Drop for Query {
    fn drop(&mut self) {
        // SAFETY: This is the unique owning handle. Closing the query releases its counters.
        unsafe { PdhCloseQuery(self.0.as_ptr()) };
    }
}

struct Counter<F> {
    query: Query,
    handle: NonNull<c_void>,
    read: F,
}

impl<F> Counter<F> {
    fn open(path: &str, read: F) -> Result<Self, Reason> {
        // Each query owns one counter and has its own collection bounds.
        let query = Query::open()?;
        let handle = query.add(path)?;
        Ok(Self {
            query,
            handle,
            read,
        })
    }
}

fn refresh(query: &Query) -> Option<pdh::Sample> {
    // The FILETIME from PdhCollectQueryDataWithTime can encode local
    // wall time. Bracket this synchronous real-time refresh in UTC.
    pdh::Sample::capture(
        // SAFETY: The query is live and local through the call.
        || unsafe { PdhCollectQueryData(query.0.as_ptr()) },
        SystemTime::now,
        Instant::now,
    )
}

impl<T, F: Fn(NonNull<c_void>) -> Result<T, Reason>> pdh::Counter<T> for Counter<F> {
    fn collect(&self) -> Option<pdh::Sample> {
        refresh(&self.query)
    }

    fn read(&self) -> Result<T, Reason> {
        (self.read)(self.handle)
    }
}

fn cpu_percent(counter: NonNull<c_void>) -> Result<f64, Reason> {
    let mut value = PdhValue {
        status: PDH_VALID_DATA,
        data: PdhData { as_double: 0.0 },
    };
    // SAFETY: The sample owns the counter's query during this call. The output is valid.
    let status = unsafe {
        PdhGetFormattedCounterValue(
            counter.as_ptr(),
            PDH_FMT_DOUBLE | PDH_FMT_NOCAP100,
            null_mut(),
            &mut value,
        )
    };
    if status != 0 || !valid(value.status) {
        return Err(Reason::READ_FAILED);
    }
    // SAFETY: PDH_FMT_DOUBLE selected this union field.
    let percent = unsafe { value.data.as_double };
    (0.0..=100.0)
        .contains(&percent)
        .then_some(percent)
        .ok_or(Reason::OUT_OF_RANGE)
}

fn read_array<T>(
    counter: NonNull<c_void>,
    decode: impl Fn(&RawCounter) -> T,
) -> Option<Vec<(String, Option<T>)>> {
    // Repeat the size query once on insufficient space. PDH does not guarantee
    // a usable output size when given a too-small non-null buffer.
    for _ in 0..2 {
        let mut bytes = 0;
        let mut count = 0;
        // SAFETY: A null buffer with zero size is the documented size query. The counter is live.
        let status =
            unsafe { PdhGetRawCounterArrayW(counter.as_ptr(), &mut bytes, &mut count, null_mut()) };
        if status != PDH_MORE_DATA {
            return None;
        }
        let supplied = bytes as usize;
        if !(size_of::<RawItem>()..=MAX_ARRAY_BYTES).contains(&supplied) {
            return None;
        }
        let mut buffer = vec![0_u64; supplied.div_ceil(size_of::<u64>())];
        let items = buffer.as_mut_ptr().cast::<RawItem>();
        // SAFETY: The buffer is aligned and holds at least bytes bytes. The counter remains live.
        let status =
            unsafe { PdhGetRawCounterArrayW(counter.as_ptr(), &mut bytes, &mut count, items) };
        if status == PDH_MORE_DATA {
            continue;
        }
        if status != 0 {
            return None;
        }
        let count = count as usize;
        let names = pdh_array::name_bytes::<RawItem>(supplied, bytes as usize, count)?;
        // SAFETY: PDH filled the aligned items in zeroed storage. Both regions fit
        // within the supplied bytes. The item array ends on a u16 boundary.
        let (items, names) = unsafe {
            let start = items.cast::<u8>().add(names.start).cast::<u16>();
            (
                std::slice::from_raw_parts(items, count),
                std::slice::from_raw_parts(start, names.len() / size_of::<u16>()),
            )
        };
        return items
            .iter()
            .map(|item| {
                let name = pdh_array::item_name(names, item.name)?;
                let value = valid(item.counter.status).then(|| decode(&item.counter));
                Some((name, value))
            })
            .collect();
    }
    None
}

type Rows<R> = Vec<(String, Option<R>)>;

/// A counter with one row per instance, and the raw rows of its last two
/// refreshes.
///
/// PDH formats a rate only for a row that both refreshes contain. A program
/// that starts to use a GPU in between would hide the load of all others.
struct RateRows<R, D, F> {
    query: Query,
    handle: NonNull<c_void>,
    refreshes: RefCell<[Option<Rows<R>>; 2]>,
    decode: D,
    rate: F,
}

impl<R, D, F> RateRows<R, D, F> {
    fn open<T>(path: &str, decode: D, rate: F) -> Result<Self, Reason>
    where
        D: Fn(&RawCounter) -> R,
        F: Fn(&Rows<R>, &Rows<R>) -> Result<T, Reason>,
    {
        let query = Query::open()?;
        let handle = query.add(path)?;
        Ok(Self {
            query,
            handle,
            refreshes: RefCell::new([None, None]),
            decode,
            rate,
        })
    }
}

impl<R, T, D, F> pdh::Counter<T> for RateRows<R, D, F>
where
    D: Fn(&RawCounter) -> R,
    F: Fn(&Rows<R>, &Rows<R>) -> Result<T, Reason>,
{
    fn collect(&self) -> Option<pdh::Sample> {
        let sample = refresh(&self.query);
        let rows = sample
            .as_ref()
            .and_then(|_| read_array(self.handle, &self.decode));
        let mut refreshes = self.refreshes.borrow_mut();
        refreshes.swap(0, 1);
        refreshes[1] = rows;
        sample
    }

    fn read(&self) -> Result<T, Reason> {
        match &*self.refreshes.borrow() {
            [Some(before), Some(after)] => (self.rate)(before, after),
            _ => Err(Reason::NO_WINDOW),
        }
    }
}

fn gpu_dedicated_bytes(
    counter: NonNull<c_void>,
    inventory: &Inventory,
) -> Result<PerGpu<u64>, Reason> {
    // This counter is a PERF_COUNTER_LARGE_RAWCOUNT: the first value is the reading.
    let rows = read_array(counter, |raw| raw.first).ok_or(Reason::READ_FAILED)?;
    dedicated_memory(
        inventory,
        rows.iter().map(|(name, bytes)| (name.as_str(), *bytes)),
    )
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

pub(super) fn collect<E>(
    device: DeviceFacts,
    nvml: &OnceCell<Result<Nvml, Reason>>,
    start: impl FnOnce() -> Result<(), E>,
) -> Result<Collected, E> {
    let mut metrics = Metrics::default();
    let cpu = Counter::open(CPU_TIME, cpu_percent);
    // The first GPU calculation is after all PDH refreshes. Enumerate once
    // then, even when only one counter works. Never cache across snapshots.
    let adapters = OnceCell::new();
    let sample = || adapters.get_or_init(|| (kmt::inventory(), unix_ms()));
    let inventory = || sample().0.as_ref().map_err(Reason::clone);
    // Keep each wildcard as one array counter to avoid individual process handles.
    let gpu = RateRows::open(
        GPU_ENGINE_TIME,
        // A PERF_100NSEC_TIMER: busy time, then the clock.
        |raw| EngineTime {
            running: raw.first,
            at: raw.second,
        },
        |before, after| {
            let shares = engine_shares(before, after).ok_or(Reason::NO_WINDOW)?;
            busiest_engine(inventory()?, shares)
        },
    );
    let processor = RateRows::open(
        ENERGY_METER_POWER,
        // A PERF_AVERAGE_BULK: energy used, then the clock.
        |raw| Energy {
            used: raw.first,
            clock: raw.second,
        },
        |before, after| Ok(processor_watts(before, after)),
    );
    let dedicated = Counter::open(GPU_DEDICATED_USAGE, |handle| {
        gpu_dedicated_bytes(handle, inventory()?)
    });
    // Setup can exceed the observer's entire endpoint tolerance. Keep these
    // queries open, but take neither rate baseline until the first UI mark.
    start()?;
    let counters = pdh::collect(
        &mut metrics,
        cpu.as_ref().map_err(Reason::clone),
        gpu.as_ref().map_err(Reason::clone),
        processor.as_ref().map_err(Reason::clone),
        dedicated.as_ref().map_err(Reason::clone),
        thread::sleep,
    );
    // The point timestamp marks the end of this inventory pass, even if both
    // PDH queries failed. Sensor refresh times are not exposed by WDDM.
    let (inventory, at_ms) = sample();
    let (gpus, count) = match inventory {
        Ok(inventory) => inventory.listed(),
        Err(reason) => (Vec::new(), Err(reason.clone())),
    };
    metrics.gpu_count = Some(metric(count, Unit::Count, Source::WINDOWS_D3DKMT, *at_ms));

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

    let logical_cores = || {
        // SAFETY: This uses the documented system-wide group selector and takes no pointers.
        let cores = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
        (cores > 0).then_some(u64::from(cores))
    };
    metrics.cpu_logical_cores = now(logical_cores, Unit::Count, Source::WINDOWS_SYSTEM_INFO);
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
    let boards = if gpus.iter().any(is_nvidia) {
        let nvml = nvml.get_or_init(Nvml::open).as_ref();
        nvml.map_err(Reason::clone).and_then(Nvml::boards)
    } else {
        Ok(Vec::new())
    };
    let gpus = entries(gpus, *at_ms, &counters, &boards, unix_ms());
    Ok(Collected {
        device,
        metrics,
        gpus,
    })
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
}
