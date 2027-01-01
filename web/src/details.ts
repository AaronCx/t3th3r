// Everything that the page knows about one machine: the hardware, its GPUs, the parts of the watts and all readings.

import { exactly } from './age.ts';
import type { components } from './api.d.ts';
import { card, gpuNames, gpusOf, valueOf, type Card, type Field } from './card.ts';
import { nameOf, visible, type Name } from './names.ts';
import { DASH, exact, installed, joined, memory, percent, used, watts, type Shown } from './numbers.ts';
import { serversOf, whyNone, type ServerDetails } from './servers.ts';
import { partsOf, seenAt } from './source.ts';
import { from, heatWord, how, placeOf, pressureLevel, problemWord, readingWord, reasonWord } from './words.ts';

type Schemas = components['schemas'];
type Device = Schemas['Device'];
type Devices = Schemas['Devices'];
type Fact = Schemas['Fact'];
type Gpu = Schemas['Gpu'];
type Metric = Schemas['Metric'];
type Metrics = Record<string, Metric | undefined>;

export interface Bar {
  kind: Field['kind'] | 'context';
  label: string;
  value: string;
  unit: string;
  isEstimated?: boolean;
  /** 0 to 100, and what else is in use behind it. Null if there is no bar. */
  percent: number | null;
  rest?: number;
  isHigh?: boolean;
  /** Why there is no value. */
  why?: string;
}

/** A line below the watts. */
interface Line {
  kind: 'power' | 'swap' | 'page_file';
  label: string;
  value: string;
  how: string;
}

/** One reading in the list of all. */
interface Reading {
  id: string;
  label: string;
  value: string;
  how: string;
  age: string;
}

export interface Details {
  name: Name;
  state: Card['state'];
  isDimmed: boolean;
  /** When the hub has heard it last, and the same for the graph. */
  seen: string;
  heard: number | null;
  /** Said while the hub is silent. */
  silence: string;
  /** They cover those of the card. */
  problems: string[];
  hardware: { label: string; value: string; source: string }[];
  groups: { title: string; bars: Bar[] }[];
  /** Null if nobody knows anything about them now. `text` is there if the machine has none. */
  servers: { text: string; all: ServerDetails[] } | null;
  /** With "W est.", or why there is no sum. */
  power: string;
  /** Of the watts, and what is on the disk instead of in the RAM. */
  parts: Line[];
  /** All of them, the machine first and then each GPU. */
  readings: { title: string; all: Reading[] }[];
  count: number;
}

const WHOLE = 'The whole machine';

