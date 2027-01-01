import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { clock } from '../../src/age.ts';
import type { components } from '../../src/api.d.ts';
import { details, type Details } from '../../src/details.ts';

type Devices = components['schemas']['Devices'];
type Device = components['schemas']['Device'];
type Metric = components['schemas']['Metric'];
type Change = (device: Device) => void;

// The hub compares its own answer with the same file.
const file = new URL('../../../crates/hub/tests/fixtures/devices.json', import.meta.url);
const read = (): Devices => JSON.parse(readFileSync(file, 'utf8'));
const NOW = read().now_ms;
const [MAC, PC, OFF, PAUSED] = [0, 1, 2, 3];

function of(index: number, change: Change = () => {}, later = 0, isKnown = true, isOld = false): Details {
  const all = read();
  change(all.devices[index]!);
  return details(all.devices[index]!, all, NOW + later, isKnown, isOld, false);
}
const facts = ({ hardware }: Details): string[] =>
  hardware.map(({ label, value, source }) => `${label} | ${value} | ${source}`);
const bars = ({ groups }: Details): string[] => groups.flatMap(({ title, bars }) => [
  title, ...bars.map(({ label, value, unit, percent }) => `${label} ${value} ${unit} ${percent.toFixed(1)}`),
]);
const lists = ({ readings }: Details): string[] => readings.flatMap(({ title, all }) => [
  title, ...all.map(({ label, value, how, age }) => `${label} | ${value} | ${how} | ${age}`),
]);

test('the details of a PC with two GPUs', () => {
  const pc = of(PC);
  assert.deepEqual(pc.name, { text: 'Example PC', number: '' });
  assert.deepEqual(pc.state, { sign: 'online', word: 'online' });
  assert.equal(pc.seen, 'The newest reading came 0.8 s ago.');
  assert.deepEqual(facts(pc), [
    'Model | — | not known', 'Processor | Example CPU | from Windows',
    'GPU | Example GPU | from the Windows graphics driver', 'GPU | — | not known', 'RAM | 32 GB | from Windows',
    // Windows 11 calls itself 10.0 too, and everybody would read that as Windows 10.
    'System | Windows, build 22000 | from Windows', 'Agent | 0.1.0 | ', 'Hub | 0.1.0 | ',
  ]);
  assert.deepEqual(bars(pc), [
    'The whole machine', 'CPU 93%  93.5', 'RAM 16.0 of 32 GB 50.0',
    'Example GPU', 'GPU 98%  98.7', 'VRAM 5.0 of 8 GB 62.5',
    'GPU', 'GPU 0%  0.0',
  ]);
  assert.equal(pc.power, '186 W est.');
  assert.deepEqual(pc.parts, [
    { label: 'Graphics card', value: '120 W', how: 'measured, NVIDIA driver', kind: 'power' },
    { label: 'Processor', value: '65.4 W', how: 'estimate, Windows counters', kind: 'power' },
    { label: 'Page file', value: '0 GB', how: 'measured, Windows', kind: 'page_file' },
  ]);
  assert.equal(pc.count, 21);
  assert.deepEqual(lists(pc), [
    'The whole machine',
    'CPU usage | 93.46% | measured, Windows counters | 0.8 s old',
    'CPU cores | 8 | measured, Windows | fixed',
    'Logical processors | 16 | measured, Windows | fixed',
    'Power of the CPU cores | — | in a moment, Windows counters | 0.8 s old',
    'Power of the processor | 65.43 W | estimate, Windows counters | 0.8 s old',
    'RAM that Windows can use | 32.00 GB | measured, Windows | fixed',
    'RAM in use | 16.00 GB | measured, Windows | 0.8 s old',
    'Page file in use | 0 GB | measured, Windows | 0.8 s old',
    'Number of GPUs | 2 | measured, Windows graphics driver | fixed',
    'Time since the last restart | 2 h 0 min | measured, Windows | 0.8 s old',
    'Example GPU',
    'Usage of the busiest part | 98.7% | measured, Windows counters | 0.8 s old',
    'VRAM | 8.00 GB | measured, Windows graphics driver | fixed',
    'VRAM in use | 5.00 GB | measured, Windows counters | 0.8 s old',
    'Temperature | 65.7 °C | measured, Windows graphics driver | 0.8 s old',
    'Fan | 1,200 rpm | measured, Windows graphics driver | 0.8 s old',
    'Power of the card | 120.13 W | measured, NVIDIA driver | 1.8 s old',
    'GPU',
    'Usage of the busiest part | 0% | measured, Windows counters | 0.8 s old',
    'VRAM | 0 GB | measured, Windows graphics driver | fixed',
    'VRAM in use | 0 GB | measured, Windows counters | 0.8 s old',
    'Temperature | — | none here, Windows graphics driver | 0.8 s old',
    'Fan | — | none here, Windows graphics driver | 0.8 s old',
  ]);
});

