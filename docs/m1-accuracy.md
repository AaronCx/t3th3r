# M1 accuracy acceptance

Run this procedure on one authorized Mac and one authorized Windows machine during an idle and steady-workload validation window. Keep a capture per platform and keep the original observations outside the checkout. Use the existing agent against the local machine only. Schedule physical validation away from active experiments and benchmarks.

## Compare equivalent readings

| Platform | Agent metric | Reference |
| --- | --- | --- |
| macOS | `cpu_usage` | Activity Monitor → CPU summary, 100 minus Idle at each update |
| macOS | `memory_total`, `memory_used`, `swap_used` | Activity Monitor → Memory, Physical Memory, Memory Used and Swap Used |
| Windows | `cpu_usage` | Task Manager → Performance → CPU, overall usage when the view reports busy time |
| Windows | `cpu_logical_cores`, `uptime` | Task Manager → Performance → CPU, Logical processors and Up time |
| Windows | `memory_total`, `memory_used` | Task Manager → Performance → Memory, usable physical capacity and that capacity minus Available |
| Windows | `gpu_usage`, `gpu_memory_used`, `gpu_memory_total` | Task Manager → Performance → GPU, highest overall physical GPU percentage, sum of dedicated memory in use and sum of dedicated capacity |

Use Activity Monitor's one-second update mode. Check the actual Task Manager refresh cadence and select its roughly one-second setting. Windows has used a frequency-weighted CPU Utility calculation in some versions, and later builds changed the default. Record the Windows build, refresh mode and view used. Confirm that the view tracks aggregate Processor Time before scoring. A local comparison to the matching Performance Monitor counter can help resolve ambiguous builds. Task Manager observations are still required. Record unmatched definitions as an open validation item. [Apple Activity Monitor update frequency](https://support.apple.com/guide/activity-monitor/actmntr2224/mac), [Microsoft legacy CPU Utility calculation](https://learn.microsoft.com/en-us/troubleshoot/windows-client/performance/cpu-usage-exceeds-100), [Microsoft Windows 11 Task Manager change](https://support.microsoft.com/en-us/servicing/os/windows-11/2025/03/march-27-2025-kb5053656-os-build-26100-3624-preview)

Confirm the Windows CPU pane shows the system-wide logical processor count and uses the same boot and sleep semantics as the agent's elapsed seconds. Record any uncertainty as incomplete. Enter Up time as `D:HH:MM:SS` or `HH:MM:SS` when no days are displayed. Use a positive integer for Logical processors. [Microsoft GetTickCount64](https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-gettickcount64)

Windows usable RAM excludes hardware-reserved RAM. Record the displayed usable capacity and available value before converting to bytes. See [Microsoft’s physical memory definition](https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-getphysicallyinstalledsystemmemory). macOS Memory Used is compared with the agent's documented kernel-counter estimate. A blocked swap query leaves the macOS comparison incomplete, even when the UI shows zero. See [Apple’s Activity Monitor memory definitions](https://support.apple.com/guide/activity-monitor/view-memory-usage-actmntr1004/mac).

