// The numbers of the whole fleet, and what each of them leaves out. The hub adds them up. Only the memory and
// the VRAM come together here.

import { clock, old } from './age.ts';
import type { components } from './api.d.ts';
import { covers, isCard, valueOf } from './card.ts';
import { cents, costOf, dollars, monthly, perHour } from './cost.ts';
import { nameOf, type Name } from './names.ts';
import { DASH, count, duration, energy, installed, joined, memory, watts, type Shown } from './numbers.ts';
import { served } from './servers.ts';
import { alertWords, list } from './words.ts';

type Schemas = components['schemas'];
type Alert = Schemas['Alert'];
type Device = Schemas['Device'];
type Devices = Schemas['Devices'];
type Total = Schemas['Total'];

export interface Sum extends Shown {
  /** Whether "est." belongs behind the unit. */
  isEstimated: boolean;
  /** The line below. */
  below: string;
  /** What stays of that line on a phone. */
  phone: string;
}

export interface AlertLine {
  kind: string;
  /** The `id` of the machine. */
  device: string;
  /** The name stands alone, because it can be in another script. */
  before: string;
  name: Name;
  after: string;
  since: string;
}

export interface Totals {
  machines: Sum;
  cores: Sum;
  gpu: Sum;
  memory: Sum;
  power: Sum;
  cost: Sum;
  energy: Sum;
  streams: Sum;
  /** `first` comes before `below`. It is null if there is no alert, or if nobody knows. */
  alerts: Sum & { first: AlertLine | null };
  /** What today costs, for the head. Null without a price. */
  spend: string | null;
}

const PARTLY = 'partly measured';
/** So much of the day a machine can miss before the page says so. */
const LITTLE = 0.05;
/** An agent sends its steps of 10 seconds when they are over, so the newest one is never in a sum. */
const OPEN_MS = 15_000;

const sum = (value: string, unit = '', below = '', phone = ''): Sum =>
  ({ value, unit, isEstimated: false, below, phone });
const isEstimated = (of: { status: string }): boolean => of.status === 'estimated';
const estimated = (unit: string, of: { status: string }): string => (isEstimated(of) ? `${unit} est.` : unit);
const without = (counted: number, all: number): string => (counted < all ? `${counted} of ${all} machines` : '');

const UNKNOWN: Totals = {
  machines: sum(DASH),
  cores: sum(DASH),
  gpu: sum(DASH),
  memory: sum(DASH),
  power: sum(DASH),
  cost: sum(DASH),
  energy: sum(DASH),
  streams: sum(DASH),
  alerts: { ...sum(DASH, '', 'not known now'), first: null },
  spend: null,
};

/** `now` is the clock of the hub. `isKnown` is false when the hub has been silent for too long. `all` is null
 * before its first answer. */
export function totals(all: Devices | null, now: number, isKnown: boolean): Totals {
  if (!all) {
    return UNKNOWN;
  }
  const { machines, devices } = all;
  const others = [[machines.stale, 'stale'], [machines.paused, 'paused'], [machines.offline, 'offline']] as const;
  const off = others.filter(([number]) => number > 0).map(([number, state]) => `${number} ${state}`);
  const ofAll = `of ${devices.length}`;
  if (!isKnown) {
    const cost = all.price ? UNKNOWN.cost : NO_PRICE;
    return { ...UNKNOWN, machines: sum(DASH, ofAll), cost, spend: all.price ? DASH : null };
  }
  return {
    machines: sum(String(machines.online), ofAll, list(off)),
    cores: cores(all),
    gpu: gpus(all),
    memory: sizes(all),
    power: power(all),
    cost: cost(all),
    energy: today(all, now),
    streams: streams(all),
    alerts: alerts(all, now),
    spend: spend(all),
  };
}

const isOnline = (device: Device): boolean => device.state === 'online';

function cores({ totals, machines }: Devices): Sum {
  const total = totals.cpu_cores;
  if (!total) {
    return sum(DASH);
  }
  const missing = without(total.machines, machines.online);
  return sum(total.value.toLocaleString('en-US'), '', missing, missing);
}

function gpus({ totals, machines, devices }: Devices): Sum {
  const { apple_gpu_cores: apple, other_gpus: other } = totals;
  const missing = without((apple?.machines ?? 0) + (other?.machines ?? 0), machines.online);
  const counted = devices.filter((one) => isOnline(one) && valueOf(one.metrics, 'gpu_count') !== undefined);
  const cards = counted.flatMap(({ platform, gpus }) => gpus.filter((gpu) => isCard(platform, gpu)));
  const areCards = other !== null && other.value > 0 && cards.length === other.value;
  if (apple) {
    const more = other && other.value > 0 ? `and ${count(other.value, areCards ? 'graphics card' : 'other GPU')}` : '';
    return sum(apple.value.toLocaleString('en-US'), 'cores', list([more, missing]), missing);
  }
  if (!other) {
    return sum(DASH);
  }
  const [value = '', unit] = count(other.value, areCards ? 'card' : 'GPU').split(' ');
  return sum(value, unit, missing, missing);
}