test('the details of a Mac', () => {
  const mac = of(MAC);
  assert.deepEqual(facts(mac), [
    'Model | Example Mac | from macOS', 'Processor | Example Chip | from macOS', 'GPU | Example GPU | from macOS',
    'RAM | 48 GB | from macOS', 'System | macOS 27.0 | from macOS', 'Agent | 0.1.0 | ', 'Hub | 0.1.0 | ',
  ]);
  assert.deepEqual(bars(mac), [
    'The whole machine', 'CPU 12%  12.3', 'RAM 30.0 of 48 GB 62.5', 'Example GPU', 'GPU 100%  100.0',
  ].map((line) => line.replace('12.3', (12.35).toFixed(1))));
  assert.equal(mac.groups[0]!.bars[1]!.isEstimated, true);
  assert.equal(mac.power, '18.5 W');
  assert.deepEqual(mac.parts.map(({ label, value }) => [label, value]), [
    ['Whole Mac', '18.5 W'], ['Of that the chip with its memory', '9.3 W'], ['Swap', '0 GB'],
  ]);
  assert.equal(mac.count, 20);
  const all = lists(mac);
  for (const line of [
    'Thermal state | hot | measured, macOS | 0.6 s old', 'Memory pressure | raised | measured, macOS | 0.6 s old',
    // This is a setting and no hardware.
    'Memory limit for the GPU | — | not set, so macOS decides, macOS | setting', 'RAM in use | 30.00 GB | estimate, macOS | 0.6 s old',
    'Fastest fan | — | none here, Mac hardware controller | 0.6 s old',
    'Time switched on | 100% | measured, Apple chip counters | 0.6 s old',
    'Installed RAM | 48.00 GB | measured, macOS | fixed',
  ]) assert.ok(all.includes(line), line);
});

test('every metric of the table has a name in words', () => {
  const table = readFileSync(new URL('../../../crates/proto/src/v2/table.rs', import.meta.url), 'utf8');
  const names = [...table.matchAll(/^ {8}(\w+): (?:f64|u64) => /gm)].map(([, name]) => name!);
  assert.equal(names.length, 28);
  const { readings } = of(MAC, ({ metrics, gpus }) => {
    for (const name of names) {
      const metric = { status: 'measured', value: 1, unit: 'count', source: 'macos_smc', age_ms: 0 };
      metrics[name] = metric;
      gpus[0]!.metrics[name] = metric;
    }
  });
  for (const { all } of readings) {
    assert.equal(all.length, names.length);
    for (const { id, label } of all) assert.ok(label !== id && !label.includes('_'), id);
  }
});

test('what a newer agent sends is there with its own words', () => {
  const { readings, count } = of(PC, ({ metrics }) => {
    metrics.future_metric = { status: 'guessed', value: 7.123, unit: 'parsecs', source: 'future_source', age_ms: 100 };
    metrics['constructor'] =
      { status: 'unavailable', reason: 'future_reason', unit: 'watts', source: 'windows_new', age_ms: 200 };
    metrics.thermal_state = { status: 'measured', value: 9, unit: 'level', source: 'windows_new' };
    metrics.future_level = { status: 'measured', value: 1, unit: 'level', source: 'windows_new' };
  });
  assert.equal(count, 25);
  assert.deepEqual(readings[0]!.all.slice(-3).map(({ label, value, how, age }) => [label, value, how, age]), [
    ['future_metric', '7.12 parsecs', 'guessed, future_source', '0.1 s old'],
    ['constructor', '—', 'future_reason, Windows', '0.2 s old'],
    ['future_level', 'level 1', 'measured, Windows', 'fixed'],
  ]);
});

