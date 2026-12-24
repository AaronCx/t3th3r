import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { clock } from '../../src/age.ts';
import type { components } from '../../src/api.d.ts';
import { alertLines, rows, totals, type Row, type Sum, type Totals } from '../../src/totals.ts';

type Schemas = components['schemas'];
type Devices = Schemas['Devices'];
type Total = Schemas['Total'];

// The hub compares its own answer with the same file.
const file = new URL('../../../crates/hub/tests/fixtures/devices.json', import.meta.url);
const read = (change: (all: Devices) => void = () => {}): Devices => {
  const all = JSON.parse(readFileSync(file, 'utf8'));
  change(all);
  return all;
};
const NOW = read().now_ms;

const of = (change?: (all: Devices) => void): Totals => totals(read(change), NOW, true);
/** The unit with "est." behind it, as on the page. */
const sum = (value: string, unit = '', below = '', phone = ''): Sum => {
  const own = unit.replace(/ ?est\.$/, '');
  return { value, unit: own, isEstimated: own !== unit, below, phone };
};

/** The local midnight before `NOW`, and the end of the last sum so long after it. */
const MIDNIGHT = new Date(2027, 0, 15).getTime();
const HOUR = 3_600_000;
/** All four machines have measured everything since midnight. It is noon, and there is no price. */
function fullDay(all: Devices): void {
  all.price = null;
  all.now_ms = MIDNIGHT + 12 * HOUR + 30_000;
  Object.assign(all.totals.energy_today!, { since_ms: MIDNIGHT, status: 'measured' });
  for (const device of all.devices) {
    const whole = { scope: 'machine', status: 'measured', since_ms: MIDNIGHT, age_ms: 30_000, covered_ms: 12 * HOUR };
    Object.assign(device.energy_today!, whole);
  }
}
const energyOf = (change: (all: Devices) => void): Sum => {
  const all = read(fullDay);
  change(all);
  return totals(all, all.now_ms, true).energy;
};

test('the sums of the frozen answer of the hub', () => {
  // In one zone of the world this day of the hub begins at midnight.
  const since = clock(1800000000000, NOW).replace('00:00', 'midnight');
  assert.deepEqual(of(), {
    machines: sum('2', 'of 4', '1 paused, 1 offline'),
    cores: sum('20'),
    gpu: sum('20', 'cores', 'and 2 other GPUs'),
    memory: sum('88', 'GB', 'RAM and VRAM'),
    power: sum('204', 'W est.', 'PCs: CPU and GPU only'),
    cost: sum('4.1', '¢/h est.', '$29 a month est. at this draw'),
    energy: sum('0.5', 'kWh est.', `11 cents est. since ${since}, partly measured`, 'partly measured'),
    streams: sum('—', '', 'not there yet', 'not yet'),
    alerts: { ...sum('2', '', '1 more'), first: alertLines(read(), NOW)[0] },
    spend: '$0.11',
  });
});

test('all machines that are not online are named, because their numbers left the sums', () => {
  const machines = (change: Partial<Devices['machines']>): Sum =>
    of((all) => { Object.assign(all.machines, change); }).machines;
  assert.equal(machines({ online: 0, stale: 1, paused: 1, offline: 2 }).below, '1 stale, 1 paused, 2 offline');
  assert.equal(machines({ online: 4, stale: 0, paused: 0, offline: 0 }).below, '');
  assert.equal(machines({ online: 0 }).value, '0');
});

test('a sum without one machine says so, also on a phone', () => {
  const less = of((all) => {
    for (const one of ['cpu_cores', 'memory', 'power'] as const) {
      all.totals[one]!.machines = 1;
    }
    all.totals.apple_gpu_cores = null;
  });
  assert.deepEqual(less.cores, sum('20', '', '1 of 2 machines', '1 of 2 machines'));
  assert.deepEqual(less.gpu, sum('2', 'GPUs', '1 of 2 machines', '1 of 2 machines'));
  assert.deepEqual(less.memory, sum('88', 'GB', 'RAM and VRAM, 1 of 2 machines', '1 of 2 machines'));
  // The Mac is in its sum, and the PC does not know its GPUs.
  const unknown = of((all) => { all.totals.other_gpus = null; });
  assert.deepEqual(unknown.gpu, sum('20', 'cores', '1 of 2 machines', '1 of 2 machines'));
  // A missing machine and watts that are only a part, both at once.
  assert.deepEqual(less.power, sum('204', 'W est.', '1 of 2 machines, PCs: CPU and GPU only', '1 of 2 machines'));
  const cost = sum('4.1', '¢/h est.', '$29 a month est. at this draw, 1 of 2 machines', '1 of 2 machines');
  assert.deepEqual(less.cost, cost);
});