/** What is built in has no ".0", as on the cards. */
function size(bytes: number): Shown {
  const { value, unit } = memory(bytes);
  return { value: value.replace(/\.0$/, ''), unit };
}

function sizes({ totals, machines, devices }: Devices): Sum {
  const { memory: ram, vram } = totals;
  if (!ram) {
    return sum(DASH);
  }
  const pcs = devices.filter((device) => isOnline(device) && device.platform !== 'macos' && device.gpus.length > 0);
  const isPartly = pcs.some(({ gpus }) => gpus.some((gpu) => valueOf(gpu.metrics, 'vram_total') === undefined));
  const cards = vram ? without(vram.machines, pcs.length) || (isPartly ? PARTLY : '') : '';
  const missing = list([without(ram.machines, machines.online), cards && `VRAM ${cards}`]);
  const { value, unit } = size(ram.value + (vram?.value ?? 0));
  return sum(value, unit, list([vram ? 'RAM and VRAM' : 'RAM', missing]), missing);
}

/** Without a machine there is nothing to measure. */
const unmeasured = (devices: Device[]): Sum => sum(DASH, '', devices.length > 0 ? 'not measured' : '');

function power({ totals, machines, devices }: Devices): Sum {
  const total = totals.power;
  if (!total) {
    return unmeasured(devices);
  }
  const missing = without(total.machines, machines.online);
  const scopes = devices.filter(isOnline).flatMap((device) => device.power?.scope ?? []);
  const below = list([missing, leftOut(scopes)]);
  return { ...sum(watts(total.value), 'W', below, missing), isEstimated: isEstimated(total) };
}

function leftOut(scopes: string[]): string {
  const parts = scopes.filter((scope) => scope !== 'machine');
  if (parts.length === 0) {
    return '';
  }
  return parts.every((scope) => scope === 'processor_and_gpus') ? 'PCs: CPU and GPU only' : PARTLY;
}

const NO_PRICE = sum(DASH, '', 'no price for today', 'no price');

/** What an hour costs. It has the machines of the power. */
function cost({ totals, price, machines, devices }: Devices): Sum {
  const total = totals.power;
  if (!price) {
    return NO_PRICE;
  }
  if (!total) {
    return unmeasured(devices);
  }
  const { value, unit } = perHour(total.value, price.cents_per_kwh);
  const missing = without(total.machines, machines.online);
  const month = `${monthly(total.value, price.cents_per_kwh)} a month est. at this draw`;
  return { ...sum(value, unit, list([month, missing]), missing), isEstimated: true };
}

/** An older hub has no field for the price. */
function spend({ totals: { energy_today: total }, price }: Devices): string | null {
  if (!price) {
    return null;
  }
  return total ? dollars(costOf(total.value, price.cents_per_kwh)) : DASH;
}

/** Empty without a price. */
const inCents = (wattHours: number, price: Devices['price']): string =>
  (price ? `${cents(costOf(wattHours, price.cents_per_kwh))} est.` : '');

function today({ totals, devices, now_ms, price }: Devices, now: number): Sum {
  const total = totals.energy_today;
  if (!total) {
    return sum(DASH);
  }
  const isPartly = devices.some(({ energy_today: one }) => {
    // The hub adds it up once a minute, so the day goes only up to then.
    const day = one ? now_ms - one.age_ms - one.since_ms : 0;
    return one !== null && (one.scope !== 'machine' || day - one.covered_ms > Math.max(LITTLE * day, OPEN_MS));
  });
  const parts = list([without(total.machines, devices.length), isPartly ? PARTLY : '']);
  const { value, unit } = energy(total.value);
  const amount = [inCents(total.value, price), begin(total, now)].filter(Boolean).join(' ');
  return { ...sum(value, unit, list([amount, parts]), parts), isEstimated: isEstimated(total) };
}

/** The midnight of the hub, which can be another time in the zone of the browser. */
function begin({ since_ms }: Total, now: number): string {
  if (since_ms === undefined) {
    return '';
  }
  const time = clock(since_ms, now);
  return `since ${time === '00:00' ? 'midnight' : time}`;
}

/** No agent sends streams yet, so there is only a reason. "No" is said only if every machine says it. The models of a
 * stale one are on its card, but not in the sum. */
function streams({ totals: { servers }, machines: { online, stale }, devices }: Devices): Sum {
  const isAll = online > 0 && stale === 0 && servers?.machines === online;
  if (isAll && servers.sum.models?.value === 0) {
    return sum(DASH, '', 'no model loaded', 'no model');
  }
  return isAll && devices.filter(isOnline).every((one) => one.servers?.list.length === 0)
    ? sum(DASH, '', 'no model server', 'no server') : sum(DASH, '', 'no machine reports it', 'not reported');
}