/** `isOld`: the hub has been silent for some seconds. */
export function details(
  device: Device, all: Devices, now: number, isKnown: boolean, isOld: boolean, isHidden: boolean,
): Details {
  const { state, isDimmed, isSilent } = card(device, all, now, isKnown);
  const later = now - all.now_ms;
  const isMac = device.platform === 'macos';
  const names = gpuNames(device);
  const gpus = gpusOf(device);
  // After a minute without news nobody knows more than of a machine that is off.
  const live = (metrics: Metrics): Metrics => (isSilent ? {} : metrics);
  const metrics = live(device.metrics);
  const text = isSilent ? '' : whyNone(device);
  const servers = isSilent ? [] : serversOf(device, now, later, isHidden);

  const bar = (kind: Bar['kind'], label: string, metric: Metric | undefined, shown: Shown, full = 0): Bar => ({
    kind, label, ...shown, percent: Math.min(full, 100), isEstimated: metric?.status === 'estimated',
    isHigh: metric?.high === true,
    why: metric?.value !== undefined || isSilent ? '' : reasonWord(metric?.reason),
  });
  const usage = (kind: Bar['kind'], label: string, metric: Metric | undefined): Bar =>
    bar(kind, label, metric, { value: percent(metric?.value), unit: '' }, metric?.value);
  /** The bar is empty if nobody knows the size. */
  const share = (kind: Bar['kind'], label: string, metric: Metric | undefined, total: number | undefined): Bar =>
    bar(kind, label, metric, used(metric?.value, total), total ? ((metric?.value ?? 0) * 100) / total : 0);
  const ofGpu = (gpu: Gpu): Details['groups'][number] => {
    const own = live(gpu.metrics);
    const total = valueOf(gpu.metrics, 'vram_total');
    const busy = isMac ? own.active_residency : own.busiest_engine_usage;
    const bars = [usage('gpu', 'GPU', busy), ...(total ? [share('vram', 'VRAM', own.vram_used, total)] : [])];
    return { title: names.get(gpu.key)!, bars };
  };

  const line = (kind: Line['kind'], label: string, value: string, metric: Metric): Line =>
    ({ kind, label, value, how: how(metric, [metric.source]) });
  const lines = isSilent ? [] : partsOf(device).map(({ label, metric }) =>
    line('power', label, metric.value === undefined ? DASH : `${watts(metric.value)} W`, metric));
  const [kind, label, disk]: [Line['kind'], string, Metric | undefined] =
    isMac ? ['swap', 'Swap', metrics.swap_used] : ['page_file', 'Page file', metrics.page_file_used];
  if (disk) {
    lines.push(line(kind, label, disk.value === undefined ? DASH : joined(memory(disk.value)), disk));
  }

  const readings = [
    { title: WHOLE, metrics: device.metrics },
    ...gpus.map(({ key, metrics }) => ({ title: names.get(key)!, metrics })),
  ].map(({ title, metrics }) => {
    const own = Object.entries(metrics).filter(([, { age_ms }]) => !isSilent || age_ms === undefined);
    own.sort(([a], [b]) => placeOf(a) - placeOf(b));
    return { title, all: own.map(([name, metric]) => reading(name, metric, device.platform, later)) };
  }).filter(({ all }) => all.length > 0);

  const { power } = device;
  return {
    name: nameOf(device.name),
    state,
    isDimmed,
    seen: seenAt(device, now, isKnown),
    heard: device.last_seen_ms,
    silence: isOld ? 'The hub is silent. These are its last values.' : '',
    problems: isKnown ? device.problems.map(problemWord) : [],
    hardware: hardware(device, gpus, all.hub_version),
    groups: [
      {
        title: WHOLE,
        bars: [
          usage('cpu', 'CPU', metrics.cpu_usage),
          share('ram', 'RAM', metrics.memory_used, valueOf(device.metrics, 'memory_total')),
        ],
      },
      ...gpus.map(ofGpu),
    ],
    servers: text || servers.length > 0 ? { text, all: servers } : null,
    power: isSilent ? DASH : power ? `${watts(power.value)} W${power.status === 'estimated' ? ' est.' : ''}`
      : `${DASH}, ${reasonWord(undefined)}`,
    parts: lines,
    readings,
    count: readings.reduce((sum, { all }) => sum + all.length, 0),
  };
}

function hardware(device: Device, gpus: Gpu[], hub: string): Details['hardware'] {
  const { platform, facts, metrics, agent_version: agent } = device;
  const known = (label: string, fact: Fact | null, shown = (value: string) => value): Details['hardware'][number] => {
    const value = visible(fact?.value ?? '').trim();
    return value ? { label, value: shown(value), source: visible(from(fact!.source)) }
      : { label, value: DASH, source: 'not known' };
  };
  const { memory_total: ram, gpu_count: number }: Metrics = metrics;
  const system = (version: string): string => {
    // Windows 11 calls itself 10.0 too, so only the build says something.
    const build = platform === 'windows' ? /^\d+\.\d+\.(\d+)$/.exec(version)?.[1] : undefined;
    return build ? `Windows, build ${build}`
      : `${{ macos: 'macOS ', windows: 'Windows ' }[platform ?? ''] ?? ''}${version}`;
  };
  return [
    known('Model', facts.model),
    known('Processor', facts.cpu_name),
    ...(gpus.length > 0 ? gpus.map(({ name }) => known('GPU', name))
      : [known('GPU', number?.value === 0 ? { value: 'none', source: number.source } : null)]),
    known('RAM', ram?.value === undefined ? null : { value: joined(installed(ram.value)), source: ram.source }),
    known('System', facts.os_version, system),
    agent ? { label: 'Agent', value: visible(agent), source: '' } : known('Agent', null),
    { label: 'Hub', value: hub, source: '' },
  ];
}

const LEVELS: Record<string, (level: number) => string> = { thermal_state: heatWord, memory_pressure: pressureLevel };

function reading(name: string, metric: Metric, platform: string | null, later: number): Reading {
  const { value, unit, source, age_ms: age } = metric;
  const level = value !== undefined && Object.hasOwn(LEVELS, name) ? LEVELS[name]!(value) : '';
  return {
    id: name,
    label: visible(readingWord(name, platform)),
    value: level || visible(exact(value, unit)),
    how: how(metric, [source]),
    age: age !== undefined ? `${exactly(age + later)} old` : name === 'gpu_wired_limit' ? 'setting' : 'fixed',
  };
}