test('a sum without any machine is missing and not 0', () => {
  const none = of((all) => {
    for (const name of Object.keys(all.totals) as (keyof Devices['totals'])[]) {
      all.totals[name] = null;
    }
  });
  assert.deepEqual(none.cores, sum('—'));
  assert.deepEqual(none.gpu, sum('—'));
  assert.deepEqual(none.memory, sum('—'));
  assert.deepEqual(none.power, sum('—', '', 'not measured'));
  assert.deepEqual(none.energy, sum('—'));
  // There is a price, so it does not say that there is none.
  assert.deepEqual(none.cost, sum('—', '', 'not measured'));
  assert.equal(none.spend, '—');
});

test('without a machine nothing is said to be not measured', () => {
  const nobody = of((all) => {
    all.devices = [];
    Object.assign(all.totals, { power: null, energy_today: null });
  });
  assert.deepEqual([nobody.power, nobody.cost], [sum('—'), sum('—')]);
});

test('without a price there is no amount anywhere', () => {
  const none = of((all) => { all.price = null; });
  assert.deepEqual(none.cost, sum('—', '', 'no price for today', 'no price'));
  assert.equal(none.spend, null);
  assert.doesNotMatch(JSON.stringify(none), /cent|\$/);
  assert.doesNotMatch(JSON.stringify(rows('energy', read((all) => { all.price = null; }), NOW, true)), /cent|\$/);
  // An older hub does not have the field.
  const older = (isKnown: boolean): Totals =>
    totals(read((all) => { delete (all as Partial<Devices>).price; }), NOW, isKnown);
  assert.deepEqual([older(true).spend, older(false).spend], [null, null]);
  // Also not a dash that hides behind the missing watts.
  const both = of((all) => { all.price = null; all.totals.power = null; });
  assert.deepEqual(both.cost, sum('—', '', 'no price for today', 'no price'));
});

test('a cost says "est." also if everything is measured the whole day', () => {
  const all = read((all) => {
    fullDay(all);
    all.price = { cents_per_kwh: 25, from: '2027-01-01' };
    Object.assign(all.totals.power!, { status: 'measured', value: 225 });
    for (const { power } of all.devices) {
      Object.assign(power ?? {}, { status: 'measured', scope: 'machine' });
    }
  });
  const { power, cost, energy, spend } = totals(all, all.now_ms, true);
  assert.deepEqual(power, sum('225', 'W'));
  assert.deepEqual(cost, sum('5.6', '¢/h est.', '$41 a month est. at this draw'));
  assert.deepEqual(energy, sum('0.5', 'kWh', '14 cents est. since midnight'));
  assert.equal(spend, '$0.14');
});

test('the amount of today is made from the energy and not from its rounded number', () => {
  const day = (wattHours: number): [string | null, string] => {
    const { spend, energy } = of((all) => {
      all.totals.energy_today!.value = wattHours;
      delete all.totals.energy_today!.since_ms;
    });
    return [spend, energy.below];
  };
  assert.deepEqual(day(2_350), ['$0.47', '47 cents est., partly measured']);
  assert.deepEqual(day(15), ['<$0.01', 'less than 1 cent est., partly measured']);
  assert.deepEqual(day(6_150), ['$1.23', '$1.23 est., partly measured']);
});

