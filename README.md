# T3TH3R

T3TH3R is an [MIT-licensed](LICENSE), local-first fleet monitor for people running models on their own machines. **The current M1 build is a read-only Rust agent for one machine.** It prints hardware readings as JSON on macOS and Windows. The agent runs in the foreground without a hub, network access or elevated privileges.

| Platform | What the agent can report today |
| --- | --- |
| macOS | CPU busy percentage, logical core count, physical RAM, estimated RAM used, memory pressure, swap used, awake uptime and thermal state. On native Apple Silicon, GPU non-OFF residency, estimated GPU watts, the configured GPU wired limit and system fan speed |
| Windows | CPU busy percentage, logical processor count, usable physical RAM, RAM used, uptime and, on supported WDDM hardware, busiest GPU engine utilization, dedicated memory used and capacity, main GPU temperature and main GPU fan speed. Native x64 builds also include an experimental NVIDIA report. Live NVML temperature and power readings remain unverified. |
| Linux | The CLI and v1 schema work. All metric slots report `unsupported`. |

Linux metrics, inference-server adapters, the fleet dashboard and optional local routing are planned. **M1 accuracy is still open.** It requires independent comparisons with Activity Monitor and Task Manager.

## Build and run

From the repository root, use stable Rust with edition 2024 support. These commands run the source checkout.

```sh
cargo build --locked -j 1
cargo run --locked -- agent --once --json
cargo run --locked -- agent --count 60 --json
cargo run --locked -- schema
```

- `--once` writes one v1 snapshot to stdout and exits.
- `--count N` takes 1 to 3600 samples in one process, sharing startup costs across the series. Use it in place of `--once`. The example emits 60 newline-delimited JSON objects and flushes each one as soon as it is ready.
- `schema` exports the JSON Schema for an individual v1 snapshot, including valid statuses and sources for every metric on each platform. Use the schema from the same build. Older strict v1 validators can reject newly supported readings and the wired-limit default reason.

Successive samples start roughly one second apart. The interval includes time spent collecting readings and writing output. A slow reader can extend the run. The agent collects one sample at a time, skips any extra wait after a slow sample and stops on an output error. The count limits the number of samples, without imposing a wall-clock deadline.

The agent stores no history. Snapshots contain a schema version, agent version, platform and 18 metric slots. They omit host, account, process and GPU identifiers. Readings and timestamps can still reveal patterns of activity. Keep any redirected output private.

## Read a snapshot

| Status | Fields and meaning |
| --- | --- |
| `measured` | Value, unit, native source and observation time |
| `estimated` | Value, unit, source of inputs and observation time |
| `unavailable` | Unit, attempted source and attempt time. No valid numeric reading is available. The macOS GPU wired limit can include a default-setting reason. |
| `unsupported` | Unit and a null source. This platform has no collector for the metric. |

Missing readings omit the value. A measured zero is a real reading. Times are Unix milliseconds. Measured `cpu_usage` and `gpu_usage` and estimated `gpu_power` include `window_start_unix_ms` and `observed_at_unix_ms` for the start and end of the rate window. Point readings include only the observation time. An unsuccessful attempt uses `attempted_at_unix_ms`.

**Check the platform and source before using `gpu_usage`.** On macOS, 100% non-OFF residency means the GPU spent the full window in a performance state. Even light work can keep it there. On Windows, 100% means the busiest engine was fully utilized, which could be a video or graphics engine. Neither establishes compute saturation, spare capacity or a basis for workload placement. Do not rank machines by comparing these percentages. The exported schema describes both meanings.

### macOS

