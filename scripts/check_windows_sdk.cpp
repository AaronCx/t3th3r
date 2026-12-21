// Verify the Windows x64 SDK ABI used by the Rust GPU capacity collector.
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

static_assert(std::is_same_v<decltype(&D3DKMTEnumAdapters2), NTSTATUS (APIENTRY*)(const D3DKMT_ENUMADAPTERS2*)>);
static_assert(std::is_same_v<decltype(&D3DKMTCloseAdapter), NTSTATUS (APIENTRY*)(const D3DKMT_CLOSEADAPTER*)>);
static_assert(std::is_same_v<decltype(&D3DKMTQueryAdapterInfo), NTSTATUS (APIENTRY*)(const D3DKMT_QUERYADAPTERINFO*)>);
