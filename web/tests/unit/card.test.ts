import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { clock } from '../../src/age.ts';
import type { components } from '../../src/api.d.ts';
import { card, isCard, type Card, type Field } from '../../src/card.ts';

type Schemas = components['schemas'];
type Alert = Schemas['Alert'];
type Device = Schemas['Device'];
type Metric = Schemas['Metric'];

// The hub compares its own answer with the same file.
const file = new URL('../../../crates/hub/tests/fixtures/devices.json', import.meta.url);
const read = (): Schemas['Devices'] => JSON.parse(readFileSync(file, 'utf8'));
const { now_ms: NOW, alerts: ALERTS, price: PRICE } = read();
const GB = 2 ** 30;

type Change = (device: Device) => void;
const copy = (index: number, change: Change): Device => {
  const device = read().devices[index]!;
  change(device);
  return device;
};
const mac = (change: Change = () => {}): Device => copy(0, change);
const pc = (change: Change = () => {}): Device => copy(1, change);
const online = (device: Device, alerts: Alert[] = [], price = PRICE): Card =>
  card(device, { alerts, price }, NOW, true);

const field = (one: Card, kind: string): Field => {
  const found = one.fields.find((other) => other.kind === kind);
  assert.ok(found, `no field ${kind}`);
  return found;
};
const failed = (metric: Metric, reason: string): Metric => {
  const { unit, source, age_ms } = metric;
  return { status: 'unavailable', reason, unit, source, ...(age_ms === undefined ? {} : { age_ms }) };
};
/** Everything that a field says. */
const text = ({ value, unit, isEstimated, below }: Field): string =>
  [value, unit, isEstimated ? 'est.' : '', '|', below].filter(Boolean).join(' ');

const SOON = { text: 'not there yet, needs your model servers', isProblem: false };
const some = (kind: Field['kind'], label: string, more: Partial<Field>): Field => ({
  kind, label, value: '—', unit: '', isEstimated: false, bar: null, cost: '', below: '', tone: 'normal', note: '', ...more,
});
/** The six fields of a Mac without any reading. */
const empty: Field[] = [
  some('cpu', 'CPU', { bar: 0, tone: 'missing' }),
  some('gpu', 'GPU', { bar: 0, tone: 'missing' }),
  some('heat', 'Heat', { tone: 'missing' }),
  some('ram', 'RAM', { unit: 'of 48 GB', bar: 0, tone: 'missing' }),
  some('swap', 'Swap', { tone: 'missing' }),
  some('power', 'Power', { tone: 'missing' }),
];
/** What the main GPU of the PC says behind its percent. */
const FULL = [{ value: '5.0', unit: 'of 8 GB' }, { value: '65', unit: '°C' }];
const part = (label: string, value = '', isHigh = false, note = '') => ({ label, value, isHigh, note });

