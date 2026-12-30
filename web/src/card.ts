// What the card of a machine shows. `now` is always the clock of the hub.

import { clock, old } from './age.ts';
import type { components } from './api.d.ts';
import { perHour } from './cost.ts';
import { nameOf, visible, type Name } from './names.ts';
import {
  DASH, count, degrees, duration, installed, joined, memory, percent, rpm, used, watts, type Shown,
} from './numbers.ts';
import { heatWord, list, pressureWord, problemWord, reasonWord, scopeWord } from './words.ts';

type Schemas = components['schemas'];
type Alert = Schemas['Alert'];
type Device = Schemas['Device'];
/** What the hub says besides the machines. */
type Hub = Pick<Schemas['Devices'], 'alerts' | 'price'>;
type Gpu = Schemas['Gpu'];
// A machine can leave out every metric.
type Metric = Schemas['Metric'] | undefined;
type Metrics = Record<string, Metric>;

/** One of the six numbers. */
export interface Field {
  kind: 'cpu' | 'gpu' | 'heat' | 'ram' | 'vram' | 'swap' | 'page_file' | 'power';
  label: string;
  value: string;
  unit: string;
  /** Whether "est." belongs behind the unit. The memory has it in the line below. */
  isEstimated: boolean;
  /** 0 to 100. Null if there is no bar. */
  bar: number | null;
  /** What the watts cost. It stands above `below`. */
  cost: string;
  below: string;
  /** `high` has the color of an alert. */
  tone: 'normal' | 'high' | 'missing';
}

/** One of the two small texts below the numbers. */
export interface Part {
  label: string;
  value: string;
  isHigh: boolean;
}

/** The GPUs that are not the main one. */
export interface MoreGpus {
  label: string;
  value: string;
  bar: number | null;
  /** What stands behind the value. */
  rest: Shown[];
  isHigh: boolean;
}

export interface Card {
  id: string;
  name: Name;
  picture: 'laptop' | 'mini' | 'tower' | 'box';
  /** Two lines, as in the picture of the page. */
  hardware: [string, string];
  state: { sign: 'online' | 'stale' | 'paused' | 'offline' | 'look' | 'unknown'; word: string };
  /** The frame has the color of an alert. */
  isAlert: boolean;
  isDimmed: boolean;
  /** Without any reading. The state says why. */
  isSilent: boolean;
  /** When the hub has heard it last. */
  seen: number | null;
  /** False only if the machine says so. */
  hasGpu: boolean;
  fields: Field[];
  foot: [Part | null, Part | null];
  more: MoreGpus | null;
  bottom: { text: string; isProblem: boolean };
}

const CARD_BYTES = 2 * 2 ** 30;

/** Whether this is a graphics card. A processor can contain a GPU, which has little memory of its own. */
export const isCard = (platform: string | null, gpu: Gpu): boolean =>
  platform !== 'macos' && (valueOf(gpu.metrics, 'vram_total') ?? 0) >= CARD_BYTES;

export const valueOf = (metrics: Metrics | undefined, name: string): number | undefined => metrics?.[name]?.value;

/** What the watts of a machine contain. Only some GPUs have watts of their own. */
export const covers = ({ gpus }: Device, scope: string): string =>
  scopeWord(scope, gpus.filter((gpu) => valueOf(gpu.metrics, 'board_power') !== undefined).length);

const isMissing = (value: number | undefined): value is undefined => value === undefined;
const part = (label: string, value = '', isHigh = false): Part => ({ label, value, isHigh });

/** What a screen reader says for a value. It would skip the dash. */
export const spoken = (label: string, { value, unit }: Shown, ...more: string[]): string =>
  `${label}: ${list([value === DASH ? 'no value' : `${value} ${unit}`.trim(), ...more])}`;

/** The names of all GPUs by their keys. Those with the same name have a number. */
export function gpuNames({ platform, gpus }: Device): Map<string, string> {
  const names = gpus.map((gpu) =>
    visible(gpu.name?.value ?? '').trim() || (isCard(platform, gpu) ? 'Graphics card' : 'GPU'));
  return new Map(gpus.map(({ key }, index) => {
    const name = names[index]!;
    const before = names.slice(0, index).filter((other) => other === name).length;
    return [key, names.indexOf(name) === names.lastIndexOf(name) ? name : `${name} (${before + 1})`];
  }));
}

