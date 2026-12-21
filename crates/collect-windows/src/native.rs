use std::cell::OnceCell;
use std::ffi::c_void;
use std::mem::{align_of, size_of};
use std::ptr::{NonNull, null, null_mut};
use std::thread;
use std::time::{Instant, SystemTime};

use t3th3r_proto::v1::{Metric, Snapshot, Source, Unit, unix_ms};

use crate::gpu::{Inventory, busiest_engine, dedicated_memory};
use crate::{kmt, metric, pdh, pdh_array, physical_memory};

const ALL_PROCESSOR_GROUPS: u16 = 0xffff;
const PDH_VALID_DATA: u32 = 0;
const PDH_NEW_DATA: u32 = 1;
const PDH_MORE_DATA: u32 = 0x8000_07d2;
const PDH_FMT_DOUBLE: u32 = 0x0000_0200;
const PDH_FMT_LARGE: u32 = 0x0000_0400;
const PDH_FMT_NOSCALE: u32 = 0x0000_1000;
const PDH_FMT_NOCAP100: u32 = 0x0000_8000;
const MAX_ARRAY_BYTES: usize = 8 * 1024 * 1024;
const CPU_TIME: &str = r"\Processor Information(_Total)\% Processor Time";
const GPU_ENGINE_TIME: &str = r"\GPU Engine(*)\Utilization Percentage";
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

impl PdhValue {
    fn valid(&self) -> bool {
        matches!(self.status, PDH_VALID_DATA | PDH_NEW_DATA)
    }
}

#[repr(C)]
struct PdhItem {
    name: *const u16,
    value: PdhValue,
}

// The wildcard output buffer uses u64 storage for both C records and UTF-16 names.
const _: () = assert!(align_of::<u64>() >= align_of::<PdhItem>());

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetActiveProcessorCount(group_number: u16) -> u32;
    fn GetTickCount64() -> u64;
    fn GlobalMemoryStatusEx(status: *mut MemoryStatus) -> i32;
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
    fn PdhGetFormattedCounterArrayW(
        counter: *mut c_void,
        format: u32,
        buffer_size: *mut u32,
        item_count: *mut u32,
        items: *mut PdhItem,
    ) -> u32;
}

struct Query(NonNull<c_void>);

impl Query {
    fn open() -> Option<Self> {
        let mut query = null_mut();
        // SAFETY: A null data source selects local, real-time counters. The out pointer is valid.
        let status = unsafe { PdhOpenQueryW(null(), 0, &mut query) };
        if status != 0 {
            return None;
        }
        NonNull::new(query).map(Self)
    }

    fn add(&self, path: &str) -> Option<NonNull<c_void>> {
        let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let mut counter = null_mut();
        // SAFETY: The query remains live, and the path is a terminated local counter path.
        let status =
            unsafe { PdhAddEnglishCounterW(self.0.as_ptr(), path.as_ptr(), 0, &mut counter) };
        if status != 0 {
            return None;
        }
        NonNull::new(counter)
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
    fn open(path: &str, read: F) -> Option<Self> {
        // Each query owns one counter and has its own collection bounds.
        let query = Query::open()?;
        let handle = query.add(path)?;
        Some(Self {
            query,
            handle,
            read,
        })
    }
}

impl<T, F: Fn(NonNull<c_void>) -> Option<T>> pdh::Counter<T> for Counter<F> {
    fn collect(&self) -> Option<pdh::Sample> {
        // The FILETIME from PdhCollectQueryDataWithTime can encode local
        // wall time. Bracket this synchronous real-time refresh in UTC.
        pdh::Sample::capture(
            // SAFETY: This counter owns its live, local query through the call.
            || unsafe { PdhCollectQueryData(self.query.0.as_ptr()) },
            SystemTime::now,
            Instant::now,
        )
    }

    fn read(&self) -> Option<T> {
        (self.read)(self.handle)
    }
}

fn cpu_percent(counter: NonNull<c_void>) -> Option<f64> {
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
    if status != 0 || !value.valid() {
        return None;
    }
    // SAFETY: PDH_FMT_DOUBLE selected this union field.
    let percent = unsafe { value.data.as_double };
    (0.0..=100.0).contains(&percent).then_some(percent)
}

fn read_array<T>(
    counter: NonNull<c_void>,
    format: u32,
    decode: impl Fn(PdhData) -> T,
) -> Option<Vec<(String, Option<T>)>> {
    // Repeat the size query once on insufficient space. PDH does not guarantee
    // a usable output size when given a too-small non-null buffer.
    for _ in 0..2 {
        let mut bytes = 0;
        let mut count = 0;
        // SAFETY: A null buffer with zero size is the documented size query. The counter is live.
        let status = unsafe {
            PdhGetFormattedCounterArrayW(
                counter.as_ptr(),
                format,
                &mut bytes,
                &mut count,
                null_mut(),
            )
        };
        if status != PDH_MORE_DATA {
            return None;
        }
        let supplied = bytes as usize;
        if !(size_of::<PdhItem>()..=MAX_ARRAY_BYTES).contains(&supplied) {
            return None;
        }
        let mut buffer = vec![0_u64; supplied.div_ceil(size_of::<u64>())];
        let items = buffer.as_mut_ptr().cast::<PdhItem>();
        // SAFETY: The buffer is aligned and holds at least bytes bytes. The counter remains live.
        let status = unsafe {
            PdhGetFormattedCounterArrayW(counter.as_ptr(), format, &mut bytes, &mut count, items)
        };
        if status == PDH_MORE_DATA {
            continue;
        }
        if status != 0 {
            return None;
        }
        let count = count as usize;
        let names = pdh_array::name_bytes::<PdhItem>(supplied, bytes as usize, count)?;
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
                let value = item.value.valid().then(|| decode(item.value.data));
                Some((name, value))
            })
            .collect();
    }
    None
}