test('every machine of the frozen answer of the hub', () => {
  const cards = read().devices.map((device) => card(device, { alerts: ALERTS, price: PRICE }, NOW, true));
  const expected: Card[] = [
    {
      id: '00000000000000000000000000000001',
      name: { text: 'Example Mac', number: '' },
      picture: 'laptop',
      hardware: ['Example Chip, 12 CPU cores,', '20 GPU cores, 48 GB'],
      state: { sign: 'online', word: 'online' },
      isAlert: true,
      isDimmed: false,
      seen: 1800009999400,
      hasGpu: true,
      fields: [
        some('cpu', 'CPU', { value: '12%', bar: 12.35 }),
        some('gpu', 'GPU', { value: '100%', bar: 100, note: 'time active, not load' }),
        some('heat', 'Heat', { value: '51', unit: '°C', below: 'hot', tone: 'high' }),
        some('ram', 'RAM', { value: '30.0', unit: 'of 48 GB', bar: 62.5, below: '62% est., pressure raised' }),
        some('swap', 'Swap', { value: '0', unit: 'GB' }),
        some('power', 'Power', { value: '18.5', unit: 'W', cost: '0.37 ¢/h est.', below: 'whole machine' }),
      ],
      foot: [null, part('Up', '1 d 1 h')],
      more: null,
      bottom: SOON,
    },
    {
      id: '00000000000000000000000000000002',
      name: { text: 'Example PC', number: '' },
      picture: 'tower',
      hardware: ['8 CPU cores, 1 graphics card', 'with 8 GB, 32 GB'],
      state: { sign: 'online', word: 'online' },
      isAlert: false,
      isDimmed: false,
      seen: 1800009999200,
      hasGpu: true,
      fields: [
        some('cpu', 'CPU', { value: '93%', bar: 93.46, tone: 'high' }),
        some('gpu', 'GPU', { value: '98%', bar: 98.7 }),
        some('heat', 'Heat', { value: '65', unit: '°C', below: 'graphics card' }),
        some('ram', 'RAM', { value: '16.0', unit: 'of 32 GB', bar: (17179869184 * 100) / 34359734272, below: '50%' }),
        some('vram', 'VRAM', { value: '5.0', unit: 'of 8 GB', bar: 62.5, below: '62%' }),
        some('power', 'Power', {
          value: '186', unit: 'W', isEstimated: true, cost: '3.7 ¢/h est.', below: 'CPU and GPU',
        }),
      ],
      foot: [part('GPU fan', '1,200 rpm'), part('Up', '2 h 0 min')],
      more: { label: 'GPU', value: '0%', bar: 0, rest: [], isHigh: false },
      bottom: { text: 'Clock wrong by over a minute. The readings are right.', isProblem: true },
    },
    {
      id: '00000000000000000000000000000003',
      name: { text: 'Example Laptop', number: '' },
      picture: 'laptop',
      hardware: ['Example Chip, 12 CPU cores,', '20 GPU cores, 48 GB'],
      state: { sign: 'offline', word: 'offline' },
      isAlert: false,
      isDimmed: false,
      seen: 1800006800000,
      hasGpu: true,
      fields: empty,
      foot: [part('Last seen', clock(1800006800000, NOW)), part('Laptops may sleep, no alert')],
      more: null,
      bottom: SOON,
    },
    {
      id: '00000000000000000000000000000004',
      name: { text: 'Example Desktop', number: '' },
      picture: 'mini',
      hardware: ['Example Chip, 12 CPU cores,', '20 GPU cores, 48 GB'],
      state: { sign: 'paused', word: 'paused' },
      isAlert: false,
      isDimmed: false,
      seen: 1800009400000,
      hasGpu: true,
      fields: empty,
      foot: [part('Paused since', clock(1800009400000, NOW)), part('No alert in a pause')],
      more: null,
      bottom: SOON,
    },
  ];
  assert.equal(cards.length, expected.length);
  cards.forEach((one, index) => assert.deepEqual(one, expected[index]));
});

test('only a machine that has measured no GPU has no line for one', () => {
  const count = (change: Partial<Metric>) => online(pc((device) => {
    device.gpus = [];
    device.metrics.gpu_count = { ...device.metrics.gpu_count!, ...change };
  })).hasGpu;
  assert.equal(count({ value: 0 }), false);
  assert.equal(count({ value: undefined, status: 'unavailable', reason: 'read_failed' }), true);
  assert.equal(online(pc((device) => { device.metrics = {}; device.gpus = []; })).hasGpu, true);
});

test('a silent machine says whether that is normal', () => {
  const since_ms = NOW - 240_000;
  const alert: Alert = { kind: 'offline', device: read().devices[0]!.id, since_ms };
  const silent = part('silent since', clock(since_ms, NOW), true);
  const cases: [string | null, Alert[], ReturnType<typeof part> | null][] = [
    ['laptop', [], part('Laptops may sleep, no alert')],
    ['desktop', [], part('may sleep, no alert')],
    [null, [], null],
    ['wristwatch', [], null],
    // With an alert nobody may read "no alert".
    ['laptop', [alert], silent],
    ['desktop', [alert], silent],
    [null, [alert], silent],
    ['desktop', [{ ...alert, since_ms: null }], part('silent, beginning not known', '', true)],
    // The alert of another machine, and another alert of this one.
    ['desktop', [{ ...alert, device: 'other' }], part('may sleep, no alert')],
    ['desktop', [{ ...alert, kind: 'future_kind' }], part('may sleep, no alert')],
  ];
  for (const [form, alerts, expected] of cases) {
    const off = mac((device) => {
      device.state = 'offline';
      device.facts.form_factor = form === null ? null : { value: form, source: 'macos_ioregistry' };
    });
    const { foot, isAlert, state } = online(off, alerts);
    assert.deepEqual(foot[1], expected, `${form} with ${alerts.length}`);
    assert.equal(isAlert, alerts.some((one) => one.device === off.id));
    assert.deepEqual(state, { sign: 'offline', word: 'offline' });
  }
});

