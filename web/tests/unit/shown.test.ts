import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import type { components } from '../../src/api.d.ts';
import { card, type Card } from '../../src/card.ts';
import { costOf, dollars, monthly, perHour } from '../../src/cost.ts';
import { details } from '../../src/details.ts';
import { addEvent, addHistory, asked, begin, graph, lastGap, scale, type Lines } from '../../src/lines.ts';
import { fullName } from '../../src/names.ts';
import { DASH, energy, installed, joined, percent, used, watts } from '../../src/numbers.ts';
import { nextSort, programOf, table, type Table, type View } from '../../src/programs.ts';
import { noAnswer, noSpeed, served, splitName, tokens } from '../../src/servers.ts';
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
  const { hardware, fields, foot, isSilent, problem } = card(device, all, all.now_ms, true);
  const numbers = fields.map(({ kind, label, value, unit, isEstimated, bar, below, tone }) => {
    // The page has the percent of a memory and its "est." in the words below.
    const isPart = value !== DASH && (kind === 'ram' || kind === 'vram');
    const est = isEstimated || (isPart && below.includes('est.')) ? ' est.' : '';
    const words = isPart ? below.replace(/^[^,]*(, )?/, '') : below;
    const number = `${label} ${value} ${unit}`.trim() + est + (bar === null ? '' : ` [${Math.round(bar)}]`);
    return number + (words && `, ${words}`) + (tone === 'high' ? '!' : '');
  });
  const { cost } = fields.at(-1)!;
  const { parts } = details(device, all, all.now_ms, true, false, false);
  return {
    hardware: hardware.filter(Boolean).join(' '), numbers, cost,
    // The other lines have a time, and "foot" has the cases for them.
    foot: isSilent ? [] : footOf(foot),
    // Of a Mac, one number is the whole machine.
    parts: device.platform === 'macos' ? []
      : parts.map(({ label, value, how }) => `${label} ${value}, ${how.split(', ')[0]}`),
    problem,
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

/** The line of the CPU of a machine, and when its history is due. All times are milliseconds after the same moment. An
 * event has its value, the age of the value and its source, and a history has pieces with seconds and a source. */
function pointsOf(steps: [step: string, now: number, ...more: any[]][]): unknown {
  const start = 1_800_000_000_000;
  const mac = answer('devices').devices[0]!;
  const lines = steps.reduce<Lines | null>((lines, [step, after, ...more]) => {
    const now = start + after;
    if (step === 'begin') return begin(lines, now);
    if (step === 'asked') return asked(lines!);
    if (step === 'event') {
      const [value, age_ms = 0, source = 'one'] = more;
      const cpu_usage = { ...mac.metrics.cpu_usage!, value, age_ms, source };
      return addEvent(lines!, { ...mac, metrics: { cpu_usage }, gpus: [], main_gpu: null, power: null }, now);
    }
    const series = more.map(([source, ...pieces]) => ({
      metric: 'cpu_usage', gpu: null, sources: [source], unit: 'percent', status: 'measured', pieces,
    }));
    const history = { device: mac.id, from_ms: start, to_ms: now, step_ms: 1_000, series, breaks: [] };
    return addHistory(lines!, history, null);
  }, null)!;
  const pieces = lines.cpu.map(({ points }) => points.map(([at, value]) => [Math.round(at - start), value]));
  return { pieces, again: lines.again === null ? null : lines.again - start };
}

/** An invented machine with a list. Its name is its id, and each program has its name, its CPU usage and its GB. */
function withPrograms(name: string, { platform = 'windows', ram, programs, ...own }: any): Devices['devices'][number] {
  const device = answer('devices').devices[platform === 'macos' ? 0 : 1]!;
  const bytes = (gb: number): number => Math.round(gb * 2 ** 30);
  if (ram) ['memory_used', 'memory_total'].forEach((name, index) => { device.metrics[name]!.value = bytes(ram[index]); });
  if (ram === null) delete device.metrics.memory_total;
  const rows = (all: [string, number, number][] = []) =>
    all.map(([name, cpu_percent, gb]) => ({ name, cpu_percent, memory_bytes: bytes(gb) }));
  return Object.assign(device, { id: name, name, problems: [], ...own }, { programs: programs && {
    status: 'measured', source: 'one', scope: 'machine', age_ms: 600, window_ms: 5_000, ...programs,
    by_cpu: rows(programs.by_cpu), by_memory: rows(programs.by_memory),
  } });
}
/** The list of the programs after each answer of the hub, in lines: the order and the tabs, the rows with the percent
 * of their two bars, the notes and the choice. A step has the seconds since the first one, and what is not as before. */
function programsOf(steps: { after: number; machines?: [string, any][]; view?: Partial<View>; pick?: string[] }[]): unknown {
  let [before, all]: [Table | null, Devices] = [null, answer('devices')];
  const start = all.now_ms;
  let view: View = { sort: 'cpu', tab: null, isAll: true, isHidden: false, picked: null, isHeld: false };
  return steps.map(({ after, machines, view: other, pick }) => {
    const devices = machines?.map(([name, own]) => withPrograms(name, own)) ?? all.devices;
    all = { ...all, alerts: [], now_ms: start + after * 1_000, devices };
    view = { ...view, ...other };
    const cards = devices.map((device) => card(device, all, all.now_ms, true));
    const picked = pick ? { device: pick[0]!, name: pick[1]!, seen: all.now_ms } : null;
    before = table(before, all, cards, all.now_ms, true, { ...view, picked });
    const { sort, tabs, rows, notes, program } = before;
    return [
      [sort, ...tabs.map(({ name, count }) => `${name?.text ?? 'All'} ${count ?? ''}`.trim())].join(' | '),
      ...rows.map(({ label, machine, cpu, size, cpuBar, sizeBar, isChosen, isOld }) => [
        (isChosen ? '> ' : '') + label, machine.text, cpu, joined(size).trim(), Math.round(cpuBar), Math.round(sizeBar),
      ].join(' | ') + (isOld ? ' | old' : '')),
      // The first one about hidden names is about a button of the page.
      ...notes.filter(({ before }) => !before.startsWith('Names are hidden')).map(({ before, names, after }) =>
        before + names.map(({ text }) => text).join(', ').replace(/, ([^,]*)$/, ' and $1') + after),
      program ? `${program.name} | ${program.device} | ${(all.now_ms - program.seen) / 1_000} s` : 'no choice',
    ];
  });
}
/** The details of a program. `cpu` has the CPU usage of its machine in each second until the list was made. */
function programDetails({ machine, name, isHidden = false, later = 0, cpu = [], now, seen }: any): unknown {
  const device = withPrograms('Desk', machine);
  const all = answer('devices');
  if (now) all.now_ms = timeOf(now);
  const end = all.now_ms - (device.programs?.age_ms ?? 0);
  const points = cpu.map((value: number, index: number) => [end - (cpu.length - 1 - index) * 1_000, value]);
  const lines: Lines = { ...begin(null, all.now_ms), cpu: [{ key: '', points }] };
  const choice = { device: 'Desk', name, seen: seen ? timeOf(seen) : 0 };
  const own = card(device, all, all.now_ms, true);
  const { label, bars, texts } = programOf(choice, device, own, lines, all, all.now_ms + later, true, isHidden);
  return [label, ...bars.map(({ label, value, unit, percent, rest }) =>
    `${`${label} ${value} ${unit}`.trim()} [${Math.round(percent)}+${Math.round(rest)}]`), texts.join(' ')];
}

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
  // Each time without data has its kind, how long ago it ended, and how long it was.
  gap: ({ now, breaks }) => {
    const now_ms = timeOf(now);
    const all = breaks.map(([kind, ago, ms]: [string, number, number]) =>
      ({ kind, from_ms: now_ms - ago - ms, to_ms: now_ms - ago, ms }));
    const history = { device: '', from_ms: now_ms - 300_000, to_ms: now_ms, step_ms: 1_000, series: [], breaks: all };
    return lastGap(addHistory(begin(null, now_ms), history, null), now_ms);
  },
  // How long ago the newest point was, and the last message of the machine.
  caption: ({ now, end, seen }) => {
    const now_ms = timeOf(now);
    const lines: Lines = { ...begin(null, now_ms), cpu: [{ key: '', points: [[now_ms - end, 1]] }] };
    return graph(lines, 'usage', { seen: seen === null ? null : now_ms - seen, hasGpu: true }, now_ms).caption;
  },
  // What the upper line of a graph with these watts stands for.
  'highest watts': (watts: number[]) =>
    scale([{ key: '', points: watts.map((value, index) => [index * 1_000, value]) }]),
  // What the hub says about the model servers of a machine. The terminal makes its short lines of the same.
  servers: ({ servers, hidden = false, silent = false, readings = true }) => {
    const device = { ...answer('devices').devices[0]!, servers, ...(readings ? {} : { metrics: {}, gpus: [] }) };
    const { parts: [, decode, loaded], names, rows, text } = served(device, 0, 0, silent, hidden);
    return {
      decode: decode!.below, loaded: loaded!.value, disk: loaded!.below, text,
      names: names.map(({ name: [start, end], isOld }) => (isOld ? '~' : '') + start + (end && `|${end}`)),
      rows: rows.map(({ name, text, isBright }) => (isBright ? '! ' : '') + name + (text && ` | ${text}`)),
    };
  },
  'no answer': ({ now, age }) => noAnswer(age ?? undefined, timeOf(now)),
  'no speed': (kinds) => noSpeed(kinds),
  'model name': (name) => splitName(name),
  context: (limit) => tokens(limit),
  points: (steps) => pointsOf(steps),
  programs: (steps) => programsOf(steps),
  // What `s` does, also while the names are hidden.
  'next sort': ([sort, isHidden]) => nextSort(sort, isHidden),
  program: (from) => programDetails(from),
  // The same, with the time when it was in the list last.
  'program that left': (from) => programDetails(from),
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