test('small and large values of the list are exact', () => {
  const value = (unit: string, value: number): string => of(PC, ({ metrics }) => {
    metrics.cpu_usage = { status: 'measured', value, unit, source: 'windows_pdh', age_ms: 0 } satisfies Metric;
  }).readings[0]!.all[0]!.value;
  const cases: [string, number, string][] = [
    ['percent', 0.004, '0%'], ['percent', 99.99, '99.99%'], ['bytes', 3 * 2 ** 20, '3 MB'], ['bytes', 1, '<1 MB'],
    ['bytes', 0, '0 GB'], ['bytes', 1234.5 * 2 ** 30, '1,234.50 GB'], ['watts', 0, '0 W'], ['celsius', 51, '51 °C'],
    ['rpm', 12_000, '12,000 rpm'], ['count', 1_024, '1,024'], ['seconds', 59, '0 min'],
  ];
  for (const [unit, number, text] of cases) assert.equal(value(unit, number), text);
});

test('two GPUs with the same name have a number everywhere', () => {
  const pc = of(PC, ({ gpus }) => { gpus[0]!.name = { ...gpus[1]!.name! }; });
  assert.deepEqual(pc.groups.map(({ title }) => title), ['The whole machine', 'Example GPU (2)', 'Example GPU (1)']);
  assert.deepEqual(pc.readings.map(({ title }) => title), ['The whole machine', 'Example GPU (2)', 'Example GPU (1)']);
});

test('a silent machine keeps its hardware, and nothing old looks new', () => {
  const seen = clock(read().devices[OFF]!.last_seen_ms!, NOW);
  const off = of(OFF);
  assert.equal(off.seen, `Last seen ${seen}, 53 min ago.`);
  assert.equal(facts(off).length, 7);
  assert.deepEqual(bars(off), ['The whole machine', 'CPU —  0.0', 'RAM — of 48 GB 0.0', 'Example GPU', 'GPU —  0.0']);
  assert.equal(off.power, '—');
  assert.deepEqual(off.parts, []);
  assert.equal(off.count, 6);
  assert.equal(of(PAUSED).state.word, 'paused');
  // The hub is gone, and the last answer still has all values.
  const gone = of(MAC, undefined, 61_000, false);
  assert.deepEqual(gone.state, { sign: 'unknown', word: 'not known' });
  assert.match(gone.seen, /^Last seen .*, 1 min ago\.$/);
  assert.deepEqual(bars(gone), bars(off));
  assert.deepEqual([gone.power, gone.parts, gone.count], ['—', [], 6]);
  assert.doesNotMatch(lists(gone).join(), / old/);
  assert.equal(of(PC, (device) => { device.state = 'stale'; }).isDimmed, true);
});

test('while the hub is silent, the details say so', () => {
  assert.equal(of(PC).silence, '');
  assert.equal(of(PC, undefined, 9_000, true, true).silence, 'The hub is silent. These are its last values.');
  // Then there are none any more.
  assert.equal(of(PC, undefined, 61_000, false, false).silence, '');
});

test('a machine that never sent anything', () => {
  const never = of(OFF, (device) => {
    Object.assign(device, {
      state: 'offline', last_seen_ms: null, agent_version: null, platform: null, metrics: {}, gpus: [], main_gpu: null,
      facts: { os_version: null, model: null, cpu_name: null, form_factor: null },
    });
  });
  assert.deepEqual(facts(never).map((line) => line.split(' | ').slice(1).join(' ')),
    [...Array(6).fill('— not known'), '0.1.0 ']);
  // Without a button that opens nothing.
  assert.equal(never.count, 0);
  assert.deepEqual(never.readings, []);
});

