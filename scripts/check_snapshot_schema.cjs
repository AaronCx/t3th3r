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
  system_power: "watts",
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
// GitHub's runners can read these. A local sandbox can block swap, so they are required only there.
const hostedStatuses = {
  macos: {
    cpu_usage: ["measured"],
    memory_total: ["measured"],
    memory_used: ["estimated", "measured"],
    swap_used: ["measured"],
  },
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
macos.metrics.thermal_state = {
  status: "measured", value: 3, unit: "level", source: "macos_process_info", observed_at_unix_ms: 2000,
};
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
  ["thermal state with sysctl source", (s) => { s.metrics.thermal_state.source = "macos_sysctl"; }],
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
  ["unavailable uptime with reason", (s) => { s.metrics.uptime.reason = "system_default"; }],
  ["unsupported value", (s) => { s.metrics.gpu_usage.value = 0; }],
  ["source on unsupported slot", (s) => { s.metrics.gpu_usage.source = "mach_cpu"; }],
  ["measured macOS GPU with Mach CPU source", (s) => { s.metrics.gpu_usage = { ...s.metrics.cpu_usage }; }],
  ["Windows capacity on macOS", (s) => { s.metrics.gpu_memory_total = { ...windows.metrics.gpu_memory_total }; }],
  ["unavailable macOS GPU with process info source", (s) => { s.metrics.gpu_usage = { ...s.metrics.uptime, unit: "percent" }; }],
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
  ["Windows swap from the memory source", (s) => { s.metrics.swap_used = { ...s.metrics.memory_used }; }],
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
  ["unavailable Windows GPU capacity with reason", (s) => {
    s.metrics.gpu_memory_total = { ...missingCapacity.metrics.gpu_memory_total, reason: "system_default" };
  }],
];
for (const [snapshot, controls] of [[macos, invalidMacos], [windows, invalidWindows]]) {
  for (const [label, mutate] of controls) {
    const candidate = structuredClone(snapshot);
    mutate(candidate);
    assert.ok(!validate(candidate), `schema accepted ${label}`);
  }
}
let negativeCount = invalidMacos.length + invalidWindows.length;

const mib = 1024 * 1024;
const maxGpuWiredLimit = 2147483647 * mib;
const maxFanSpeed = 65535;
const supplementalMetrics = [
  {
    name: "memory_pressure",
    platform: "macos",
    measuredValues: [0, 1, 2],
    invalidValues: [-1, 0.5, 3],
  },
  {
    name: "gpu_wired_limit",
    platform: "macos",
    allowSystemDefault: true,
    measuredValues: [mib, maxGpuWiredLimit],
    invalidValues: [-mib, 0, mib + 0.5, mib + 1, maxGpuWiredLimit + mib],
  },
  {
    name: "temperature",
    platform: "windows",
    measuredValues: [0.1, 0.3, 65.7, 65.75, 101.5, 200],
    invalidValues: [-1, 0, 0.09, 200.1, "65.7"],
  },
  {
    name: "swap_used",
    platform: "windows",
    sources: { source: "windows_page_file", wrongSource: "windows_memory" },
    measuredValues: [4096, 0, 8 * 1024 ** 3],
    invalidValues: [-1, 0.5, "4096", null],
  },
  {
    name: "gpu_power",
    platform: "windows",
    sources: { source: "windows_nvml", wrongSource: "windows_d3dkmt" },
    measuredValues: [8.25, 0, 285, 1400.5],
    invalidValues: [-0.1, "8.25", null, true],
  },
  {
    name: "temperature",
    platform: "macos",
    sources: { source: "macos_smc", wrongSource: "macos_process_info" },
    measuredValues: [0.1, 0.3, 65.7, 65.75, 101.5, 200],
    invalidValues: [-1, 0, 0.09, 200.1, "65.7"],
  },
  {
    name: "system_power",
    platform: "macos",
    sources: { source: "macos_smc", wrongSource: "macos_ioreport" },
    measuredValues: [18.457, 0.01, 480],
    invalidValues: [-1, 0, "18.457", null, true],
  },
  {
    name: "fan_speed",
    platform: "windows",
    measuredValues: [1200, 0, maxFanSpeed],
    invalidValues: [-1, 1.5, maxFanSpeed + 1, "1200", null, true],
  },
  {
    name: "fan_speed",
    platform: "macos",
    sources: { source: "macos_smc", wrongSource: "macos_sysctl" },
    // Use an RPM valid on both platforms as the cross-platform source control.
    measuredValues: [1200, 0, maxFanSpeed],
    invalidValues: [-1, 1.5, maxFanSpeed + 1, "1200", null, true],
  },
];
const supplementalSources = {
  macos: { source: "macos_sysctl", wrongSource: "macos_process_info" },
  windows: { source: "windows_d3dkmt", wrongSource: "windows_pdh" },
};

