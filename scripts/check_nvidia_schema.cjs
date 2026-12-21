// Check the exported schemas with synthetic data only.
const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const { isDeepStrictEqual } = require("node:util");
const Ajv2020 = require("ajv/dist/2020");

const executable = join(
  __dirname, "..", "target", "debug", process.platform === "win32" ? "t3th3r.exe" : "t3th3r",
);

function readSchema(args) {
  const result = spawnSync(executable, args, {
    encoding: "utf8",
    maxBuffer: 256 * 1024,
    timeout: 15000,
    windowsHide: true,
  });
  assert.ok(result.status === 0, "schema command failed");
  assert.ok(result.stderr.length === 0, "schema command wrote to stderr");
  assert.ok(result.stdout.trimEnd().split("\n").length === 1, "expected one schema document");
  let schema;
  try {
    schema = JSON.parse(result.stdout);
  } catch {
    throw new Error("schema command returned invalid JSON");
  }
  assert.ok(schema.$schema === "https://json-schema.org/draft/2020-12/schema", "incorrect schema dialect");
  return schema;
}

const nvidiaSchema = readSchema(["schema", "--nvidia"]);
const legacySchema = readSchema(["schema"]);
// The schema requires exact milliwatt increments. Binary division such as
// 1.001 / 0.001 can be slightly below an integer. Bound that roundoff in
// the quotient, including at the 10,000 W upper limit.
const validate = new Ajv2020({ strict: true, multipleOfPrecision: 8 }).compile(nvidiaSchema);
const validateLegacy = new Ajv2020({ strict: true }).compile(legacySchema);

const fixture = {
  kind: "nvidia_telemetry",
  version: 1,
  agent_version: "0.1.0",
  platform: "windows",
  scope: "single_nvml_device",
  metrics: {
    temperature: {
      status: "measured", value: 61, unit: "celsius", source: "windows_nvml", observed_at_unix_ms: 1001,
    },
    power: {
      status: "measured", value: 12.345, unit: "watts", source: "windows_nvml", observed_at_unix_ms: 1002,
    },
  },
};
const shared = [
  "library_unavailable", "trust_rejected", "signature_unverified", "driver_load_rejected",
  "driver_error", "device_scope", "timeout", "worker_error",
];

function unavailable(unit, reason) {
  return { status: "unavailable", unit, source: "windows_nvml", attempted_at_unix_ms: 1000, reason };
}

function withMetric(name, reading) {
  return { ...fixture, metrics: { ...fixture.metrics, [name]: reading } };
}

let negativeCount = 0;
function reject(candidate, label, validator = validate) {
  assert.ok(!validator(candidate), `schema accepted ${label}`);
  negativeCount += 1;
}