test('a reading that fails says why beside its bar', () => {
  const pc = of(PC, ({ metrics, gpus }) => {
    const { unit, source, age_ms } = metrics.memory_used!;
    metrics.memory_used = { status: 'unavailable', reason: 'read_failed', unit, source, age_ms };
    delete gpus[1]!.metrics.busiest_engine_usage;
    metrics.gpu_count!.value = 0;
  });
  const why = pc.groups.slice(0, 2).map(({ bars }) => bars.map((bar) => bar.why));
  assert.deepEqual(why, [['', 'read failed'], ['not measured', '']]);
  const none = of(PC, (device) => { device.gpus = []; device.metrics.gpu_count!.value = 0; });
  assert.ok(facts(none).includes('GPU | none | from the Windows graphics driver'));
});

test('without its size the RAM is no percent', () => {
  const { unit, source } = read().devices[PC]!.metrics.memory_total!;
  const totals: [Metric | undefined, string][] = [
    [undefined, 'RAM 16.0 GB 0.0'],
    [{ status: 'unavailable', reason: 'read_failed', unit, source }, 'RAM 16.0 GB 0.0'],
    [{ status: 'measured', value: 0, unit, source }, 'RAM 16.0 of 0 GB 0.0'],
  ];
  for (const [total, text] of totals) {
    const pc = of(PC, ({ metrics }) => {
      if (total) metrics.memory_total = total;
      else delete metrics.memory_total;
    });
    assert.equal(bars(pc)[2], text);
  }
  // More than there is, because the two readings have different times.
  const full = of(PC, ({ metrics }) => { metrics.memory_used!.value = 40 * 2 ** 30; });
  assert.equal(bars(full)[2], 'RAM 40.0 of 32 GB 100.0');
});

test('each age goes on between two events', () => {
  const pc = of(PC, undefined, 3_000);
  const ages = pc.readings.flatMap(({ all }) => all.map(({ age }) => age));
  assert.deepEqual([...new Set(ages)].sort(), ['3.8 s old', '4.8 s old', 'fixed']);
  assert.equal(pc.seen, 'The newest reading came 3.8 s ago.');
});

test('nothing in the details turns the text around', () => {
  const BAD = '\u202eA\u200bB\u2066';
  const pc = of(PC, (device) => {
    for (const name of ['model', 'cpu_name', 'os_version'] as const) {
      device.facts[name] = { value: BAD, source: `windows_${BAD}` };
    }
    device.agent_version = BAD;
    device.gpus[0]!.name = { value: BAD, source: BAD };
    device.metrics[BAD] = { status: BAD, value: 1, unit: BAD, source: BAD, age_ms: 0 };
  });
  assert.doesNotMatch(JSON.stringify({ ...pc, readings: pc.readings.map(({ all }) =>
    all.map(({ id, ...shown }) => shown)) }), /[\u202e\u200b\u2066]/);
  assert.deepEqual(facts(pc).filter((line) => line.includes('AB')).length, 5);
});

test('a problem of the machine is there as on its card', () => {
  assert.deepEqual(of(MAC).problems, []);
  assert.deepEqual(of(PC).problems, ['Clock wrong by over a minute. The readings are right.']);
  const old: Change = (device) => { device.problems = ['unsupported_version']; };
  assert.deepEqual(of(OFF, old).problems,
    ['Its agent does not fit this hub. Install the same build on both, the hub first.']);
  assert.match(of(OFF, old).seen, /^Last reading /);
  assert.deepEqual(of(OFF, old, 61_000, false).problems, []);
});

test('the version of Windows', () => {
  const system = (value: string) => facts(of(PC, ({ facts }) => { facts.os_version!.value = value; }))
    .find((line) => line.startsWith('System'))!.split(' | ')[1];
  assert.equal(system('10.0.26100'), 'Windows, build 26100');
  assert.equal(system('10.0.19045'), 'Windows, build 19045');
  assert.equal(system('future'), 'Windows future');
});

test('without a sum of the watts the details show the parts that there are', () => {
  const pc = of(PC, (device) => { device.power = null; });
  assert.equal(pc.power, '—, not measured');
  assert.equal(pc.parts.length, 3);
});
