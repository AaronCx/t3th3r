// What an invented hub knows. The machines come from the answer against which the hub tests itself.
import { readFileSync } from 'node:fs';
import type { components } from '../../src/api.d.ts';

export type Devices = components['schemas']['Devices'];
export type Device = components['schemas']['Device'];
export type History = components['schemas']['History'];
export type Series = components['schemas']['Series'];
type Metric = components['schemas']['Metric'];

const FILE = new URL('../../../crates/hub/tests/fixtures/devices.json', import.meta.url);
const GB = 2 ** 30;
const read = (): Devices => JSON.parse(readFileSync(FILE, 'utf8'));

/** A hub without a machine. */
export function nobody(): Devices {
  const all = read();
  const totals = Object.fromEntries(Object.keys(all.totals).map((name) => [name, null])) as Devices['totals'];
  return { ...all, totals, machines: { online: 0, stale: 0, offline: 0, paused: 0 }, alerts: [], devices: [] };
}

function machine(index: number, name: string, change: (device: Device) => void = () => {}): Device {
  const device = read().devices[index];
  device.id = name;
  device.name = name;
  change(device);
  return device;
}

export const studio = (name = 'Studio', change?: (device: Device) => void) => machine(0, name, change);
export const desk = (name = 'Desk', change?: (device: Device) => void) => machine(1, name, change);
export const laptop = (name = 'Laptop', change?: (device: Device) => void) => machine(2, name, change);
export const attic = (name = 'Attic', change?: (device: Device) => void) => machine(3, name, change);

export type Server = components['schemas']['Server'];
type Sum = components['schemas']['ServerSum'];
/** Ollama as the hub gives it. */
export const ollama = (names: string[] = [], more: Partial<Server> = {}): Server => ({
  kind: 'ollama', port: 11434, state: 'up', version: '0.41.0', age_ms: 3_200, on_disk: 7, streams: null,
  models: names.map((name) => ({ name, memory_bytes: 6 * GB, context: 32_768 })), ...more,
});
/** LM Studio, which says no version and no memory. */
export const lmStudio = (names: string[] = [], more: Partial<Server> = {}): Server => ({
  kind: 'lm_studio', port: 1234, state: 'up', age_ms: 3_200, on_disk: 5, streams: null,
  models: names.map((name) => ({ name, context: 16_384 })), ...more,
});
/** A port on which nobody has said who it is. */
export const port = (number = 8080): Server =>
  ({ kind: 'unknown', port: number, state: 'no_answer', is_added: true, streams: null, models: null });

/** What the hub adds up, by the rules of `sum` in `crates/hub/src/fleet/servers.rs`. */
function add(...lists: Server[][]): Sum {
  const known = lists.flat().filter(({ kind }) => kind !== 'unknown');
  const count = (parts: (number | null | undefined)[]): Sum['models'] => {
    const said = parts.filter((one) => one != null);
    const [value, at_least] = [said.reduce((all, one) => all + one, 0), said.length < parts.length];
    return said.length === 0 || (value === 0 && at_least) ? null : { value, at_least: at_least || undefined };
  };
  const silent = known.filter((one) => one.is_silent);
  const models = count(known.map(({ models }) => models?.length));
  // An agent sends no more of them for its machine.
  if (lists.some((list) => list.flatMap(({ models }) => models ?? []).length === 32)) models!.at_least = true;
  return {
    work: 'unknown', streams: null, models,
    on_disk: count(known.map(({ on_disk }) => on_disk)), silent: silent.length,
    silent_kinds: [...new Set(silent.map(({ kind }) => kind))],
  };
}
/** Gives a machine these servers. The hub leaves out what is false. */
export function serve(device: Device, ...servers: Server[]): Device {
  const list = servers.map((one) => ({
    ...one, is_silent: (one.kind !== 'unknown' && one.models?.length !== 0) || undefined,
    attention: ['no_answer', 'bad_answer'].includes(one.state) || undefined,
  }));
  device.servers = { status: 'measured', list, sum: add(list) };
  return device;
}
/** The machines, and the sums of their servers. */
export function served(...devices: Device[]): Devices {
  const on = devices.filter(({ state }) => state === 'online');
  const known = on.flatMap(({ servers }) => (servers?.status === 'measured' ? [servers.list] : []));
  const of = (own: string) => devices.filter(({ state }) => state === own).length;
  return sums(fleet(...devices), { servers: { machines: known.length, sum: add(...known) } }, {
    machines: { online: on.length, stale: of('stale'), offline: of('offline'), paused: of('paused') },
  });
}