test('only a silent machine says that it may sleep', () => {
  for (const state of ['online', 'stale']) {
    for (const form of ['laptop', 'desktop']) {
      const one = mac((device) => {
        device.state = state;
        device.facts.form_factor!.value = form;
      });
      assert.deepEqual(online(one).foot, [null, part('Up', '1 d 1 h')]);
    }
  }
});

test('a stale machine keeps its values and says how old they are', () => {
  const stale = online(mac((device) => {
    device.state = 'stale';
    device.last_seen_ms = NOW - 22_400;
  }));
  assert.deepEqual(stale.state, { sign: 'stale', word: 'stale 22 s' });
  assert.equal(stale.isDimmed, true);
  assert.equal(field(stale, 'cpu').value, '12%');
});

test('a hub that does not know when a machine was there says no time', () => {
  const unseen = (state: string): Card => online(mac((device) => {
    device.state = state;
    device.last_seen_ms = null;
  }));
  assert.deepEqual(unseen('stale').state, { sign: 'stale', word: 'stale' });
  assert.deepEqual(unseen('paused').foot, [part('Paused'), part('No alert in a pause')]);
});

test('a machine without any reading is waiting, for example after a restart of the hub', () => {
  const waiting = copy(2, (device) => {
    device.state = 'stale';
  });
  const one = online(waiting);
  assert.deepEqual(one.state, { sign: 'stale', word: 'waiting' });
  assert.deepEqual(one.fields, empty);
  assert.deepEqual(one.foot, [part('Last seen', clock(1800006800000, NOW)), null]);
});

test('a machine that never sent anything', () => {
  const facts = { os_version: null, model: null, cpu_name: null, form_factor: null };
  for (const [state, word] of [['stale', 'waiting'], ['offline', 'offline']] as const) {
    const one = online(copy(2, (device) => {
      Object.assign(device, { state, facts, platform: null, metrics: {}, gpus: [], main_gpu: null });
      device.last_seen_ms = null;
    }));
    assert.equal(one.state.word, word);
    assert.equal(one.picture, 'box');
    assert.deepEqual(one.hardware, ['', '']);
    assert.deepEqual(one.foot, [part('never seen'), null]);
    assert.deepEqual(one.fields.map(text), ['— |', '— |', '— |', '— |', '— |', '— |']);
  }
});

test('without news from the hub nothing on a card looks alive', () => {
  const alerts = [...ALERTS, { kind: 'offline', device: '00000000000000000000000000000002', since_ms: NOW }];
  for (const device of read().devices) {
    const one = card(device, { alerts, price: PRICE }, NOW + 3_600_000, false);
    assert.deepEqual(one.state, { sign: 'unknown', word: 'not known' });
    assert.ok(one.fields.every(({ value, tone, below }) => value === '—' && tone === 'missing' && below === ''));
    assert.equal(one.isAlert, false);
    assert.equal(one.isDimmed, false);
    assert.equal(one.foot[0]?.label, 'Last seen');
    assert.equal(one.foot[1], null);
    assert.deepEqual(one.bottom, SOON);
    // The names and the hardware stay.
    assert.deepEqual(one.hardware, online(device).hardware);
    assert.match(field(one, 'ram').unit, /^of \d\d GB$/);
  }
  const { more } = card(pc(), { alerts: [], price: PRICE }, NOW, false);
  assert.deepEqual(more, { label: 'GPU', value: '—', bar: 0, rest: [], isHigh: false });
});

