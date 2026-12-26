import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import type { components } from '../../src/api.d.ts';
import { card, type Card } from '../../src/card.ts';
import { costOf, dollars, monthly, perHour } from '../../src/cost.ts';
import { details } from '../../src/details.ts';
import { fullName } from '../../src/names.ts';
import { DASH, energy, installed, joined, percent, used, watts } from '../../src/numbers.ts';
import { alertLines, totals, type Sum } from '../../src/totals.ts';
import { heatWord, reasonWord } from '../../src/words.ts';

type Devices = components['schemas']['Devices'];

const read = (path: string) => JSON.parse(readFileSync(new URL(`../../../crates/${path}`, import.meta.url), 'utf8'));
const answer = (name: string): Devices => read(`hub/tests/fixtures/${name}.json`);
/** The terminal has a test that reads the same cases (crates/agent/src/view/shown.rs). So a change of a text here
 * is red there, until both say the same. */
const CASES: { rule: string; in: any; out: unknown }[] = read('proto/tests/fixtures/shown.json');

const inAnHour = (watts: number, price: number): string => joined(perHour(watts, price));

/** All numbers from 0.00 to 99.99, but only those at which the text becomes another one. */
function changes(text: (value: number) => string): string[] {
  const all = Array.from({ length: 10_000 }, (_, index) => [(index / 100).toFixed(2), text(index / 100)] as const);
  return all.filter(([, own], index) => own !== all[index - 1]?.[1]).map(([value, own]) => `${value}: ${own}`);
}

/** A sum as the terminal says it. Null if there is none. */
const said = (sum: Sum): string | null =>
  (sum.value === DASH ? null : joined(sum) + (sum.isEstimated ? ' est.' : ''));

const stateOf = (device: Devices['devices'][number], all: Devices): string[] => {
  const { sign, word } = card(device, all, all.now_ms, true).state;
  return [sign, word];
};
/** What the card says of a machine that sends nothing: the state and the text below the numbers, in one sentence. */
const silent = (device: Devices['devices'][number], all: Devices): string => {
  const { state: { word }, foot: [seen] } = card(device, all, all.now_ms, true);
  const text = `${seen!.label.toLowerCase()} ${seen!.value}`.trim();
  return text.startsWith(word) ? text : `${word}, ${text}`;
};
/** GPU, CPU, RAM, its percent, power, heat and cost of an hour. An orange one ends with an exclamation mark, and one
 * that nobody knows is null. The terminal says that a machine is hot, but not that it is normal or warm. */
const readingsOf = (device: Devices['devices'][number], all: Devices): (string | null)[] => {
  const [cpu, gpu, heat, ram, , power] = card(device, all, all.now_ms, true).fields;
  const text = ({ value, tone }: { value: string; tone: string }, more = ''): string | null =>
    (tone === 'missing' ? null : value + more + (tone === 'high' ? '!' : ''));
  const isHot = device.metrics.thermal_state?.high === true;
  const degrees = heat!.unit ? ` ${heat!.unit}${isHot ? ` ${heat!.below}` : ''}` : '';
  return [
    text(gpu!), text(cpu!), text(ram!, ` ${ram!.unit}`), text({ ...ram!, value: ram!.below.split(/ |,/)[0]! }),
    text(power!, ` W${power!.isEstimated ? ' est.' : ''}`), degrees || isHot ? text(heat!, degrees) : null,
    power!.cost.replace(/ est\.$/, '') || null,
  ];
};
const footOf = (foot: Card['foot']): string[] => foot.flatMap((part) =>
  (part ? [`${part.label} ${part.value}`.trim() + (part.isHigh ? '!' : '')] : []));
/** What the live view shows of a card: the hardware, the numbers with the percent of their bars and the words about
 * them, the lines below, what is in the watts of a PC, and a problem. */
