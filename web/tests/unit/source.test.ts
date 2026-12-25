import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import type { About } from '../../src/about.ts';
import { clock } from '../../src/age.ts';
import type { components } from '../../src/api.d.ts';
import { source, type Place } from '../../src/source.ts';

type Devices = components['schemas']['Devices'];
type Device = components['schemas']['Device'];
type Metric = components['schemas']['Metric'];
type Change = (device: Device) => void;

// The hub compares its own answer with the same file.
const file = new URL('../../../crates/hub/tests/fixtures/devices.json', import.meta.url);
const read = (): Devices => JSON.parse(readFileSync(file, 'utf8'));
const NOW = read().now_ms;
const [MAC, PC, OFF, PAUSED] = [0, 1, 2, 3];
const EACH_SECOND = 'The agent tries again each second, and the value comes by itself as soon as that works.';
/** The agent opens these sources again only after a minute, and then ever less often. */
const SOMETIME = 'The agent goes on trying, and the value comes by itself as soon as that works. That can take up to an hour.';

/** The note about one place on the card of a machine of the frozen answer. */
function maybe(
  place: Place, index: number, change: Change = () => {}, later = 0, isKnown = true, isOld = false,
): About | null {
  const all = read();
  change(all.devices[index]!);
  return source(place, all.devices[index]!, all, NOW + later, isKnown, isOld);
}
function of(...[place, ...more]: Parameters<typeof maybe>): About {
  const found = maybe(place, ...more);
  assert.ok(found, `no note for ${place}`);
  return found;
}
const failed = (metric: Metric | undefined, reason: string): Metric => {
  const { unit, source, age_ms } = metric!;
  return { status: 'unavailable', reason, unit, source, age_ms: age_ms ?? 0 };
};
const big = ({ sum: { value, unit, isEstimated } }: About): string =>
  [value, unit, isEstimated ? 'est.' : ''].filter(Boolean).join(' ');
const lines = ({ rows }: About): string[] => rows.map(({ name, value, about }) => `${name.text} | ${value} | ${about}`);
const main = ({ gpus, main_gpu }: Device) => gpus.find(({ key }) => key === main_gpu)!;

test('the watts of a PC with their parts', () => {
  const about = of('power', PC, ({ metrics }) => {
    metrics.cpu_power = { ...metrics.processor_power!, value: 41.2 };
  });
  assert.equal(about.title, 'Power');
  assert.deepEqual(about.name, { text: 'Example PC', number: '' });
  assert.equal(big(about), '186 W est.');
  assert.equal(about.sum.below, 'The oldest part is 1.8 s old.');
  assert.deepEqual(lines(about), [
    'Graphics card | 120 W | measured, NVIDIA driver, 1.8 s ago',
    'Processor | 65.4 W | estimate, Windows counters, 0.8 s ago',
  ]);
  assert.deepEqual(about.texts, [
    'Without the rest of the PC and the loss in its power supply, so the PC really draws more. '
      + 'The processor contains its cores (41.2 W), so they are not added again.',
    'At 20 cents per kWh that is 3.7 cents an hour.',
  ]);
  assert.equal(about.code, 'windows_nvml, windows_pdh');
  // Without the watts of the cores and without a price there is nothing to say about them.
  const all = read();
  all.price = null;
  const { texts } = source('power', all.devices[PC]!, all, NOW, true)!;
  assert.equal(texts.length, 1);
  assert.doesNotMatch(texts.join(), /cores|cent/);
});

