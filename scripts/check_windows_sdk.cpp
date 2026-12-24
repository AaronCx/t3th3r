// Verify the Windows x64 SDK ABI used by the Rust code for Windows.
// This one comes first. Otherwise windows.h brings an older version of it.
#include <winsock2.h>
#include <windows.h>
#include <winternl.h>
#include <d3dkmthk.h>
#include <iphlpapi.h>
#include <pdh.h>
#include <pdhmsg.h>
#include <powrprof.h>
#include <psapi.h>
#include <ws2ipdef.h>

#include <cstddef>
#include <type_traits>

static_assert(sizeof(void*) == 8);
static_assert(sizeof(NTSTATUS) == 4 && std::is_signed_v<NTSTATUS>);

static_assert(KMTQAITYPE_ADAPTERADDRESS == 6);
static_assert(KMTQAITYPE_ADAPTERREGISTRYINFO == 8);
static_assert(KMTQAITYPE_ADAPTERTYPE == 15);
static_assert(KMTQAITYPE_PHYSICALADAPTERCOUNT == 30);
static_assert(KMTQAITYPE_PHYSICALADAPTERDEVICEIDS == 31);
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

static_assert(sizeof(D3DKMT_ADAPTERADDRESS) == 12);
static_assert(offsetof(D3DKMT_ADAPTERADDRESS, BusNumber) == 0);
static_assert(offsetof(D3DKMT_ADAPTERADDRESS, DeviceNumber) == 4);
static_assert(offsetof(D3DKMT_ADAPTERADDRESS, FunctionNumber) == 8);

static_assert(sizeof(D3DKMT_ADAPTERREGISTRYINFO) == 2080);
static_assert(offsetof(D3DKMT_ADAPTERREGISTRYINFO, AdapterString) == 0);
static_assert(sizeof(D3DKMT_ADAPTERREGISTRYINFO::AdapterString) == 520);

static_assert(sizeof(D3DKMT_QUERY_DEVICE_IDS) == 28);
static_assert(offsetof(D3DKMT_QUERY_DEVICE_IDS, PhysicalAdapterIndex) == 0);
static_assert(offsetof(D3DKMT_QUERY_DEVICE_IDS, DeviceIds) == 4);
static_assert(sizeof(D3DKMT_DEVICE_IDS) == 24);
static_assert(offsetof(D3DKMT_DEVICE_IDS, VendorID) == 0);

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

static_assert(SystemProcessInformation == 5);
static_assert(sizeof(SYSTEM_PROCESS_INFORMATION) == 256);
static_assert(offsetof(SYSTEM_PROCESS_INFORMATION, NextEntryOffset) == 0);
static_assert(offsetof(SYSTEM_PROCESS_INFORMATION, NumberOfThreads) == 4);
// The private working set, the start and the CPU times are in here. The SDK does not say where.
static_assert(offsetof(SYSTEM_PROCESS_INFORMATION, Reserved1) == 8);
static_assert(sizeof(SYSTEM_PROCESS_INFORMATION::Reserved1) == 48);
static_assert(offsetof(SYSTEM_PROCESS_INFORMATION, ImageName) == 56);
static_assert(offsetof(SYSTEM_PROCESS_INFORMATION, UniqueProcessId) == 80);
static_assert(offsetof(SYSTEM_PROCESS_INFORMATION, WorkingSetSize) == 144);
static_assert(sizeof(SYSTEM_THREAD_INFORMATION) == 80);
static_assert(offsetof(UNICODE_STRING, Length) == 0 && sizeof(UNICODE_STRING::Length) == 2);
static_assert(offsetof(UNICODE_STRING, Buffer) == 8);
static_assert(std::is_same_v<decltype(&NtQuerySystemInformation),
    NTSTATUS (NTAPI*)(SYSTEM_INFORMATION_CLASS, PVOID, ULONG, PULONG)>);

static_assert(sizeof(FILETIME) == 8);
static_assert(offsetof(FILETIME, dwLowDateTime) == 0 && offsetof(FILETIME, dwHighDateTime) == 4);
static_assert(std::is_same_v<decltype(&GetCurrentProcess), HANDLE (WINAPI*)()>);
static_assert(std::is_same_v<decltype(&GetProcessTimes),
    BOOL (WINAPI*)(HANDLE, LPFILETIME, LPFILETIME, LPFILETIME, LPFILETIME)>);
// Only a test uses these two.
static_assert(sizeof(PROCESS_MEMORY_COUNTERS_EX2) == 96);
static_assert(offsetof(PROCESS_MEMORY_COUNTERS_EX2, PrivateWorkingSetSize) == 80);
static_assert(std::is_same_v<decltype(&K32GetProcessMemoryInfo),
    BOOL (WINAPI*)(HANDLE, PPROCESS_MEMORY_COUNTERS, DWORD)>);