test('the GPUs of PCs stand below the cores, or alone without a Mac', () => {
  const gpu = (count: number, change: (all: Devices) => void = () => {}): string => {
    const { value, unit, below } = of((all) => {
      Object.assign(all.totals.other_gpus!, { value: count });
      change(all);
    }).gpu;
    return [value, unit, below].join('|');
  };
  const noMac = (all: Devices): void => {
    all.totals.apple_gpu_cores = null;
    all.machines.online = 1;
    all.devices[0]!.state = 'offline';
  };
  // The only card of the example is the second GPU of the PC.
  assert.equal(gpu(1), '20|cores|and 1 graphics card');
  assert.equal(gpu(2), '20|cores|and 2 other GPUs');
  assert.equal(gpu(0), '20|cores|');
  assert.equal(gpu(1, noMac), '1|card|');
  assert.equal(gpu(2, noMac), '2|GPUs|');
  assert.equal(gpu(0, noMac), '0|GPUs|');
  // A PC that did not count its GPUs has a card, but the sum has only the GPU of another PC.
  assert.equal(gpu(1, (all) => {
    const pc = all.devices[1]!;
    all.devices[2] = { ...structuredClone(pc), id: '3', gpus: [pc.gpus[0]!] };
    all.machines.online = 3;
    delete pc.metrics.gpu_count;
  }), '20|cores|and 1 other GPU, 2 of 3 machines');
  // A card in a machine that is off is not in the sum.
  assert.equal(gpu(1, (all) => { all.devices[1]!.state = 'offline'; }), '20|cores|and 1 other GPU');
});

test('the memory says whether VRAM is in it', () => {
  const memory = (vram: Total | null): Sum => of((all) => { all.totals.vram = vram; }).memory;
  assert.deepEqual(memory(null), sum('80', 'GB', 'RAM'));
  const both = of((all) => {
    all.devices[2] = { ...all.devices[1]!, id: '3' };
    all.machines.online = 3;
    all.totals.memory!.machines = 3;
  });
  assert.equal(both.memory.below, 'RAM and VRAM, VRAM 1 of 2 machines');
  assert.equal(both.memory.phone, 'VRAM 1 of 2 machines');
  // A PC without a GPU has no VRAM that could be missing.
  const without = of((all) => {
    all.devices[2] = { ...all.devices[1]!, id: '3', gpus: [], main_gpu: null };
    all.machines.online = 3;
    all.totals.memory!.machines = 3;
  });
  assert.deepEqual(without.memory, sum('88', 'GB', 'RAM and VRAM'));
  // One that did not say how much it has is missing in the sum.
  const part = of((all) => { delete all.devices[1]!.gpus[0]!.metrics.vram_total; }).memory;
  assert.deepEqual(part, sum('88', 'GB', 'RAM and VRAM, VRAM partly measured', 'VRAM partly measured'));
  // VRAM alone is no memory of the fleet.
  assert.deepEqual(of((all) => { all.totals.memory = null; }).memory, sum('—'));
});

test('a whole size has no decimal, as on the cards', () => {
  const memory = (ram: number): string => of((all) => {
    all.totals.vram = null;
    all.totals.memory!.value = ram * 2 ** 30;
  }).memory.value;
  assert.deepEqual([15.99, 47, 47.1, 63.06, 100].map(memory), ['16', '47', '47.1', '63.1', '100']);
});

test('what the watts of the fleet leave out', () => {
  const power = (first: string, second: string): string => of((all) => {
    all.devices[0]!.power!.scope = first;
    all.devices[1]!.power!.scope = second;
  }).power.below;
  assert.equal(power('machine', 'machine'), '');
  assert.equal(power('machine', 'processor_and_gpus'), 'PCs: CPU and GPU only');
  for (const scope of ['chip', 'processor', 'gpus', 'future_scope']) {
    assert.equal(power(scope, 'processor_and_gpus'), 'partly measured');
    assert.equal(power('machine', scope), 'partly measured');
  }
  const measured = of((all) => { all.totals.power!.status = 'measured'; });
  assert.equal(measured.power.unit, 'W');
});

test('the energy of a whole day says only since when', () => {
  assert.deepEqual(energyOf(() => {}), sum('0.5', 'kWh', 'since midnight'));
});

test('the day of the hub can begin at another time here', () => {
  const since = (since_ms: number): string => energyOf((all) => {
    all.totals.energy_today!.since_ms = since_ms;
  }).below;
  assert.equal(since(MIDNIGHT + 6 * HOUR), 'since 06:00');
  assert.equal(since(MIDNIGHT - 3 * HOUR), 'since Thu 21:00');
});