function validateMetric(snapshot, name, metric) {
  return validate({ ...snapshot, metrics: { ...snapshot.metrics, [name]: metric } });
}

const rates = [
  {
    platform: "macos", name: "gpu_usage", source: "macos_ioreport",
    status: "measured", wrongStatus: "estimated", values: [0, 42.5, 100],
    invalidValues: [100.1], wrongUnit: "bytes", otherSlots: [],
  },
  {
    platform: "macos", name: "gpu_power", source: "macos_ioreport",
    status: "estimated", wrongStatus: "measured", values: [0, 0.125, 164.25],
    invalidValues: [], wrongUnit: "percent", otherSlots: ["system_power"],
  },
  {
    platform: "macos", name: "cpu_power", source: "macos_ioreport",
    status: "estimated", wrongStatus: "measured", values: [0.125, 21.5],
    invalidValues: [], wrongUnit: "percent", otherSlots: ["system_power"],
  },
  {
    platform: "macos", name: "ane_power", source: "macos_ioreport",
    status: "estimated", wrongStatus: "measured", values: [0, 1.5],
    invalidValues: [], wrongUnit: "percent", otherSlots: ["system_power"],
  },
  {
    platform: "macos", name: "package_power", source: "macos_ioreport",
    status: "estimated", wrongStatus: "measured", values: [0.125, 38.25],
    invalidValues: [], wrongUnit: "percent", otherSlots: ["system_power"],
  },
  {
    platform: "windows", name: "cpu_power", source: "windows_pdh",
    status: "estimated", wrongStatus: "measured", values: [0, 0.125, 21.5],
    invalidValues: [], wrongUnit: "percent", otherSlots: ["gpu_power", "ane_power"],
  },
  {
    platform: "windows", name: "package_power", source: "windows_pdh",
    status: "estimated", wrongStatus: "measured", values: [0.125, 38.25, 350],
    invalidValues: [], wrongUnit: "percent", otherSlots: ["gpu_power", "ane_power"],
  },
];

for (const { platform, name, source, status, wrongStatus, values, invalidValues, wrongUnit, otherSlots } of rates) {
  const snapshot = defaults[platform];
  const unit = units[name];
  const rate = {
    status, unit, source, value: 0, window_start_unix_ms: 1000, observed_at_unix_ms: 2000,
  };
  const unavailable = { status: "unavailable", unit, source, attempted_at_unix_ms: 2000 };
  for (const value of values) {
    assert.ok(validateMetric(snapshot, name, { ...rate, value }),
      `schema rejected ${status} ${platform} ${name} value ${value}`);
  }
  assert.ok(validateMetric(snapshot, name, unavailable), `schema rejected unavailable ${platform} ${name}`);

  for (const [reading, invalidFields] of [
    [rate, [
      ...[-0.1, "0", null, true, ...invalidValues].map((value) =>
        [`with invalid value ${JSON.stringify(value)}`, { value }]),
      [`as ${wrongStatus}`, { status: wrongStatus }],
      ["with an attempt timestamp", { attempted_at_unix_ms: 2000 }],
    ]],
    [unavailable, [
      ["with a value", { value: 0 }],
      ["with a window start", { window_start_unix_ms: 1000 }],
      ["with an observation time", { observed_at_unix_ms: 2000 }],
    ]],
  ]) {
    const label = `${reading.status} ${platform} ${name}`;
    const invalidReadings = [
      ["with the wrong unit", { unit: wrongUnit }],
      ["with a source of the other platform", { source: platform === "macos" ? "windows_pdh" : "macos_ioreport" }],
      ["with a different source", { source: platform === "macos" ? "macos_sysctl" : "windows_memory" }],
      ["with an unknown source", { source: "unknown" }],
      ["with a null source", { source: null }],
      ["with a device ID", { device_id: "synthetic" }],
      ["with a channel ID", { channel_id: "synthetic" }],
      ["with a reason", { reason: "system_default" }],
      ...invalidFields,
    ].map(([description, fields]) => [description, { ...reading, ...fields }]);
    for (const field of Object.keys(reading)) {
      const candidate = { ...reading };
      delete candidate[field];
      invalidReadings.push([`without ${field}`, candidate]);
      if (field.endsWith("_unix_ms")) {
        for (const value of [0, -1, 1000.5, "1000", null]) {
          invalidReadings.push([`with invalid ${field} ${JSON.stringify(value)}`, { ...reading, [field]: value }]);
        }
      }
    }
    for (const [description, candidate] of invalidReadings) {
      assert.ok(!validateMetric(snapshot, name, candidate), `schema accepted ${label} ${description}`);
      negativeCount += 1;
    }
    for (const other of Object.keys(defaults).filter((key) => key !== platform)) {
      assert.ok(!validateMetric(defaults[other], name, reading), `schema accepted ${label} on ${other}`);
      negativeCount += 1;
    }
    for (const slot of otherSlots) {
      assert.ok(!validateMetric(snapshot, slot, reading), `schema accepted ${label} in ${slot}`);
      negativeCount += 1;
    }
  }
}

