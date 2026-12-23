# M1 accuracy acceptance

**The M1 gate is closed.** The owner accepted the averages in the [README](../README.md#m1-accuracy) as the M1 gate on 2026-12-21. The checker’s stricter rule for every single reading was not met. The checker stays as it is, and this page describes how to run a later check.

Run this procedure on one authorized Mac and one authorized Windows machine during an idle and steady-workload validation window. Keep a capture per platform and keep the original observations outside the checkout. Use the existing agent against the local machine only. Schedule physical validation away from active experiments and benchmarks.

## Compare equivalent readings

| Platform | Agent metric | Reference |
| --- | --- | --- |
| macOS | `cpu_usage` | Activity Monitor → CPU summary, 100 minus Idle at each update |
| macOS | `memory_total`, `memory_used`, `swap_used` | Activity Monitor → Memory, Physical Memory, Memory Used and Swap Used |
| Windows | `cpu_usage` | Task Manager → Performance → CPU, overall usage when the view reports busy time |
| Windows | `cpu_logical_cores`, `uptime` | Task Manager → Performance → CPU, Logical processors and Up time |
| Windows | `memory_total`, `memory_used` | Task Manager → Performance → Memory, usable physical capacity and that capacity minus Available |
| Windows, all GPUs together | `busiest_engine_usage`, `vram_used`, `vram_total` | Task Manager → Performance → GPU, highest overall physical GPU percentage, sum of dedicated memory in use and sum of dedicated capacity |

Use Activity Monitor's one-second update mode. Check the actual Task Manager refresh cadence and select its roughly one-second setting. Windows has used a frequency-weighted CPU Utility calculation in some versions, and later builds changed the default. Record the Windows build, refresh mode and view used. Confirm that the view tracks aggregate Processor Time before scoring. A local comparison to the matching Performance Monitor counter can help resolve ambiguous builds. Task Manager observations are still required. Record unmatched definitions as an open validation item. [Apple Activity Monitor update frequency](https://support.apple.com/guide/activity-monitor/actmntr2224/mac), [Microsoft legacy CPU Utility calculation](https://learn.microsoft.com/en-us/troubleshoot/windows-client/performance/cpu-usage-exceeds-100), [Microsoft Windows 11 Task Manager change](https://support.microsoft.com/en-us/servicing/os/windows-11/2025/03/march-27-2025-kb5053656-os-build-26100-3624-preview)

Confirm the Windows CPU pane shows the system-wide logical processor count and uses the same boot and sleep semantics as the agent's elapsed seconds. Record any uncertainty as incomplete. Enter Up time as `D:HH:MM:SS` or `HH:MM:SS` when no days are displayed. Use a positive integer for Logical processors. [Microsoft GetTickCount64](https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-gettickcount64)

Windows usable RAM excludes hardware-reserved RAM. Record the displayed usable capacity and available value before converting to bytes. See [Microsoft’s physical memory definition](https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-getphysicallyinstalledsystemmemory). macOS Memory Used is compared with the agent's documented kernel-counter estimate. A blocked swap query leaves the macOS comparison incomplete, even when the UI shows zero. See [Apple’s Activity Monitor memory definitions](https://support.apple.com/guide/activity-monitor/view-memory-usage-actmntr1004/mac).

For Windows GPU comparisons, use the **Dedicated GPU memory** row in each applicable Task Manager pane. Add the in-use numerators and the capacity denominators separately. Use the same set of physical hardware render adapters for both sums and for the highest usage percentage. Count linked physical GPUs once each. Exclude software and display-only adapters, shared memory, combined memory and process totals. See [Microsoft’s GPU comparison semantics](https://devblogs.microsoft.com/directx/gpus-in-the-task-manager/).

The agent reports each GPU on its own, and the capture helper combines them in the same way: it adds up `vram_used` and `vram_total` and takes the highest `busiest_engine_usage`. **If one GPU has no value, or the agent could not list every GPU, the combined reading is unavailable.** It would be too low otherwise.

The agent queries dedicated capacity per physical GPU using WDDM 2.2 or later. A displayed zero dedicated capacity requires zero dedicated use. A missing row or unavailable counter cannot stand in for zero. The checker rejects used bytes above total bytes on either side. A single physical GPU is easiest to verify. If coverage is uncertain or you cannot see all relevant GPU panes at the same refresh, leave the GPU comparison incomplete.

### Windows PDH timestamps

Use the corrected build for fresh observations. Earlier builds treated the first counter's [PDH FILETIME](https://learn.microsoft.com/en-us/windows/win32/api/pdh/nf-pdh-pdhcollectquerydatawithtime) as UTC. On a non-UTC system this could shift both rate endpoints and the dedicated memory usage point by the local offset. A one-second window can still be hours out of alignment. Do not adjust a saved capture by hand or change the system clock or time zone.

The agent opens separate [real-time queries](https://learn.microsoft.com/en-us/windows/win32/api/pdh/nf-pdh-pdhopenqueryw). It brackets each [synchronous collection](https://learn.microsoft.com/en-us/windows/win32/api/pdh/nf-pdh-pdhcollectquerydata) with [UTC wall time](https://doc.rust-lang.org/std/time/struct.SystemTime.html) and the two clocks that count from the last restart, one with sleep and one without. It uses the midpoint of each bracket, converting UTC to whole Unix milliseconds after computing the midpoint. All three spans must be at most 100 ms, so each midpoint is within 50 ms of either edge before rounding. A failed refresh or reversed clock makes that reading unavailable. The agent rejects a rate unless the PC was awake for 0.5 to 10 seconds between the two refreshes. The wall interval must agree with that time to within 100 ms, and at most 100 ms of sleep may lie between them. No local timestamp needs to be resolved during a skipped or repeated hour.

On Windows with working processor counters, run the same additional test as Windows CI from the checkout root.

```powershell
cargo test --offline --locked -p t3th3r --test cli -j 1 -- --ignored --exact windows_pdh_timestamps_match_process_bounds
```

Require one passing test. It brackets a real `--once` process with independent Unix timestamps, requires measured `cpu_usage`, and checks measured `busiest_engine_usage` and `vram_used` of each GPU when available. The rate windows must each span 750–1,500 ms and fall inside the process lifetime. Dedicated usage is a point. Unavailable GPU counters leave GPU timing unverified. These bounds check the collection call, which can differ from a driver's own refresh time. Process launch and shutdown can add latency. Check each endpoint against the independently marked UI refreshes below, even when the process test passes.

A UTC runner alone cannot reproduce the local offset. The portable tests also feed the same bounds check shifted windows and points, including a fractional-hour offset and a skipped or repeated hour. Verify the native result on a non-UTC system in its existing configuration.

### Windows observer timing

Process and counter setup can take longer than the 250 ms allowed at each rate endpoint. For the CPU and GPU panes, the helper launches a fresh local process **before** prompting for the first mark. The agent opens its PDH queries, signals readiness and waits. The first Enter triggers the initial CPU and GPU counter reads on those same queries. Their second reads follow one second later. The agent brackets each refresh as described above. It receives no UI timestamps or values.

After building the matching debug binary, check the complete timing path from the checkout root.

```powershell
py -3.12 -B scripts/check_windows_timing.py
```

The check runs six fresh processes. On each trial it waits half a second after readiness to expose any premature baseline, then uses two actual clock marks about one second apart. It checks both rate windows, point spacing and the 500 ms limit on the span within each pane. It prints status and counts, and no measured values. If it fails, it says why, for example the trial, the missing CPU reading and the reason that the agent gave. Require `cpu_usage aligned 6/6` and `busiest_engine_usage aligned 6/6` for timing evidence on both rates. The check fails on a mistimed reading, missing CPU measurement or partial GPU rate coverage. A runner without GPU readings can verify CPU timing alone. Any `unverified` field remains open. These timed marks cannot establish Task Manager refresh timing or numerical agreement.

The helper uses `agent --once --json --on-mark` only on Windows, with local pipes. This form is for the helper to invoke. It expects `ready` followed by a line feed on standard error within five seconds and sends one `G` byte followed by end of input at the first mark. The agent waits up to 60 seconds for that signal. An interrupted or expired attempt needs a fresh observation. The helper never falls back to a late start.

If the second prompt remains unanswered for 6.5 seconds, the helper stops any still-running prepared child. The terminal can still be waiting for input. Type `?` and press Enter to end the attempt. This cleanup limit does not extend the 1,500 ms observation window. After the second mark, reading the response and waiting for exit share five seconds, with a 64 KiB snapshot limit. Windows Memory, supplemental temperature and macOS observations use the ordinary one-shot path.

### Supplemental macOS checks

Keep uptime, thermal state, core counts, memory pressure, the GPU wired limit, GPU non-OFF residency, estimated GPU, CPU, Neural Engine and chip power, whole-Mac power, system fan speed and die temperature outside the Activity Monitor score. These readings lack an established equivalent numeric reading in that UI. The observer omits them from comparison files.

Use `node scripts/check_snapshot_schema.cjs` after the build and dependency setup in the [README](../README.md). It checks a snapshot against the schema and lists the status of every reading. For an optional local cross-check, compare the same revision's `agent --once --json` privately against read-only queries immediately before and after the run. If a signal changes during the window, leave the observation unconfirmed. Do not change settings or generate memory pressure for this check.

- `/usr/sbin/sysctl -n kern.memorystatus_vm_pressure_level` returns a dispatch flag. Values 1, 2 and 4 map to `memory_pressure` levels 0, 1 and 2 respectively. Unknown or combined flags are unavailable. A thermal level of 3 is valid only for `thermal_state`.
- On native Apple Silicon, `/usr/sbin/sysctl -n iogpu.wired_limit_mb` can expose an explicit override. Compare a positive 32-bit setting to `gpu_wired_limit` in bytes by multiplying by 1,048,576. Zero means system default and must produce no byte value, with status `unavailable` and reason `system_default`. An inaccessible setting gives the reason `read_failed` and a negative one `out_of_range`. An Intel build has no such reading.

Both signals use `macos_sysctl` and point timestamps. Agreement with the source checks the mapping only. It cannot establish effective GPU capacity, an equivalent pressure graph, or agreement with the UI within 5%.

#### GPU residency on native Apple Silicon

`active_residency` in the GPU entry, with source `macos_ioreport`, measures non-OFF residency. Windows measures the busiest engine of each GPU (`busiest_engine_usage`). Treat the two percentages separately. [Activity Monitor GPU History](https://support.apple.com/guide/activity-monitor/view-gpu-activity-actm9329b315/mac) and process percentages have no verified numeric equivalence to this IOReport channel. Even 100% residency cannot establish compute saturation or justify workload placement.

1. Run the schema check above to see the supplemental status. For a brief private timing check, run `cargo run --locked -- agent --count 2 --json` and inspect the two windows locally. Use the same build for the schema and agent. Keep output private.
2. Require two measured readings with source `macos_ioreport`, unit `percent`, values from 0 through 100, increasing timestamps and a second window that starts exactly where the first one ends. The collector accepts 0.5 to 10 seconds of monotonic elapsed time between two reads. An unavailable or partial pair leaves this check incomplete. A duration or status check cannot establish accuracy.
3. For an independent source audit, match a single `GPU Stats` / `GPU Performance States` / `GPUPH` channel in the request, subscription and both samples. Require the same provider, channel, unit and all 16 states in order. Divide the sum of `P1` through `P15` tick differences by the total difference including `OFF`, then multiply by 100. Exclude resets and zero totals. Do not retain channel or provider identifiers.

[Apple’s state reporter](https://github.com/apple-oss-distributions/xnu/blob/main/iokit/Kernel/IOStateReporter.cpp) can refresh one state while others keep older timestamps. The newest update must be within 20 ms of each read. A state gaining ticks must have an update after the start of the window. At each update, the cumulative duration of states updated by that time must fit the elapsed interval with a tolerance of 2% of the full read interval. The sum of state durations must agree with the read interval and the interval between newest updates to within 2% of the read interval. This internal consistency check is separate from the 5% UI criterion. Report missing, unavailable or invalid readings separately, without substituting zero.

#### Estimated GPU watts on native Apple Silicon

[Activity Monitor Energy Impact](https://support.apple.com/guide/activity-monitor/view-energy-consumption-actmntr43697/mac) is a relative application score. It cannot serve as a watt reference for the GPU. Do not mix `core_power` into the v4 comparison or use a zero to fill a gap.

Use the same two-sample procedure above. If either estimate is missing, report an incomplete timing check. For each available estimate, require `estimated`, `watts`, `macos_ioreport`, a nonnegative value and an increasing window from `window_start_unix_ms` to `observed_at_unix_ms`. The second window must start where the first one ends. A schema pass alone says nothing about numerical agreement.

For an independent audit of the calculation, use just the `GPU Energy` total in `Energy Model`. Require one Simple counter with no subgroup, the same provider and channel at both reads, and the numeric unit and label for nanojoules. Do not add other GPU, memory or component channels. Divide the integer energy difference by the elapsed publication time in nanoseconds. Each update must be within 20 ms of its read and both the read and publication intervals must be 0.5 to 10 seconds. Reject stale timestamps, resets and partial pairs. Keep only aggregate results and no identifiers. This verifies the conversion, without establishing physical power accuracy.

#### Estimated CPU, Neural Engine and chip watts on native Apple Silicon

Activity Monitor shows no watts for these either. On a base M1, M2, M3 or M4 with macOS 27, require `estimated`, `watts`, `macos_ioreport` and one common window for `cpu_power`, `ane_power` and `chip_power`. On any other Mac all three must be missing. One value without the others is an error.

Run `agent --count 90 --json` and keep the output private. Leave the Mac idle for the first 20 seconds, run a load on a few CPU cores for 20 seconds, then stop it. `cpu_power` and `chip_power` must rise within two seconds and fall again after the end, and `ane_power` must stay near zero. Then run something that uses the GPU and something that uses the Neural Engine, such as text recognition. Only `core_power` or `ane_power` may then rise strongly, together with `chip_power`.

During steady load `chip_power` must be at least the sum of the other three, with 0.5 W of tolerance, and lower than `system_power`. Compare averages over ten seconds or more, because `system_power` is one to two seconds behind. This confirms the meaning of each counter on that chip. It does not prove the watts. That needs an independent reference, such as `powermetrics`, which requires root and is not part of the agent.

#### System fan speed on native Apple Silicon

Check `system_fan_speed` separately in the same two private snapshots. A complete check needs two `measured` results from `macos_smc`, each with unit `rpm`, an integer from 0 to 65,535 and an increasing point timestamp. An unavailable reading makes the check incomplete. A Mac without a fan has no such reading. Keep this field out of the v4 score. Activity Monitor has no established equivalent. Windows measures the fans of the GPUs instead.

The collector requires one AppleSMC keys endpoint and the same fan count (1–10) at both ends of a pass lasting at most 100 ms, including time asleep. For each reported fan it requires both actual and maximum RPM in the supported float format. The maximum must be 1–65,535 RPM. Actual RPM must be zero or at least 0.5, no more than 10% above that fan's maximum and no higher than 65,535. The agent rounds the highest actual reading to the nearest integer, with halves rounding up. With a fan count of zero, or if the controller has no key for the count, the reading is missing. A reported speed alone cannot establish physical motion.

Use the schema check for availability and format only. Do not adjust fans, enumerate controller keys or retain fan details for this check.

#### Whole-Mac power on native Apple Silicon

Activity Monitor shows no watts for the whole Mac, so `system_power` has no reference in this procedure. Require `measured`, `watts`, `macos_smc`, a value above 0 and an increasing point timestamp. The value must rise with a CPU load. After about five seconds of steady load it must be higher than `core_power`. Right after a load starts it can be lower, because it is one to two seconds behind.

A power meter at the wall is the right reference on a desktop Mac. Compare averages over at least a minute of steady load, because of that delay. The meter shows more, because the reading leaves out the loss in the power supply. Keep the readings private. On a laptop, wait until the battery is full, because a meter also counts the charging.

#### Die temperature on native Apple Silicon

Activity Monitor shows no temperature, so `die_temperature` has no reference in this procedure. Require `measured`, `celsius`, `macos_smc`, a value from 0.1 to 200 in tenths and an increasing point timestamp. On a chip other than the base M1, M2, M3 or M4 the reading must be missing.

Check that the value follows the load. Run `agent --count 90 --json` and keep the output private. Leave the Mac idle for the first 20 seconds, run a load on a few CPU cores for 20 seconds, then stop it. The value must rise within a few seconds of the start and fall again after the end. It should stay above room temperature and below about 110 °C.

Do not compare it with a tool that shows `TCMz` or a CPU hotspot. That key includes a fixed margin and read 10 to 25 °C higher on an M4. A tool that shows single sensors can serve as a check if it names the keys in the list of the agent.

### Supplemental Windows GPU temperature

The v4 file covers eight Windows metrics. GPU temperature has its own comparison because [Task Manager exposes Celsius only on some configurations](https://blogs.windows.com/windows-insider/2019/08/16/announcing-windows-10-insider-preview-build-18963/). First run the core procedure below. Use the same revision, one-second update setting and approved workload conditions for this additional check.

```powershell
py -3.12 -B scripts/capture_m1_accuracy.py --gpu-temperature
```

1. In Task Manager → Performance, confirm you can observe the main GPU temperature in °C for **all** eligible physical render GPUs at the same refresh. Exclude software and display-only adapters. A memory temperature, hot spot, limit or the busiest GPU alone cannot establish the maximum main sensor reading. If the definitions or coverage are unclear, leave this comparison incomplete. The helper takes the highest `temperature` in the snapshot. A GPU without a temperature, such as some integrated ones, makes it unavailable, so this check cannot be completed on such a PC.
2. Type `yes` only after confirming coverage. Mark two successive refreshes with Enter as in the core procedure. Enter the highest applicable temperature at the second refresh as a number with at most one decimal place. Use `?` for uncertainty. The agent accepts 0.1–200 °C and records a `windows_d3dkmt` point reading. Its timestamp is the end of the query pass. Driver caching and UI rounding can affect agreement.
3. Complete three idle and three steady observations. Each refresh interval must be 750–1,500 ms, point skew at most 500 ms, with at least 750 ms between observations on each side even across scenarios. Every aligned pair must meet the inclusive 5% rule without a display allowance. Whole degrees round by less than 5% above 10 °C. Retain misses and timing problems privately.

This Windows-only mode runs in memory and cannot be combined with `--save`. Terminal input may remain in scrollback. A late input or collection error returns `INVALID` (exit 2) and reports the counts already collected, including prior misses. Retain the separate summary, revision, UI definitions and cadence privately.

A core pass alone leaves temperature unverified. Missing Task Manager readings, nonmatching scope or missing telemetry cannot establish a temperature match. The main GPU fan speed has no established equivalent Task Manager reading. Validate `fan_speed` separately through the schema, source and availability checks.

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

Overlapping rate windows, reused observations, insufficient spacing or excessive pane skew make the capture incomplete. Record unavailability explicitly.

Every supplied comparable reading must be within **5% of its reference plus half of the last digit the UI shows**, inclusive. The UI rounds its numbers, so without the second part an agent with no error would fail at idle: a true 1.4% is shown as 1%. A zero reference passes only within half a display step.

| UI | Readings | Last digit shown | Allowance on top of 5% |
| --- | --- | --- | --- |
| Activity Monitor | `cpu_usage` | 0.01% | 0.005 percentage points |
| Activity Monitor | `memory_total`, `memory_used`, `swap_used` | 0.01 GB | 0.005 GB |
| Task Manager | `cpu_usage`, `busiest_engine_usage` | 1% | 0.5 percentage points |
| Task Manager | `memory_total`, `memory_used`, `vram_used`, `vram_total` | 0.1 GB | 0.05 GB |
| Task Manager | `uptime` | 1 second | 0.5 seconds |
| Task Manager | `cpu_logical_cores` | Exact count | None |

GB here means 2^30 bytes. The checker holds these steps as fixed constants and applies the allowance once per pair. They stay the same when the UI shows a small amount in a smaller unit.

Task Manager rounds to the nearest digit. On a test PC it showed a fixed amount of memory rounded up. Its whole CPU percents averaged the same as the agent’s over four runs of about 50 seconds. If it cut digits off, they would average half a point lower. Activity Monitor’s last digit is so small that the difference does not matter.

A reference calculated from two displayed numbers, such as RAM used on Windows or memory across two GPUs, can miss through rounding alone when it is below 1 GB.

### The average of each scenario

The pair rule is generous at low readings. So the checker also takes the average of agent minus UI, with its sign, over all aligned pairs of a metric in a scenario. That average must be within **5% of the average reference or half of the last digit, whichever is larger**, inclusive. The two limits are not added here.

An agent with no error always meets this limit. Each rounding error is at most half a digit, so their average is too, even for a value that stands still. For Windows RAM used and GPU memory the limit is a whole digit, 0.1 GB, because two rounded numbers can be behind one reference. With three or more GPUs, compare a sum only if it is at least 1 GB per GPU.

The tests simulate a UI that shows whole percents. A reading that stands still keeps one value for the whole capture. This is how many captures fail:

| Agent error | True reading | Pairs | Pair rule alone | With the average |
| --- | --- | ---: | ---: | ---: |
| None | Idle, steady or still | 3 to 10 | 0% | 0% |
| 8% too high | About 10%, changing | 3 | 67% | 95% |
| 6% too high | About 20%, changing | 3 | 52% | 87% |
| 8% too high | 9.5% to 10.5%, standing still | 3 or 30 | 31% | 78% |
| 0.4 points too high | About 1.5%, changing | 3 | 68% | 68% |
| 0.4 points too high | About 1.5%, changing | 10 | 98% | 98% |
| 3% too high | About 10%, changing | 3 | 0% | 11% |
| 4% too high | About 5%, changing | 3 | 0% | 4% |
| 4% too high | About 10%, changing | 3 | 0% | 27% |
| 4% too high | About 10%, changing | 10 | 0% | 13% |
| 4% too high | About 20%, changing | 3 | 0% | 14% |
| 4% too high | About 50%, changing | 3 | 0% | 0% |
| 1% too high | 9.5% to 10.5%, standing still | 3 or 30 | 0% | 10% |
| 4% too high | 9.5% to 10.5%, standing still | 3 or 30 | 0% | 40% |

- **The price is in the last rows.** An agent with a real error below 5% can fail, because rounding can lift its average above 5% of the displayed average. The closer the error is to 5%, the more often this happens. It happens most often near 10%, where 5% and half a digit are the same size, and less often at lower and higher readings. Keep such a miss like any other.
- **More pairs help only when the reading changes.** Then the rounding errors cancel out better, and a miss from a small error usually gets rarer. Beside a reading that stands still, the same small error fails every time or never.
- **Close to zero little changes.** An agent that reads 1.4% beside a displayed 1% must pass, because an agent with no error does the same when the true value is 1.4%. Check `mean_diff` in the report for a one-sided miss. More pairs of a changing reading also catch it more often.
- **Timing differences are not rounding.** A changing load and marks that are slightly off can fail either rule.

## Capture format and tool

Use the synthetic [macOS](../tests/fixtures/m1-accuracy/macos-synthetic.json) or [Windows](../tests/fixtures/m1-accuracy/windows-synthetic.json) capture as a format example. The offline comparison file uses `version: 4` for both platforms. This number belongs to the capture file. The snapshots of the agent have format 2. Version 4 uses the names of snapshot format 2, and an `unavailable` reading needs a `reason`. The checker refuses versions 1 to 3, so collect such captures again with the current tools.

Each `samples` row has a `scenario`, an `agent` map holding the corresponding metric objects copied unchanged from the agent, with one combined object for all Windows GPUs, and a `reference` map with the same metric keys. A reference object has `value`, `unit`, `observed_at_unix_ms`, and for rate metrics `window_start_unix_ms`. Use `percent`, `bytes`, `count` or `seconds` as applicable. Set `evidence` to `physical` only for genuine on-machine observations. The label is operator-supplied. The tool checks the format, internal consistency, timing and accuracy of the submitted values.

Run the checker from the checkout with the capture on stdin.

```sh
python3 -B scripts/check_m1_accuracy.py < tests/fixtures/m1-accuracy/macos-synthetic.json
python3 -B scripts/check_m1_accuracy.py < tests/fixtures/m1-accuracy/windows-synthetic.json
```

```powershell
Get-Content -Raw -Encoding utf8 tests/fixtures/m1-accuracy/windows-synthetic.json | py -3.12 -B scripts/check_m1_accuracy.py
```

For authorized local measurements use the private physical capture's path in place of the fixture. Exit codes are `0` for a complete pass, `1` for complete evidence outside tolerance, `2` for invalid input or a collection error, and `3` for incomplete evidence, including missing availability, counts or timing.

The report shows counts for each metric and scenario. `max_error_pct` is the largest aligned relative error with a nonzero reference, rounded **up** to six significant digits for display. The decision uses exact fractions. On a small reading `max_error_pct` can exceed 5 in a passing report, because the display allowance covers the difference. `mean_diff` is the average of agent minus UI over all aligned pairs. A plus sign means that the agent reads higher. It is in percentage points, GB of 2^30 bytes, seconds, counts or °C, rounded away from zero to six significant digits. Together with `max_error_pct` it can reveal a reading, so keep the report private. `n/a` means no such comparison. Zero references and those missed by more than half a display step have separate counts. `max_skew_ms` is the largest absolute endpoint or point difference across available pairs, including mistimed pairs. An average outside its limit is listed as `average_outside_tolerance` with its scenario and metric. After that, the first 32 issues identify the one-based sample row, metric and reason. All issues count toward the result. When completeness and accuracy both fail, the result is incomplete and the aligned misses remain visible.

| Bundled synthetic capture | Rows | Metric pairs | Worst aligned error | Maximum skew | Expected exit |
| --- | ---: | ---: | ---: | ---: | ---: |
| macOS | 6 | 24 | 5% | 100 ms | 0 |
| Windows | 6 | 48 | 5% | 100 ms | 0 |

The Windows fixture includes three exact zero-reference GPU comparisons. Both fixtures include CPU readings that are exactly 5% off. Neither establishes hardware accuracy.

## Evidence to retain

Keep build/revision, OS version or Windows build, UI view and cadence, measurement definitions, conversion and rounding notes, idle or workload context, capture date and comparator summary in the private hardware validation log. Keep the raw numeric capture private, reduce shared notes to sanitized decision summaries, and omit host names, device identifiers, screenshots and unrelated application data.

| Check | Evidence that closes it in a later check |
| --- | --- |
| Synthetic comparison | Passing fixtures for both platforms and checker regression tests |
| Native Windows execution | A successful native build/test and agent JSON/schema check on Windows |
| macOS physical accuracy | Declared physical capture with a passing checker result and independently recorded Activity Monitor observations |
| Windows core physical accuracy | Declared physical capture with a passing checker result and independently recorded Task Manager observations for all eight v4 metrics |
| Windows GPU temperature accuracy | Separate passing six-point comparison with independently verified Task Manager sensor coverage |
| Hosted CI | Passed macOS, Windows and Linux jobs from the same revision |

Only the first row can be established by fixture data. The physical accuracy rows require independent observations on both platforms.