test('a machine with another version needs an update, and that is the first problem', () => {
  const one = online(copy(2, (device) => {
    device.problems = ['wrong_clock', 'unsupported_version'];
  }));
  assert.deepEqual(one.state, { sign: 'look', word: 'update needed' });
  assert.equal(one.foot[0]?.label, 'Last seen');
  assert.match(one.bottom.text, /^Its agent does not fit this hub/);
  assert.equal(one.bottom.isProblem, true);
});

test('the words of a newer hub are shown as they came', () => {
  const one = online(mac((device) => {
    device.state = 'future_state';
    device.problems = ['future_problem'];
    device.metrics.cpu_usage = failed(device.metrics.cpu_usage!, 'future_reason');
    device.power!.scope = 'future_scope';
  }), [{ kind: 'future_kind', device: mac().id, since_ms: null }]);
  assert.deepEqual(one.state, { sign: 'unknown', word: 'future_state' });
  assert.deepEqual(one.bottom, { text: 'future_problem', isProblem: true });
  assert.equal(text(field(one, 'cpu')), '— | future_reason');
  assert.equal(text(field(one, 'power')), '18.5 W | future_scope');
  assert.equal(one.isAlert, true);
});

test('the picture needs the platform and the kind of machine', () => {
  const cases: [string | null, string | null, string][] = [
    ['macos', 'laptop', 'laptop'], ['windows', 'laptop', 'laptop'], ['macos', 'desktop', 'mini'],
    ['windows', 'desktop', 'tower'], ['linux', 'desktop', 'tower'], ['macos', null, 'box'],
    [null, 'desktop', 'box'], ['macos', 'wristwatch', 'box'],
  ];
  for (const [platform, form, picture] of cases) {
    const one = mac((device) => {
      device.platform = platform;
      device.facts.form_factor = form === null ? null : { value: form, source: 'macos_ioregistry' };
    });
    assert.equal(online(one).picture, picture);
  }
});

test('the hardware leaves out what nobody knows', () => {
  const cases: [Device, [string, string]][] = [
    [mac((device) => { device.facts.cpu_name = null; }), ['12 CPU cores,', '20 GPU cores, 48 GB']],
    [mac((device) => { device.gpus = []; }), ['Example Chip, 12 CPU cores,', '48 GB']],
    [mac((device) => { delete device.metrics.memory_total; }), ['Example Chip, 12 CPU cores,', '20 GPU cores']],
    [pc((device) => { device.metrics.memory_total!.value = 31.2 * GB; }),
      ['8 CPU cores, 1 graphics card', 'with 8 GB, 31 GB']],
    [pc((device) => { device.gpus[0]!.metrics.vram_total!.value = 15.99 * GB; }),
      ['8 CPU cores, 2 graphics cards,', 'the largest with 16 GB, 32 GB']],
    [pc((device) => { device.gpus.pop(); }), ['8 CPU cores, 1 GPU,', '32 GB']],
    [pc((device) => { device.gpus = []; }), ['8 CPU cores,', '32 GB']],
    [pc((device) => { device.gpus.pop(); delete device.metrics.memory_total; }), ['8 CPU cores, 1 GPU', '']],
  ];
  for (const [device, lines] of cases) {
    assert.deepEqual(online(device).hardware, lines);
  }
});

test('a GPU with 2 GB of its own is a graphics card, but never in a Mac', () => {
  const withMemory = (bytes: number): Device => pc((device) => {
    device.gpus.shift();
    device.gpus[0]!.metrics.vram_total!.value = bytes;
  });
  assert.equal(field(online(withMemory(2 * GB)), 'heat').below, 'graphics card');
  assert.equal(field(online(withMemory(2 * GB - 1)), 'heat').below, 'GPU');
  const [, gpu] = pc().gpus;
  assert.equal(isCard('windows', gpu!), true);
  assert.equal(isCard('macos', gpu!), false);
});