test('each scope of the watts says what is in it and what is not', () => {
  const scope = (word: string, index: number, change: Change = () => {}) => of('power', index, (device) => {
    device.power!.scope = word;
    change(device);
  });
  const machine = scope('machine', MAC);
  assert.equal(big(machine), '18.5 W');
  assert.equal(machine.sum.below, 'measured, Mac hardware controller, 0.6 s ago');
  assert.deepEqual(lines(machine),
    ['Of that the chip with its memory | 9.3 W | estimate, Apple chip counters, 0.6 s ago']);
  assert.match(machine.texts[0]!, /whole Mac.*power supply.*battery.*display with its own plug/s);

  const chip = scope('chip', MAC, ({ power, metrics }) => {
    Object.assign(power!, { value: 9.25, status: 'estimated', sources: ['macos_ioreport'], age_ms: 612 });
    delete metrics.system_power;
  });
  assert.equal(big(chip), '9.3 W est.');
  assert.equal(chip.sum.below, 'estimate, Apple chip counters, 0.6 s ago');
  assert.deepEqual(lines(chip), []);
  assert.match(chip.texts[0]!, /^Only the Apple chip with its memory\. The rest of the Mac is not in it/);
  // A Mac whose controller has never said how much the whole of it draws.
  const zero = scope('chip', MAC, ({ metrics }) => {
    metrics.system_power = failed(metrics.system_power, 'read_failed');
  });
  assert.deepEqual(lines(zero), ['Whole Mac | — | read failed, Mac hardware controller, tried 0.6 s ago']);

  const processor = scope('processor', PC, (device) => {
    device.gpus.forEach((gpu) => { delete gpu.metrics.board_power; });
  });
  assert.deepEqual(lines(processor), []);
  assert.match(processor.texts[0]!, /^Only the processor\./);
  // The agent cannot do more. The cards of others have watts too.
  assert.match(processor.texts[0]!, /Example GPU is not in it: the agent can read the watts of NVIDIA cards only\./);

  // A card that has never had a value is no part of the sum.
  const failing = scope('processor', PC, ({ power, gpus }) => {
    Object.assign(power!, { value: 65.43, sources: ['windows_pdh'], age_ms: 812 });
    gpus[1]!.metrics.board_power = failed(gpus[1]!.metrics.board_power, 'no_driver');
  });
  assert.equal(failing.sum.below, 'estimate, Windows counters, 0.8 s ago');
  assert.deepEqual(lines(failing).map((line) => line.split(' | ').slice(0, 2).join(' ')),
    ['Graphics card —', 'Processor 65.4 W']);
  assert.match(failing.texts.join(' '), /The NVIDIA driver is missing on this PC or too old\. After somebody has installed/);

  const gpus = scope('gpus', PC, ({ metrics }) => { delete metrics.processor_power; });
  assert.deepEqual(lines(gpus), []);
  assert.match(gpus.texts[0]!, /^Only the graphics card\./);

  const unknown = scope('future_scope', PC);
  assert.match(unknown.texts[0]!, /^The hub calls these watts “future_scope”\. This page does not know what is in them\./);
});

test('a second card without watts is not in the sum, and the note says so', () => {
  const { texts } = of('power', PC, ({ gpus }) => {
    gpus[0]!.name = { value: 'Example Card B', source: 'windows_d3dkmt' };
    gpus[0]!.metrics.vram_total!.value = 8 * 2 ** 30;
  });
  assert.match(texts[0]!, /Example Card B is not in it: the agent can read the watts of NVIDIA cards only\./);
});

test('two cards have their names in the parts, and two with the same name have numbers', () => {
  const names = (first: string | null, second: string | null) => lines(of('power', PC, ({ gpus }) => {
    [first, second].forEach((value, index) => {
      gpus[index]!.name = value === null ? null : { value, source: 'windows_d3dkmt' };
      gpus[index]!.metrics.vram_total!.value = 8 * 2 ** 30;
      gpus[index]!.metrics.board_power = { ...gpus[1]!.metrics.board_power!, value: 100 + index };
    });
  })).map((line) => line.split(' | ').slice(0, 2).join(' '));
  // The second one is the main one here.
  assert.deepEqual(names('Example Card A', 'Example Card B').slice(0, 2), ['Example Card B 101 W', 'Example Card A 100 W']);
  assert.deepEqual(names('Example Card', 'Example Card').slice(0, 2), ['Example Card (2) 101 W', 'Example Card (1) 100 W']);
  assert.deepEqual(names(null, '\u202e ').slice(0, 2), ['Graphics card (2) 101 W', 'Graphics card (1) 100 W']);
});