/** `isKnown` is false when the hub has been silent for too long. Then only the names and the hardware stay. */
export function card(device: Device, { alerts, price }: Hub, now: number, isKnown: boolean): Card {
  const own = isKnown ? alerts.filter((alert) => alert.device === device.id) : [];
  const isWaiting = device.state === 'stale' && !hasReading(device);
  // The state says already why there is no value.
  const isSilent = !isKnown || isWaiting || device.state === 'offline' || device.state === 'paused';
  const { problems } = device;
  const problem = problems.includes('unsupported_version') ? 'unsupported_version' : problems[0];
  return {
    id: device.id,
    name: nameOf(device.name),
    picture: picture(device),
    hardware: hardware(device),
    state: isKnown ? state(device, isWaiting, now) : { sign: 'unknown', word: 'not known' },
    isAlert: own.length > 0,
    isDimmed: isKnown && device.state === 'stale',
    isSilent,
    seen: device.last_seen_ms,
    hasGpu: valueOf(device.metrics, 'gpu_count') !== 0,
    fields: fields(device, price, isSilent),
    foot: isSilent ? silentFoot(device, own, now, isKnown) : foot(device),
    more: moreGpus(device, isSilent),
    bottom: isKnown && problem !== undefined
      ? { text: problemWord(problem), isProblem: true }
      : { text: 'not there yet, needs your model servers', isProblem: false },
  };
}

function hasReading({ metrics, gpus }: Device): boolean {
  const all = [metrics, ...gpus.map((gpu) => gpu.metrics)].flatMap((some) => Object.values(some));
  // Only hardware has no age.
  return all.some((metric) => metric.age_ms !== undefined);
}

export const mainGpu = ({ gpus, main_gpu }: Device): Gpu | undefined => gpus.find((gpu) => gpu.key === main_gpu);

/** All of them, the main one first. */
export function gpusOf(device: Device): Gpu[] {
  const main = mainGpu(device);
  return main ? [main, ...device.gpus.filter((gpu) => gpu !== main)] : device.gpus;
}

function picture({ platform, facts }: Device): Card['picture'] {
  const form = facts.form_factor?.value;
  if (form === 'laptop') {
    return 'laptop';
  }
  if (form !== 'desktop' || platform === null) {
    return 'box';
  }
  return platform === 'macos' ? 'mini' : 'tower';
}

function hardware(device: Device): Card['hardware'] {
  const { platform, metrics, gpus, facts } = device;
  const several = (number: number | undefined, one: string): string => (isMissing(number) ? '' : count(number, one));
  const total = valueOf(metrics, 'memory_total');
  const ram = isMissing(total) ? '' : joined(installed(total));
  const cores = several(valueOf(metrics, 'cpu_physical_cores'), 'CPU core');
  if (platform === 'macos') {
    const first = list([visible(facts.cpu_name?.value ?? ''), cores]);
    return lines(first, list([several(valueOf(mainGpu(device)?.metrics, 'cores'), 'GPU core'), ram]));
  }
  const cards = gpus.filter((gpu) => isCard(platform, gpu)).map((gpu) => valueOf(gpu.metrics, 'vram_total') ?? 0);
  if (cards.length > 0) {
    const largest = `with ${joined(installed(Math.max(...cards)))}`;
    const first = list([cores, count(cards.length, 'graphics card')]);
    return cards.length > 1 ? lines(first, list([`the largest ${largest}`, ram])) : [first, list([largest, ram])];
  }
  const none = valueOf(metrics, 'gpu_count') === 0 ? 'no GPU' : '';
  return lines(list([cores, gpus.length > 0 ? count(gpus.length, 'GPU') : none]), ram);
}

const lines = (first: string, second: string): [string, string] => [first && second ? `${first},` : first, second];

function state(device: Device, isWaiting: boolean, now: number): Card['state'] {
  if (device.problems.includes('unsupported_version')) {
    return { sign: 'look', word: 'update needed' };
  }
  switch (device.state) {
    case 'stale': {
      const age = device.last_seen_ms === null ? '' : ` ${old(now - device.last_seen_ms)}`;
      return { sign: 'stale', word: isWaiting ? 'waiting' : `stale${age}` };
    }
    case 'online':
    case 'paused':
    case 'offline':
      return { sign: device.state, word: device.state };
    default:
      return { sign: 'unknown', word: device.state };
  }
}