- CPU usage is the busy share of Mach CPU ticks across logical cores. RAM used estimates app memory from non-purgeable internal pages, then adds wired and physical compressor pages using the kernel page size. See [Activity Monitor memory definitions](https://support.apple.com/guide/activity-monitor/view-memory-usage-actmntr1004/mac) and [Apple’s vm_stat source](https://github.com/apple-oss-distributions/system_cmds/blob/main/vm_stat/vm_stat.c).
- [Uptime](https://developer.apple.com/documentation/foundation/processinfo/systemuptime) counts time awake since the last restart. [Thermal state](https://developer.apple.com/documentation/foundation/processinfo/thermalstate-swift.enum) uses 0 for nominal, 1 for fair, 2 for serious and 3 for critical.
- `memory_pressure` reports the [XNU pressure signal](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/kern_memorystatus_notify.c) as a level. The agent maps normal to 0, warning (including urgent) to 1 and critical to 2. Activity Monitor draws a graph. Its height and color have no numeric conversion in this agent.
- On native Apple Silicon builds, `gpu_wired_limit` reads the [configured GPU wired memory override](https://github.com/ml-explore/mlx-lm#large-models) at `iogpu.wired_limit_mb`. Positive settings are [whole MiB](https://github.com/jundot/omlx/blob/main/omlx/process_memory_enforcer.py), reported in bytes. Zero selects the system default, so the slot is `unavailable` with `"reason": "system_default"` and no value. The effective limit may differ from a setting. The agent never substitutes [Metal’s recommended working set](https://developer.apple.com/documentation/metal/mtldevice/recommendedmaxworkingsetsize) or treats shared physical RAM as dedicated GPU capacity.
- Memory pressure and the wired limit are `macos_sysctl` point readings with separate timestamps. Each adds one read per sample where supported, without another wait. These kernel and driver interfaces can change. Unknown flags, unexpected sizes and failed reads are unavailable without a reason. A sandbox can also block swap. Dedicated GPU memory counters are unsupported on macOS.

#### Apple Silicon GPU residency

Native Apple Silicon builds use the private system IOReport interface (`macos_ioreport`). The agent measures the percentage of [GPU state time](https://github.com/apple-oss-distributions/xnu/blob/main/iokit/IOKit/IOReportTypes.h) outside `OFF`, without weighting by clock frequency. It requests one GPU performance-state channel per command. Two reads per sample share the CPU wait and have their own timestamps. The agent starts no extra process and requests no elevated access.

For recurring samples, use one `--count` command. The agent checks for the sampling function and a valid clock ratio before looking up GPU channels. It reuses the setup result for that command, even when setup fails. Each sample still gets fresh rate windows. Repeating `--once` pays the setup cost every time.

**Startup can exceed the 1% CPU budget even in an optimized build.** The first output includes channel lookups and subscription setup. The `cpu_usage` field measures system activity over a separate window. Check the agent's launch cost separately from sustained CPU usage and peak memory. The [macOS overhead check](docs/m1-accuracy.md#check-agent-overhead-on-macos) uses a local optimized binary and discards snapshot output.

The collector requires one `GPUPH` channel with `OFF` followed by `P1` through `P15`. A missing interface, denied access, partial subscription, unknown layout, stale or inconsistent counters, or a clock discontinuity leaves the reading `unavailable`. Zero requires a valid interval entirely in `OFF`. Other Mac architectures report `unsupported`. The [validation procedure](docs/m1-accuracy.md) explains why this field is outside the Activity Monitor comparison.

#### Apple Silicon GPU power

`gpu_power` is an **estimate of average GPU power in watts**. The agent selects one [GPU Energy counter](https://github.com/kennss/SiliconScope/blob/main/docs/ioreport-channels.md) in the system Energy Model and skips the individual components. It opens a separate IOReport subscription once per command and takes two reads during the same CPU interval. It divides the change in nanojoules by the time in nanoseconds between counter updates. The exported window marks the two reads.

On native Apple Silicon, the status is `estimated` with source `macos_ioreport` or `unavailable` when access, scope, units, counters or timestamps cannot be verified. A fresh unchanged counter can yield 0 W. A frozen timestamp cannot. Power and residency can be available independently. Other Mac architectures report `unsupported`.

Use this estimate for local GPU trends. It cannot establish package power, wall power, energy cost or efficiency across machines. CPU, Neural Engine and package watts are unsupported. CPU and Neural Engine counters can [stall or update in batches](https://github.com/vladkens/macmon/issues/76). Summing the available components would give an incomplete package figure.

#### Apple Silicon system fans

On native Apple Silicon, `fan_speed` is the highest **system fan** reading from the system management controller (SMC), rounded once to whole RPM. The `macos_smc` point timestamp marks the end of the pass. A complete reading can be zero. The controller can also report a speed floor. These readings cannot establish physical blade motion or the speed of a GPU fan.

The agent opens one private AppleSMC connection per sample. It reads only [fan count, actual speeds and maximum speeds](https://github.com/sebhildebrandt/macos-smc/blob/main/docs/smc-keys.md). It never lists keys, changes fan settings or requests additional privileges. The pass includes at most 44 metadata and data requests with no extra wait. The 100 ms freshness limit includes time asleep. A slower pass yields no reading. OS calls can take longer.

A fanless system, a changed count, an unknown layout, denied access or any invalid fan makes the reading `unavailable`. Other Mac architectures report `unsupported`. macOS reports thermal state separately and has no Celsius reading.

### Windows

- CPU usage measures processor busy time. Windows builds and Task Manager views can differ in how they calculate utilization. RAM used is OS-usable physical memory minus available memory. [Uptime](https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-gettickcount64) includes time asleep.
- The agent reads UTC immediately before and after each live [PDH refresh](https://learn.microsoft.com/en-us/windows/win32/api/pdh/nf-pdh-pdhcollectquerydata). It uses the midpoint for each CPU and GPU rate endpoint and for the dedicated memory usage point. This bounds the collection time independently of local time zones and daylight saving changes. The provider's internal update time can differ. Failed calls, reversed clocks or refreshes over 100 ms on either the UTC or monotonic clock leave that reading unavailable.
- The v1 agent [enumerates adapters](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmthk/nf-d3dkmthk-d3dkmtenumadapters2) once per sample through Windows GDI32. It counts each physical GPU in a linked group separately and skips software and display-only adapters. The inventory is bounded to 256 adapters and 256 physical GPUs. Handles close within the sample. This pass adds no sampling interval and uses no vendor library.
- `gpu_memory_total` is a `windows_d3dkmt` point reading in bytes. On Windows 10 version 1703 or later with [WDDM 2.2 segment queries](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmthk/ns-d3dkmthk-_d3dkmt_segmentgroupsizeinfo), the agent adds [dedicated video and dedicated system memory](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmthk/ns-d3dkmthk-_d3dkmt_segmentsizeinfo) across those GPUs. It excludes shared memory, overlapping local memory and budgets. An integrated GPU can have zero dedicated capacity. A missing size makes the total unavailable.
- PDH provides dedicated bytes in use and GPU utilization. The agent sums use across the same GPUs. For utilization it sums distinct process contributions per physical engine and reports the busiest engine. See [Microsoft’s Task Manager GPU design](https://devblogs.microsoft.com/directx/gpus-in-the-task-manager/).
- The affected reading is unavailable if adapter coverage is incomplete, a row is invalid or duplicated, usage exceeds a known capacity, or an engine exceeds 100% beyond rounding noise of 0.000000001 percentage points. A missing capacity query alone leaves valid counters usable. PDH can omit individual processes. Confirm scope and driver support during physical validation. Windows swap is unsupported.

#### Windows GPU sensors

On Windows 10 version 1803 and later, the agent requests [WDDM 2.4 sensor capabilities](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmthk/ns-d3dkmthk-_d3dkmt_adapter_perfdatacaps) and [current performance data](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/d3dkmthk/ns-d3dkmthk-_d3dkmt_adapter_perfdata) during the same inventory pass. Each physical GPU adds at most two queries and no additional wait. The `windows_d3dkmt` point timestamp marks the end of the pass. A driver's internal sensor refresh time can differ.

- `temperature` is the highest main GPU sensor reading in °C, in tenths. The agent accepts 0.1–200 °C for the reading and the reported damage threshold as a broad data check. It never substitutes a threshold for a reading or clamps at the throttling point.
- `fan_speed` is the highest main GPU fan speed in RPM. A reading must be positive and within that adapter's reported maximum. WDDM does not distinguish every stopped fan from a missing counter. Zero is unavailable here.
- Each maximum requires valid data from **every** eligible GPU, with matching physical indexes and a powered-on indication. The two maxima can come from different GPUs. Missing or ambiguous sensors leave that metric unavailable independently of utilization and memory. These readings describe GPU hardware only.

The WDDM power field is in tenths of a percent. The Windows v1 snapshot keeps `gpu_power` unsupported.

#### Optional NVIDIA device report on Windows

**Experimental.** Tests cover the report format and cases where the agent withholds values. We have yet to verify live temperature or power readings through this path on any Windows system.

The separate `schema --nvidia` command works on every platform. The one-shot report requires a trusted local build on **native x64 Windows** and targets the System32 layout of an installed [NVIDIA DCH driver](https://docs.nvidia.com/deploy/nvml-api/latest/nvml-api-reference.html). NVIDIA documents limited NVML support for some GPUs. **Getting a device handle can wake a GPU or a linked peer.** Keep output private.

```powershell
.\target\debug\t3th3r.exe schema --nvidia
.\target\debug\t3th3r.exe agent --nvidia --once --json
```

Exit code 0 means the agent wrote a report. **Check each status.** Even a verified publisher signature cannot guarantee a successful load. In this synthetic example, the signed load failed or the agent could not confirm the loaded path. The agent stopped before calling NVML. Both fields omit the value. The example uses an invented timestamp and extra line breaks for readability. The CLI writes one line.

```json
{
  "kind": "nvidia_telemetry",
  "version": 1,
  "agent_version": "0.1.0",
  "platform": "windows",
  "scope": "single_nvml_device",
  "metrics": {
    "temperature": {
      "status": "unavailable", "unit": "celsius", "source": "windows_nvml",
      "attempted_at_unix_ms": 1000, "reason": "driver_load_rejected"
    },
    "power": {
      "status": "unavailable", "unit": "watts", "source": "windows_nvml",
      "attempted_at_unix_ms": 1000, "reason": "driver_load_rejected"
    }
  }
}
```

The `nvidia_telemetry` v1 report targets a `single_nvml_device`. The scope names the intended target even when enumeration never ran. For a measurement, both [NVML v2 counts](https://docs.nvidia.com/deploy/nvml-api/latest/api/group__nvmlDeviceQueries.html) must equal one, before and after the reads. The agent uses one handle for both sensors. A hybrid PC can have other GPUs outside this scope. There is no adapter identifier, DXGI index mapping, all-GPU maximum or system total. Never combine this value with WDDM readings to estimate host power.

| `windows_nvml` metric | Meaning |
| --- | --- |
| `temperature` | GPU die temperature in whole °C. The agent uses `nvmlDeviceGetTemperatureV` or the older `nvmlDeviceGetTemperature` only when the newer export is absent. |
| `power` | GPU and associated circuitry including memory, in watts from `nvmlDeviceGetPowerUsage` milliwatts. NVML reports a one-second average on Ampere except GA100 and on newer GPUs, and instantaneous power on GA100 and older GPUs. |

A `measured` timestamp marks retrieval. Sensor age and the precise averaging window are unknown. A missing sensor can leave the other available. A failed trust check, ambiguous device count, driver failure or timeout leaves both `unavailable` with a reason and no value. Fan percentage cannot supply RPM. This command has no fan field, `--count` or observer mode. Ordinary snapshots and comparisons never load NVML.

Windows and its protected System32 copies of WinTrust and Crypt32 supply the trust APIs. Only the installed System32 `nvml.dll` is eligible for the driver call. The worker requires [cache-only Windows trust verification](https://learn.microsoft.com/en-us/windows/win32/api/wintrust/ns-wintrust-wintrust_data) of its embedded NVIDIA signature and separately requires Windows to enforce the signature at load time. Either check can prevent a reading. There is no alternate path, download, elevation, driver configuration or control operation. The one-shot command starts a second process and can incur driver startup costs. See [verification, limits and failure reasons](docs/m1-accuracy.md#optional-nvidia-device-report).

## Verify the build

The [CI workflow](.github/workflows/ci.yml) builds and tests on macOS, Windows and Linux. At the [initial M1 merge](https://github.com/AaronCx/t3th3r/pull/1), [all three native jobs and the blocked-source check passed](https://github.com/AaronCx/t3th3r/actions/runs/50682419380). With physical adapter checks enabled, the [Windows capacity build](https://github.com/AaronCx/t3th3r/actions/runs/50709293185) passed native tests and reported GPU utilization, dedicated use and capacity as unavailable on the hosted runner. The [GPU residency build](https://github.com/AaronCx/t3th3r/actions/runs/50716916987) passed its native checks with residency unavailable on the hosted Mac. The [GPU power build](https://github.com/AaronCx/t3th3r/actions/runs/50719443235) also passed, with GPU power unavailable on the hosted Mac. Counter availability varies by hardware, driver and permissions.

For local verification, use Python 3.12 or later and Node.js 22 or later with npm. The full sequence below uses a POSIX shell. Build once to populate the Rust dependency cache before using `--offline`. The npm command installs the locked schema validator dependencies with lifecycle scripts disabled.

```sh
npm ci --prefix scripts --ignore-scripts --no-audit --no-fund
cargo fmt --all -- --check
cargo build --offline --locked --workspace -j 1
cargo clippy --offline --locked --workspace --all-targets -j 1 -- -D warnings
cargo test --offline --locked --workspace -j 1 -- --test-threads=1
python3 -B -m unittest discover -s scripts
python3 -B scripts/check_blocked_sources.py
node scripts/check_snapshot_schema.cjs
node scripts/check_nvidia_schema.cjs
```

The Python tests cover the observer and offline comparison tools using synthetic captures. The blocked-source check scans project code and build files for known private-backend, stored-credential, browser-session and terminal-scraping references. The schema checks validate a native snapshot and synthetic examples, including rejection of NVIDIA data in ordinary snapshots. Windows CI checks GDI32, loader, trust and process declarations against the installed x64 Windows SDK, runs WDDM enumeration and [checks live PDH timestamps](docs/m1-accuracy.md#windows-pdh-timestamps) against the CLI process lifetime. That timing test requires measured CPU usage and checks GPU readings when available. Enumeration can succeed without exposing an eligible GPU. CI tests the NVIDIA path with synthetic calls and Windows rejection and timeout tests. It never requests live NVML readings.

## What’s next

The next gate is **within 5% of the corresponding UI readings** on both macOS and Windows. The [M1 accuracy procedure](docs/m1-accuracy.md) covers the one-terminal observer, aligned idle and steady samples, equivalent UI definitions and offline replay. Synthetic fixtures, CI and resource checks cannot establish physical accuracy.

Build the agent and use the matching `scripts/capture_m1_accuracy.py` in a private terminal. On Windows, starting a new process at a Task Manager refresh can use up the entire 250 ms alignment allowance. For **CPU and GPU** the helper now prepares a separate `--once` process and its counters first. Wait for **Ready**, then press Enter at one visible refresh and again at the next. The first mark triggers real collection. Both ends of the measured window must still align within 250 ms. Windows CI [checks the timing path](docs/m1-accuracy.md#windows-observer-timing) using independent clock marks. GPU coverage requires working hardware counters.

The Windows Memory and temperature checks and all macOS panes still launch at the first mark. After the second mark, reading the response and waiting for exit share a five-second budget. A response timeout or more than 64 KiB of JSON makes the attempt invalid. The observer keeps readings in memory by default. Its comparison file uses format v3, which includes Windows dedicated GPU capacity. Agent snapshots remain v1.

On Windows, run `py -3.12 -B scripts/capture_m1_accuracy.py --gpu-temperature` separately when Task Manager shows comparable temperatures for the full GPU set. This in-memory check takes three idle and three steady observations. The v3 comparison covers the other UI readings. It cannot certify GPU temperature. Neither Activity Monitor nor Task Manager provides a confirmed equivalent for the corresponding fan reading.

After acceptance, the roadmap includes a hub and dashboard, Linux collectors and adapters for oMLX, LM Studio, llama.cpp, Ollama and vLLM. Other planned work includes optional local inference routing, vendor API spending and electricity cost estimates where measured power and throughput are available. The standalone agent has no provider or account integration. Planned subscription readings would use documented Claude Code and Codex interfaces. Direct usage from the Claude and ChatGPT apps is outside that coverage. A versioned API for optional consumers is planned for M5.

## Prior art

[macmon](https://github.com/vladkens/macmon) demonstrates Apple Silicon telemetry. [Ollama Herd](https://github.com/geeks-accelerator/ollama-herd) explores fleet management for local inference. [exo](https://github.com/exo-explore/exo) explores distributed inference across devices.
