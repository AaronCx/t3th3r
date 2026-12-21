// Validate native and synthetic snapshots with a draft 2020-12 implementation.
// Do not print snapshot data.
const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const Ajv2020 = require("ajv/dist/2020");

const executable = join(
  __dirname, "..", "target", "debug", process.platform === "win32" ? "t3th3r.exe" : "t3th3r",
);

// Keep this allowlist independent of the generated schema. A new public field
// or a unit change requires an explicit contract review.
const units = {
  cpu_usage: "percent",
  cpu_logical_cores: "count",
  memory_total: "bytes",
  memory_used: "bytes",
  memory_pressure: "level",
  swap_used: "bytes",
  uptime: "seconds",
  gpu_usage: "percent",
  gpu_memory_used: "bytes",
  gpu_memory_total: "bytes",
  gpu_wired_limit: "bytes",
  cpu_power: "watts",
  gpu_power: "watts",
  ane_power: "watts",
  package_power: "watts",
  temperature: "celsius",
  thermal_state: "level",
  fan_speed: "rpm",
};
const gateMetrics = {
  macos: ["cpu_usage", "memory_total", "memory_used", "swap_used"],
  windows: ["cpu_usage", "cpu_logical_cores", "uptime", "memory_total", "memory_used",
    "gpu_usage", "gpu_memory_used", "gpu_memory_total"],
  linux: [],
};

function readJson(args) {
  const result = spawnSync(executable, args, {
    encoding: "utf8",
    maxBuffer: 256 * 1024,
    timeout: 15000,
    windowsHide: true,
  });
  assert.equal(result.status, 0, "agent command failed");
  assert.ok(result.stderr.length === 0, "agent command wrote to stderr");
  assert.equal(result.stdout.trimEnd().split("\n").length, 1, "expected one JSON document");
  try {
    return JSON.parse(result.stdout);
  } catch {
    throw new Error("agent command returned invalid JSON");
  }
}

const schema = readJson(["schema"]);
assert.equal(schema.$schema, "https://json-schema.org/draft/2020-12/schema");
const validate = new Ajv2020({ strict: true }).compile(schema);
const native = readJson(["agent", "--once", "--json"]);
assert.ok(validate(native), "native snapshot does not conform to schema");

function unsupportedSnapshot(platform) {
  const { metrics } = schema.oneOf.find((branch) => branch.properties.platform.const === platform).properties;
  const expected = Object.keys(units).sort();
  assert.deepEqual(Object.keys(metrics.properties).sort(), expected, "unexpected schema metric set");
  assert.deepEqual([...metrics.required].sort(), expected, "unexpected required metrics");
  return {
    version: 1,
    platform,
    agent_version: "0.1.0",
    metrics: Object.fromEntries(Object.entries(units).map(([name, unit]) =>
      [name, { status: "unsupported", unit, source: null }])),
  };
}

const defaults = Object.fromEntries(["linux", "macos", "windows"].map((platform) => {
  const snapshot = unsupportedSnapshot(platform);
  assert.ok(validate(snapshot), `unsupported ${platform} snapshot does not conform to schema`);
  return [platform, snapshot];
}));

for (const platform of ["macos", "windows"]) {
  const path = join(__dirname, "..", "tests", "fixtures", "m1-accuracy", `${platform}-synthetic.json`);
  const fixture = JSON.parse(readFileSync(path, "utf8"));
  assert.equal(fixture.version, 3, "expected M1 comparison format v3");
  assert.equal(fixture.platform, platform);
  assert.equal(fixture.evidence, "synthetic");
  assert.ok(fixture.samples.length > 0, `missing synthetic ${platform} samples`);
  for (const [index, sample] of fixture.samples.entries()) {
    const required = [...gateMetrics[platform]].sort();
    assert.deepEqual(Object.keys(sample.agent).sort(), required, "missing or unexpected agent metric");
    assert.deepEqual(Object.keys(sample.reference).sort(), required, "missing or unexpected reference metric");
    const base = defaults[platform];
    const snapshot = { ...base, metrics: { ...base.metrics, ...sample.agent } };
    assert.ok(validate(snapshot), `synthetic ${platform} accuracy sample ${index + 1} does not conform to schema`);
  }
}