test('with one part missing there are no watts, and the note shows which part it is', () => {
  const about = of('power', PC, (device) => {
    device.power = null;
    device.metrics.processor_power = failed(device.metrics.processor_power, 'no_window');
  });
  assert.equal(big(about), '—');
  assert.equal(about.sum.below, 'A part of the watts is missing right now.');
  assert.deepEqual(lines(about), [
    'Graphics card | 120 W | measured, NVIDIA driver, 1.8 s ago',
    'Processor | — | in a moment, Windows counters, tried 0.8 s ago',
  ]);
  assert.deepEqual(about.texts, ['The rest alone would be too little, so the page shows no sum. It comes by itself.']);
  assert.equal(about.code, 'windows_pdh, no_window');

  // A computer without any counter for them, such as a virtual one.
  const never = of('power', PC, (device) => {
    device.power = null;
    device.gpus.forEach((gpu) => { delete gpu.metrics.board_power; });
    device.metrics.processor_power = failed(device.metrics.processor_power, 'not_present');
  });
  assert.equal(never.sum.below, 'The system of this machine offers no reading of the watts.');
  // It has a processor.
  assert.deepEqual(lines(never), ['Processor | — | not measured here, Windows counters']);
  const none = of('power', PC, (device) => {
    device.power = null;
    delete device.metrics.processor_power;
    device.gpus.forEach((gpu) => { delete gpu.metrics.board_power; });
  });
  assert.equal(none.sum.below, 'The agent has no way to read the watts of this machine.');
  assert.deepEqual(none.texts,
    ['It can read them only on Macs with an Apple chip, from NVIDIA cards and from some processors.']);
  assert.deepEqual(lines(none), []);
  // The Mac has only its chip.
  const mac = of('power', MAC, (device) => {
    device.power = null;
    device.metrics.system_power = failed(device.metrics.system_power, 'read_failed');
  });
  assert.deepEqual(lines(mac).map((line) => line.split(' | ')[0]), ['Whole Mac', 'Of that the chip with its memory']);
});

test('what a Mac shows is easily misunderstood', () => {
  const gpu = of('gpu', MAC);
  assert.equal(big(gpu), '100%');
  assert.equal(gpu.sum.below, 'measured, Apple chip counters, 0.6 s ago');
  assert.match(gpu.texts[0]!, /switched on\. That is not its load: even light work can hold it at 100%/);
  assert.equal(gpu.code, 'macos_ioreport');

  const heat = of('heat', MAC);
  assert.equal(big(heat), '51 °C');
  assert.deepEqual(lines(heat), ['Thermal state | hot | measured, macOS, 0.6 s ago']);
  assert.match(heat.texts[0]!, /hottest sensor in the CPU and the GPU/);
  assert.match(heat.texts[0]!, /“hot” is how macOS itself rates the heat\. The page does not work it out from the °C\./);
  assert.equal(heat.code, 'macos_smc, macos_process_info');

  const ram = of('ram', MAC);
  assert.equal(big(ram), '30.0 of 48 GB est.');
  assert.equal(ram.sum.below, 'estimate, macOS, 0.6 s ago');
  assert.deepEqual(lines(ram), ['Memory pressure | raised | measured, macOS, 0.6 s ago']);
  assert.match(ram.texts[0]!, /^An estimate, because the agent works it out: .*“Memory Used” in Activity Monitor/);
  assert.match(ram.texts[0]!, /macOS rates the memory pressure itself\. It can be high at any percent\./);
  // The size has another source, but the same word.
  assert.equal(ram.code, 'mach_vm, macos_sysctl');
  assert.doesNotMatch(ram.texts.join(' '), /Size/);
  assert.equal(of('ram', MAC, ({ metrics }) => { delete metrics.memory_pressure; }).code, 'mach_vm, macos_sysctl');
  // A normal pressure has no word on the card.
  const normal = of('ram', MAC, ({ metrics }) => { metrics.memory_pressure!.value = 0; });
  assert.deepEqual(lines(normal), ['Memory pressure | normal | measured, macOS, 0.6 s ago']);

  assert.equal(big(of('swap', MAC)), '0 GB');
  assert.match(of('swap', MAC).texts[0]!, /from the RAM to the disk/);
});

test('a Mac without a temperature has only the word of macOS', () => {
  const missing = of('heat', MAC, ({ metrics }) => { delete metrics.die_temperature; });
  assert.equal(big(missing), 'hot');
  assert.equal(missing.sum.below, 'measured, macOS, 0.6 s ago');
  assert.match(missing.texts[0]!, /does not know the heat sensors of this chip\. So this is only how macOS itself rates the/);
  assert.equal(missing.code, 'macos_process_info');
  const broken = of('heat', MAC, ({ metrics }) => {
    metrics.die_temperature = failed(metrics.die_temperature, 'read_failed');
  });
  assert.equal(big(broken), 'hot');
  assert.deepEqual(lines(broken), ['Temperature | — | read failed, Mac hardware controller, tried 0.6 s ago']);
  const nothing = of('heat', MAC, ({ metrics }) => { delete metrics.die_temperature; delete metrics.thermal_state; });
  assert.equal(big(nothing), '—');
  assert.match(nothing.sum.below, /The agent does not know the heat sensors of this chip/);
});