static_assert(static_cast<DWORD>(PDH_NO_DATA) == 0x800007D5);
static_assert(static_cast<DWORD>(PDH_CALC_NEGATIVE_DENOMINATOR) == 0x800007D6);
static_assert(static_cast<DWORD>(PDH_CALC_NEGATIVE_TIMEBASE) == 0x800007D7);
static_assert(static_cast<DWORD>(PDH_CALC_NEGATIVE_VALUE) == 0x800007D8);
static_assert(static_cast<DWORD>(PDH_CSTATUS_NO_OBJECT) == 0xC0000BB8);
static_assert(static_cast<DWORD>(PDH_CSTATUS_NO_COUNTER) == 0xC0000BB9);
static_assert(static_cast<DWORD>(PDH_CANNOT_READ_NAME_STRINGS) == 0xC0000BC8);
static_assert(static_cast<DWORD>(PDH_ACCESS_DENIED) == 0xC0000BDB);

static_assert(std::is_same_v<decltype(&QueryInterruptTime), VOID (WINAPI*)(PULONGLONG)>);
static_assert(std::is_same_v<decltype(&QueryUnbiasedInterruptTime), BOOL (WINAPI*)(PULONGLONG)>);

// The SDK declares RtlGetVersion only for drivers. It fills this structure.
static_assert(sizeof(RTL_OSVERSIONINFOW) == 276);
static_assert(offsetof(RTL_OSVERSIONINFOW, dwOSVersionInfoSize) == 0);
static_assert(offsetof(RTL_OSVERSIONINFOW, dwMajorVersion) == 4);
static_assert(offsetof(RTL_OSVERSIONINFOW, dwMinorVersion) == 8);
static_assert(offsetof(RTL_OSVERSIONINFOW, dwBuildNumber) == 12);

static_assert(RRF_RT_REG_SZ == 2);
static_assert(std::is_same_v<decltype(&RegGetValueW),
    LSTATUS (APIENTRY*)(HKEY, LPCWSTR, LPCWSTR, DWORD, LPDWORD, PVOID, LPDWORD)>);

static_assert(POWER_PLATFORM_ROLE_V2 == 2);
static_assert(PlatformRoleDesktop == 1 && PlatformRoleMobile == 2 && PlatformRoleWorkstation == 3);
static_assert(PlatformRoleEnterpriseServer == 4 && PlatformRoleSOHOServer == 5);
static_assert(PlatformRolePerformanceServer == 7 && PlatformRoleSlate == 8);
static_assert(std::is_same_v<decltype(&PowerDeterminePlatformRoleEx), POWER_PLATFORM_ROLE (WINAPI*)(ULONG)>);

static_assert(RelationProcessorCore == 0);
static_assert(offsetof(SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX, Relationship) == 0);
static_assert(offsetof(SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX, Size) == 4);
static_assert(std::is_same_v<decltype(&GetLogicalProcessorInformationEx),
    BOOL (WINAPI*)(LOGICAL_PROCESSOR_RELATIONSHIP, PSYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX, PDWORD)>);

static_assert(AF_UNSPEC == 0 && AF_INET == 2 && AF_INET6 == 23);
static_assert(GAA_FLAG_SKIP_ANYCAST == 0x02 && GAA_FLAG_SKIP_MULTICAST == 0x04);
static_assert(GAA_FLAG_SKIP_DNS_SERVER == 0x08 && GAA_FLAG_SKIP_FRIENDLY_NAME == 0x20);
static_assert(ERROR_BUFFER_OVERFLOW == 111);
static_assert(IF_TYPE_PROP_VIRTUAL == 53 && IfOperStatusUp == 1);
static_assert(offsetof(IP_ADAPTER_ADDRESSES, Next) == 8);
static_assert(offsetof(IP_ADAPTER_ADDRESSES, FirstUnicastAddress) == 24);
static_assert(offsetof(IP_ADAPTER_ADDRESSES, IfType) == 100);
static_assert(offsetof(IP_ADAPTER_ADDRESSES, OperStatus) == 104);
static_assert(sizeof(IP_ADAPTER_ADDRESSES::IfType) == 4 && sizeof(IP_ADAPTER_ADDRESSES::OperStatus) == 4);
static_assert(offsetof(IP_ADAPTER_UNICAST_ADDRESS, Next) == 8);
static_assert(offsetof(IP_ADAPTER_UNICAST_ADDRESS, Address) == 16);
static_assert(offsetof(SOCKET_ADDRESS, lpSockaddr) == 0);
static_assert(offsetof(SOCKET_ADDRESS, iSockaddrLength) == 8);
static_assert(sizeof(ADDRESS_FAMILY) == 2);
static_assert(offsetof(SOCKADDR_IN, sin_family) == 0 && offsetof(SOCKADDR_IN6, sin6_family) == 0);
static_assert(offsetof(SOCKADDR_IN, sin_addr) == 4 && sizeof(SOCKADDR_IN) == 16);
static_assert(offsetof(SOCKADDR_IN6, sin6_addr) == 8 && sizeof(SOCKADDR_IN6) == 28);
static_assert(std::is_same_v<decltype(&GetAdaptersAddresses),
    ULONG (WINAPI*)(ULONG, ULONG, PVOID, PIP_ADAPTER_ADDRESSES, PULONG)>);