test('a PC without a GPU, and one that does not know', () => {
  const without = pc((device) => {
    Object.assign(device, { gpus: [], main_gpu: null });
    device.metrics.gpu_count!.value = 0;
  });
  const one = online(without);
  assert.deepEqual(field(one, 'gpu'), some('gpu', 'GPU', { value: 'none', below: 'no GPU in here', tone: 'missing' }));
  assert.equal(text(field(one, 'heat')), '— | no sensor');
  assert.equal(text(field(one, 'page_file')), '0 GB |');
  assert.deepEqual(one.hardware, ['8 CPU cores, no GPU,', '32 GB']);
  assert.equal(one.more, null);
  assert.equal(one.foot[0], null);
  without.state = 'offline';
  assert.equal(text(field(online(without), 'gpu')), '— |');

  const unknown = online(pc((device) => {
    Object.assign(device, { gpus: [], main_gpu: null });
    device.metrics.gpu_count = failed(device.metrics.gpu_count!, 'incomplete');
  }));
  assert.equal(text(field(unknown, 'gpu')), '— | incomplete');
  assert.equal(field(unknown, 'gpu').bar, null);
});

test('the main GPU gives the values, not the first one', () => {
  const one = online(pc((device) => {
    device.main_gpu = device.gpus[0]!.key;
    device.gpus[0]!.metrics.busiest_engine_usage!.value = 7.9;
  }));
  assert.equal(field(one, 'gpu').value, '7%');
  assert.deepEqual(one.more, {
    label: 'Example GPU', value: '98%', bar: 98.7, rest: FULL, isHigh: false,
  });
});

test('the heat of a Mac is a number and a word, and either one can be missing', () => {
  const heat = (degrees: boolean, level: number | null, high = false): Field => field(online(mac((device) => {
    const { die_temperature, thermal_state } = device.metrics;
    if (!degrees) {
      device.metrics.die_temperature = failed(die_temperature!, 'not_present');
    }
    if (level === null) {
      delete device.metrics.thermal_state;
    } else {
      device.metrics.thermal_state = { ...thermal_state!, value: level, high };
    }
  })), 'heat');
  assert.equal(text(heat(true, 0)), '51 °C | normal');
  assert.equal(heat(true, 0).tone, 'normal');
  assert.equal(heat(true, 2, true).tone, 'high');
  assert.equal(text(heat(true, null)), '51 °C |');
  assert.equal(text(heat(false, 1)), 'warm |');
  assert.equal(heat(false, 3, true).tone, 'high');
  assert.equal(text(heat(false, null)), '— | no sensor');
});

test('a value that is missing says why', () => {
  const cases: [string, string, string][] = [
    ['no_window', '— | in a moment', '— of 32 GB | in a moment'],
    ['not_present', '— | none here', '— of 32 GB | none here'],
    ['read_failed', '— | read failed', '— of 32 GB | read failed'],
  ];
  for (const [reason, cpu, ram] of cases) {
    const one = online(pc((device) => {
      device.metrics.cpu_usage = failed(device.metrics.cpu_usage!, reason);
      device.metrics.memory_used = failed(device.metrics.memory_used!, reason);
      device.gpus[1]!.metrics.temperature = failed(device.gpus[1]!.metrics.temperature!, reason);
    }));
    assert.equal(text(field(one, 'cpu')), cpu);
    assert.equal(field(one, 'cpu').tone, 'missing');
    // The first row has room for one of the two, and the second one for both.
    assert.equal(field(one, 'cpu').bar, null);
    assert.equal(field(one, 'ram').bar, 0);
    assert.equal(text(field(one, 'ram')), ram);
    assert.equal(text(field(one, 'heat')), reason === 'not_present' ? '— | no sensor' : cpu);
  }
  const absent = online(pc((device) => { delete device.metrics.cpu_usage; }));
  assert.equal(text(field(absent, 'cpu')), '— | not measured');
});