test('what a PC shows is easily misunderstood', () => {
  const ram = of('ram', PC);
  assert.equal(big(ram), '16.0 of 32 GB');
  assert.match(ram.texts[0]!, /what Windows can use, usually a little less than what is built in/);
  assert.deepEqual(lines(ram), []);
  const heat = of('heat', PC);
  assert.equal(heat.sum.below, 'measured, Windows graphics driver, 0.8 s ago');
  assert.match(heat.texts[0]!, /main sensor of the graphics card.*heat of the processor is not measured/s);
  assert.match(of('gpu', PC).texts[0]!,
    /^This is the busiest part of the graphics card\. That can be graphics, video or other work\./);
  const vram = of('vram', PC);
  assert.match(vram.texts[0]!, /RAM that it shares with the processor is not in it\. Size from the Windows graphics driver\.$/);
  assert.equal(vram.code, 'windows_pdh, windows_d3dkmt');
  assert.match(of('cpu', PC).texts[0]!, /^How busy all cores together were, on average over about a second\..*Task Manager/);
  assert.doesNotMatch(of('cpu', MAC).texts[0]!, /Task Manager/);
  // Without a GPU with memory of its own.
  const small = (device: Device) => { main(device).metrics.vram_total!.value = 0; };
  assert.match(of('page_file', PC, small).texts[0]!, /page files.*“Committed”/s);
  assert.equal(maybe('vram', PC, small), null);
});

test('a fan at 0 is normal for a cool card', () => {
  const fan = of('fan', PC);
  assert.equal(fan.title, 'GPU fan');
  assert.equal(big(fan), '1,200 rpm');
  assert.doesNotMatch(fan.texts[0]!, /normal/);
  const still = of('fan', PC, (device) => { main(device).metrics.fan_speed!.value = 0; });
  assert.equal(big(still), '0 rpm');
  assert.match(still.texts[0]!, /0 rpm is normal for a cool card/);
  const mac = of('fan', MAC, ({ metrics }) => {
    metrics.system_fan_speed = { status: 'measured', value: 1000, unit: 'rpm', source: 'macos_smc', age_ms: 600 };
  });
  assert.equal(mac.title, 'Fan');
  assert.match(mac.texts[0]!, /fastest of all fans/);
  // A Mac without a fan has no place for one.
  assert.equal(maybe('fan', MAC), null);
  const broken = of('fan', PC, (device) => {
    main(device).metrics.fan_speed = failed(main(device).metrics.fan_speed, 'read_failed');
  });
  assert.equal(broken.sum.below, 'The system did not give the speed of the fan.');
});

test('an orange value says why it is orange', () => {
  // The hub decides it. This page only says the limits of the hub in words.
  const hub = readFileSync(new URL('../../../crates/hub/src/fleet.rs', import.meta.url), 'utf8');
  for (const rule of [
    '("cpu_usage", Value::Real(percent)) => percent >= 90.0',
    '("temperature", Value::Real(celsius)) => celsius >= 85.0',
    '("thermal_state" | "memory_pressure", Value::Whole(level)) => level >= 2',
    'used * 10 >= total * 9',
  ]) assert.ok(hub.includes(rule), rule);
  const high = (metric: Metric | undefined) => { metric!.high = true; };
  const cases: [Place, number, Change, string][] = [
    ['cpu', PC, ({ metrics }) => high(metrics.cpu_usage), 'Orange from 90%.'],
    ['ram', PC, ({ metrics }) => high(metrics.memory_used), 'Orange from 90%.'],
    ['ram', MAC, ({ metrics }) => high(metrics.memory_pressure), 'Orange because macOS says that the pressure is high.'],
    ['ram', MAC, ({ metrics }) => [metrics.memory_used, metrics.memory_pressure].forEach(high),
      'Orange from 90%, and because macOS says that the pressure is high.'],
    ['heat', PC, (device) => high(main(device).metrics.temperature), 'Orange from 85 °C.'],
    ['heat', MAC, () => {}, 'Orange because macOS says that the Mac is hot.'],
    ['more', PC, ({ gpus }) => high(gpus[0]!.metrics.temperature), 'Orange from 85 °C.'],
  ];
  for (const [place, index, change, text] of cases) {
    const note = of(place, index, change);
    assert.equal(note.isHigh, true, text);
    assert.equal(note.texts[1], text);
  }
  const cool: Change = ({ metrics }) => { metrics.cpu_usage!.high = metrics.thermal_state!.high = false; };
  for (const place of ['cpu', 'heat', 'ram', 'power'] as const) {
    const note = of(place, MAC, cool);
    assert.equal(note.isHigh, false, place);
    assert.doesNotMatch(note.texts.join(' '), /Orange/);
  }
  // The part that is orange, and not its neighbour.
  assert.deepEqual(of('heat', MAC).rows.map(({ isHigh }) => isHigh), [true]);
  assert.deepEqual(of('ram', MAC).rows.map(({ isHigh }) => isHigh), [false]);
  // An old value is gray, but it was one of these.
  assert.equal(of('heat', OFF).isHigh, false);
});