const ORDER = ['offline', 'heat', 'memory_pressure', 'stale'];

/** The most important one first. */
export function alertLines({ alerts, devices }: Devices, now: number): AlertLine[] {
  const rank = ({ kind }: Alert): number => (ORDER.includes(kind) ? ORDER.indexOf(kind) : ORDER.length);
  return [...alerts].sort((a, b) => rank(a) - rank(b)).map(({ kind, device, since_ms, ports = [] }) => {
    const [before, after] = alertWords(kind);
    const name = nameOf(devices.find(({ id }) => id === device)?.name ?? '');
    const areMore = ports.length > 1;
    // With several ports it is the time of the first one.
    const since = since_ms === null ? 'beginning not known'
      : `${areMore ? 'the first ' : ''}since ${clock(since_ms, now)}`;
    const all = ports.join(', ').replace(/, (?=\d+$)/, ' and ');
    const at = all && `port${areMore ? 's' : ''} ${all}`;
    return { kind, device, before, name, after, since: list([at, since]) };
  });
}

function alerts(all: Devices, now: number): Totals['alerts'] {
  const lines = alertLines(all, now);
  const more = lines.length > 1 ? `${lines.length - 1} more` : '';
  return { ...sum(String(lines.length), '', more), first: lines[0] ?? null };
}

/** One machine in the list behind a sum. */
export interface Row {
  name: Name;
  value: string;
  about: string;
}

export type Behind = 'machines' | 'cores' | 'gpu' | 'memory' | 'power' | 'cost' | 'energy' | 'streams';

/** All machines, also those that are missing in the sum. */
export function rows(kind: Behind, all: Devices, now: number, isKnown: boolean): Row[] {
  const { devices, now_ms, price } = all;
  return devices.map((device) => {
    const head = { name: nameOf(device.name) };
    if (!isKnown) {
      return { ...head, value: DASH, about: 'not known' };
    }
    // Only these two count a machine that is not online.
    const isIn = isOnline(device) || kind === 'machines' || kind === 'energy';
    const own = isIn ? share(kind, device, price, now, now - now_ms) : null;
    // The energy also begins with nothing after each midnight.
    const none = kind === 'energy' ? 'nothing for today yet' : 'not measured';
    const [value, about] = own ?? [DASH, isIn ? none : device.state];
    return { ...head, value, about };
  });
}

/** What one machine adds to a sum, and what to say about it. `later` is the time since the ages were right. */
function share(
  kind: Behind, device: Device, price: Devices['price'], now: number, later: number,
): [string, string] | null {
  const { platform, metrics, gpus, state, last_seen_ms: seen, power, energy_today } = device;
  const age = (ms: number): string => `${old(ms + later)} old`;
  switch (kind) {
    case 'streams': {
      const { parts: [first], text } = served(device, now, later, false, false);
      return [first!.value, first!.below || text.replace(/\.$/, '')];
    }
    case 'machines':
      return [state, isOnline(device) || seen === null ? '' : `last seen ${clock(seen, now)}`];
    case 'cores': {
      const number = valueOf(metrics, 'cpu_physical_cores');
      return number === undefined ? null : [String(number), ''];
    }
    case 'gpu': {
      const isMac = platform === 'macos';
      const number = isMac ? valueOf(gpus[0]?.metrics, 'cores') : valueOf(metrics, 'gpu_count');
      if (number === undefined) {
        return null;
      }
      const areCards = gpus.length > 0 && gpus.every((gpu) => isCard(platform, gpu));
      return [count(number, isMac ? 'core' : areCards ? 'graphics card' : 'GPU'), ''];
    }
    case 'memory': {
      const ram = valueOf(metrics, 'memory_total');
      if (ram === undefined) {
        return null;
      }
      const vram = gpus.reduce((all, gpu) => all + (valueOf(gpu.metrics, 'vram_total') ?? 0), 0);
      return [joined(size(ram + vram)), vram > 0 ? `RAM and ${joined(installed(vram))} VRAM` : 'RAM'];
    }
    case 'power':
    case 'cost': {
      if (!power) {
        return null;
      }
      const own = `${watts(power.value)} ${estimated('W', power)}`;
      const about = list([covers(device, power.scope), age(power.age_ms)]);
      if (kind === 'power') {
        return [own, about];
      }
      return price && [`${joined(perHour(power.value, price.cents_per_kwh))} est.`, list([own, about])];
    }
    case 'energy': {
      if (!energy_today) {
        return null;
      }
      const { value, unit } = energy(energy_today.value);
      const measured = `${duration(energy_today.covered_ms / 1_000)} measured`;
      return [
        `${value} ${estimated(unit, energy_today)}`,
        list([
          inCents(energy_today.value, price), covers(device, energy_today.scope), measured, age(energy_today.age_ms),
        ]),
      ];
    }
  }
}
