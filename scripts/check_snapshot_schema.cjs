// Validate a native snapshot, the frozen examples and the synthetic accuracy samples against the
// schema that the agent prints, and the frozen answers of the hub against docs/openapi.json. Do not
// print snapshot data.
//
// Within format 2 readers accept additions, so the schema leaves the known sources, reasons and
// limits open. crates/proto/tests/v2.rs checks those, and crates/agent/tests/cli.rs checks them on
// a native snapshot.
const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const Ajv2020 = require("ajv/dist/2020");

const root = join(__dirname, "..");
const executable = join(root, "target", "debug", process.platform === "win32" ? "t3th3r.exe" : "t3th3r");

// The readings of the M1 accuracy check. An accuracy capture has one combined reading for all GPUs.
const gateMetrics = {
  macos: { machine: ["cpu_usage", "memory_total", "memory_used", "swap_used"], gpu: [] },
  windows: {
    machine: ["cpu_usage", "cpu_logical_cores", "uptime", "memory_total", "memory_used"],
    gpu: ["busiest_engine_usage", "vram_used", "vram_total"],
  },
  linux: { machine: [], gpu: [] },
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
// These formats only name the Rust type.
const formats = { int32: true, int64: true, double: true };
const validate = new Ajv2020({ strict: true, formats }).compile(schema);
const isHosted = process.env.GITHUB_ACTIONS === "true";
// GitHub's runners have no model server. Anywhere else this could ask a real one.
const native = readJson(["agent", "--once", "--json", ...(isHosted ? ["--servers"] : [])]);
assert.ok(validate(native), "native snapshot does not conform to schema");
assert.equal(native.servers?.status, isHosted ? "measured" : undefined);

const [macos, windows] = ["macos", "windows"].map((platform) => {
  const path = join(root, "crates", "proto", "tests", "fixtures", `snapshot-v2-${platform}.json`);
  const example = JSON.parse(readFileSync(path, "utf8"));
  assert.ok(validate(example), `${platform} example does not conform to schema`);
  return example;
});

const path = join(root, "crates", "proto", "tests", "fixtures", "programs-v2.json");
const [listed, notListed] = JSON.parse(readFileSync(path, "utf8"));
assert.ok(validate(listed), "example with a list of programs does not conform to schema");
assert.ok(validate(notListed), "example without a list of programs does not conform to schema");

const serversPath = join(root, "crates", "proto", "tests", "fixtures", "servers-v2.json");
const [asked, notAsked] = JSON.parse(readFileSync(serversPath, "utf8"));
assert.ok(validate(asked), "example with a list of model servers does not conform to schema");
assert.ok(validate(notAsked), "example without a list of model servers does not conform to schema");

for (const example of [macos, windows]) {
  const { platform } = example;
  const path = join(root, "tests", "fixtures", "m1-accuracy", `${platform}-synthetic.json`);
  const fixture = JSON.parse(readFileSync(path, "utf8"));
  assert.equal(fixture.version, 4, "expected M1 comparison format v4");
  assert.equal(fixture.platform, platform);
  assert.equal(fixture.evidence, "synthetic");
  assert.ok(fixture.samples.length > 0, `missing synthetic ${platform} samples`);
  const { machine, gpu } = gateMetrics[platform];
  const known = { ...example.metrics, ...example.gpus[0].metrics };
  for (const [index, sample] of fixture.samples.entries()) {
    const required = [...machine, ...gpu].sort();
    assert.deepEqual(Object.keys(sample.agent).sort(), required, "missing or unexpected agent metric");
    assert.deepEqual(Object.keys(sample.reference).sort(), required, "missing or unexpected reference metric");
    // The schema leaves these open. The examples follow the table in the Rust code.
    for (const name of required) {
      for (const field of ["status", "unit", "source"]) {
        assert.equal(sample.agent[name][field], known[name][field], `unexpected ${field} of ${name}`);
      }
    }
    const pick = (names) => Object.fromEntries(names.map((name) => [name, sample.agent[name]]));
    const snapshot = {
      ...example,
      metrics: pick(machine),
      gpus: gpu.length > 0 ? [{ ...example.gpus[0], metrics: pick(gpu) }] : [],
    };
    assert.ok(validate(snapshot), `synthetic ${platform} accuracy sample ${index + 1} does not conform to schema`);
  }
}

const accepted = [
  ["an unknown field", macos, (s) => { s.metrics.future = s.future = { nested: true }; }],
  ["an unknown source", macos, (s) => { s.metrics.cpu_usage.source = "future"; }],
  ["an unknown reason", macos, (s) => { s.metrics.gpu_wired_limit.reason = "future"; }],
  ["an unknown form factor", macos, (s) => { s.device.form_factor.value = "future"; }],
  ["no metrics and no GPU", windows, (s) => { s.metrics = {}; s.gpus = []; }],
  ["an unknown source of the programs", listed, (s) => { s.programs.source = "future"; }],
  ["an unknown scope of the programs", listed, (s) => { s.programs.scope = "future"; }],
  ["an unknown reason for no programs", notListed, (s) => { s.programs.reason = "future"; }],
  ["an unknown field of a program", listed, (s) => { s.programs.by_cpu[0].future = 1; }],
  ["an empty list of programs", listed, (s) => { s.programs.by_cpu = []; }],
  ["an unknown kind of model server", asked, (s) => { s.servers.list[0].kind = "future"; }],
  ["an unknown state of a model server", asked, (s) => { s.servers.list[0].state = "future"; }],
  ["an unknown reason for no model servers", notAsked, (s) => { s.servers.reason = "future"; }],
  ["an unknown field of a model server", asked, (s) => { s.servers.list[0].future = 1; }],
  ["an unknown field of a model", asked, (s) => { s.servers.list[0].models[0].future = 1; }],
  ["an empty list of model servers", asked, (s) => { s.servers.list = []; }],
  ["a model server that says nothing about itself", asked, (s) => {
    for (const field of ["version", "on_disk", "observed_at_unix_ms"]) delete s.servers.list[0][field];
  }],
];
const rejected = [
  ["another version", macos, (s) => { s.version = 3; }],
  ["an unknown platform", macos, (s) => { s.platform = "future"; }],
  ["an unknown unit", macos, (s) => { s.metrics.cpu_usage.unit = "future"; }],
  ["an unknown status", macos, (s) => { s.metrics.cpu_usage.status = "future"; }],
  ["the old unsupported status", macos, (s) => { s.metrics.cpu_usage = { status: "unsupported", unit: "percent", source: null }; }],
  ["an unavailable metric without a reason", macos, (s) => { delete s.metrics.gpu_wired_limit.reason; }],
  ["an unavailable GPU metric without a reason", windows, (s) => { delete s.gpus[1].metrics.fan_speed.reason; }],
  ["a reading without a value", macos, (s) => { delete s.metrics.cpu_usage.value; }],
  ["a fraction of a byte", macos, (s) => { s.metrics.memory_used.value = 0.5; }],
  ["an absent metric as null", macos, (s) => { s.metrics.cpu_usage = null; }],
  ["a window start as null", macos, (s) => { s.metrics.uptime.window_start_unix_ms = null; }],
  ["65 GPUs", macos, (s) => { s.gpus = Array(65).fill(s.gpus[0]); }],
  ["a missing device fact", windows, (s) => { delete s.device.model; }],
  ["programs as null", macos, (s) => { s.programs = null; }],
  ["an unknown status of the programs", listed, (s) => { s.programs.status = "future"; }],
  ["programs without a status", listed, (s) => { delete s.programs.status; }],
  ["programs without a scope", listed, (s) => { delete s.programs.scope; }],
  ["programs without a window", listed, (s) => { delete s.programs.window_start_unix_ms; }],
  ["programs without the list by memory", listed, (s) => { delete s.programs.by_memory; }],
  ["no programs without a reason", notListed, (s) => { delete s.programs.reason; }],
  ["six programs", listed, (s) => { s.programs.by_cpu = Array(6).fill(s.programs.by_cpu[0]); }],
  ["a program without a name", listed, (s) => { delete s.programs.by_cpu[0].name; }],
  ["the CPU usage of a program as null", listed, (s) => { s.programs.by_cpu[0].cpu_percent = null; }],
  ["the memory of a program as a text", listed, (s) => { s.programs.by_memory[0].memory_bytes = "1"; }],
  ["model servers as null", macos, (s) => { s.servers = null; }],
  ["an unknown status of the model servers", asked, (s) => { s.servers.status = "future"; }],
  ["model servers without a status", asked, (s) => { delete s.servers.status; }],
  ["model servers without a list", asked, (s) => { delete s.servers.list; }],
  ["no model servers without a reason", notAsked, (s) => { delete s.servers.reason; }],
  ["17 model servers", asked, (s) => { s.servers.list = Array(17).fill(s.servers.list[0]); }],
  ["33 models in one server", asked, (s) => { s.servers.list[0].models = Array(33).fill(s.servers.list[0].models[0]); }],
  ["a model server without a port", asked, (s) => { delete s.servers.list[0].port; }],
  ["the port of a model server as a text", asked, (s) => { s.servers.list[0].port = "11434"; }],
  ["whether somebody added a model server as a text", asked, (s) => { s.servers.list[0].is_added = "true"; }],
  ...["is_added", "version", "on_disk", "observed_at_unix_ms"].map((field) => (
    [`${field} of a model server as null`, asked, (s) => { s.servers.list[0][field] = null; }])),
  ["a model without a name", asked, (s) => { delete s.servers.list[0].models[0].name; }],
  ["the memory of a model as a text", asked, (s) => { s.servers.list[0].models[0].memory_bytes = "1"; }],
  ...["memory_bytes", "context"].map((field) => (
    [`${field} of a model as null`, asked, (s) => { s.servers.list[0].models[0][field] = null; }])),
];
for (const [controls, expected] of [[accepted, true], [rejected, false]]) {
  for (const [label, example, mutate] of controls) {
    const candidate = structuredClone(example);
    mutate(candidate);
    assert.equal(validate(candidate), expected, `schema decides wrongly on ${label}`);
  }
}

process.stdout.write("Snapshot schema validated native JSON, 6 examples, synthetic accuracy samples, "
  + `${accepted.length} additions and ${rejected.length} negative controls.\n`);

// The hub gives exactly the frozen answers, and Rust tests make sure of that.
const api = JSON.parse(readFileSync(join(root, "docs", "openapi.json"), "utf8"));
const $defs = JSON.parse(JSON.stringify(api.components.schemas).replaceAll("#/components/schemas/", "#/$defs/"));
for (const [name, type] of Object.entries($defs)) {
  assert.equal(type.type, "object", `${name} is no object`);
  for (const [field, { type: kind, $ref, oneOf }] of Object.entries(type.properties)) {
    assert.ok(kind || $ref || oneOf, `${name}.${field} can be anything`);
  }
  // A reader accepts a field that the file does not name. Here it would be a mistake in the file.
  type.additionalProperties = false;
}
const answers = new Ajv2020({ strict: true, allowUnionTypes: true, formats });
const [validDevices, validDevice, validHistory, validUsage] = ["Devices", "OneDevice", "History", "Usage"].map((name) =>
  answers.compile({ $ref: `#/$defs/${name}`, $defs }));
const [devices, hard, history, usage] = ["devices", "devices-hard", "history", "usage"].map((name) =>
  JSON.parse(readFileSync(join(root, "crates", "hub", "tests", "fixtures", `${name}.json`), "utf8")));
assert.ok(validDevices(devices), "devices.json does not conform to docs/openapi.json");
assert.ok(validDevices(hard), "devices-hard.json does not conform to docs/openapi.json");
for (const device of devices.devices) {
  assert.ok(validDevice({ now_ms: devices.now_ms, device }), "one device does not conform to docs/openapi.json");
}
assert.ok(validHistory(history), "history.json does not conform to docs/openapi.json");
assert.ok(validUsage(usage), "usage.json does not conform to docs/openapi.json");
const mistakes = [
  ["a field that is not in the file", (d) => { d.devices[0].future = 1; }],
  ["a field of a reading that is not in the file", (d) => { d.devices[0].metrics.cpu_usage.future = 1; }],
  ["a missing field", (d) => { delete d.devices[0].main_gpu; }],
  ["a missing sum", (d) => { delete d.totals.vram; }],
  ["a reading without a status", (d) => { delete d.devices[0].metrics.cpu_usage.status; }],
  ["a text as a value", (d) => { d.devices[0].metrics.cpu_usage.value = "12.35"; }],
  ["a text as watts", (d) => { d.devices[0].power.value = "18.5"; }],
  ["a text as a sum", (d) => { d.totals.memory.value = "1"; }],
  ["energy without its time", (d) => { delete d.devices[0].energy_today.covered_ms; }],
  ["a sum without the energy", (d) => { delete d.totals.energy_today; }],
  ["a text as energy", (d) => { d.devices[0].energy_today.value = "51.25"; }],
  ["an answer without the price", (d) => { delete d.price; }],
  ["a text as the price", (d) => { d.price.cents_per_kwh = "20"; }],
  ["a price without its date", (d) => { delete d.price.from; }],
  ["an answer without alerts", (d) => { delete d.alerts; }],
  ["an alert without a time", (d) => { delete d.alerts[0].since_ms; }],
  ["an alert with a text", (d) => { d.alerts[0].text = "Example"; }],
  ["an age as null", (d) => { d.devices[0].metrics.memory_total.age_ms = null; }],
  ["a machine without programs", (d) => { delete d.devices[2].programs; }],
  ["programs without an age", (d) => { delete d.devices[0].programs.age_ms; }],
  ["programs without the list by memory", (d) => { delete d.devices[1].programs.by_memory; }],
  ["a reason as null", (d) => { d.devices[0].programs.reason = null; }],
  ["a scope as null", (d) => { d.devices[1].programs.scope = null; }],
  ["a window as null", (d) => { d.devices[1].programs.window_ms = null; }],
  ["a program with its path", (d) => { d.devices[0].programs.by_cpu[0].path = "/Example"; }],
  ["a program without a name", (d) => { delete d.devices[0].programs.by_cpu[0].name; }],
  ["a text as the memory of a program", (d) => { d.devices[0].programs.by_cpu[0].memory_bytes = "1"; }],
  ["six programs", (d) => { d.devices[0].programs.by_cpu = Array(6).fill(d.devices[0].programs.by_cpu[0]); }],
  ["a machine without model servers", (d) => { delete d.devices[2].servers; }],
  ["sums without the model servers", (d) => { delete d.totals.servers; }],
  ["the sum of the model servers as null", (d) => { d.totals.servers = null; }],
  ["model servers without their sum", (d) => { delete d.devices[0].servers.sum; }],
  ["17 model servers", (d) => { d.devices[0].servers.list = Array(17).fill(d.devices[0].servers.list[0]); }],
  ["a model server without models", (d) => { delete d.devices[0].servers.list[0].models; }],
  ["33 models", (d) => { d.devices[0].servers.list[0].models = Array(33).fill(d.devices[0].servers.list[0].models[0]); }],
  ["the version of a model server as null", (d) => { d.devices[0].servers.list[0].version = null; }],
  ["a model with its path", (d) => { d.devices[0].servers.list[0].models[0].path = "/Example"; }],
  ["the port of an alert as a text", (d) => { d.alerts[0].ports = ["8080"]; }],
];
const mistakesOfHistory = [
  ["a field that is not in the file", (h) => { h.future = 1; }],
  ["a field of a series that is not in the file", (h) => { h.series[0].future = 1; }],
  ["a field of a break that is not in the file", (h) => { h.breaks[0].future = 1; }],
  ["a series without a GPU field", (h) => { delete h.series[0].gpu; }],
  ["a series without pieces", (h) => { delete h.series[0].pieces; }],
  ["a scope as null", (h) => { h.series[1].scope = null; }],
  ["a break without a length", (h) => { delete h.breaks[0].ms; }],
  ["an empty piece", (h) => { h.series[0].pieces[0] = []; }],
  ["a point without a value", (h) => { h.series[0].pieces[0][0] = [1]; }],
  ["a point with five numbers", (h) => { h.series[0].pieces[0][0] = [1, 2, 3, 4, 5]; }],
  ["a text in a point", (h) => { h.series[0].pieces[0][0][1] = "2"; }],
];
const mistakesOfUsage = [
  ["a field that is not in the file", (u) => { u.future = 1; }],
  ["the name of a model", (u) => { u.days[3].claude_code.model = "example-model-1"; }],
  ["a year without today", (u) => { delete u.today; }],
  ["a year that does not say whether it is exact", (u) => { delete u.is_exact; }],
  ["a source without a state", (u) => { delete u.sources[0].state; }],
  ["a source that does not say when it began", (u) => { delete u.sources[2].since; }],
  ["a machine without its last reading", (u) => { delete u.sources[0].machines[0].read_ms; }],
  ["a problem as null", (u) => { u.sources[0].machines[0].problem = null; }],
  ["a day without tokens", (u) => { delete u.days[0].tokens; }],
  ["the tokens of a day as null", (u) => { u.days[0].tokens = null; }],
  ["a source as null", (u) => { u.days[0].claude_code = null; }],
  ["a step as null", (u) => { u.days[4].level = null; }],
  ["a fifth step", (u) => { u.days[0].level = 5; }],
  ["a part as null", (u) => { u.days[0].codex.cached = null; }],
  ["a place as a number", (u) => { u.days[3].missing = [1]; }],
];
for (const [example, valid, controls] of [
  [devices, validDevices, mistakes],
  [history, validHistory, mistakesOfHistory],
  [usage, validUsage, mistakesOfUsage],
]) {
  for (const [label, mutate] of controls) {
    const candidate = structuredClone(example);
    mutate(candidate);
    assert.ok(!valid(candidate), `docs/openapi.json accepts ${label}`);
  }
}
const controls = mistakes.length + mistakesOfHistory.length + mistakesOfUsage.length;
process.stdout.write(`docs/openapi.json validated the 4 frozen answers of the hub and ${controls} negative controls.\n`);

const { platform } = native;
const { machine } = gateMetrics[platform];
for (const name of machine) {
  assert.ok(native.metrics[name], `${name} is missing`);
}
// Names, statuses and reasons only. A GPU key can be a PCI address, so give the position instead.
function coverage(label, metrics) {
  const states = Object.entries(metrics).map(([name, { status, reason }]) =>
    `${name}=${status}${reason ? `(${reason})` : ""}`);
  process.stdout.write(`Native ${platform} ${label}: ${states.join(" ") || "no readings"}\n`);
}
coverage("machine", native.metrics);
native.gpus.forEach((gpu, index) => coverage(`GPU ${index + 1}`, gpu.metrics));
if (isHosted) {
  for (const [name, allowed] of Object.entries(hostedStatuses[platform] ?? {})) {
    const { status } = native.metrics[name];
    assert.ok(allowed.includes(status), `${name} is ${status} on a hosted runner, expected ${allowed.join(" or ")}`);
  }
}