test('the uptime counts the time asleep', () => {
  const up = of('up', MAC);
  assert.equal(up.title, 'Uptime');
  assert.equal(big(up), '1 d 1 h');
  assert.match(up.texts[0]!, /last restart.*asleep/s);
  assert.equal(up.code, 'macos_process_info');
});

test('each reason of a dash is a sentence', () => {
  const reasons: [string, RegExp, RegExp][] = [
    ['no_window', /^This needs two good reads/, /comes by itself/],
    ['not_present', /^The driver of this GPU offers no heat sensor\.$/, /only if something changes there/],
    ['no_driver', /^The NVIDIA driver is missing on this PC or too old\.$/, /by itself within an hour/],
    ['access_denied', /^The system does not let the agent read this\.$/, /tries again each second/],
    ['incomplete', /^A part of this reading is missing, and the rest alone could be wrong\.$/, /tries again each second/],
    ['out_of_range', /^The system gave an impossible value, so the agent does not use it\.$/, /tries again each second/],
    ['read_failed', /^The system did not give the temperature of the graphics card\.$/, /tries again each second/],
    ['future_reason', /^The agent says “future_reason”, and this page does not know that word\.$/, /tries again/],
    ['constructor', /“constructor”/, /tries again/],
  ];
  for (const [reason, why, again] of reasons) {
    const heat = of('heat', PC, (device) => {
      main(device).metrics.temperature = failed(main(device).metrics.temperature, reason);
    });
    assert.equal(big(heat), '—', reason);
    assert.match(heat.sum.below, why);
    assert.match(heat.texts[0]!, /^Tried 0\.8 s ago\. /, reason);
    assert.match(heat.texts[0]!, again);
    assert.equal(heat.code, `windows_d3dkmt, ${reason}`);
  }
  // Only a part of the sources is asked each second. For the others a failure is no fresh one.
  const next = (place: Place, index: number, change: Change) => of(place, index, change).texts[0];
  const cpu = (reason: string): Change => ({ metrics }) => { metrics.cpu_usage = failed(metrics.cpu_usage, reason); };
  assert.equal(next('cpu', PC, cpu('read_failed')), SOMETIME);
  assert.equal(next('cpu', PC, cpu('access_denied')), SOMETIME);
  assert.equal(next('cpu', PC, cpu('no_window')), 'Tried 0.8 s ago. It comes by itself.');
  assert.equal(next('cpu', PC, cpu('out_of_range')), `Tried 0.8 s ago. ${EACH_SECOND}`);
  assert.equal(next('cpu', MAC, cpu('read_failed')), `Tried 0.6 s ago. ${EACH_SECOND}`);
  assert.equal(next('gpu', MAC, (device) => {
    main(device).metrics.active_residency = failed(main(device).metrics.active_residency, 'read_failed');
  }), SOMETIME);
  // One that this page does not know promises nothing.
  assert.equal(next('cpu', PC, (device) => { cpu('read_failed')(device); device.metrics.cpu_usage!.source = 'future'; }),
    SOMETIME);
  const what: [Place, number, string, RegExp][] = [
    ['cpu', MAC, 'cpu_usage', /the CPU usage/], ['ram', PC, 'memory_used', /the RAM in use/],
    ['swap', MAC, 'swap_used', /the swap in use/],
  ];
  for (const [place, index, name, words] of what) {
    const { sum } = of(place, index, ({ metrics }) => { metrics[name] = failed(metrics[name], 'read_failed'); });
    assert.match(sum.below, words);
  }
  const usage = of('cpu', PC, cpu('not_present'));
  assert.equal(usage.sum.below, 'The system of this machine offers no reading of the CPU usage.');
});