const macos = structuredClone(defaults.macos);
macos.metrics.cpu_usage = {
  status: "measured",
  unit: "percent",
  source: "mach_cpu",
  value: 45,
  window_start_unix_ms: 1000,
  observed_at_unix_ms: 2000,
};
macos.metrics.memory_used = {
  status: "estimated",
  unit: "bytes",
  source: "mach_vm",
  value: 0,
  observed_at_unix_ms: 2000,
};
macos.metrics.uptime = {
  status: "unavailable",
  unit: "seconds",
  source: "macos_process_info",
  attempted_at_unix_ms: 2000,
};
macos.metrics.cpu_logical_cores = {
  status: "measured", value: 1, unit: "count", source: "macos_sysctl", observed_at_unix_ms: 2000,
};
macos.metrics.memory_total = { ...macos.metrics.cpu_logical_cores, unit: "bytes", value: 4096 };
assert.ok(validate(macos), "synthetic macOS snapshot does not conform to schema");

const windows = structuredClone(defaults.windows);
windows.metrics.cpu_usage = { ...macos.metrics.cpu_usage, source: "windows_pdh" };
windows.metrics.memory_used = { ...macos.metrics.memory_used, status: "measured", source: "windows_memory" };
windows.metrics.cpu_logical_cores = { ...macos.metrics.cpu_logical_cores, source: "windows_system_info" };
windows.metrics.memory_total = { ...macos.metrics.memory_total, source: "windows_memory" };
windows.metrics.uptime = { ...macos.metrics.uptime, source: "windows_tick_count" };
windows.metrics.gpu_usage = { ...windows.metrics.cpu_usage, value: 0 };
windows.metrics.gpu_memory_used = { ...windows.metrics.memory_used, source: "windows_pdh" };
windows.metrics.gpu_memory_total = { ...windows.metrics.memory_used, source: "windows_d3dkmt" };
assert.ok(validate(windows), "synthetic Windows snapshot does not conform to schema");
const missingCapacity = structuredClone(windows);
missingCapacity.metrics.gpu_memory_total = {
  status: "unavailable", source: "windows_d3dkmt", unit: "bytes", attempted_at_unix_ms: 2000,
};
assert.ok(validate(missingCapacity), "unavailable GPU capacity must be representable");

const invalidMacos = [
  ["zero macOS logical cores", (s) => { s.metrics.cpu_logical_cores.value = 0; }],
  ["zero macOS physical memory", (s) => { s.metrics.memory_total.value = 0; }],
  ["unknown top-level field", (s) => { s.extra = true; }],
  ["wrong version", (s) => { s.version = 2; }],
  ["null agent version", (s) => { s.agent_version = null; }],
  ["empty agent version", (s) => { s.agent_version = ""; }],
  ["missing metric", (s) => { delete s.metrics.fan_speed; }],
  ["unrecognized metric", (s) => { s.metrics.extra = { ...s.metrics.fan_speed }; }],
  ["extra metric field", (s) => { s.metrics.cpu_usage.extra = 1; }],
  ["missing rate start", (s) => { delete s.metrics.cpu_usage.window_start_unix_ms; }],
  ["nonpositive rate start", (s) => { s.metrics.cpu_usage.window_start_unix_ms = 0; }],
  ["noninteger timestamp", (s) => { s.metrics.cpu_usage.observed_at_unix_ms = 2000.5; }],
  ["point measurement has window", (s) => { s.metrics.memory_used.window_start_unix_ms = 1000; }],
  ["estimated rate", (s) => { s.metrics.cpu_usage.status = "estimated"; }],
  ["out of bounds percentage", (s) => { s.metrics.cpu_usage.value = 101; }],
  ["negative bytes", (s) => { s.metrics.memory_used.value = -1; }],
  ["unknown thermal state", (s) => {
    s.metrics.thermal_state = {
      status: "measured", value: 4, unit: "level", source: "macos_process_info", observed_at_unix_ms: 2000,
    };
  }],
  ["wrong unit", (s) => { s.metrics.cpu_usage.unit = "bytes"; }],
  ["unknown source", (s) => { s.metrics.cpu_usage.source = "unknown"; }],
  ["wrong platform source", (s) => { s.metrics.cpu_usage.source = "windows_pdh"; }],
  ["wrong macOS CPU source", (s) => { s.metrics.cpu_usage.source = "macos_sysctl"; }],
  ["wrong macOS unavailable source", (s) => { s.metrics.uptime.source = "mach_vm"; }],
  ["measured macOS memory used", (s) => { s.metrics.memory_used.status = "measured"; }],
  ["zero point observation time", (s) => { s.metrics.memory_used.observed_at_unix_ms = 0; }],
  ["negative attempt time", (s) => { s.metrics.uptime.attempted_at_unix_ms = -1; }],
  ["source on Linux", (s) => { s.platform = "linux"; }],
  ["missing attempt timestamp", (s) => { delete s.metrics.uptime.attempted_at_unix_ms; }],
  ["unavailable value", (s) => { s.metrics.uptime.value = 0; }],
  ["unsupported value", (s) => { s.metrics.gpu_usage.value = 0; }],
  ["source on unsupported slot", (s) => { s.metrics.gpu_usage.source = "mach_cpu"; }],
  ["measured macOS GPU", (s) => { s.metrics.gpu_usage = { ...s.metrics.cpu_usage }; }],
  ["Windows capacity on macOS", (s) => { s.metrics.gpu_memory_total = { ...windows.metrics.gpu_memory_total }; }],
  ["unavailable macOS GPU", (s) => { s.metrics.gpu_usage = { ...s.metrics.uptime, unit: "percent" }; }],
];