type Program = [name: string, cpu_percent: number, gigabytes: number];
/** Gives a machine a list, with the five largest by each number as an agent sends them. */
export function list(device: Device, ...rows: Program[]): Device {
  const all = rows.map(([name, cpu_percent, size]) => ({ name, cpu_percent, memory_bytes: Math.round(size * GB) }));
  const by = (key: 'cpu_percent' | 'memory_bytes') => [...all].sort((a, b) => b[key] - a[key]).slice(0, 5);
  const isMac = device.platform === 'macos';
  device.programs = {
    status: 'measured', source: isMac ? 'macos_libproc' : 'windows_process_list', scope: isMac ? 'account' : 'machine',
    age_ms: 3_000, window_ms: 5_000, by_cpu: by('cpu_percent'), by_memory: by('memory_bytes'),
  };
  return device;
}

/** The sums stay those of the frozen answer. */
export const fleet = (...devices: Device[]): Devices => ({ ...read(), alerts: [], devices });

/** With other sums. */
export const sums = (all: Devices, totals: Partial<Devices['totals']>, more: Partial<Devices> = {}): Devices =>
  ({ ...all, ...more, totals: { ...all.totals, ...totals } });

/** An alert of each of these machines. */
export const alert = (all: Devices, ...names: string[]): Devices => ({
  ...all, alerts: names.map((device) => ({ kind: 'offline', device, since_ms: all.now_ms - 60_000 })),
});

const failed = (metric: Metric, reason: string): Metric => {
  const { unit, source, age_ms } = metric;
  return { status: 'unavailable', reason, unit, source, ...(age_ms === undefined ? {} : { age_ms }) };
};

/** No reading works. */
export function unread({ metrics, gpus }: Device) {
  for (const some of [metrics, ...gpus.map((gpu) => gpu.metrics)]) {
    for (const [name, metric] of Object.entries(some)) {
      // Hardware and the pressure still have their values.
      if (metric.age_ms !== undefined && name !== 'memory_pressure') some[name] = failed(metric, 'access_denied');
    }
  }
}

/** The same machines some milliseconds later. */
export const later = (all: Devices, ms: number): Devices => ({
  ...all,
  now_ms: all.now_ms + ms,
  devices: all.devices.map((device) => (device.state === 'online'
    ? { ...device, last_seen_ms: device.last_seen_ms! + ms } : device)),
});

/** The past of the CPU usage of a Mac. Each point has its age in seconds and its value. */
export const past = (...pieces: [age: number, value: number][][]): Series[] => [{
  metric: 'cpu_usage', gpu: null, sources: ['mach_cpu'], unit: 'percent', status: 'measured',
  pieces: pieces.map((piece) => piece.map(([age, value]) => [300 - age, value])),
}];

/** The graphs of a machine that had the longest texts below it. */
export const flat = (gpu: string, source: string, watts: number): Series[] => {
  const pieces = [Array.from({ length: 300 }, (_, index) => [index, 50])];
  const measured = { unit: 'percent', status: 'measured', sources: [source], pieces };
  return [
    { ...measured, metric: 'cpu_usage', gpu: null },
    { ...measured, metric: 'busiest_engine_usage', gpu },
    { ...measured, metric: 'power', gpu: null, unit: 'watts', pieces: [pieces[0].map(([at]) => [at, watts])] },
  ];
};

const LONG = 'Archive in the small room at the end of the hall, W';
/** A name that is HTML, one that turns the line around, one without a place to break, and a wide one. */
const HOSTILE = ['<img src=x onerror=alert(1)>', '\u202Eedisni eht morf', 'W'.repeat(64), '\u{FDFD}'.repeat(12)];