test('a reading that the machine does not send at all', () => {
  const none = of('cpu', PC, ({ metrics }) => { delete metrics.cpu_usage; });
  assert.equal(none.sum.below, 'The agent has no way to read this on this machine.');
  assert.deepEqual(none.texts, ['It does not come by itself.']);
  assert.equal(none.code, '');
  const gpu = of('gpu', PC, (device) => {
    Object.assign(device, { gpus: [], main_gpu: null });
    device.metrics.gpu_count!.value = 0;
  });
  assert.equal(big(gpu), 'none');
  assert.equal(gpu.sum.below, 'measured, Windows graphics driver');
  assert.match(gpu.texts[0]!, /Windows lists no GPU/);
  const heat = of('heat', PC, (device) => { Object.assign(device, { gpus: [], main_gpu: null }); });
  assert.match(heat.sum.below, /no GPU whose heat/);
});

test('a silent machine has only the words of its state', () => {
  const seen = clock(read().devices[OFF]!.last_seen_ms!, NOW);
  for (const place of ['cpu', 'gpu', 'heat', 'swap', 'power', 'fan', 'up'] as const) {
    const off = of(place, OFF);
    assert.equal(off.sum.value, '—', place);
    // The agent can still run and measure while only the network is away.
    assert.equal(off.sum.below, 'The hub has not heard this machine for more than a minute.');
    assert.deepEqual(off.texts, [`Last seen ${seen}. The values come back by themselves when it is back.`]);
    assert.deepEqual([off.code, off.rows], ['offline', []]);
  }
  // The size is hardware.
  const ram = of('ram', OFF);
  assert.equal(big(ram), '— of 48 GB');
  assert.equal(ram.texts[1], 'Size from macOS.');
  assert.equal(ram.code, 'offline, macos_sysctl');
  const paused = of('cpu', PAUSED);
  assert.equal(paused.sum.below, 'Somebody has paused the agent of this machine.');
  // The hub hears it each second.
  const last = clock(read().devices[PAUSED]!.last_seen_ms!, NOW);
  assert.deepEqual(paused.texts, [`Last reading ${last}. The values come back by themselves after the pause.`]);
  const waiting = of('cpu', PC, (device) => {
    device.state = 'stale';
    device.metrics = {};
    device.gpus = [];
  });
  assert.equal(waiting.sum.below, 'The hub waits for the first readings of this machine.');
  const gone = of('cpu', MAC, () => {}, 61_000, false);
  assert.equal(gone.sum.value, '—');
  assert.equal(gone.sum.below, 'The hub has been silent for more than a minute, so nobody knows this value now.');
  assert.equal(gone.code, '');
});

test('a stale machine shows its last values with their age', () => {
  const stale = of('cpu', PC, (device) => {
    device.state = 'stale';
    device.last_seen_ms = NOW - 22_000;
    device.metrics.cpu_usage!.age_ms = 22_100;
  });
  assert.equal(big(stale), '93%');
  assert.equal(stale.isDimmed, true);
  assert.equal(stale.sum.below, 'measured, Windows counters, 22 s ago');
  assert.equal(stale.texts.at(-1),
    'The machine is silent, and this is the last value. After a minute the page shows a dash.');
  // A normal value needs no such sentence.
  assert.equal(of('gpu', PC).texts.length, 1);
});

test('while the hub is silent, each note says so', () => {
  const END = 'The hub is silent, and this is the last value. After a minute the page shows a dash.';
  for (const place of ['cpu', 'gpu', 'heat', 'ram', 'vram', 'power', 'fan', 'up', 'more'] as const) {
    assert.equal(of(place, PC, undefined, 37_000, true, true).texts.at(-1), END, place);
  }
  assert.equal(of('cpu', PC, undefined, 37_000, true, true).sum.below, 'measured, Windows counters, 37 s ago');
  // The size of the RAM does not get old, and neither does the number of GPUs.
  const none = of('gpu', PC, (device) => {
    Object.assign(device, { gpus: [], main_gpu: null });
    device.metrics.gpu_count!.value = 0;
  }, 37_000, true, true);
  assert.equal(none.texts.length, 1);
  const state = of('state', MAC, undefined, 37_000, true, true);
  assert.equal(state.sum.below, 'The newest reading came 37 s ago.');
  assert.deepEqual(state.texts,
    ['The hub is silent, and this is the last state that it knew. After a minute the page says “not known”.']);
  // Its machine can have a problem too, which does not go away.
  assert.match(of('state', PC, undefined, 37_000, true, true).texts[1]!, /Clock wrong/);
});

