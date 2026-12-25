import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import type { components } from '../../src/api.d.ts';
import { card } from '../../src/card.ts';
import { costOf, dollars, perHour } from '../../src/cost.ts';
import { fullName } from '../../src/names.ts';
import { DASH, joined, percent, used, watts } from '../../src/numbers.ts';
import { alertLines, totals, type Sum } from '../../src/totals.ts';
import { heatWord } from '../../src/words.ts';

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
const alertsOf = (all: Devices): string[] =>
  alertLines(all, all.now_ms).map(({ before, name, after }) => before + name.text + name.number + after);
const sumsOf = (all: Devices): (string | null)[] => {
  const { power, cost, spend } = totals(all, all.now_ms, true);
  return [said(power), said(cost), spend === DASH ? null : spend];
};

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
    const time = ([year, month, day, ...rest]: number[]): number => new Date(year!, month! - 1, day!, ...rest).getTime();
    all.now_ms = time(now);
    Object.assign(device, { state, problems, last_seen_ms: seen && time(seen) }, readings ? {} : { metrics: {} });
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
