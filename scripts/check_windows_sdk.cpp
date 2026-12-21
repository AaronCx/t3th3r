// Verify the Windows x64 SDK ABI used by the Rust GPU capacity and thermal collectors.
#include <windows.h>
#include <winternl.h>
#include <d3dkmthk.h>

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

// Offline Authenticode verification of the optional NVML file.
#include <wincrypt.h>
#include <wintrust.h>
#include <softpub.h>

constexpr GUID authenticode = WINTRUST_ACTION_GENERIC_VERIFY_V2;
static_assert(sizeof(GUID) == 16);
static_assert(authenticode.Data1 == 0x00aac56b && authenticode.Data2 == 0xcd44 && authenticode.Data3 == 0x11d0);
static_assert(authenticode.Data4[0] == 0x8c && authenticode.Data4[1] == 0xc2 &&
              authenticode.Data4[2] == 0x00 && authenticode.Data4[3] == 0xc0 &&
              authenticode.Data4[4] == 0x4f && authenticode.Data4[5] == 0xc2 &&
              authenticode.Data4[6] == 0x95 && authenticode.Data4[7] == 0xee);

static_assert(WTD_UI_NONE == 2 && WTD_CHOICE_FILE == 1 && WTD_REVOKE_NONE == 0);
static_assert(WTD_STATEACTION_VERIFY == 1 && WTD_STATEACTION_CLOSE == 2);
static_assert(WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT == 0x80);
static_assert(WTD_CACHE_ONLY_URL_RETRIEVAL == 0x1000 && WTD_DISABLE_MD2_MD4 == 0x2000);
static_assert(CERT_NAME_ATTR_TYPE == 3);

static_assert(sizeof(WINTRUST_FILE_INFO) == 32);
static_assert(offsetof(WINTRUST_FILE_INFO, pcwszFilePath) == 8);
static_assert(offsetof(WINTRUST_FILE_INFO, hFile) == 16);
static_assert(sizeof(WINTRUST_DATA) == 88);
static_assert(offsetof(WINTRUST_DATA, dwUIChoice) == 24);
static_assert(offsetof(WINTRUST_DATA, dwUnionChoice) == 32);
static_assert(offsetof(WINTRUST_DATA, pFile) == 40);
static_assert(offsetof(WINTRUST_DATA, dwStateAction) == 48);
static_assert(offsetof(WINTRUST_DATA, hWVTStateData) == 56);
static_assert(offsetof(WINTRUST_DATA, dwProvFlags) == 72);
static_assert(sizeof(CRYPT_PROVIDER_CERT) >= 16);
static_assert(offsetof(CRYPT_PROVIDER_CERT, cbStruct) == 0);
static_assert(offsetof(CRYPT_PROVIDER_CERT, pCert) == 8);

static_assert(std::is_same_v<decltype(&WinVerifyTrust), LONG (WINAPI*)(HWND, GUID*, LPVOID)>);
static_assert(std::is_same_v<decltype(&WTHelperProvDataFromStateData), CRYPT_PROVIDER_DATA* (WINAPI*)(HANDLE)>);
static_assert(std::is_same_v<decltype(&WTHelperGetProvSignerFromChain), CRYPT_PROVIDER_SGNR* (WINAPI*)(CRYPT_PROVIDER_DATA*, DWORD, BOOL, DWORD)>);
static_assert(std::is_same_v<decltype(&WTHelperGetProvCertFromChain), CRYPT_PROVIDER_CERT* (WINAPI*)(CRYPT_PROVIDER_SGNR*, DWORD)>);
static_assert(std::is_same_v<decltype(&CertGetNameStringW), DWORD (WINAPI*)(PCCERT_CONTEXT, DWORD, DWORD, void*, LPWSTR, DWORD)>);

// Restricted System32 loader and the one-shot worker's lifetime.
static_assert(LOAD_LIBRARY_SEARCH_SYSTEM32 == 0x800 && LOAD_LIBRARY_REQUIRE_SIGNED_TARGET == 0x80);
static_assert(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS == 4 && GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT == 2);
static_assert(IMAGE_FILE_MACHINE_AMD64 == 0x8664 && IMAGE_FILE_MACHINE_UNKNOWN == 0);
static_assert(DRIVE_FIXED == 3 && FILE_TYPE_DISK == 1 && FILE_TYPE_PIPE == 3);
static_assert(GENERIC_READ == 0x80000000 && FILE_SHARE_READ == 1 && OPEN_EXISTING == 3);
static_assert(FILE_FLAG_OPEN_REPARSE_POINT == 0x00200000 && FileAttributeTagInfo == 9);
static_assert(sizeof(FILE_ATTRIBUTE_TAG_INFO) == 8 && offsetof(FILE_ATTRIBUTE_TAG_INFO, FileAttributes) == 0);
static_assert(FILE_ATTRIBUTE_DIRECTORY == 0x10 && FILE_ATTRIBUTE_REPARSE_POINT == 0x400);
static_assert(CREATE_NO_WINDOW == 0x08000000 && JobObjectExtendedLimitInformation == 9);
static_assert(JOB_OBJECT_LIMIT_ACTIVE_PROCESS == 8 && JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE == 0x2000);
static_assert(sizeof(JOBOBJECT_EXTENDED_LIMIT_INFORMATION) == 144);
static_assert(offsetof(JOBOBJECT_EXTENDED_LIMIT_INFORMATION, BasicLimitInformation) == 0);
static_assert(offsetof(JOBOBJECT_BASIC_LIMIT_INFORMATION, LimitFlags) == 16);
static_assert(offsetof(JOBOBJECT_BASIC_LIMIT_INFORMATION, ActiveProcessLimit) == 40);