test('energy with a hole, a missing machine, or without a part of a machine is a lower bound', () => {
  const partly = 'partly measured';
  const covered = (ms: number): Sum => energyOf((all) => { all.devices[2]!.energy_today!.covered_ms = ms; });
  assert.equal(covered(0.95 * (12 * HOUR)).phone, '');
  assert.deepEqual(covered(0.95 * (12 * HOUR) - 1), sum('0.5', 'kWh', `since midnight, ${partly}`, partly));
  const scope = energyOf((all) => { all.devices[1]!.energy_today!.scope = 'processor_and_gpus'; });
  assert.equal(scope.below, `since midnight, ${partly}`);
  const missing = (all: Devices): void => {
    all.devices[3]!.energy_today = null;
    all.totals.energy_today!.machines = 3;
  };
  // It counts all machines, not only those that are online.
  assert.deepEqual(energyOf(missing), sum('0.5', 'kWh', 'since midnight, 3 of 4 machines', '3 of 4 machines'));
  const both = energyOf((all) => {
    missing(all);
    all.devices[2]!.energy_today!.covered_ms = 0;
  });
  assert.equal(both.phone, `3 of 4 machines, ${partly}`);
});

test('the hub adds the energy up once a minute, so the last minute is no hole', () => {
  const early = energyOf((all) => {
    all.now_ms = MIDNIGHT + 5 * 60_000;
    for (const { energy_today } of all.devices) {
      Object.assign(energy_today!, { age_ms: 59_000, covered_ms: 4 * 60_000 });
    }
  });
  assert.equal(early.below, 'since midnight');
});

test('the last 10 s before a sum are not in it yet, and that is no hole either', () => {
  const after = (minutes: number, missing: number): string => energyOf((all) => {
    // The hub added it up 5 s after a full minute.
    all.now_ms = MIDNIGHT + minutes * 60_000 + 35_000;
    for (const { energy_today } of all.devices) {
      Object.assign(energy_today!, { age_ms: 30_000, covered_ms: minutes * 60_000 + 5_000 - missing });
    }
  }).phone;
  for (const minutes of [1, 2, 3, 4, 60]) {
    assert.equal(after(minutes, 10_000), '', `${minutes} min`);
  }
  assert.equal(after(1, 20_000), 'partly measured');
  assert.equal(after(60, 181_000), 'partly measured');
});

test('the alerts have an order, and one of an unknown kind is there too', () => {
  const all = read(({ alerts, devices }) => {
    const kinds = ['future_kind', 'stale', 'memory_pressure', 'heat', 'offline'];
    alerts.splice(0, 2, ...kinds.map((kind, index) => ({ kind, device: devices[index % 4]!.id, since_ms: null })));
  });
  const lines = alertLines(all, NOW).map(({ before, name, after }) => before + name.text + after);
  assert.deepEqual(lines, [
    'Example Mac is offline', 'Example Desktop is hot', 'Memory tight on Example Laptop',
    'Example PC does not answer', 'future_kind: Example Mac',
  ]);
  const { alerts } = totals(all, NOW, true);
  assert.deepEqual([alerts.value, alerts.first!.after, alerts.below], ['5', ' is offline', '4 more']);
});

test('an alert says since when', () => {
  const [heat, memory] = alertLines(read(), NOW);
  assert.equal(heat!.since, 'beginning not known');
  assert.equal(memory!.since, `since ${clock(1800009960000, NOW)}`);
  assert.equal(memory!.device, read().devices[0]!.id);
});

test('an alert for a machine that is not in the list has a name too', () => {
  const [first] = alertLines(read((all) => { all.alerts[0]!.device = 'other'; }), NOW);
  assert.deepEqual([first!.device, first!.name], ['other', { text: 'unnamed', number: '' }]);
});

test('no alert is a 0, and one has nothing behind it', () => {
  const alerts = (count: number): Totals['alerts'] => of((all) => { all.alerts.splice(count); }).alerts;
  assert.deepEqual(alerts(0), { ...sum('0'), first: null });
  assert.equal(alerts(1).below, '');
  assert.equal(alerts(1).first!.name.text, 'Example Mac');
});