test('the memory of a Mac is an estimate, and only a raised pressure has a word', () => {
  const ram = (level: number, share: number, highPressure = false): Field => field(online(mac((device) => {
    const { memory_pressure, memory_used } = device.metrics;
    device.metrics.memory_pressure = { ...memory_pressure!, value: level, high: highPressure };
    device.metrics.memory_used = { ...memory_used!, value: 48 * GB * share, high: share >= 0.9 };
  })), 'ram');
  assert.equal(text(ram(0, 0.625)), '30.0 of 48 GB | 62% est.');
  assert.equal(text(ram(1, 0.625)), '30.0 of 48 GB | 62% est., pressure raised');
  assert.equal(ram(1, 0.625).tone, 'normal');
  assert.equal(text(ram(2, 0.9375, true)), '45.0 of 48 GB | 93% est., pressure high');
  assert.equal(ram(2, 0.625, true).tone, 'high');
  assert.equal(ram(0, 0.9).tone, 'high');
  assert.equal(ram(0, 0.9).below, '90% est.');
});

test('memory without its size or without its use', () => {
  const alone = online(mac((device) => { delete device.metrics.memory_total; }));
  assert.equal(text(field(alone, 'ram')), '30.0 GB | est., pressure raised');
  assert.equal(field(alone, 'ram').bar, null);
  const unread = online(mac((device) => {
    device.metrics.memory_used = failed(device.metrics.memory_used!, 'read_failed');
  }));
  // Only the reason, because the swap can have one too, and both lines are next to each other.
  assert.equal(text(field(unread, 'ram')), '— of 48 GB | read failed');
});

test('the fifth field is swap, VRAM or the page file', () => {
  assert.equal(online(mac()).fields[4]!.label, 'Swap');
  assert.equal(online(pc()).fields[4]!.label, 'VRAM');
  const unread = online(pc((device) => {
    const { metrics } = device.gpus[1]!;
    metrics.vram_used = failed(metrics.vram_used!, 'read_failed');
  }));
  assert.equal(text(unread.fields[4]!), '— of 8 GB | read failed');
  // Also for a little of it, which does not make a graphics card.
  const small = online(pc((device) => { device.gpus[1]!.metrics.vram_total!.value = GB; }));
  assert.equal(small.fields[4]!.unit, 'of 1.0 GB');
  // An integrated GPU can have no memory of its own.
  const integrated = online(pc((device) => {
    device.main_gpu = device.gpus[0]!.key;
    device.metrics.page_file_used!.value = 0.3 * GB;
  }));
  assert.equal(integrated.fields[4]!.label, 'Page file');
  assert.equal(text(integrated.fields[4]!), '0.3 GB |');
});

test('the watts say what they cover, and a part is never shown as the sum', () => {
  const power = (scope: string, cards = 1): string => text(field(online(pc((device) => {
    Object.assign(device.power!, { scope, status: scope === 'machine' ? 'measured' : 'estimated' });
    if (cards === 2) {
      device.gpus[0]!.metrics.board_power = { ...device.gpus[1]!.metrics.board_power! };
    }
  })), 'power'));
  assert.equal(power('machine'), '186 W | whole machine');
  assert.equal(power('chip'), '186 W est. | chip only');
  assert.equal(power('processor_and_gpus'), '186 W est. | CPU and GPU');
  assert.equal(power('processor_and_gpus', 2), '186 W est. | CPU and GPUs');
  assert.equal(power('processor'), '186 W est. | CPU only');
  assert.equal(power('gpus'), '186 W est. | GPU only');
  // The graphics card did not answer. The processor alone still has its watts.
  const part = online(pc((device) => {
    device.power = null;
    device.gpus[1]!.metrics.board_power = failed(device.gpus[1]!.metrics.board_power!, 'read_failed');
  }));
  assert.equal(text(field(part, 'power')), '— | not measured');
});