function readExample() {
  const readme = readFileSync(join(__dirname, "..", "README.md"), "utf8");
  const sections = readme.split(/^#### Optional NVIDIA device report on Windows\r?$/m);
  assert.ok(sections.length === 2, "expected one README section for the NVIDIA report");
  const section = sections[1].split(/^#{1,4} /m, 1)[0];
  const examples = [...section.matchAll(/^```json\r?\n([\s\S]*?)^```\r?$/gm)];
  assert.ok(examples.length === 1, "expected one NVIDIA JSON example");
  try {
    return JSON.parse(examples[0][1]);
  } catch {
    throw new Error("invalid NVIDIA example JSON");
  }
}

const example = readExample();
assert.ok(validate(example), "schema rejected the README example");
reject(example, "the NVIDIA README example in the legacy schema", validateLegacy);
assert.ok(validate(fixture), "schema rejected a measured report");
for (const reason of shared) {
  const failure = { ...fixture, metrics: {
    temperature: unavailable("celsius", reason),
    power: unavailable("watts", reason),
  } };
  assert.ok(validate(failure), "schema rejected a request-wide failure");
  if (reason === "driver_load_rejected") {
    assert.ok(isDeepStrictEqual(example, failure), "expected the fixed synthetic load rejection in the README");
  }
  for (const other of [...shared, "sensor_unavailable"]) {
    if (other === reason) continue;
    reject({ ...fixture, metrics: { ...failure.metrics, power: unavailable("watts", other) } },
      "contradictory request-wide failures");
  }
}

for (const field of Object.keys(fixture)) {
  const candidate = { ...fixture };
  delete candidate[field];
  reject(candidate, `report missing ${field}`);
}
for (const [label, fields] of [
  ["an unknown kind", { kind: "snapshot" }],
  ["an unknown version", { version: 2 }],
  ["an empty agent version", { agent_version: "" }],
  ["a null agent version", { agent_version: null }],
  ["an arbitrary agent version", { agent_version: "synthetic" }],
  ["another platform", { platform: "linux" }],
  ["another scope", { scope: "all_gpus" }],
  ["device identity", { device_id: "synthetic" }],
]) {
  reject({ ...fixture, ...fields }, `report with ${label}`);
}
reject(withMetric("fan_speed", fixture.metrics.temperature), "report with a fan field");

for (const [name, bounds, outOfRange] of [
  ["temperature", [1, 200], [0, -1, 60.5, 201]],
  ["power", [0.001, 1.001, 9999.999, 10000], [0, -1, 0.0001, 1.0005, 9999.9999, 10000.001]],
]) {
  const measured = fixture.metrics[name];
  for (const value of bounds) {
    assert.ok(validate(withMetric(name, { ...measured, value })), `schema rejected a valid ${name} boundary`);
  }
  for (const value of [...outOfRange, "61", null, true]) {
    reject(withMetric(name, { ...measured, value }), `${name} with an invalid value`);
  }
  for (const reason of shared) {
    reject(withMetric(name, unavailable(measured.unit, reason)), "measurement after request-wide failure");
  }
  for (const reason of ["sensor_unavailable", "invalid_reading", "timing"]) {
    assert.ok(validate(withMetric(name, unavailable(measured.unit, reason))),
      `schema rejected an unavailable ${name} reading`);
  }

  const missing = { ...fixture.metrics };
  delete missing[name];
  reject({ ...fixture, metrics: missing }, `report missing ${name}`);

  const failed = unavailable(measured.unit, "sensor_unavailable");
  for (const [reading, timestamp] of [[measured, "observed_at_unix_ms"], [failed, "attempted_at_unix_ms"]]) {
    const label = `${reading.status} ${name}`;
    for (const field of Object.keys(reading)) {
      const candidate = { ...reading };
      delete candidate[field];
      reject(withMetric(name, candidate), `${label} missing ${field}`);
    }
    for (const value of [1, Number.MAX_SAFE_INTEGER]) {
      assert.ok(validate(withMetric(name, { ...reading, [timestamp]: value })),
        `schema rejected valid time for ${label}`);
    }
    for (const value of [0, -1, 1000.5, Number.MAX_SAFE_INTEGER + 1, "1000", null]) {
      reject(withMetric(name, { ...reading, [timestamp]: value }), `${label} with an invalid timestamp`);
    }
    for (const [description, fields] of [
      ["a mismatched unit", { unit: name === "temperature" ? "watts" : "celsius" }],
      ["a legacy Windows source", { source: "windows_d3dkmt" }],
      ["a null source", { source: null }],
      ["estimated status", { status: "estimated" }],
      ["unsupported status", { status: "unsupported" }],
      ["a device index", { device_index: 0 }],
      ["a time window", { window_start_unix_ms: 1000 }],
    ]) {
      reject(withMetric(name, { ...reading, ...fields }), `${label} with ${description}`);
    }
  }
  reject(withMetric(name, { ...measured, attempted_at_unix_ms: 1000 }), `measured ${name} with attempt time`);
  reject(withMetric(name, { ...measured, reason: "timeout" }), `measured ${name} with reason`);
  reject(withMetric(name, { ...failed, observed_at_unix_ms: 1000 }), `unavailable ${name} with observation time`);
  reject(withMetric(name, { ...failed, value: measured.value }), `unavailable ${name} with a value`);
  reject(withMetric(name, { ...failed, reason: "system_default" }), `unavailable ${name} with a legacy reason`);
  reject(withMetric(name, { ...failed, reason: null }), `unavailable ${name} with a null reason`);
}

const windows = legacySchema.oneOf.find((branch) => branch.properties.platform.const === "windows");
const legacy = {
  version: 1,
  platform: "windows",
  agent_version: "0.1.0",
  metrics: Object.fromEntries(Object.entries(windows.properties.metrics.properties).map(([name, metric]) => {
    const { unit } = metric.oneOf.find((branch) => branch.properties.status.const === "unsupported").properties;
    return [name, { status: "unsupported", unit: unit.const, source: null }];
  })),
};
assert.ok(validateLegacy(legacy), "legacy schema rejected its synthetic Windows snapshot");
reject(legacy, "legacy snapshot");
reject(fixture, "NVIDIA report in the legacy schema", validateLegacy);
for (const [legacySlot, reading] of [["temperature", fixture.metrics.temperature], ["gpu_power", fixture.metrics.power]]) {
  reject({ ...legacy, metrics: { ...legacy.metrics, [legacySlot]: reading } },
    `NVIDIA reading in the legacy ${legacySlot} slot`, validateLegacy);
}

process.stdout.write(`NVIDIA schema validated synthetic reports and rejected ${negativeCount} negative controls.\n`);