For Windows GPU comparisons, use the **Dedicated GPU memory** row in each applicable Task Manager pane. Add the in-use numerators and the capacity denominators separately. Use the same set of physical hardware render adapters for both sums and for the highest usage percentage. Count linked physical GPUs once each. Exclude software and display-only adapters, shared memory, combined memory and process totals. See [Microsoft’s GPU comparison semantics](https://devblogs.microsoft.com/directx/gpus-in-the-task-manager/).

The agent queries dedicated capacity per physical GPU using WDDM 2.2 or later. A displayed zero dedicated capacity requires zero dedicated use. A missing row or unavailable counter cannot stand in for zero. The checker rejects used bytes above total bytes on either side. A single physical GPU is easiest to verify. If coverage is uncertain or you cannot see all relevant GPU panes at the same refresh, leave the GPU gate open.

### Windows PDH timestamps

Use the corrected build for fresh observations. Earlier builds treated the first counter's [PDH FILETIME](https://learn.microsoft.com/en-us/windows/win32/api/pdh/nf-pdh-pdhcollectquerydatawithtime) as UTC. On a non-UTC system this could shift both rate endpoints and the dedicated memory usage point by the local offset. A one-second window can still be hours out of alignment. Do not adjust a saved capture by hand or change the system clock or time zone.

The agent opens separate [real-time queries](https://learn.microsoft.com/en-us/windows/win32/api/pdh/nf-pdh-pdhopenqueryw). It brackets each [synchronous collection](https://learn.microsoft.com/en-us/windows/win32/api/pdh/nf-pdh-pdhcollectquerydata) with [UTC wall time](https://doc.rust-lang.org/std/time/struct.SystemTime.html) and a [monotonic clock](https://doc.rust-lang.org/std/time/struct.Instant.html). It uses the midpoint of each bracket, converting UTC to whole Unix milliseconds after computing the midpoint. Both spans must be at most 100 ms, so each midpoint is within 50 ms of either edge before rounding. A failed refresh or reversed clock makes that reading unavailable. The agent rejects a rate if the wall interval is nonpositive or differs from monotonic elapsed time by more than 100 ms. No local timestamp needs to be resolved during a skipped or repeated hour.

On Windows with working processor counters, run the same additional test as Windows CI from the checkout root.

```powershell
cargo test --offline --locked -p t3th3r --test cli -j 1 -- --ignored --exact windows_pdh_timestamps_match_process_bounds
```

Require one passing test. It brackets a real `--once` process with independent Unix timestamps, requires measured `cpu_usage`, and checks measured `gpu_usage` and `gpu_memory_used` when available. The rate windows must each span 750–1,500 ms and fall inside the process lifetime. Dedicated usage is a point. Unavailable GPU counters leave GPU timing unverified. These bounds check the collection call, which can differ from a driver's own refresh time. Process launch and shutdown can add latency. Check each endpoint against the independently marked UI refreshes below, even when the process test passes.

A UTC runner alone cannot reproduce the local offset. The portable tests also feed the same bounds check shifted windows and points, including a fractional-hour offset and a skipped or repeated hour. Verify the native result on a non-UTC system in its existing configuration.

### Windows observer timing

Process and counter setup can take longer than the 250 ms allowed at each rate endpoint. For the CPU and GPU panes, the helper launches a fresh local process **before** prompting for the first mark. The agent opens the three PDH queries, signals readiness and waits. The first Enter triggers the initial CPU and GPU counter reads on those same queries. Their second reads follow one shared one-second wait. The agent brackets each refresh as described above. It receives no UI timestamps or values.

After building the matching debug binary, check the complete timing path from the checkout root.

```powershell
py -3.12 -B scripts/check_windows_timing.py
```

The check runs six fresh processes. On each trial it waits half a second after readiness to expose any premature baseline, then uses two actual clock marks about one second apart. It checks both rate windows, point spacing and the 500 ms limit on the span within each pane. It prints status and counts only. Require `cpu_usage aligned 6/6` and `gpu_usage aligned 6/6` for timing evidence on both rates. The check fails on a mistimed reading, missing CPU measurement or partial GPU rate coverage. A runner without GPU readings can verify CPU timing alone. Any `unverified` field remains open. These timed marks cannot establish Task Manager refresh timing or numerical agreement.

The helper uses `agent --once --json --on-mark` only on Windows, with local pipes. This form is for the helper to invoke. It expects `ready` followed by a line feed on standard error within five seconds and sends one `G` byte followed by end of input at the first mark. The agent waits up to 60 seconds for that signal. An interrupted or expired attempt needs a fresh observation. The helper never falls back to a late start.

If the second prompt remains unanswered for 6.5 seconds, the helper stops any still-running prepared child. The terminal can still be waiting for input. Type `?` and press Enter to end the attempt. This cleanup limit does not extend the 1,500 ms observation window. After the second mark, reading the response and waiting for exit share five seconds, with a 64 KiB snapshot limit. Windows Memory, supplemental temperature and macOS observations use the ordinary one-shot path.

### Supplemental macOS checks

Keep awake uptime, thermal state, logical core count, memory pressure, the GPU wired limit, GPU non-OFF residency, estimated GPU power and system fan speed outside the Activity Monitor score. These slots lack an established equivalent numeric reading in that UI. The observer omits them from comparison files. Unsupported slots have no value to compare.

Use `node scripts/check_snapshot_schema.cjs` after the build and dependency setup in the [README](../README.md). It checks the v1 contract and reports supplemental availability separately. For an optional local cross-check, compare the same revision's `agent --once --json` privately against read-only queries immediately before and after the run. If a signal changes during the window, leave the observation unconfirmed. Do not change settings or generate memory pressure for this check.

- `/usr/sbin/sysctl -n kern.memorystatus_vm_pressure_level` returns a dispatch flag. Values 1, 2 and 4 map to `memory_pressure` levels 0, 1 and 2 respectively. Unknown or combined flags are unavailable. A thermal level of 3 is valid only for `thermal_state`.
- On native Apple Silicon, `/usr/sbin/sysctl -n iogpu.wired_limit_mb` can expose an explicit override. Compare a positive 32-bit setting to `gpu_wired_limit` in bytes by multiplying by 1,048,576. Zero means system default and must produce no byte value, with status `unavailable` and reason `system_default`. An inaccessible or invalid setting has no reason or value. Other architectures report `unsupported`.

Both signals use `macos_sysctl` and point timestamps. Agreement with the source checks the mapping only. It cannot establish effective GPU capacity, an equivalent pressure graph, or the 5% UI gate.

#### GPU residency on native Apple Silicon

The v1 `gpu_usage` field with source `macos_ioreport` measures non-OFF residency. Windows measures busiest GPU engine utilization. Treat the two percentages separately. [Activity Monitor GPU History](https://support.apple.com/guide/activity-monitor/view-gpu-activity-actm9329b315/mac) and process percentages have no verified numeric equivalence to this IOReport channel. Even 100% residency cannot establish compute saturation or justify workload placement.

1. Run the schema check above to see the supplemental status. For a brief private timing check, run `cargo run --locked -- agent --count 2 --json` and inspect the two windows locally. Use the same build for the schema and agent. Keep output private.
2. Require two measured readings with source `macos_ioreport`, unit `percent`, values from 0 through 100, increasing timestamps and nonoverlapping windows. The collector requires 750–1500 ms of monotonic elapsed time. An unavailable or partial pair leaves this check incomplete. A duration or status check cannot establish accuracy.
3. For an independent source audit, match a single `GPU Stats` / `GPU Performance States` / `GPUPH` channel in the request, subscription and both samples. Require the same provider, channel, unit and all 16 states in order. Divide the sum of `P1` through `P15` tick differences by the total difference including `OFF`, then multiply by 100. Exclude resets and zero totals. Do not retain channel or provider identifiers.

[Apple’s state reporter](https://github.com/apple-oss-distributions/xnu/blob/main/iokit/Kernel/IOStateReporter.cpp) can refresh one state while others keep older timestamps. The newest update must be within 20 ms of each read. A state gaining ticks must have an update after the start of the window. At each update, the cumulative duration of states updated by that time must fit the elapsed interval with a tolerance of 2% of the full read interval. The sum of state durations must agree with the read interval and the interval between newest updates to within 2% of the read interval. This internal consistency check is separate from the 5% UI criterion. Report missing, unsupported or invalid readings separately, without substituting zero.

#### Estimated GPU watts on native Apple Silicon

[Activity Monitor Energy Impact](https://support.apple.com/guide/activity-monitor/view-energy-consumption-actmntr43697/mac) is a relative application score. It cannot serve as a watt reference for the GPU. Do not mix `gpu_power` into the v3 comparison or use a zero to fill a gap.

Use the same two-sample procedure above. If either estimate is missing, report an incomplete timing check. For each available estimate, require `estimated`, `watts`, `macos_ioreport`, a nonnegative value and an increasing window from `window_start_unix_ms` to `observed_at_unix_ms`. Consecutive windows must not overlap. A schema pass alone says nothing about numerical agreement.

For an independent audit of the calculation, use just the `GPU Energy` total in `Energy Model`. Require one Simple counter with no subgroup, the same provider and channel at both reads, and the numeric unit and label for nanojoules. Do not add other GPU, memory or component channels. Divide the integer energy difference by the elapsed publication time in nanoseconds. Each update must be within 20 ms of its read and both the read and publication intervals must be 750–1500 ms. Reject stale timestamps, resets and partial pairs. Keep only aggregate results and no identifiers. This verifies the conversion, without establishing physical power accuracy.

#### System fan speed on native Apple Silicon

Check `fan_speed` separately in the same two private snapshots. A complete check needs two `measured` results from `macos_smc`, each with unit `rpm`, an integer from 0 to 65,535 and an increasing point timestamp. A missing reading makes the check incomplete. Keep this field out of the v3 score. Activity Monitor has no established equivalent. Windows measures a different set of fans.

The collector requires one AppleSMC keys endpoint and the same fan count (1–10) at both ends of a pass lasting at most 100 ms, including time asleep. For each reported fan it requires both actual and maximum RPM in the supported float format. The maximum must be 1–65,535 RPM. Actual RPM must be zero or at least 0.5 and no higher than that fan's maximum. The agent rounds the highest actual reading to the nearest integer, with halves rounding up. A zero fan count leaves the slot unavailable. A reported speed alone cannot establish physical motion.

Use the schema check for availability and format only. Do not adjust fans, enumerate controller keys or retain fan details for this check.

### Supplemental Windows GPU temperature

The v3 file covers eight Windows metrics. GPU temperature has its own comparison because [Task Manager exposes Celsius only on some configurations](https://blogs.windows.com/windows-insider/2019/08/16/announcing-windows-10-insider-preview-build-18963/). First run the core procedure below. Use the same revision, one-second update setting and approved workload conditions for this additional check.

```powershell
py -3.12 -B scripts/capture_m1_accuracy.py --gpu-temperature
```

1. In Task Manager → Performance, confirm you can observe the main GPU temperature in °C for **all** eligible physical render GPUs at the same refresh. Exclude software and display-only adapters. A memory temperature, hot spot, limit or the busiest GPU alone cannot establish the maximum main sensor reading. If the definitions or coverage are unclear, leave this comparison incomplete.
2. Type `yes` only after confirming coverage. Mark two successive refreshes with Enter as in the core procedure. Enter the highest applicable temperature at the second refresh as a number with at most one decimal place. Use `?` for uncertainty. The agent accepts 0.1–200 °C and records a `windows_d3dkmt` point reading. Its timestamp is the end of the query pass. Driver caching and UI rounding can affect agreement.
3. Complete three idle and three steady observations. Each refresh interval must be 750–1,500 ms, point skew at most 500 ms, with at least 750 ms between observations on each side even across scenarios. Every aligned pair must meet the inclusive 5% rule. Retain misses and timing problems privately.

This Windows-only mode runs in memory and cannot be combined with `--save`. Terminal input may remain in scrollback. A late input or collection error returns `INVALID` (exit 2) and reports the counts already collected, including prior misses. Retain the separate summary, revision, UI definitions and cadence privately.

A core pass alone leaves temperature unverified. Missing Task Manager readings, nonmatching scope or missing telemetry cannot establish a temperature match. The main GPU fan speed has no established equivalent Task Manager reading. Validate that slot separately through the schema, source and availability checks.

### Optional NVIDIA device report

**Keep this report outside the comparison workflow.** The temperature comparison requires a WDDM maximum across every eligible GPU. A single NVML device on a hybrid system cannot establish that maximum. The v3 score has no watts slot. Another tool using the same driver can check consistency but cannot establish independent UI accuracy.

**Experimental support.** Live temperature and power readings through this path remain unverified. Use the matching [build and commands](../README.md) only on an authorized, quiet, native x64 Windows system. The agent requires [IsWow64Process2](https://learn.microsoft.com/en-us/windows/win32/api/wow64apiset/nf-wow64apiset-iswow64process2) to confirm the architecture. Microsoft documents Windows 10 version 1709 as the minimum client for that API. The agent checks only the [DCH System32 location](https://docs.nvidia.com/deploy/nvml-api/latest/nvml-api-reference.html). It does not search the Standard driver's separate directory. Meeting these prerequisites cannot guarantee a successful load or sensor availability.

The reporting command can initialize a GPU and linked peers. Avoid repeated polling. Ordinary v1 commands, `schema --nvidia` and the test suite do not request NVML telemetry.

1. Run `node scripts/check_nvidia_schema.cjs` with the built CLI and locked validation dependencies. This checks the two schemas with synthetic inputs, including the README example. It does not test the installed driver.
2. For a real support check, run `agent --nvidia --once --json` once. Expect one JSON line and empty stderr. Check `kind` = `nvidia_telemetry`, `version` = 1, `platform` = `windows`, `scope` = `single_nvml_device` and the matching build's `schema --nvidia`. Only `metrics.temperature` and `metrics.power` are permitted. Both use source `windows_nvml`. Exit 0 means a report was written. Inspect both statuses before claiming support.
3. Keep the output private. Check times against UTC before launch and after exit. A measured time is the midpoint of one retrieval, rounded down to Unix milliseconds. Both UTC and monotonic durations must be at most 100 ms and differ by at most 20 ms. A measured power timestamp cannot precede a measured temperature timestamp. A clock reversal, readings outside the process or a whole-request discrepancy over 100 ms invalidates the result. These checks do not bound the age of cached sensor data.
4. Check whole degrees Celsius from 1 to 200 and power from 0.001 to 10,000 watts in milliwatt increments. Validate the schema's `multipleOf` with decimal arithmetic. The project uses Ajv's `multipleOfPrecision: 8` to account for binary division roundoff on exact milliwatts such as 1.001 W. These conservative data checks make no assumptions about the device's rated limits. This report omits zero, missing outputs, sentinels and out-of-range values.
5. Credit only fields with a valid `measured` result from that build with every protection enabled. An unavailable pair establishes no device count or sensor support. Keep only revision, availability by field, failure category and timing pass or miss for support records. Do not publish readings or machine information.

| Unavailable reason | Interpretation |
| --- | --- |
| `library_unavailable` | The expected System32 DLL was absent. There is no search of other locations. |
| `trust_rejected` | The platform, file or path checks failed, or a Windows trust DLL could not be loaded safely. An already loaded NVML copy is also rejected. |
| `signature_unverified` | The verification functions could not be resolved in their expected modules, or offline signature and publisher checks failed. An incomplete cache can cause this. |
| `driver_load_rejected` | Offline publisher verification passed. The signed load failed or the agent could not confirm the mapped path. The agent called no NVML functions. |
| `device_scope` | Either count differed from one. No device is selected from a larger inventory. |
| `driver_error` | A required export, initialization, count, handle, driver call or shutdown failed. Both readings are suppressed. |
| `sensor_unavailable`, `invalid_reading` | A sensor export was absent, NVML reported no support, or the returned data failed validation. Check the other field separately. |
| `timing` | A retrieval or the whole request failed a clock check. |
| `worker_error`, `timeout` | Process isolation, output validation or the time budget failed. No partial reply is used. |

An unavailable field contains the request start time and no value. If the start clock itself is unusable the command fails without a report. The agent resolves required calls before [NVML initialization](https://docs.nvidia.com/deploy/nvml-api/latest/api/group__nvmlInitializationAndCleanup.html), reads through one handle and calls shutdown once after successful initialization on every normal return. An unexpected driver error invalidates the pair. Only an absent temperature export permits the older API, never a failed call.

The parent starts one private copy of the same local executable, with a System32 working directory and a minimal environment. A [Windows process limit](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_basic_limit_information) confines it to one process and requests termination on parent exit. The parent gives startup, collection and clean exit a shared five-second budget and accepts at most 512 bytes on its private result pipe. OS process creation, termination and output writes can add latency. Forced termination can preclude normal shutdown. Each request can incur verification and device startup costs. Measure both processes separately from steady v1 CPU and memory use.

#### Windows trust requirements

Use a trusted local agent directory, OS, Windows trust store and installed driver. The worker runs as the caller and can inherit Windows handles. Its lifetime limit provides no security sandbox. If a trust check fails, leave the reading unavailable. Do not change security policy, install certificates or copy DLLs alongside the executable.

- **Operating system.** Only `wintrust.dll` and `crypt32.dll` use the Windows platform trust boundary. Microsoft requires [dynamic lookup of the trust provider helpers](https://learn.microsoft.com/en-us/windows/win32/api/wintrust/nf-wintrust-wthelperprovdatafromstatedata). The agent cross-checks the [native system directory](https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-getsystemdirectoryw) against the shared Windows directory on a fixed local drive and rejects redirected directories. It locks and verifies the final paths of both files before loading either. It relies on Windows to protect those system files, without independently verifying their signatures.
- **Third-party driver.** The worker refuses preloaded NVML. It requires [offline signature verification](https://learn.microsoft.com/en-us/windows/win32/api/wintrust/nf-wintrust-winverifytrust) of the locked file. The verified primary signer's organization and common name must both equal `NVIDIA Corporation`. Revocation checks exclude the root and use the local cache only. The subsequent [load](https://learn.microsoft.com/en-us/windows/win32/api/libloaderapi/nf-libloaderapi-loadlibraryexw) also requires `LOAD_LIBRARY_REQUIRE_SIGNED_TARGET`. The platform loader cannot accept a driver name. Failure never triggers a second loading strategy.
- **Both paths.** The worker refuses adjacent DLL redirection files and requires regular files with matching final paths. Read locks deny writes and deletion through use. The agent uses absolute paths and System32-only search flags, verifies mapped paths and checks that each function belongs to its intended module. These checks provide no key pin, fresh online revocation check or independent proof of every dependency.

If the signed load returns no handle, or if [GetModuleFileNameW](https://learn.microsoft.com/en-us/windows/win32/api/libloaderapi/nf-libloaderapi-getmodulefilenamew) yields a missing, truncated or mismatched path, the worker returns the same `driver_load_rejected` reason. It omits the Windows error code. This result alone cannot diagnose the signature, the driver or the hardware. Leave both fields unavailable.

## Check agent overhead on macOS

Use a quiet Apple Silicon Mac and record the revision and build profile privately. Finish other builds first. From the checkout root, after the [dependency setup](../README.md), run these commands in order. The default Cargo target directory is assumed.

```sh
cargo build --release --offline --locked -j 1
file target/release/t3th3r
```

Confirm that `file` reports a native Mach-O `arm64` executable. An Intel build running under Rosetta skips IOReport and cannot measure its setup cost. Check sensor availability separately before interpreting timings. Run the following commands only with the native build.

```sh
/usr/bin/time -lp target/release/t3th3r agent --once --json > /dev/null
/usr/bin/time -lp target/release/t3th3r agent --count 60 --json > /dev/null
```

The optimized profile builds a local executable. Run the executable directly so Cargo and compilation stay outside the measurement. The commands discard snapshots and leave timing information on standard error. Check that each command exits successfully. Keep resource results private.

- **One launch.** The first timed command includes setup, one sample and shutdown. GPU channel lookup can take enough CPU to exceed 1% of one core for this interval. Repeat launches can have different costs.
- **Sustained cost.** The second timed command shares setup across 60 samples. Include startup and shutdown. For each command compute `100 × (user + sys) / real` from the reported seconds. Compare the series with the targets of **under 1% of one core** and **under 50,000,000 bytes** of peak resident memory. On macOS use the `maximum resident set size` line, in bytes.
- **Limits.** The output of `time` is rounded. Treat a borderline result as inconclusive. A one-shot launch is a separate run. Subtracting it from the series cannot isolate exact startup CPU time. The series average can pass while the first interval exceeds the target. These timings cannot verify individual sample cadence, sensor availability or UI accuracy.

Use the debug build and matching helper for the independent UI procedure below. A successful overhead check does not count toward the 5% comparison.

## Record both sides from one terminal

Build the same revision on each machine with `cargo build --locked --workspace -j 1`. Use the binary, capture helper and checker from that revision. Keep older results tied to the build that produced them. The helper uses the local debug binary at `target/debug/t3th3r` or `target\debug\t3th3r.exe`. Use Python 3.12 or later in a private local terminal with the UI visible beside it. Run from the checkout for an in-memory comparison.

```sh
python3 -B scripts/capture_m1_accuracy.py
```

```powershell
py -3.12 -B scripts/capture_m1_accuracy.py
```

For replayable evidence, start in an existing private local directory **outside the checkout** and invoke the script by absolute path with `--save`. On macOS use a directory owned by you with no group or other access. On Windows check the directory's access list first. Keep it off shared, remote and synchronized storage. The helper creates a new randomly named JSON file there after validating the complete input. This includes failed and mistimed comparisons. The default run writes no capture file. Terminal input can be visible in scrollback.

1. Start at idle. At each prompt select the named pane and wait for the view to settle. For Windows CPU and GPU, wait for **Ready** and make the first mark within 60 seconds. Press Enter at one visible UI refresh and again at the very next refresh. The first mark triggers the prepared sample on those two panes and launches the agent on all others. The second mark records the UI observation time before waiting for output. Both marks use the machine's Unix clock in milliseconds. They approximate refresh times and include the observer's reaction time.
2. Enter the displayed values from the **second** refresh, before seeing the comparison. The helper lists what to note before each sample and prompts for changing values first. On macOS enter Idle directly, then use the Memory pane for Memory Used, Swap Used and Physical Memory. On Windows enter CPU usage, Up time and Logical processors for the CPU pane. The helper computes macOS busy time as 100 minus Idle and Windows RAM used as usable capacity minus Available. For Windows GPU enter the highest overall adapter percentage, combined dedicated memory in use, then combined dedicated capacity from that refresh.
3. Enter percentages without a percent sign. Use a decimal point and up to six fractional digits. Supply an explicit memory unit. Use `B` for bytes, `KB`, `MB`, `GB`, `TB` for powers of 1,000 and `KiB`, `MiB`, `GiB`, `TiB` for powers of 1,024. Establish the UI's actual base first. For example, enter `8 GiB` for a binary 8 × 1,073,741,824 bytes. Each displayed amount is rounded to the nearest byte, with ties rounded up. Retain the original displayed precision and conversion notes privately.
4. Complete three samples per pane. When prompted for `steady`, wait for a preexisting, approved sustained workload to settle. Repeat all panes. The helper runs 12 one-shot commands on macOS and 18 on Windows, one at a time. Each of the six sample rows groups separate pane observations by scenario and ordinal. Each metric keeps its own timestamps.
5. Type `?` if a refresh was unclear, a reference is unavailable or the units are ambiguous. This ends the attempt as incomplete without saving a partial capture. The Memory pane stores only point timestamps, so the helper checks its first and second marks immediately. A gap outside 750–1,500 ms also ends the attempt as incomplete before transcription. Log the reason and retain any observations privately. Keep every completed attempt, including failures. Restart with a fresh capture after resolving a timing issue. Never discard a comparable miss or replace it with a more favorable reading.

## Alignment and scoring

Manual captures follow the same rules. Prefer the helper for Windows CPU and GPU. With a standalone `t3th3r agent --once --json` command, setup may put the first reading too late. Keep the original timestamps and report any misalignment. Never subtract startup time, infer a mark from the agent or choose the closest of several samples.

Mark two consecutive refreshes independently and record the values at the second. Keep at least three independent samples each for `idle` and `steady`. Copy the selected agent metric objects directly. Use the two observed refreshes for rate windows and the relevant pane's observation time for each point reading. For each rate metric, agent windows must be disjoint from other agent windows. The same rule applies separately to reference windows. Adjacent windows may share an endpoint.

The checker requires 750–1,500 ms rate windows on both sides and at most 250 ms skew at each endpoint. Point observations allow up to 500 ms skew. Consecutive observations of the same point metric must be at least 750 ms apart on each side, including across scenarios. Within a single pane, all point readings and any rate's end must fit in a 500 ms span. These checks apply independently to the agent and UI. Separate panes may use separate runs.

Overlapping rate windows, reused observations, insufficient spacing or excessive pane skew make the capture incomplete. Every supplied comparable reading must be within 5% relative error of its reference, inclusive. A zero reference requires a zero reading. No fixed percentage-point or UI rounding allowance is applied. Record unavailability explicitly.

## Capture format and tool

Use the synthetic [macOS](../tests/fixtures/m1-accuracy/macos-synthetic.json) or [Windows](../tests/fixtures/m1-accuracy/windows-synthetic.json) capture as a format example. The offline comparison file uses `version: 3` for both platforms. Windows now requires dedicated GPU capacity as a byte point reading from `windows_d3dkmt`. Recollect older v1 and v2 captures with the current tools. The Rust snapshot schema stays at v1.

Each `samples` row has a `scenario`, an `agent` map holding the corresponding metric objects copied unchanged from the agent, and a `reference` map with the same metric keys. A reference object has `value`, `unit`, `observed_at_unix_ms`, and for rate metrics `window_start_unix_ms`. Use `percent`, `bytes`, `count` or `seconds` as applicable. Set `evidence` to `physical` only for genuine on-machine observations. The label is operator-supplied. The tool checks the format, internal consistency, timing and accuracy of the submitted values.

Run the checker from the checkout with the capture on stdin.

```sh
python3 -B scripts/check_m1_accuracy.py < tests/fixtures/m1-accuracy/macos-synthetic.json
python3 -B scripts/check_m1_accuracy.py < tests/fixtures/m1-accuracy/windows-synthetic.json
```

```powershell
Get-Content -Raw -Encoding utf8 tests/fixtures/m1-accuracy/windows-synthetic.json | py -3.12 -B scripts/check_m1_accuracy.py
```

For authorized local measurements use the private physical capture's path in place of the fixture. Exit codes are `0` for a complete pass, `1` for complete evidence outside tolerance, `2` for invalid input or a collection error, and `3` for incomplete evidence, including missing availability, counts or timing.

The report shows counts for each metric and scenario. `max_error_pct` is the largest aligned relative error with a nonzero reference, rounded **up** to six significant digits for display. The decision uses exact ratios. `n/a` means no such comparison. Zero references and mismatches have separate counts. `max_skew_ms` is the largest absolute endpoint or point difference across available pairs, including mistimed pairs. The first 32 issues identify the one-based sample row, metric and reason. All issues count toward the result. When completeness and accuracy both fail, the result is incomplete and the aligned misses remain visible.

| Bundled synthetic capture | Rows | Metric pairs | Worst aligned error | Maximum skew | Expected exit |
| --- | ---: | ---: | ---: | ---: | ---: |
| macOS | 6 | 24 | 5% | 100 ms | 0 |
| Windows | 6 | 48 | 5% | 100 ms | 0 |

The Windows fixture includes three exact zero-reference GPU comparisons. Both fixtures exercise the inclusive upper limit for CPU. Neither establishes hardware accuracy.

## Evidence to retain

Keep build/revision, OS version or Windows build, UI view and cadence, measurement definitions, conversion and rounding notes, idle or workload context, capture date and comparator summary in the private hardware validation log. Keep the raw numeric capture private, reduce shared notes to sanitized decision summaries, and omit host names, device identifiers, screenshots and unrelated application data.

| Check | Evidence that closes it |
| --- | --- |
| Synthetic comparison | Passing fixtures for both platforms and checker regression tests |
| Native Windows execution | A successful native build/test and agent JSON/schema check on Windows |
| macOS physical accuracy | Declared physical capture with a passing checker result and independently recorded Activity Monitor observations |
| Windows core physical accuracy | Declared physical capture with a passing checker result and independently recorded Task Manager observations for all eight v3 metrics |
| Windows GPU temperature accuracy | Separate passing six-point comparison with independently verified Task Manager sensor coverage |
| Hosted CI | Passed macOS, Windows and Linux jobs from the same revision |

Only the first row can be established by fixture data. The physical accuracy rows require independent observations on both platforms.
