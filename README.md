# T3TH3R

T3TH3R is an MIT-licensed, local-first fleet monitor for people who run models across their own machines. Its goals are one install per node, support for heterogeneous hardware and inference servers, documented sources for hardware and subscription data, and a versioned API for optional consumers.

The fleet monitor is designed around three features.

- One inference-server adapter interface, with planned adapters for oMLX, LM Studio, llama.cpp, Ollama and vLLM.
- Native macOS and Windows telemetry with Linux support planned.
- Local hardware and inference throughput alongside documented Claude Code, Codex and vendor API usage. Measured power and throughput can feed an estimate of electricity cost per million tokens.

## M1 node agent

With stable Rust, build and run one read-only local snapshot.

```sh
cargo build --locked
cargo run --locked -- agent --once --json
cargo run --locked -- schema
```

The CLI writes one JSON snapshot to stdout. The schema command exports its v1 JSON Schema, including the allowed sources and statuses for each metric on each platform. This contract is for M1 and remains subject to revision before the M5 API freeze.

| Platform | M1 coverage |
| --- | --- |
| macOS | Aggregate CPU time across logical cores via Mach, logical core count, physical RAM, estimated RAM used, swap used, Foundation uptime and thermal state |
| Windows | Processor time via PDH, logical core count, physical RAM and RAM used, uptime, and WDDM GPU usage and dedicated memory usage when the PDH samples are valid |
| Linux | v1 snapshot with unsupported metrics |

CPU percentages represent busy time over roughly one second. macOS RAM used estimates app memory from non-purgeable internal pages and adds wired and physical compressor pages, using the kernel's page size. Windows RAM used is OS-usable physical memory minus available physical memory. Windows GPU percentage sums distinct process contributions per physical engine, then takes the busiest engine across adapters. Dedicated memory usage sums the readings from returned adapters. Missing values, invalid readings or duplicate contributions in returned PDH rows make the affected metric unavailable. Engine totals over 100% are rejected beyond a rounding allowance of 0.000000001 percentage points. PDH can omit instances entirely, so confirm adapter coverage during physical validation. macOS thermal state uses the Foundation scale of 0 nominal, 1 fair, 2 serious and 3 critical. [Apple Activity Monitor memory guide](https://support.apple.com/guide/activity-monitor/view-memory-usage-actmntr1004/mac), [Apple vm_stat source](https://github.com/apple-oss-distributions/system_cmds/blob/main/vm_stat/vm_stat.c#L126), [Apple thermal guidance](https://developer.apple.com/archive/documentation/Performance/Conceptual/power_efficiency_guidelines_osx/RespondtoThermalStateChanges.html), [Microsoft Task Manager GPU design](https://devblogs.microsoft.com/directx/gpus-in-the-task-manager/)

The macOS uptime metric counts time awake since the last restart. The Windows uptime metric includes time spent asleep. [Apple systemUptime](https://developer.apple.com/documentation/foundation/processinfo/systemuptime), [Microsoft GetTickCount64](https://learn.microsoft.com/en-us/windows/win32/api/sysinfoapi/nf-sysinfoapi-gettickcount64)

| Metric status | JSON |
| --- | --- |
| `measured` | Value, unit, native source and observation time |
| `estimated` | Value, unit, source of inputs and observation time |
| `unavailable` | Unit, attempted source and attempt time |
| `unsupported` | Unit and a null source |

Times are Unix milliseconds. Measured `cpu_usage` and `gpu_usage` include `window_start_unix_ms` and use `observed_at_unix_ms` as the window end. Windows takes those timestamps from PDH collections. Point readings carry their observation time. Consumers can subtract an observation time from the current time to compute age. Missing readings omit the value. GPU capacity, temperature, watts, fan speed, and memory pressure are currently unsupported. macOS GPU readings and Windows swap are also unsupported. macOS swap usage can be unavailable under sandbox restrictions. [Microsoft PDH timestamps](https://learn.microsoft.com/en-us/windows/win32/api/pdh/nf-pdh-pdhcollectquerydatawithtime)

The agent opens no listeners, makes no network requests, and uses native APIs without elevation. Snapshot fields are limited to platform, version, metric values, sources, units and timestamps. It includes no node, account, process, GPU or host identifiers. M1 runs standalone. The hub, dashboard, inference adapters, account usage and optional Monad integration are future milestones. The Claude and ChatGPT apps lack a documented direct usage API for this project. Planned plan-window coverage uses Claude Code and Codex.

## Verification

The verification scripts require Python 3.12 or later. The JSON Schema check also uses Node.js 22 or later. Install the locked validation dependencies with `npm ci --prefix scripts --ignore-scripts --no-audit --no-fund`. With a populated npm cache, add `--offline`.

```sh
cargo fmt --all -- --check
cargo build --offline --locked --workspace -j 1
cargo clippy --offline --locked --workspace --all-targets -j 1 -- -D warnings
cargo test --offline --locked --workspace -j 1
python3 -B -m unittest discover -s scripts
python3 -B scripts/check_blocked_sources.py
node scripts/check_snapshot_schema.cjs
```

Once the locked Rust crates are cached, the Rust checks can run offline. The workflow runs Rust checks, native JSON Schema validation and synthetic comparisons on macOS, Windows and Linux. The blocked-source check on Linux scans project code and workflow files for known disallowed credential, private-backend, browser-session and terminal scraping references.

M1 acceptance requires aligned physical macOS and Windows comparisons within 5% of Activity Monitor and Task Manager. The [accuracy procedure](docs/m1-accuracy.md) describes how to mark two UI refreshes in one terminal with `scripts/capture_m1_accuracy.py`, compare a private capture offline and interpret the error and timing summaries. The helper keeps readings in memory by default. Synthetic comparisons, physical observations and hosted CI are separate gates.

## Prior art

macmon demonstrates Apple Silicon telemetry. Ollama Herd explores fleet management for Ollama. exo explores distributed inference across devices. [macmon](https://github.com/vladkens/macmon), [Ollama Herd](https://github.com/geeks-accelerator/ollama-herd), [exo](https://github.com/exo-explore/exo)