fn gpu_percent(counter: NonNull<c_void>, inventory: &Inventory) -> Option<f64> {
    let rows = read_array(counter, PDH_FMT_DOUBLE | PDH_FMT_NOCAP100, |value| {
        // SAFETY: PDH_FMT_DOUBLE selected this union field.
        unsafe { value.as_double }
    })?;
    busiest_engine(
        inventory,
        rows.iter().map(|(name, value)| (name.as_str(), *value)),
    )
}

fn gpu_dedicated_bytes(counter: NonNull<c_void>, inventory: &Inventory) -> Option<u64> {
    let rows = read_array(
        counter,
        PDH_FMT_LARGE | PDH_FMT_NOSCALE | PDH_FMT_NOCAP100,
        |value| {
            // SAFETY: PDH_FMT_LARGE selected this union field.
            unsafe { value.as_large }
        },
    )?;
    dedicated_memory(
        inventory,
        rows.iter().map(|(name, bytes)| (name.as_str(), *bytes)),
    )
}

pub(super) fn collect<E>(
    mut snapshot: Snapshot,
    start: impl FnOnce() -> Result<(), E>,
) -> Result<Snapshot, E> {
    let cpu = Counter::open(CPU_TIME, cpu_percent);
    // The first formatted GPU read is after all PDH refreshes. Enumerate once
    // then, even when only one counter works. Never cache across snapshots.
    let devices = OnceCell::new();
    let sample = || devices.get_or_init(|| (kmt::inventory(), unix_ms()));
    // Keep each wildcard as one array counter to avoid individual process handles.
    let gpu = Counter::open(GPU_ENGINE_TIME, |handle| {
        gpu_percent(handle, sample().0.as_ref()?)
    });
    let dedicated = Counter::open(GPU_DEDICATED_USAGE, |handle| {
        gpu_dedicated_bytes(handle, sample().0.as_ref()?)
    });
    // Setup can exceed the observer's entire endpoint tolerance. Keep these
    // queries open, but take neither rate baseline until the first UI mark.
    start()?;
    pdh::collect(
        &mut snapshot.metrics,
        cpu.as_ref(),
        gpu.as_ref(),
        dedicated.as_ref(),
        thread::sleep,
    );
    // The point timestamp marks the end of this inventory pass, even if both
    // PDH queries failed. Sensor refresh times are not exposed by WDDM.
    let (inventory, at_ms) = sample();
    snapshot.metrics.gpu_memory_total = metric(
        inventory.as_ref().and_then(Inventory::total),
        Unit::Bytes,
        Source::WindowsD3dkmt,
        *at_ms,
    );
    snapshot.metrics.temperature = metric(
        inventory.as_ref().and_then(Inventory::temperature),
        Unit::Celsius,
        Source::WindowsD3dkmt,
        *at_ms,
    );
    snapshot.metrics.fan_speed = metric(
        inventory.as_ref().and_then(Inventory::fan_speed),
        Unit::Rpm,
        Source::WindowsD3dkmt,
        *at_ms,
    );

    let mut memory = MemoryStatus {
        length: size_of::<MemoryStatus>() as u32,
        ..MemoryStatus::default()
    };
    // SAFETY: The caller initialized the structure size and supplies writable storage.
    let has_memory = unsafe { GlobalMemoryStatusEx(&mut memory) != 0 };
    let now = unix_ms();
    let (memory_total, memory_used) =
        physical_memory(has_memory, memory.total_physical, memory.available_physical);
    snapshot.metrics.memory_total = metric(memory_total, Unit::Bytes, Source::WindowsMemory, now);
    snapshot.metrics.memory_used = metric(memory_used, Unit::Bytes, Source::WindowsMemory, now);

    // SAFETY: This uses the documented system-wide group selector and takes no pointers.
    let cores = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
    snapshot.metrics.cpu_logical_cores = metric(
        (cores > 0).then_some(u64::from(cores)),
        Unit::Count,
        Source::WindowsSystemInfo,
        unix_ms(),
    );
    // SAFETY: This function takes no parameters and returns milliseconds since boot.
    let uptime_seconds = unsafe { GetTickCount64() } / 1000;
    snapshot.metrics.uptime = Metric::measured(
        uptime_seconds,
        Unit::Seconds,
        Source::WindowsTickCount,
        unix_ms(),
    );
    Ok(snapshot)
}