/** The longest values that a machine can have, and names that somebody has made to break the page. */
export function extremes(): Devices {
  const set = (metrics: Record<string, Metric>, values: Record<string, number>) => {
    for (const [name, value] of Object.entries(values)) {
      metrics[name] = { ...metrics[name], status: 'measured', value, high: name !== 'uptime' };
    }
  };
  const large = (device: Device) => {
    const { metrics, gpus } = device;
    set(metrics, { cpu_usage: 100, memory_total: 128 * GB, memory_used: 99.9 * GB, cpu_physical_cores: 128 });
    set(metrics, { uptime: (1204 * 24 + 23) * 3600 });
    const main = { busiest_engine_usage: 100, temperature: 104, vram_total: 128 * GB, vram_used: 99.9 * GB };
    set(gpus[1].metrics, { ...main, fan_speed: 12_000, board_power: 1_000 });
    // The second one has a line of its own.
    gpus[0].name = { value: 'Example Card with a name that is much too long', source: 'windows_d3dkmt' };
    gpus[0].metrics.board_power = { ...gpus[1].metrics.board_power };
    set(gpus[0].metrics, { ...main, vram_total: 96 * GB, vram_used: 95.9 * GB, board_power: 1_000 });
    delete gpus[0].metrics.fan_speed;
    device.power = { ...device.power!, value: 4_250 };
  };
  const hot = ({ metrics, gpus, facts, power }: Device) => {
    facts.cpu_name!.value = 'Example Chip with a name that is much too long';
    set(metrics, { cpu_usage: 100, die_temperature: 104, thermal_state: 3, swap_used: 99.9 * GB });
    set(metrics, { memory_total: 128 * GB, memory_used: 120.1 * GB, memory_pressure: 2, system_fan_speed: 12_000 });
    set(gpus[0].metrics, { active_residency: 100, cores: 160 });
    power!.value = 1_250;
  };
  const wordy = ({ metrics }: Device) => {
    delete metrics.die_temperature;
    set(metrics, { thermal_state: 3, memory_pressure: 1 });
    // The line below the RAM reaches under this field.
    metrics.swap_used = failed(metrics.swap_used!, 'read_failed');
  };
  const since = read().now_ms - 400 * 24 * 3_600_000;
  const all = fleet(
    desk(`${LONG} (2)`, large),
    studio(HOSTILE[0], hot),
    studio(HOSTILE[1], (device) => { wordy(device); device.problems = ['unsupported_version']; }),
    desk(HOSTILE[2], (device) => { large(device); unread(device); }),
    studio(HOSTILE[3], (device) => { unread(device); }),
    // The other three are silent.
    laptop('Laptop', (device) => { device.last_seen_ms = since; }),
    attic('Attic', (device) => { device.last_seen_ms = since; }),
    desk('Garage', (device) => { device.state = 'offline'; device.last_seen_ms = since; }),
    desk('Rack', (device) => { device.state = 'stale'; device.last_seen_ms = device.last_seen_ms! - 59_000; }),
    studio('Unknown', (device) => { device.state = 'future_state'; }),
  );
  const total = (name: keyof Devices['totals'], value: number, machines: number) =>
    ({ ...all.totals[name]!, value, machines });
  return sums(all, {
    // At 20 cents that is 99.9 cents an hour, and $123.45 today.
    power: total('power', 4_995, 5),
    energy_today: total('energy_today', 617_250, 9),
    cpu_cores: total('cpu_cores', 1_024, 5),
    apple_gpu_cores: total('apple_gpu_cores', 1_240, 2),
    other_gpus: total('other_gpus', 12, 3),
    memory: total('memory', 1_008 * GB, 5),
    vram: total('vram', 896 * GB, 1),
  }, {
    machines: { online: 6, stale: 1, paused: 1, offline: 2 },
    alerts: [
      { kind: 'memory_pressure', device: `${LONG} (2)`, since_ms: since },
      { kind: 'offline', device: 'Garage', since_ms: null },
      ...HOSTILE.map((device) => ({ kind: 'heat', device, since_ms: since })),
    ],
  });
}
