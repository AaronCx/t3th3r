// Verify the Windows x64 SDK ABI used by the Rust GPU collectors.
#include <windows.h>
#include <winternl.h>
#include <d3dkmthk.h>
#include <pdh.h>
#include <psapi.h>

#include <cstddef>
#include <type_traits>

static_assert(sizeof(void*) == 8);
static_assert(sizeof(NTSTATUS) == 4 && std::is_signed_v<NTSTATUS>);

static_assert(KMTQAITYPE_ADAPTERTYPE == 15);
static_assert(KMTQAITYPE_PHYSICALADAPTERCOUNT == 30);
static_assert(KMTQAITYPE_GETSEGMENTGROUPSIZE == 42);
static_assert(KMTQAITYPE_ADAPTERPERFDATA == 62);
static_assert(KMTQAITYPE_ADAPTERPERFDATA_CAPS == 63);

static_assert(sizeof(D3DKMT_ADAPTERINFO) == 20);
static_assert(offsetof(D3DKMT_ADAPTERINFO, hAdapter) == 0);
static_assert(offsetof(D3DKMT_ADAPTERINFO, AdapterLuid) == 4);
static_assert(offsetof(D3DKMT_ADAPTERINFO, NumOfSources) == 12);
static_assert(offsetof(D3DKMT_ADAPTERINFO, bPrecisePresentRegionsPreferred) == 16);

static_assert(sizeof(D3DKMT_ENUMADAPTERS2) == 16);
static_assert(offsetof(D3DKMT_ENUMADAPTERS2, NumAdapters) == 0);
static_assert(offsetof(D3DKMT_ENUMADAPTERS2, pAdapters) == 8);

static_assert(sizeof(D3DKMT_QUERYADAPTERINFO) == 24);
static_assert(offsetof(D3DKMT_QUERYADAPTERINFO, hAdapter) == 0);
static_assert(offsetof(D3DKMT_QUERYADAPTERINFO, Type) == 4);
static_assert(offsetof(D3DKMT_QUERYADAPTERINFO, pPrivateDriverData) == 8);
static_assert(offsetof(D3DKMT_QUERYADAPTERINFO, PrivateDriverDataSize) == 16);

static_assert(sizeof(D3DKMT_CLOSEADAPTER) == 4);
static_assert(offsetof(D3DKMT_CLOSEADAPTER, hAdapter) == 0);
static_assert(sizeof(D3DKMT_PHYSICAL_ADAPTER_COUNT) == 4);
static_assert(offsetof(D3DKMT_PHYSICAL_ADAPTER_COUNT, Count) == 0);
static_assert(sizeof(D3DKMT_ADAPTERTYPE) == 4);
static_assert(offsetof(D3DKMT_ADAPTERTYPE, Value) == 0);

static_assert(sizeof(D3DKMT_SEGMENTSIZEINFO) == 24);
static_assert(offsetof(D3DKMT_SEGMENTSIZEINFO, DedicatedVideoMemorySize) == 0);
static_assert(offsetof(D3DKMT_SEGMENTSIZEINFO, DedicatedSystemMemorySize) == 8);
static_assert(offsetof(D3DKMT_SEGMENTSIZEINFO, SharedSystemMemorySize) == 16);

static_assert(sizeof(D3DKMT_SEGMENTGROUPSIZEINFO) == 56);
static_assert(offsetof(D3DKMT_SEGMENTGROUPSIZEINFO, PhysicalAdapterIndex) == 0);
static_assert(offsetof(D3DKMT_SEGMENTGROUPSIZEINFO, LegacyInfo) == 8);
static_assert(offsetof(D3DKMT_SEGMENTGROUPSIZEINFO, LocalMemory) == 32);
static_assert(offsetof(D3DKMT_SEGMENTGROUPSIZEINFO, NonLocalMemory) == 40);
static_assert(offsetof(D3DKMT_SEGMENTGROUPSIZEINFO, NonBudgetMemory) == 48);