const cardOf = (device: Devices['devices'][number], all: Devices): unknown => {
  const { hardware, fields, foot, isSilent, bottom } = card(device, all, all.now_ms, true);
  const numbers = fields.map(({ kind, label, value, unit, isEstimated, bar, below, tone }) => {
    // The page has the percent of a memory and its "est." in the words below.
    const isPart = value !== DASH && (kind === 'ram' || kind === 'vram');
    const est = isEstimated || (isPart && below.includes('est.')) ? ' est.' : '';
    const words = isPart ? below.replace(/^[^,]*(, )?/, '') : below;
    const number = `${label} ${value} ${unit}`.trim() + est + (bar === null ? '' : ` [${Math.round(bar)}]`);
    return number + (words && `, ${words}`) + (tone === 'high' ? '!' : '');
  });
  const { cost } = fields.at(-1)!;
  const { parts } = details(device, all, all.now_ms, true, false);
  return {
    hardware: hardware.filter(Boolean).join(' '), numbers, cost,
    // The other lines have a time, and "foot" has the cases for them.
    foot: isSilent ? [] : footOf(foot),
    // Of a Mac, one number is the whole machine.
    parts: device.platform === 'macos' ? []
      : parts.map(({ label, value, how }) => `${label} ${value}, ${how.split(', ')[0]}`),
    problem: bottom.isProblem ? bottom.text : '',
  };
};
/** The numbers of the whole fleet, and what is missing in them. A terminal says "since midnight" and "at this draw"
 * nowhere, because it has less room. */
const totalsOf = (all: Devices): string[] => {
  const { machines, cores, gpu, memory, power, cost, energy } = totals(all, all.now_ms, true);
  const line = (sum: Sum, below: string): string =>
    [joined(sum).trim() + (sum.isEstimated ? ' est.' : ''), below, sum.phone].join(' | ').trimEnd();
  return [
    line({ ...machines, phone: '' }, machines.below), ...[cores, gpu, memory, power].map((sum) => line(sum, sum.below)),
    line(cost, cost.below.replace(' at this draw', '')), line(energy, energy.phone),
  ];
};
/** A frozen answer with other values. A metric that is null is missing, and so is a value of it. */
function changed(name: string, change: Record<string, any>): Devices {
  const all = answer(name);
  for (const [path, value] of Object.entries(change)) {
    const keys = path.slice(1).split('/');
    const last = keys.pop()!;
    const place = keys.reduce((some, key) => some[key], all as any);
    const isMetric = keys.includes('metrics');
    if (value?.constructor === Object) {
      const some = Object.entries({ ...place[last], ...value }).filter(([, one]) => !isMetric || one !== null);
      place[last] = Object.fromEntries(some);
    } else if (value === null && isMetric) {
      delete place[last];
    } else {
      place[last] = value;
    }
  }
  return all;
}
const alertsOf = (all: Devices): string[] =>
  alertLines(all, all.now_ms).map(({ before, name, after }) => before + name.text + name.number + after);
const sumsOf = (all: Devices): (string | null)[] => {
  const { power, cost, spend } = totals(all, all.now_ms, true);
  return [said(power), said(cost), spend === DASH ? null : spend];
};

const timeOf = ([year, month, day, ...rest]: number[]): number =>
  new Date(year!, month! - 1, day!, ...rest).getTime();