test('a fan that stands is no missing fan', () => {
  const fan = (change: (metric: Metric) => Metric | undefined) => online(pc((device) => {
    const { metrics } = device.gpus[1]!;
    const changed = change(metrics.fan_speed!);
    delete metrics.fan_speed;
    if (changed) {
      metrics.fan_speed = changed;
    }
  })).foot[0];
  const cool = fan((metric) => ({ ...metric, value: 0 }));
  assert.deepEqual(cool, part('GPU fan', '0 rpm', false, 'Normal for a cool card'));
  assert.deepEqual(fan((metric) => failed(metric, 'read_failed')), part('GPU fan', '—'));
  assert.equal(fan((metric) => failed(metric, 'not_present')), null);
  assert.equal(fan(() => undefined), null);
  const own = online(mac((device) => {
    device.metrics.system_fan_speed = { status: 'measured', value: 0, unit: 'rpm', source: 'macos_smc', age_ms: 600 };
  }));
  assert.deepEqual(own.foot[0], part('Fan', '0 rpm'));
});

test('a second GPU has one line, and more have one together', () => {
  const several = (number: number, change: Change = () => {}): Card['more'] => online(pc((device) => {
    const [, main] = device.gpus;
    device.gpus = Array.from({ length: number }, (_, index) => {
      const gpu = structuredClone(main!);
      gpu.key = `0000:0${index}:00.0`;
      gpu.name = { value: `Example Card ${index}`, source: 'windows_d3dkmt' };
      gpu.metrics.busiest_engine_usage!.value = 100 - 29 * index;
      return gpu;
    });
    device.main_gpu = '0000:00:00.0';
    change(device);
  })).more;
  assert.equal(several(1), null);
  assert.deepEqual(several(2), {
    label: 'Example Card 1', value: '71%', bar: 71, rest: FULL, isHigh: false,
  });
  assert.deepEqual(several(3), { label: '2 more GPUs, up to', value: '71%', bar: null, rest: [], isHigh: false });
  // One that nobody could read can be at 100%.
  const unread = (...places: number[]): Change => ({ gpus }) => {
    for (const { metrics } of places.map((place) => gpus[place]!)) {
      metrics.busiest_engine_usage = failed(metrics.busiest_engine_usage!, 'read_failed');
    }
  };
  assert.deepEqual(several(3, unread(1)), {
    label: '2 more GPUs, up to', value: '42%', bar: null, rest: [{ value: '1', unit: 'not measured' }], isHigh: false,
  });
  assert.deepEqual(several(3, unread(1, 2)), {
    label: '2 more GPUs, up to', value: '—', bar: null, rest: [{ value: '2', unit: 'not measured' }], isHigh: false,
  });
  assert.deepEqual(several(3, unread(0))?.rest, []);
  // It is orange if one of them is hot.
  const hot: Change = (device) => { device.gpus.at(-1)!.metrics.temperature!.high = true; };
  assert.equal(several(2, hot)?.isHigh, true);
  assert.equal(several(4, hot)?.isHigh, true);
  // The card keeps its height when the machine goes.
  const off: Change = (device) => { device.state = 'offline'; };
  assert.deepEqual(several(2, off), {
    label: 'Example Card 1', value: '—', bar: 0, rest: [{ value: '—', unit: 'of 8 GB' }], isHigh: false,
  });
  assert.deepEqual(several(3, off), { label: '2 more GPUs, up to', value: '—', bar: null, rest: [], isHigh: false });
});

test('names of machines and chips cannot turn the line around', () => {
  const one = online(mac((device) => {
    device.name = '\u202eDesk (2)';
    device.facts.cpu_name!.value = 'Example\u202e Chip';
  }));
  assert.deepEqual(one.name, { text: 'Desk', number: ' (2)' });
  assert.equal(one.hardware[0], 'Example Chip, 12 CPU cores,');
});

test('the cents below the watts need a price and watts', () => {
  const cost = (one: Card): string => field(one, 'power').cost;
  assert.equal(cost(online(mac(({ power }) => { power!.value = 225; }))), '4.5 ¢/h est.');
  assert.equal(cost(online(mac(), [], null)), '');
  assert.equal(cost(online(mac((device) => { device.power = null; }))), '');
  assert.equal(cost(online(mac((device) => { device.state = 'offline'; }))), '');
  assert.equal(cost(card(mac(), { alerts: [], price: PRICE }, NOW, false)), '');
  // A stale card keeps its watts, so it keeps their price too.
  assert.equal(cost(online(mac((device) => { device.state = 'stale'; }))), '0.37 ¢/h est.');
});