function fields(device: Device, price: Hub['price'], isSilent: boolean): Field[] {
  const isMac = device.platform === 'macos';
  const gpu = mainGpu(device);
  const machine: Metrics = isSilent ? {} : device.metrics;
  const main: Metrics = isSilent ? {} : gpu?.metrics ?? {};
  const why = (metric: Metric): string => (isSilent ? '' : reasonWord(metric?.reason));

  const field = (kind: Field['kind'], label: string, more: Partial<Field>): Field => ({
    kind, label, value: DASH, unit: '', isEstimated: false, bar: null, cost: '', below: '', tone: 'missing',
    ...more,
  });
  const tone = (...metrics: Metric[]): Field['tone'] => (metrics.some((metric) => metric?.high) ? 'high' : 'normal');
  const isEstimated = (metric: { status: string } | undefined): boolean => metric?.status === 'estimated';

  /** A percent without a value. The reason takes the place of the bar, because the first row of the card has no
   * room for both. */
  const unused = (kind: Field['kind'], label: string, metric: Metric): Field => {
    const below = why(metric);
    return field(kind, label, { bar: below ? null : 0, below });
  };
  /** A percent. */
  const usage = (kind: Field['kind'], label: string, metric: Metric): Field => {
    const value = metric?.value;
    if (isMissing(value)) {
      return unused(kind, label, metric);
    }
    const more = { value: percent(value), bar: value, tone: tone(metric) };
    return field(kind, label, { ...more, isEstimated: isEstimated(metric) });
  };
  /** A part of something that has a size. The size is hardware, so it always stays. */
  const share = (
    kind: Field['kind'], label: string, metric: Metric, total: number | undefined, pressure?: Metric,
  ): Field => {
    const value = metric?.value;
    const word = isMissing(pressure?.value) ? '' : pressureWord(pressure.value);
    const shown = used(value, total);
    if (isMissing(value)) {
      // Without the word, because the field next to it can have a reason too, and there is no room for both.
      return field(kind, label, { ...shown, bar: 0, below: why(metric) });
    }
    const full = total ? (value * 100) / total : undefined;
    const below = [isMissing(full) ? '' : percent(full), isEstimated(metric) ? 'est.' : ''].filter(Boolean).join(' ');
    const bar = isMissing(full) ? null : Math.min(full, 100);
    return field(kind, label, { ...shown, bar, below: list([below, word]), tone: tone(metric, pressure) });
  };
  const size = (kind: Field['kind'], label: string, metric: Metric): Field =>
    isMissing(metric?.value)
      ? field(kind, label, { below: why(metric) })
      : field(kind, label, { ...memory(metric.value), isEstimated: isEstimated(metric), tone: tone(metric) });

  const graphics = (): Field => {
    if (isMac) {
      return usage('gpu', 'GPU', main.active_residency);
    }
    if (gpu) {
      return usage('gpu', 'GPU', main.busiest_engine_usage);
    }
    return machine.gpu_count?.value === 0
      ? field('gpu', 'GPU', { value: 'none', below: 'no GPU in here' })
      : unused('gpu', 'GPU', machine.gpu_count);
  };
  const heat = (): Field => {
    const metric = isMac ? machine.die_temperature : main.temperature;
    const level = isMac ? machine.thermal_state : undefined;
    const word = isMissing(level?.value) ? '' : heatWord(level.value);
    if (!isMissing(metric?.value)) {
      const place = gpu && isCard(device.platform, gpu) ? 'graphics card' : 'GPU';
      const more = { value: degrees(metric.value), unit: '°C', isEstimated: isEstimated(metric) };
      return field('heat', 'Heat', { ...more, below: isMac ? word : place, tone: tone(metric, level) });
    }
    if (word) {
      return field('heat', 'Heat', { value: word, tone: tone(level) });
    }
    const hasNoSensor = !isSilent && (metric?.reason ?? 'not_present') === 'not_present';
    return field('heat', 'Heat', { below: hasNoSensor ? 'no sensor' : why(metric) });
  };
  const fifth = (): Field => {
    if (isMac) {
      return size('swap', 'Swap', machine.swap_used);
    }
    const total = valueOf(gpu?.metrics, 'vram_total');
    return total
      ? share('vram', 'VRAM', main.vram_used, total)
      : size('page_file', 'Page file', machine.page_file_used);
  };
  const power = (): Field => {
    // One missing part makes the whole sum null, and what is left of it is not what the machine draws.
    if (isSilent || !device.power) {
      return field('power', 'Power', { below: why(undefined) });
    }
    const { value, scope } = device.power;
    const more = { value: watts(value), unit: 'W', isEstimated: isEstimated(device.power) };
    const cost = price ? `${joined(perHour(value, price.cents_per_kwh))} est.` : '';
    return field('power', 'Power', { ...more, cost, below: covers(device, scope), tone: 'normal' });
  };

  const total = valueOf(device.metrics, 'memory_total');
  return [
    usage('cpu', 'CPU', machine.cpu_usage),
    graphics(),
    heat(),
    share('ram', 'RAM', machine.memory_used, total, machine.memory_pressure),
    fifth(),
    power(),
  ];
}