const RULES: Record<string, (from: any) => unknown> = {
  watts,
  'watts from 0.00 to 99.99': () => changes(watts),
  'cost of an hour': ({ watts, cents }) => inAnHour(watts, cents),
  // At 20 cents, 50 W cost one cent.
  'cents an hour from 0.00 to 99.99': () => changes((cents) => inAnHour(cents * 50, 20)),
  'cost of a day': ({ watt_hours, cents }) => dollars(costOf(watt_hours, cents)),
  percent,
  memory: ([bytes, total]) => joined(used(bytes, total)),
  heat: heatWord,
  name: fullName,
  state: ({ state, seen_ms_ago, readings, problems }) => {
    const all = answer('devices-hard');
    const device = all.devices[0]!;
    const last_seen_ms = seen_ms_ago === null ? null : all.now_ms - seen_ms_ago;
    Object.assign(device, { state, problems, last_seen_ms }, readings ? {} : { metrics: {} });
    return stateOf(device, all);
  },
  // The times are those of the computer that runs the test.
  silent: ({ state, seen, now, readings, problems }) => {
    const all = answer('devices-hard');
    const device = all.devices[0]!;
    all.now_ms = timeOf(now);
    Object.assign(device, { state, problems, last_seen_ms: seen && timeOf(seen) }, readings ? {} : { metrics: {} });
    return silent(device, all);
  },
  // A machine of the frozen answer with other values. One that is null is missing.
  readings: ({ machine, change }) => {
    const all = answer('devices');
    const device: any = all.devices[machine]!;
    for (const [path, value] of Object.entries<any>(change)) {
      const keys = path.slice(1).split('/');
      const last = keys.pop()!;
      const place = keys.reduce((some, key) => some[key], device);
      place[last] = value === null || typeof value === 'string' ? value : { ...place[last], ...value };
    }
    return readingsOf(device, all);
  },
  // Each alert names its machine by its place in the list.
  alerts: ({ names, alerts }) => {
    const all = answer('devices');
    names.forEach((name: string, index: number) => { all.devices[index]!.name = name; });
    all.alerts = alerts.map(([kind, index]: [string, number]) =>
      ({ kind, device: all.devices[index]?.id ?? 'unknown', since_ms: null }));
    return alertsOf(all);
  },
  sums: ({ watts, status, watt_hours, cents }) => {
    const all = answer('devices');
    const { power, energy_today } = all.totals;
    all.totals.power = watts === null ? null : { ...power!, value: watts, status };
    all.totals.energy_today = watt_hours === null ? null : { ...energy_today!, value: watt_hours };
    all.price = cents === null ? null : { ...all.price!, cents_per_kwh: cents };
    return sumsOf(all);
  },
  energy: (value) => joined(energy(value)),
  month: ({ watts, cents }) => monthly(watts, cents),
  installed: (bytes) => joined(installed(bytes)),
  reason: (word) => reasonWord(word ?? undefined),
  card: ({ answer: name, machine, change }) => {
    const all = changed(name, change);
    return cardOf(all.devices[machine]!, all);
  },
  totals: ({ answer: name, change }) => totalsOf(changed(name, change)),
  // The two lines of a machine that sends nothing, and since when it has its alert.
  foot: ({ state, seen, now, form, alert, readings }) => {
    const all = answer('devices-hard');
    const device = all.devices[0]!;
    all.now_ms = timeOf(now);
    const form_factor = form && { value: form, source: 'windows_power' };
    const last_seen_ms = seen && timeOf(seen);
    Object.assign(device, { state, last_seen_ms, facts: { ...device.facts, form_factor } });
    Object.assign(device, readings === false ? { metrics: {} } : {});
    all.alerts = alert === undefined ? [] : [{ kind: 'offline', device: device.id, since_ms: alert && timeOf(alert) }];
    return [footOf(card(device, all, all.now_ms, true).foot), ...alertLines(all, all.now_ms).map(({ since }) => since)];
  },
  // One of the two frozen answers of the hub, as it is.
  answer: (name) => {
    const all = answer(name);
    const machines = all.devices.map((device) => [fullName(device.name), ...stateOf(device, all)]);
    const readings = all.devices.map((device) => readingsOf(device, all));
    return { machines, readings, alerts: alertsOf(all), sums: sumsOf(all) };
  },
};

test('the page says what the terminal says', () => {
  const known = Object.keys(RULES);
  for (const { rule, in: from, out } of CASES) {
    assert.ok(known.includes(rule), `nobody here knows the rule "${rule}"`);
    assert.deepEqual(RULES[rule]!(from), out, `${rule}: ${JSON.stringify(from)}`);
  }
  assert.deepEqual([...new Set(CASES.map(({ rule }) => rule))].sort(), known.sort(), 'a rule without a case');
});