const invalidWindows = [
  ["zero Windows logical cores", (s) => { s.metrics.cpu_logical_cores.value = 0; }],
  ["zero Windows physical memory", (s) => { s.metrics.memory_total.value = 0; }],
  ["estimated Windows memory used", (s) => { s.metrics.memory_used.status = "estimated"; }],
  ["wrong Windows point source", (s) => { s.metrics.memory_used.source = "windows_pdh"; }],
  ["GPU rate without a window", (s) => { delete s.metrics.gpu_usage.window_start_unix_ms; }],
  ["GPU rate with a string time", (s) => { s.metrics.gpu_usage.window_start_unix_ms = "1000"; }],
  ["GPU bytes with a window", (s) => { s.metrics.gpu_memory_used.window_start_unix_ms = 1000; }],
  ["GPU bytes with a fraction", (s) => { s.metrics.gpu_memory_used.value = 0.5; }],
  ["GPU bytes with a memory source", (s) => { s.metrics.gpu_memory_used.source = "windows_memory"; }],
  ["measured Windows swap", (s) => { s.metrics.swap_used = { ...s.metrics.memory_used }; }],
  ["PDH GPU capacity", (s) => { s.metrics.gpu_memory_total = { ...s.metrics.gpu_memory_used }; }],
  ["estimated GPU capacity", (s) => { s.metrics.gpu_memory_total.status = "estimated"; }],
  ["negative GPU capacity", (s) => { s.metrics.gpu_memory_total.value = -1; }],
  ["fractional GPU capacity", (s) => { s.metrics.gpu_memory_total.value = 0.5; }],
  ["GPU capacity with a rate window", (s) => { s.metrics.gpu_memory_total.window_start_unix_ms = 1000; }],
  ["GPU capacity without a timestamp", (s) => { delete s.metrics.gpu_memory_total.observed_at_unix_ms; }],
  ["GPU capacity in the wrong unit", (s) => { s.metrics.gpu_memory_total.unit = "count"; }],
  ["GPU capacity with adapter identity", (s) => { s.metrics.gpu_memory_total.adapter = "synthetic"; }],
  ["unavailable GPU capacity with value", (s) => {
    s.metrics.gpu_memory_total = { ...missingCapacity.metrics.gpu_memory_total, value: 0 };
  }],
  ["wrong unavailable capacity source", (s) => {
    s.metrics.gpu_memory_total = { ...missingCapacity.metrics.gpu_memory_total, source: "windows_pdh" };
  }],
];
for (const [snapshot, controls] of [[macos, invalidMacos], [windows, invalidWindows]]) {
  for (const [label, mutate] of controls) {
    const candidate = structuredClone(snapshot);
    mutate(candidate);
    assert.ok(!validate(candidate), `schema accepted ${label}`);
  }
}
const negativeCount = invalidMacos.length + invalidWindows.length;
process.stdout.write(`Snapshot schema validated native JSON, synthetic accuracy samples, all four status shapes, and ${negativeCount} negative controls.\n`);
const coverage = gateMetrics[native.platform].map((name) => `${name}=${native.metrics[name].status}`);
process.stdout.write(`Native ${native.platform} gate status: ${coverage.join(" ") || "no M1 gate on this platform"}\n`);