function foot(device: Device): Card['foot'] {
  const isMac = device.platform === 'macos';
  const machine: Metrics = device.metrics;
  const main: Metrics = mainGpu(device)?.metrics ?? {};
  const fan = isMac ? machine.system_fan_speed : main.fan_speed;
  const uptime = machine.uptime?.value;
  return [
    fan && fan.reason !== 'not_present' ? part(isMac ? 'Fan' : 'GPU fan', rpm(fan.value)) : null,
    isMissing(uptime) ? null : part('Up', duration(uptime)),
  ];
}

function silentFoot(device: Device, own: Alert[], now: number, isKnown: boolean): Card['foot'] {
  const { state, last_seen_ms: seen, facts } = device;
  if (isKnown && state === 'paused') {
    return [seen === null ? part('Paused') : part('Paused since', clock(seen, now)), part('No alert in a pause')];
  }
  const last = seen === null ? part('never seen') : part('Last seen', clock(seen, now));
  if (!isKnown || state !== 'offline') {
    return [last, null];
  }
  const alert = own.find(({ kind }) => kind === 'offline');
  if (alert) {
    const { since_ms: since } = alert;
    const unknown = part('silent, beginning not known', '', true);
    return [last, since === null ? unknown : part('silent since', clock(since, now), true)];
  }
  switch (facts.form_factor?.value) {
    case 'laptop':
      return [last, part('Laptops may sleep, no alert')];
    case 'desktop':
      // It would have an alert if somebody had not paired it with `--may-sleep`.
      return [last, part('may sleep, no alert')];
    default:
      return [last, null];
  }
}

function moreGpus(device: Device, isSilent: boolean): MoreGpus | null {
  const { platform, gpus } = device;
  const others = gpus.filter((gpu) => gpu !== mainGpu(device));
  const live = others.map((gpu): Metrics => (isSilent ? {} : gpu.metrics));
  const usage = platform === 'macos' ? 'active_residency' : 'busiest_engine_usage';
  const usages = live.map((metrics) => valueOf(metrics, usage));
  const isHigh = live.some((metrics) => metrics.temperature?.high === true);
  const [gpu] = others;
  if (!gpu) {
    return null;
  }
  if (others.length > 1) {
    const known = usages.filter((value) => !isMissing(value));
    const most = known.length > 0 ? Math.max(...known) : undefined;
    // One that nobody could read can be busier than the others.
    const unread = isSilent ? 0 : others.length - known.length;
    const rest = unread > 0 ? [{ value: String(unread), unit: 'not measured' }] : [];
    return { label: `${others.length} more GPUs, up to`, value: percent(most), bar: null, rest, isHigh };
  }
  const kind = isCard(platform, gpu) ? 'graphics card' : 'GPU';
  const total = valueOf(gpu.metrics, 'vram_total');
  const temperature = valueOf(live[0], 'temperature');
  const rest = [
    ...(total ? [used(valueOf(live[0], 'vram_used'), total)] : []),
    ...(isMissing(temperature) ? [] : [{ value: degrees(temperature), unit: '°C' }]),
  ];
  const label = visible(gpu.name?.value ?? '').trim() || kind;
  return { label, value: percent(usages[0]), bar: usages[0] ?? 0, rest, isHigh };
}
