// Validate the frozen format 2 examples against the exported schema. Pipe the schema in:
// cargo run --locked -q -p t3th3r-proto --example schema_v2 | node scripts/check_snapshot_v2_schema.cjs
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const Ajv2020 = require("ajv/dist/2020");

const schema = JSON.parse(readFileSync(0, "utf8"));
// These formats only name the Rust type.
const formats = { int32: true, int64: true, double: true };
const validate = new Ajv2020({ strict: true, formats }).compile(schema);

const [macos, windows] = ["macos", "windows"].map((platform) => {
  const path = join(__dirname, "..", "crates", "proto", "tests", "fixtures", `snapshot-v2-${platform}.json`);
  const example = JSON.parse(readFileSync(path, "utf8"));
  assert.ok(validate(example), `${platform} example does not conform to schema`);
  return example;
});

const accepted = [
  ["an unknown field", macos, (s) => { s.metrics.future = s.future = { nested: true }; }],
  ["an unknown source", macos, (s) => { s.metrics.cpu_usage.source = "future"; }],
  ["an unknown reason", macos, (s) => { s.metrics.gpu_wired_limit.reason = "future"; }],
  ["an unknown form factor", macos, (s) => { s.device.form_factor.value = "future"; }],
  ["no metrics and no GPU", windows, (s) => { s.metrics = {}; s.gpus = []; }],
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
];
for (const [controls, expected] of [[accepted, true], [rejected, false]]) {
  for (const [label, example, mutate] of controls) {
    const candidate = structuredClone(example);
    mutate(candidate);
    assert.equal(validate(candidate), expected, `schema decides wrongly on ${label}`);
  }
}
process.stdout.write(`Format 2 schema validated 2 examples, ${accepted.length} additions and ${rejected.length} negative controls.\n`);