const unavailableWindowsGpuUsage = {
  status: "unavailable", unit: "percent", source: "windows_pdh", attempted_at_unix_ms: 2000,
};
assert.ok(validateMetric(defaults.windows, "gpu_usage", unavailableWindowsGpuUsage),
  "schema rejected unavailable Windows GPU usage");

for (const { name, platform, measuredValues, invalidValues, allowSystemDefault, sources } of supplementalMetrics) {
  const snapshot = defaults[platform];
  const unit = units[name];
  const { source, wrongSource } = sources ?? supplementalSources[platform];
  const measured = {
    status: "measured", unit, source, value: measuredValues[0], observed_at_unix_ms: 2000,
  };
  const unavailable = {
    status: "unavailable", unit, source, attempted_at_unix_ms: 2000,
  };
  const systemDefault = { ...unavailable, reason: "system_default" };
  const unsupported = snapshot.metrics[name];
  assert.ok(validateMetric(snapshot, name, unavailable), `unavailable ${name} must be representable`);
  if (allowSystemDefault) {
    assert.ok(validateMetric(snapshot, name, systemDefault), `unavailable ${name} must allow system_default`);
  }
  for (const value of measuredValues) {
    assert.ok(validateMetric(snapshot, name, { ...measured, value }), `schema rejected ${name} value ${value}`);
  }

  const missingObservation = { ...measured };
  delete missingObservation.observed_at_unix_ms;
  const missingValue = { ...measured };
  delete missingValue.value;
  const missingAttempt = { ...unavailable };
  delete missingAttempt.attempted_at_unix_ms;
  const invalidShapes = [
    ...invalidValues.map((value) => [`invalid value ${JSON.stringify(value)}`, { ...measured, value }]),
    ["estimated", { ...measured, status: "estimated" }],
    ["wrong unit", { ...measured, unit: "count" }],
    ["wrong unavailable unit", { ...unavailable, unit: "count" }],
    ["wrong measured source", { ...measured, source: wrongSource }],
    ["wrong unavailable source", { ...unavailable, source: wrongSource }],
    ["null measured source", { ...measured, source: null }],
    ["null unavailable source", { ...unavailable, source: null }],
    ["measured with window", { ...measured, window_start_unix_ms: 1000 }],
    ["measured with reason", { ...measured, reason: "system_default" }],
    ["measured with extra field", { ...measured, extra: true }],
    ["measured without value", missingValue],
    ["measured without observation time", missingObservation],
    ["measured with nonpositive observation time", { ...measured, observed_at_unix_ms: 0 }],
    ["measured with fractional observation time", { ...measured, observed_at_unix_ms: 2000.5 }],
    ["measured with attempt time", { ...measured, attempted_at_unix_ms: 2000 }],
    ["unavailable with unknown reason", { ...unavailable, reason: "synthetic" }],
    ["unavailable with null reason", { ...unavailable, reason: null }],
    ["unavailable with extra field", { ...unavailable, extra: true }],
    ["unavailable with value", { ...unavailable, value: measuredValues[0] }],
    ["unavailable with window", { ...unavailable, window_start_unix_ms: 1000 }],
    ["unavailable with observation time", { ...unavailable, observed_at_unix_ms: 2000 }],
    ["unavailable without attempt time", missingAttempt],
    ["unavailable with nonpositive attempt time", { ...unavailable, attempted_at_unix_ms: 0 }],
    ["unavailable with fractional attempt time", { ...unavailable, attempted_at_unix_ms: 2000.5 }],
    ["unsupported with reason", { ...unsupported, reason: "system_default" }],
    ["unsupported with value", { ...unsupported, value: measuredValues[0] }],
    ["unsupported with source", { ...unsupported, source }],
    ["unsupported with observation time", { ...unsupported, observed_at_unix_ms: 2000 }],
    ["unsupported with attempt time", { ...unsupported, attempted_at_unix_ms: 2000 }],
    ["unsupported with window", { ...unsupported, window_start_unix_ms: 1000 }],
  ];
  if (!allowSystemDefault) {
    invalidShapes.push(["unavailable with system_default", systemDefault]);
  }
  if (name === "fan_speed") {
    for (const reading of [measured, unavailable, unsupported]) {
      const { status } = reading;
      for (const [field, value] of Object.entries({
        key: "synthetic", smc_key: "synthetic", fan_count: 1, fan_id: "synthetic",
      })) {
        invalidShapes.push([`${status} with ${field}`, { ...reading, [field]: value }]);
      }
      for (const field of ["status", "unit", "source"]) {
        const candidate = { ...reading };
        delete candidate[field];
        invalidShapes.push([`${status} without ${field}`, candidate]);
      }
      invalidShapes.push([`${status} with unknown status`, { ...reading, status: "unknown" }]);
    }
    invalidShapes.push(
      ["unsupported in the wrong unit", { ...unsupported, unit: "count" }],
      ["unsupported with extra field", { ...unsupported, extra: true }],
    );
    for (const value of [-1, "2000", null]) {
      invalidShapes.push(
        [`invalid observation time ${JSON.stringify(value)}`, { ...measured, observed_at_unix_ms: value }],
        [`invalid attempt time ${JSON.stringify(value)}`, { ...unavailable, attempted_at_unix_ms: value }],
      );
    }
  }
  for (const [label, metric] of invalidShapes) {
    assert.ok(!validateMetric(snapshot, name, metric), `schema accepted ${platform} ${name} ${label}`);
    negativeCount += 1;
  }
  for (const [otherPlatform, otherSnapshot] of Object.entries(defaults)) {
    if (otherPlatform === platform) continue;
    for (const [label, metric] of [["measured", measured], ["unavailable", unavailable], ["system_default", systemDefault]]) {
      assert.ok(!validateMetric(otherSnapshot, name, metric),
        `schema accepted ${platform} ${name} ${label} on ${otherPlatform}`);
      negativeCount += 1;
    }
  }
}

process.stdout.write(`Snapshot schema validated native JSON, synthetic accuracy samples, all four status shapes, and ${negativeCount} negative controls.\n`);
const coverage = gateMetrics[native.platform].map((name) => `${name}=${native.metrics[name].status}`);
process.stdout.write(`Native ${native.platform} gate status: ${coverage.join(" ") || "no M1 gate on this platform"}\n`);
const supplementalCoverage = supplementalMetrics
  .filter(({ platform }) => platform === native.platform)
  .map(({ name }) => `${name}=${native.metrics[name].status}`);
supplementalCoverage.push(...rates
  .filter(({ platform }) => platform === native.platform)
  .map(({ name }) => `${name}=${native.metrics[name].status}`));
if (supplementalCoverage.length > 0) {
  process.stdout.write(`Native ${native.platform} supplemental status: ${supplementalCoverage.join(" ")}\n`);
}
if (process.env.GITHUB_ACTIONS === "true") {
  for (const [name, allowed] of Object.entries(hostedStatuses[native.platform] ?? {})) {
    const { status } = native.metrics[name];
    assert.ok(allowed.includes(status), `${name} is ${status} on a hosted runner, expected ${allowed.join(" or ")}`);
  }
}