test('without news from the hub no sum is known', () => {
  assert.deepEqual(totals(read(), NOW + HOUR, false), {
    machines: sum('—', 'of 4'),
    cores: sum('—'),
    gpu: sum('—'),
    memory: sum('—'),
    power: sum('—'),
    cost: sum('—'),
    energy: sum('—'),
    streams: sum('—', '', 'not there yet', 'not yet'),
    alerts: { ...sum('—', '', 'not known now'), first: null },
    spend: '—',
  });
});

test('before the first answer of the hub there is not even a number of machines', () => {
  const none = totals(null, NOW, true);
  assert.deepEqual(none, { ...totals(read(), NOW, false), machines: sum('—'), spend: null });
});

test('behind each sum are all machines, also those that are not in it', () => {
  const lines = (list: Row[]): string[] => list.map(({ name, value, about }) => `${name.text}: ${value} | ${about}`);
  const now = NOW + 2_000;
  assert.deepEqual(lines(rows('machines', read(), now, true)), [
    'Example Mac: online | ', 'Example PC: online | ',
    `Example Laptop: offline | last seen ${clock(1800006800000, NOW)}`,
    `Example Desktop: paused | last seen ${clock(1800009400000, NOW)}`,
  ]);
  const never = read(({ devices }) => { devices[2]!.last_seen_ms = null; });
  assert.equal(lines(rows('machines', never, now, true))[2], 'Example Laptop: offline | ');
  assert.deepEqual(lines(rows('cores', read(), now, true)), [
    'Example Mac: 12 | ', 'Example PC: 8 | ', 'Example Laptop: — | offline', 'Example Desktop: — | paused',
  ]);
  assert.deepEqual(lines(rows('gpu', read(), now, true)).slice(0, 2), [
    'Example Mac: 20 cores | ', 'Example PC: 2 GPUs | ',
  ]);
  assert.deepEqual(lines(rows('memory', read(), now, true)).slice(0, 2), [
    'Example Mac: 48 GB | RAM', 'Example PC: 40 GB | RAM and 8 GB VRAM',
  ]);
  assert.deepEqual(lines(rows('power', read(), now, true)), [
    'Example Mac: 18.5 W | whole machine, 2 s old', 'Example PC: 186 W est. | CPU and GPU, 3 s old',
    'Example Laptop: — | offline', 'Example Desktop: — | paused',
  ]);
  // The energy counts all of them.
  assert.deepEqual(lines(rows('energy', read(), now, true)), [
    'Example Mac: 51 Wh | 1 cent est., whole machine, 2 h 46 min measured, 33 s old',
    'Example PC: 0.5 kWh est. | 9 cents est., CPU and GPU, 2 h 29 min measured, 33 s old',
    'Example Laptop: 8 Wh | less than 1 cent est., whole machine, 25 min measured, 33 s old',
    'Example Desktop: 21 Wh | less than 1 cent est., whole machine, 2 h 36 min measured, 33 s old',
  ]);
  assert.deepEqual(lines(rows('cost', read(), now, true)), [
    'Example Mac: 0.37 ¢/h est. | 18.5 W, whole machine, 2 s old',
    'Example PC: 3.7 ¢/h est. | 186 W est., CPU and GPU, 3 s old',
    'Example Laptop: — | offline', 'Example Desktop: — | paused',
  ]);
  const missing = read((all) => {
    all.devices[0]!.power = null;
    all.devices[1]!.energy_today = null;
    delete all.devices[1]!.metrics.memory_total;
    all.devices[1]!.gpus = [];
    delete all.devices[1]!.metrics.gpu_count;
  });
  assert.equal(lines(rows('power', missing, now, true))[0], 'Example Mac: — | not measured');
  // Every night for up to a minute, and nobody has stopped measuring.
  assert.equal(lines(rows('energy', missing, now, true))[1], 'Example PC: — | nothing for today yet');
  assert.equal(lines(rows('memory', missing, now, true))[1], 'Example PC: — | not measured');
  assert.equal(lines(rows('gpu', missing, now, true))[1], 'Example PC: — | not measured');
  assert.equal(lines(rows('cost', missing, now, true))[0], 'Example Mac: — | not measured');
  for (const kind of ['machines', 'cores', 'gpu', 'memory', 'power', 'cost', 'energy'] as const) {
    assert.ok(rows(kind, read(), now, false).every(({ value, about }) => value === '—' && about === 'not known'));
  }
});