test('an agent that does not fit the hub does not come back by itself', () => {
  const FIT = 'Install the same build on both, the hub first.';
  const old = (state: string): Change => (device) => {
    Object.assign(device, { state, problems: ['unsupported_version'] });
  };
  for (const index of [OFF, PAUSED]) {
    const seen = clock(read().devices[index]!.last_seen_ms!, NOW);
    for (const place of ['cpu', 'ram', 'power', 'up'] as const) {
      const { sum, texts, code } = of(place, index, old('offline'));
      assert.equal(sum.below, 'Its agent does not fit this hub, so the hub cannot use its readings.');
      assert.equal(texts[0], `${FIT} Last reading ${seen}.`);
      assert.doesNotMatch(texts.join(' '), /by themselves|silent/);
      // The same words as behind the state.
      assert.equal(code, `offline, unsupported_version${place === 'ram' ? ', macos_sysctl' : ''}`, place);
    }
  }
  for (const state of ['online', 'stale', 'offline']) {
    const { sum, texts } = of('state', OFF, old(state));
    assert.equal(sum.value, 'update needed');
    assert.deepEqual(texts, [`Its agent does not fit this hub. ${FIT}`]);
  }
  // The values from before are still there for a minute.
  const stale = of('cpu', PC, old('stale'));
  assert.equal(big(stale), '93%');
  assert.equal(stale.texts.at(-1),
    'Its agent does not fit this hub, and this is the last value. After a minute the page shows a dash.');
  const waiting = of('cpu', PC, (device) => { old('stale')(device); device.metrics = {}; device.gpus = []; });
  assert.match(waiting.sum.below, /does not fit this hub/);
  // If the hub itself is gone, nobody knows even that.
  const gone = of('cpu', PC, old('offline'), 61_000, false);
  assert.match(gone.sum.below, /The hub has been silent/);
  assert.equal(gone.code, '');
});

test('the age goes on between two events', () => {
  assert.equal(of('cpu', MAC, undefined, 1_000).sum.below, 'measured, macOS, 1.6 s ago');
  assert.equal(of('cpu', MAC, undefined, 9_380).sum.below, 'measured, macOS, 9.9 s ago');
  assert.equal(of('cpu', MAC, undefined, 9_400).sum.below, 'measured, macOS, 10 s ago');
  const watts = of('power', PC, undefined, 3_000);
  assert.equal(watts.sum.below, 'The oldest part is 4.8 s old.');
  assert.deepEqual(watts.rows.map(({ about }) => about),
    ['measured, NVIDIA driver, 4.8 s ago', 'estimate, Windows counters, 3.8 s ago']);
  const mac = of('power', MAC, undefined, 3_000);
  assert.equal(mac.sum.below, 'measured, Mac hardware controller, 3.6 s ago');
  assert.deepEqual(mac.rows.map(({ about }) => about), ['estimate, Apple chip counters, 3.6 s ago']);
  const fan = of('fan', PC, (device) => {
    main(device).metrics.fan_speed = failed(main(device).metrics.fan_speed, 'read_failed');
  }, 3_000);
  assert.match(fan.texts[0]!, /^Tried 3\.8 s ago\./);
});