static_assert(sizeof(D3DKMT_ADAPTER_PERFDATA) == 64);
static_assert(offsetof(D3DKMT_ADAPTER_PERFDATA, PhysicalAdapterIndex) == 0);
static_assert(offsetof(D3DKMT_ADAPTER_PERFDATA, MemoryFrequency) == 8);
static_assert(offsetof(D3DKMT_ADAPTER_PERFDATA, MaxMemoryFrequency) == 16);
static_assert(offsetof(D3DKMT_ADAPTER_PERFDATA, MaxMemoryFrequencyOC) == 24);
static_assert(offsetof(D3DKMT_ADAPTER_PERFDATA, MemoryBandwidth) == 32);
static_assert(offsetof(D3DKMT_ADAPTER_PERFDATA, PCIEBandwidth) == 40);
static_assert(offsetof(D3DKMT_ADAPTER_PERFDATA, FanRPM) == 48);
static_assert(offsetof(D3DKMT_ADAPTER_PERFDATA, Power) == 52);
static_assert(offsetof(D3DKMT_ADAPTER_PERFDATA, Temperature) == 56);
static_assert(offsetof(D3DKMT_ADAPTER_PERFDATA, PowerStateOverride) == 60);
static_assert(std::is_same_v<decltype(D3DKMT_ADAPTER_PERFDATA::MemoryFrequency), ULONGLONG>);
static_assert(std::is_same_v<decltype(D3DKMT_ADAPTER_PERFDATA::MaxMemoryFrequency), ULONGLONG>);
static_assert(std::is_same_v<decltype(D3DKMT_ADAPTER_PERFDATA::MaxMemoryFrequencyOC), ULONGLONG>);
static_assert(std::is_same_v<decltype(D3DKMT_ADAPTER_PERFDATA::MemoryBandwidth), ULONGLONG>);
static_assert(std::is_same_v<decltype(D3DKMT_ADAPTER_PERFDATA::PCIEBandwidth), ULONGLONG>);

static_assert(sizeof(D3DKMT_ADAPTER_PERFDATACAPS) == 40);
static_assert(offsetof(D3DKMT_ADAPTER_PERFDATACAPS, PhysicalAdapterIndex) == 0);
static_assert(offsetof(D3DKMT_ADAPTER_PERFDATACAPS, MaxMemoryBandwidth) == 8);
static_assert(offsetof(D3DKMT_ADAPTER_PERFDATACAPS, MaxPCIEBandwidth) == 16);
static_assert(offsetof(D3DKMT_ADAPTER_PERFDATACAPS, MaxFanRPM) == 24);
static_assert(offsetof(D3DKMT_ADAPTER_PERFDATACAPS, TemperatureMax) == 28);
static_assert(offsetof(D3DKMT_ADAPTER_PERFDATACAPS, TemperatureWarning) == 32);
static_assert(std::is_same_v<decltype(D3DKMT_ADAPTER_PERFDATACAPS::MaxMemoryBandwidth), ULONGLONG>);
static_assert(std::is_same_v<decltype(D3DKMT_ADAPTER_PERFDATACAPS::MaxPCIEBandwidth), ULONGLONG>);

static_assert(std::is_same_v<decltype(&D3DKMTEnumAdapters2), NTSTATUS (APIENTRY*)(const D3DKMT_ENUMADAPTERS2*)>);
static_assert(std::is_same_v<decltype(&D3DKMTCloseAdapter), NTSTATUS (APIENTRY*)(const D3DKMT_CLOSEADAPTER*)>);
static_assert(std::is_same_v<decltype(&D3DKMTQueryAdapterInfo), NTSTATUS (APIENTRY*)(const D3DKMT_QUERYADAPTERINFO*)>);

static_assert(sizeof(PDH_RAW_COUNTER) == 40);
static_assert(offsetof(PDH_RAW_COUNTER, CStatus) == 0);
static_assert(offsetof(PDH_RAW_COUNTER, FirstValue) == 16);
static_assert(offsetof(PDH_RAW_COUNTER, SecondValue) == 24);
static_assert(std::is_same_v<decltype(PDH_RAW_COUNTER::FirstValue), LONGLONG>);
static_assert(std::is_same_v<decltype(PDH_RAW_COUNTER::SecondValue), LONGLONG>);
static_assert(sizeof(PDH_RAW_COUNTER_ITEM_W) == 48);
static_assert(offsetof(PDH_RAW_COUNTER_ITEM_W, szName) == 0);
static_assert(offsetof(PDH_RAW_COUNTER_ITEM_W, RawValue) == 8);
static_assert(std::is_same_v<decltype(&PdhGetRawCounterArrayW),
    PDH_STATUS (APIENTRY*)(PDH_HCOUNTER, LPDWORD, LPDWORD, PPDH_RAW_COUNTER_ITEM_W)>);

static_assert(sizeof(ENUM_PAGE_FILE_INFORMATION) == 32);
static_assert(offsetof(ENUM_PAGE_FILE_INFORMATION, TotalSize) == 8);
static_assert(offsetof(ENUM_PAGE_FILE_INFORMATION, TotalInUse) == 16);
static_assert(std::is_same_v<PENUM_PAGE_FILE_CALLBACKW,
    BOOL (*)(LPVOID, PENUM_PAGE_FILE_INFORMATION, LPCWSTR)>);
static_assert(std::is_same_v<decltype(&K32EnumPageFilesW), BOOL (WINAPI*)(PENUM_PAGE_FILE_CALLBACKW, LPVOID)>);
static_assert(sizeof(SYSTEM_INFO) == 48);
static_assert(offsetof(SYSTEM_INFO, dwPageSize) == 4);