test('the state says what it means and when the hub has heard the machine last', () => {
  const state = (index: number, change?: Change, isKnown = true) => of('state', index, change, 0, isKnown);
  const time = (index: number) => clock(read().devices[index]!.last_seen_ms!, NOW);
  const online = state(MAC);
  assert.equal(online.title, 'State');
  assert.equal(big(online), 'online');
  assert.equal(online.sum.below, 'The newest reading came 0.6 s ago.');
  assert.equal(online.code, 'online');
  const off = state(OFF);
  assert.equal(big(off), 'offline');
  assert.equal(off.sum.below, `Last seen ${time(OFF)}, 53 min ago.`);
  assert.match(off.texts[0]!, /a minute.*off, asleep or away/s);
  assert.equal(off.texts[1], 'Laptops may sleep, so there is no alert.');
  // The card says nothing about this one either.
  assert.equal(state(OFF, ({ facts }) => { facts.form_factor = null; }).texts.length, 1);
  const paused = state(PAUSED);
  assert.equal(paused.sum.below, `Last reading ${time(PAUSED)}, 10 min ago.`);
  assert.match(paused.texts[0]!, /Somebody has paused its agent/);
  // Its agent is not silent, and a desktop that gets silent in a pause is an alert.
  assert.equal(paused.texts[1], 'No alert in a pause.');
  const stale = state(PC, (device) => { device.state = 'stale'; device.last_seen_ms = NOW - 22_000; });
  assert.equal(big(stale), 'stale 22 s');
  assert.match(stale.texts[0]!, /more than 5 s.*After a minute/s);
  // Its clock is wrong, which the card says too.
  assert.match(stale.texts.join(' '), /Clock wrong by over a minute/);
  assert.equal(stale.code, 'stale, wrong_clock');
  const never = state(OFF, (device) => { device.last_seen_ms = null; });
  assert.equal(never.sum.below, 'The hub does not know when it heard the machine last.');
  const gone = state(OFF, undefined, false);
  assert.equal(big(gone), 'not known');
  assert.match(gone.texts[0]!, /The hub has been silent/);
  assert.equal(state(MAC, undefined, false).sum.below, `Last seen ${time(MAC)}, <1 s ago.`);
  const old = state(MAC, (device) => { device.problems = ['unsupported_version']; });
  assert.equal(big(old), 'update needed');
  assert.match(old.texts.join(' '), /Install the same build/);
  const future = state(MAC, (device) => { device.state = 'future_state'; });
  assert.equal(big(future), 'future_state');
  assert.match(future.texts[0]!, /This page does not know the state “future_state”/);
});

test('the other GPUs, one or several', () => {
  const one = of('more', PC);
  assert.equal(one.title, 'Other GPU');
  assert.equal(big(one), '0%');
  assert.equal(one.sum.below, 'GPU');
  assert.deepEqual(lines(one), ['Usage | 0% | measured, Windows counters, 0.8 s ago']);
  const card = (device: Device) => {
    const { metrics } = device.gpus[0]!;
    device.gpus[0]!.name = { value: 'Example Card B', source: 'windows_d3dkmt' };
    metrics.vram_total!.value = 4 * 2 ** 30;
    metrics.vram_used!.value = 2 ** 30;
    metrics.temperature = { ...metrics.temperature!, status: 'measured', value: 61.2 };
    delete metrics.temperature.reason;
  };
  const second = of('more', PC, card);
  assert.equal(second.sum.below, 'Example Card B');
  // Each has the color of its field.
  assert.deepEqual(second.rows.map(({ kind }) => kind), ['gpu', 'vram', 'heat']);
  assert.match(second.texts[0]!, /^The usage is that of its busiest part\. That can be graphics, video or other work\./);
  assert.deepEqual(lines(second), [
    'Usage | 0% | measured, Windows counters, 0.8 s ago',
    'VRAM | 1.0 of 4 GB | measured, Windows counters, 0.8 s ago',
    'Heat | 61 °C | measured, Windows graphics driver, 0.8 s ago',
  ]);
  const several = of('more', PC, (device) => {
    card(device);
    device.gpus.push({ ...structuredClone(device.gpus[0]!), key: '0000:03:00.0' });
    const { metrics } = device.gpus[2]!;
    metrics.busiest_engine_usage = failed(metrics.busiest_engine_usage, 'read_failed');
  });
  assert.equal(several.title, 'Other GPUs');
  assert.equal(several.sum.below, 'The busiest of these 2.');
  assert.deepEqual(lines(several), [
    'Example Card B (1) | 0% | measured, Windows counters, 0.8 s ago',
    'Example Card B (2) | — | read failed, Windows counters',
  ]);
  assert.equal(maybe('more', MAC), null);
  assert.equal(of('more', PC, (device) => { device.state = 'offline'; }).sum.value, '—');
});

test('words of a newer agent are shown as they came', () => {
  const cpu = of('cpu', PC, ({ metrics }) => {
    metrics.cpu_usage = { ...metrics.cpu_usage!, status: 'guessed', source: 'future_\u202esource' };
  });
  assert.equal(cpu.sum.below, 'guessed, future_source, 0.8 s ago');
  assert.equal(cpu.code, 'future_source');
  const count = of('gpu', PC, (device) => {
    Object.assign(device, { gpus: [], main_gpu: null });
    device.metrics.gpu_count = failed(device.metrics.gpu_count, 'incomplete');
  });
  assert.equal(count.code, 'windows_d3dkmt, incomplete');
});
