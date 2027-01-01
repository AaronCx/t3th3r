// What stands behind a value on the card of a machine: where it comes from, how old it is, and what it means. The
// README and `crates/proto/src/v2/table.rs` say what each reading means. Nothing here is a guess.

import { STREAMS, type About } from './about.ts';
import { clock, exactly, old } from './age.ts';
import type { components } from './api.d.ts';
import { card, gpuNames, gpusOf, isCard, mainGpu, valueOf, type Card, type Field } from './card.ts';
import { inWords, perHour } from './cost.ts';
import { visible } from './names.ts';
import { DASH, degrees, duration, joined, percent, rpm, used, watts, type Shown } from './numbers.ts';
import { kindName, NOT_REPORTED, served, serversOf, type ServerDetails } from './servers.ts';
import { from, heatWord, how, list, pressureLevel, problemWord, sourceWord } from './words.ts';

type Schemas = components['schemas'];
type Device = Schemas['Device'];
type Devices = Schemas['Devices'];
type Metric = Schemas['Metric'];
type Metrics = Record<string, Metric | undefined>;

/** What opens a note on a card. */
export type Place = Field['kind'] | 'fan' | 'up' | 'more' | 'state' | 'streams' | 'decode' | 'models';

const TITLES: Record<Place, string> = {
  cpu: 'CPU', gpu: 'GPU', heat: 'Heat', ram: 'RAM', vram: 'VRAM', swap: 'Swap', page_file: 'Page file', power: 'Power',
  fan: 'Fan', up: 'Uptime', more: 'Other GPU', state: 'State',
  streams: 'Active streams', decode: 'Decode', models: 'Models loaded',
};
/** The end of "The system did not give …". */
const WHAT: Partial<Record<Place, string>> = {
  cpu: 'the CPU usage', gpu: 'the usage of the GPU', ram: 'the RAM in use', vram: 'the VRAM in use',
  swap: 'the swap in use', page_file: 'the page file in use', fan: 'the speed of the fan',
};

const AGAIN = 'The agent tries again each second, and the value comes by itself as soon as that works.';
const SOMETIME = 'The agent goes on trying, and the value comes by itself as soon as that works. That can take up to '
  + 'an hour.';
/** The agent keeps these open. If one fails, it opens it again only after a minute, and then ever less often. */
const HELD = ['macos_ioreport', 'windows_nvml', 'windows_pdh'];
/** If a read ends with one of these, it was no failure of the source. */
const HARMLESS = ['no_window', 'out_of_range'];
const REASONS: Record<string, [why: string, then?: string]> = {
  no_window: ['This needs two good reads that follow each other, and there are not two yet.', 'It comes by itself.'],
  no_driver: [
    'The NVIDIA driver is missing on this PC or too old.',
    'After somebody has installed a new one, it comes by itself within an hour.',
  ],
  access_denied: ['The system does not let the agent read this.'],
  incomplete: ['A part of this reading is missing, and the rest alone could be wrong.'],
  out_of_range: ['The system gave an impossible value, so the agent does not use it.'],
};
/** Why the hub calls a value high, in `is_high` of `crates/hub/src/fleet.rs`. */
const HIGH: Record<string, string> = {
  cpu_usage: 'from 90%',
  memory_used: 'from 90%',
  temperature: 'from 85 °C',
  memory_pressure: 'because macOS says that the pressure is high',
  thermal_state: 'because macOS says that the Mac is hot',
};
const DECODE = 'How fast the models write, in tokens a second (tok/s). A token is a piece of a word.';
const MEMORY = 'Memory as the server reports it. A dash means that it does not say it.';
/** Before the command that does it. */
const LOST = 'Start it, or take the port off the list on that machine:';
const GONE = 'The hub has been silent for more than a minute';
const NO_WAY = 'The agent has no way to read this on this machine.';
const NO_SENSORS = 'The agent does not know the heat sensors of this chip.';
const SHARED = 'RAM that it shares with the processor is not in it.';
const LOW = 'A single value can be too low, because Windows counts work only when it ends.';
const BUSIEST = `That can be graphics, video or other work. ${LOW}`;

const isMac = ({ platform }: Device): boolean => platform === 'macos';
/** The agent is there, but the hub refuses what it sends. */
const isUnfit = ({ problems }: Device): boolean => problems.includes('unsupported_version');
/** Whether the agent has really asked for this and does so each second. */
const isAsked = ({ source, reason = '' }: Metric): boolean =>
  HARMLESS.includes(reason) || sourceWord(source) !== source && !HELD.includes(source);

/** Each loaded model with its server, and each server without one. `sum` is how many they are, and `since` says why
 * these are old values, if they are. */
function modelsOf(device: Device, servers: ServerDetails[], sum: string, since: string): Partial<About> {
  const line = (text: string, value: string, ...about: string[]): About['rows'][number] =>
    ({ name: { text, number: '' }, value, about: list(about), kind: 'ram' });
  const rows = servers.flatMap(({ name: server, about, text, isOld, models }) => (models.length === 0
    ? [line(server, '', about, text)]
    : models.map(({ name, memory }) =>
      ({ ...line(name, memory ? joined(memory) : DASH, server, about, text), isOld }))));
  // No advice from an old value. "Start it" would also sound like the hub or the machine.
  const lost = since ? undefined : device.servers?.list.find((one) => one.is_added && one.state === 'no_answer');
  return {
    rows,
    // Only a number can be the last one.
    texts: [servers.some(({ models }) => models.length > 0) ? MEMORY : '', sum === DASH ? '' : since, lost ? LOST : ''],
    command: lost ? `t3th3r agent servers remove ${lost.port}` : '',
  };
}

/** The parts of the watts as the machine sends them. The page never adds them up. */
export function partsOf(device: Device): { label: string; metric: Metric }[] {
  const { platform } = device;
  const metrics: Metrics = device.metrics;
  const names = gpuNames(device);
  const cards = gpusOf(device).filter((gpu) => gpu.metrics.board_power);
  const all: [string, Metric | undefined][] = isMac(device)
    ? [['Whole Mac', metrics.system_power], ['Of that the chip with its memory', metrics.chip_power]]
    : [
      ...cards.map((gpu): [string, Metric | undefined] => [
        cards.length > 1 ? names.get(gpu.key)! : isCard(platform, gpu) ? 'Graphics card' : 'GPU',
        gpu.metrics.board_power,
      ]),
      ['Processor', metrics.processor_power],
    ];
  return all.flatMap(([label, metric]) => (metric ? [{ label, metric }] : []));
}

/** `later` is the time since the ages were right. */
const ago = ({ age_ms: age }: Pick<Metric, 'age_ms'>, later: number): string =>
  (age === undefined ? '' : `${exactly(age + later)} ago`);

function origin(metric: Metric, later: number): string {
  const when = ago(metric, later);
  const isMissing = metric.value === undefined;
  return list([how(metric, [metric.source]), isMissing ? when && isAsked(metric) ? `tried ${when}` : '' : when]);
}

const row = (text: string, value: string, metric: Metric, later: number, kind?: Place): About['rows'][number] =>
  ({ name: { text, number: '' }, value, about: origin(metric, later), kind, isHigh: metric.high === true });

/** The words of the agent, each only once. */
const raw = (metrics: (Metric | undefined)[]): string => visible(list([
  ...new Set(metrics.flatMap((metric) => (metric ? [metric.source, metric.reason ?? ''] : []))),
]));

/** Why there is no value, and what has to happen. `none` is for one that the machine does not send at all, and
 * `absent` for one that its system does not have. */
function why(metric: Metric | undefined, what: string, none: string, absent = ''): [why: string, then: string] {
  if (!metric) {
    return [none, 'It does not come by itself.'];
  }
  const { reason = '' } = metric;
  if (reason === 'not_present') {
    return [
      absent || `The system of this machine offers no reading of ${what}.`,
      'The agent goes on asking, but it comes only if something changes there, such as the driver.',
    ];
  }
  const [text, then = isAsked(metric) ? AGAIN : SOMETIME] = reason === 'read_failed'
    ? [`The system did not give ${what}.`]
    : Object.hasOwn(REASONS, reason) ? REASONS[reason]!
      : [`The agent says “${visible(reason)}”, and this page does not know that word.`];
  return [text, then];
}

const tried = (metric: Metric | undefined, later: number): string =>
  (metric?.age_ms === undefined || !isAsked(metric) ? '' : `Tried ${ago(metric, later)}. `);

function high(limits: Metrics = {}): string {
  const causes = Object.entries(limits).filter(([, metric]) => metric?.high).map(([name]) => HIGH[name]!);
  return causes.length > 0 ? `High ${causes.join(', and ')}.` : '';
}

/** Why this is an old value. Nothing for one that is not. */
function last(device: Device, isOld: boolean): string {
  const who = isOld ? 'The hub is silent' : isUnfit(device) ? 'Its agent does not fit this hub'
    : device.state === 'stale' ? 'The machine is silent' : '';
  return who && `${who}, and this is the last value. After a minute the page shows a dash.`;
}

/** What belongs to a value. `kind` gives its color. */
type Line = [label: string, value: string, metric: Metric, kind?: Place];

/** One place of a card. */
interface Reading extends Partial<Shown> {
  metric: Metric | undefined;
  /** What the value means, and what it does not. */
  text: string;
  rows?: Line[];
  /** What can make it high, by the names of the hub. */
  limits?: Metrics;
  /** Instead of the origin, if there is more than one. */
  below?: string;
  what?: string;
  /** Why this machine never has it. */
  none?: string;
  absent?: string;
}

/** The note about one place on the card of a machine. Null if the card does not have it any more. `isOld`: the hub
 * has been silent for some seconds. */
export function source(
  place: Place, device: Device, all: Devices, now: number, isKnown: boolean, isOld: boolean, isHidden: boolean,
): About | null {
  const shown = card(device, all, now, isKnown);
  const field = shown.fields.find(({ kind }) => kind === place);
  const later = now - all.now_ms;
  const title = place === 'fan' && !isMac(device) ? 'GPU fan'
    : place === 'more' && device.gpus.length > 2 ? 'Other GPUs' : TITLES[place];
  const note = (sum: Partial<About['sum']>, more: Partial<About>): About => ({
    title, name: shown.name, rows: [], command: '', code: '', isDimmed: shown.isDimmed,
    isHigh: place === 'more' ? shown.more?.isHigh === true : field?.tone === 'high', ...more,
    texts: (more.texts ?? []).filter(Boolean),
    sum: { value: field?.value ?? DASH, unit: field?.unit ?? '', isEstimated: false, below: '', phone: '', ...sum },
  });
  if (place === 'state') {
    return note({ value: shown.state.word, below: seenAt(device, now, isKnown) }, stateOf(device, isKnown, isOld));
  }
  if (!field && place in WHAT && place !== 'fan') {
    return null;
  }
  // The size is hardware, so it always stays.
  const size = place === 'ram' ? valued(device.metrics.memory_total)
    : place === 'vram' ? valued(mainGpu(device)?.metrics.vram_total) : undefined;
  const sized = size ? `Size ${from(size.source)}.` : '';
  if (shown.isSilent) {
    const [below, then] = silence(device, now, isKnown);
    const own = isKnown ? [device.state, ...device.problems] : [];
    const code = visible(list([...own, size?.source ?? '']));
    return note({ below }, { texts: [then, sized], code });
  }
  const { parts, names, text: missing } = served(device, now, later, false, isHidden);
  const part = parts.find(({ kind }) => kind === place);
  if (part) {
    const { value, below } = part;
    const kinds = below === NOT_REPORTED && names.length > 0 ? device.servers!.sum.silent_kinds.map(kindName) : [];
    const speed = kinds.length > 0 ? `${list(kinds)} report${kinds.length > 1 ? '' : 's'} no live speed.` : '';
    return note({ value, unit: '', below: below || missing }, place === 'streams' ? { texts: [STREAMS] }
      : place === 'decode' ? { texts: [DECODE, speed] }
        : modelsOf(device, serversOf(device, now, later, isHidden), value, last(device, isOld)));
  }
  if (place === 'power') {
    return power(device, all, later, last(device, isOld), note);
  }
  const reading = readingOf(place, device, shown);
  if (!reading) {
    return null;
  }
  const { metric, text, what = WHAT[place] ?? 'this', none = NO_WAY, absent, value, unit } = reading;
  const rows = (reading.rows ?? []).map(([label, value, metric, kind]) => row(label, value, metric, later, kind));
  if (metric?.value === undefined) {
    const [below, then] = why(metric, what, none, absent);
    return note({ below }, { texts: [tried(metric, later) + then, sized], rows, code: raw([metric, size]) });
  }
  const code = raw([metric, size, ...(reading.rows ?? []).map((one) => one[2])]);
  // Often it is the source of the value too.
  const isSame = !size || sourceWord(size.source) === sourceWord(metric.source);
  const more = value === undefined ? {} : { value, unit: unit ?? '' };
  // Hardware does not get old.
  const end = metric.age_ms === undefined ? '' : last(device, isOld);
  return note(
    { ...more, isEstimated: metric.status === 'estimated', below: reading.below ?? origin(metric, later) },
    { rows, texts: [isSame ? text : `${text} ${sized}`, high(reading.limits), end], code },
  );
}

const valued = (metric: Metric | undefined): Metric | undefined => (metric?.value === undefined ? undefined : metric);

/** If the value was there a moment ago. */
export const gone = (text: string): About => ({
  title: 'Not there any more', name: null, isHigh: false, rows: [], texts: [], command: '', code: '', isDimmed: false,
  sum: { value: DASH, unit: '', isEstimated: false, below: text, phone: '' },
});

function readingOf(place: Place, device: Device, { fields, foot, more }: Card): Reading | null {
  const { platform, gpus } = device;
  const metrics: Metrics = device.metrics;
  const gpu = mainGpu(device);
  const main: Metrics = gpu?.metrics ?? {};
  const name = gpu && isCard(platform, gpu) ? 'graphics card' : 'GPU';
  const mac = isMac(device);
  switch (place) {
    case 'cpu':
      return {
        metric: metrics.cpu_usage,
        text: 'How busy all cores together were, on average over about a second.'
          + (mac ? '' : ' Task Manager can calculate it in another way.'),
        limits: { cpu_usage: metrics.cpu_usage },
      };
    case 'gpu':
      if (mac) {
        return {
          metric: main.active_residency,
          text: 'How much of the last second the GPU was switched on. That is not its load: even light work can hold '
            + 'it at 100%.',
        };
      }
      if (gpu) {
        return {
          metric: main.busiest_engine_usage,
          text: `This is the busiest part of the ${name}. ${BUSIEST}`,
        };
      }
      return { metric: metrics.gpu_count, text: 'Windows lists no GPU in this PC.', what: 'the list of the GPUs' };
    case 'heat': {
      if (!mac) {
        return {
          metric: main.temperature,
          text: `The main sensor of the ${name}, as its driver reports it. The heat of the processor is not measured.`,
          what: `the temperature of the ${name}`,
          absent: 'The driver of this GPU offers no heat sensor.',
          limits: { temperature: main.temperature },
          none: gpu ? NO_WAY : 'This is the heat of the GPU, and there is no GPU whose heat somebody could measure.',
        };
      }
      const { die_temperature: metric, thermal_state: state } = metrics;
      const word = heatWord(state?.value ?? 0);
      const limits = { thermal_state: state };
      if (metric?.value === undefined && state?.value !== undefined) {
        return {
          metric: state,
          text: `${metric ? 'There is no temperature right now, so this' : `${NO_SENSORS} So this`} is only how macOS `
            + 'itself rates the heat.',
          rows: metric ? [['Temperature', DASH, metric]] : [],
          limits,
        };
      }
      const itself = `“${word}” is how macOS itself rates the heat. The page does not work it out from the °C.`;
      return {
        metric,
        text: 'The hottest sensor in the CPU and the GPU. A short peak can be higher, and nothing else in the Mac is '
          + `part of it.${state?.value === undefined ? '' : ` ${itself}`}`,
        rows: state ? [['Thermal state', state.value === undefined ? DASH : word, state]] : [],
        limits,
        what: 'the temperature of the chip',
        none: NO_SENSORS,
      };
    }
    case 'ram': {
      const { memory_used, memory_pressure: pressure } = metrics;
      const limits = { memory_used, memory_pressure: pressure };
      if (!mac) {
        return {
          metric: memory_used,
          limits,
          text: 'What Windows and all programs use. The whole is what Windows can use, usually a little less than what '
            + 'is built in.',
        };
      }
      const word = pressure?.value === undefined ? DASH : pressureLevel(pressure.value);
      return {
        metric: memory_used,
        limits,
        text: 'An estimate, because the agent works it out: all RAM without the free part and without copies of files, '
          + 'like “Memory Used” in Activity Monitor.'
          + (pressure ? ' macOS rates the memory pressure itself. It can be high at any percent.' : ''),
        rows: pressure ? [['Memory pressure', word, pressure]] : [],
      };
    }
    case 'vram':
      return {
        metric: main.vram_used,
        text: `The memory of the ${name} itself that is in use, for all programs together. ${SHARED}`,
      };
    case 'swap':
      return { metric: metrics.swap_used, text: 'What macOS has moved from the RAM to the disk.' };
    case 'page_file':
      return {
        metric: metrics.page_file_used,
        text: 'What is in use in all page files on the disk together. “Committed” in Task Manager is another number, '
          + 'and much higher.',
      };
    case 'fan': {
      const metric = mac ? metrics.system_fan_speed : main.fan_speed;
      if (!foot[0]) {
        return null;
      }
      const still = metric?.value === 0 ? ' 0 rpm is normal for a cool card.' : '';
      return {
        metric,
        value: rpm(metric?.value).replace(' rpm', ''),
        unit: metric?.value === undefined ? '' : 'rpm',
        text: mac ? 'The fastest of all fans that the Mac reports.'
          : `The main fan of the ${name}, as its driver reports it.${still} Other fans of the PC are not measured.`,
      };
    }
    case 'up':
      return foot[1] && {
        metric: metrics.uptime,
        value: duration(metrics.uptime?.value),
        text: 'The time since the last restart, also while the machine was asleep.',
      };
    default: {
      const others = gpus.filter((one) => one !== gpu);
      const [one] = others;
      if (!one || !more) {
        return null;
      }
      const names = gpuNames(device);
      const usage = (of: Metrics) => (mac ? of.active_residency : of.busiest_engine_usage);
      const usages = (label: string, metric: Metric | undefined): Line[] =>
        (metric ? [[label, percent(metric.value), metric, 'gpu']] : []);
      const heat = (label: string, metric: Metric): Line =>
        [label, metric.value === undefined ? DASH : `${degrees(metric.value)} °C`, metric, 'heat'];
      const { value } = more;
      if (others.length > 1) {
        const all = others.flatMap(({ metrics }) => usage(metrics) ?? []);
        const rows = others.flatMap(({ key, metrics }) => {
          const { temperature }: Metrics = metrics;
          const name = names.get(key)!;
          return [...usages(name, usage(metrics)), ...(temperature?.high ? [heat(`${name}, heat`, temperature)] : [])];
        });
        return {
          metric: all.sort((a, b) => (b.value ?? -1) - (a.value ?? -1))[0], value, rows, text: LOW,
          below: `The busiest of these ${others.length}.`,
          limits: { temperature: rows.find((row) => row[3] === 'heat')?.[2] },
        };
      }
      const { vram_used: vram, temperature }: Metrics = one.metrics;
      const total = valueOf(one.metrics, 'vram_total');
      const metric = usage(one.metrics);
      return {
        metric, value, below: names.get(one.key), what: 'the usage of this GPU',
        text: `The usage is that of its busiest part. ${BUSIEST}`,
        rows: [
          ...usages('Usage', metric),
          ...(vram && total ? [['VRAM', joined(used(vram.value, total)), vram, 'vram'] satisfies Line] : []),
          ...(temperature && temperature.reason !== 'not_present' ? [heat('Heat', temperature)] : []),
        ],
        limits: { temperature },
      };
    }
  }
}

/** `old` says why this is an old value. */
function power(
  device: Device, { price }: Devices, later: number, old: string,
  note: (sum: Partial<About['sum']>, more: Partial<About>) => About,
): About {
  const { platform, gpus, power: sum } = device;
  const all = partsOf(device);
  const rows = all.map(({ label, metric }) =>
    row(label, metric.value === undefined ? DASH : `${watts(metric.value)} W`, metric, later));
  if (!sum) {
    if (rows.length === 0) {
      const texts = ['It can read them only on Macs with an Apple chip, from NVIDIA cards and from some processors.'];
      return note({ below: 'The agent has no way to read the watts of this machine.' }, { texts });
    }
    const missing = all.map(({ metric }) => metric).filter(({ value }) => value === undefined);
    const code = raw(missing);
    const [below, then] = why(missing[0], 'the watts', NO_WAY);
    if (missing.length === all.length) {
      return note({ below }, { rows, texts: [tried(missing[0], later) + then], code });
    }
    const text = `The rest alone would be too little, so the page shows no sum. ${then}`;
    return note({ below: 'A part of the watts is missing right now.' }, { rows, texts: [text], code });
  }
  const { value, scope, status, sources, age_ms } = sum;
  const metrics: Metrics = device.metrics;
  // What the sum itself is stands above.
  const itself = scope === 'machine' ? metrics.system_power : scope === 'chip' ? metrics.chip_power : undefined;
  const own = all.length > 1 ? rows.filter((_, index) => all[index]!.metric !== itself) : [];
  const areSeveral = !itself && own.filter(({ value }) => value !== DASH).length > 1;
  const below = areSeveral ? `The oldest part is ${exactly(age_ms + later)} old.`
    : list([how({ status }, sources), ago({ age_ms }, later)]);
  const cores = valueOf(metrics, 'cpu_power');
  const names = gpuNames(device);
  // An integrated GPU is a part of the processor.
  const silent = gpus.filter((gpu) => isCard(platform, gpu) && !gpu.metrics.board_power)
    .map(({ key }) => names.get(key)!);
  const areMany = gpus.filter((gpu) => gpu.metrics.board_power).length > 1;
  const REST = 'Without the rest of the PC and the loss in its power supply, so the PC really draws more.';
  const scopes: Record<string, string> = {
    machine: 'What the whole Mac draws. The loss in its power supply, the charging of its battery and a display with '
      + 'its own plug are not in it.',
    chip: 'Only the Apple chip with its memory. The rest of the Mac is not in it, so the Mac really draws more.',
    processor_and_gpus: REST,
    processor: `Only the processor. ${REST}`,
    gpus: `Only the graphics card${areMany ? 's' : ''}. ${REST}`,
  };
  const said = [
    Object.hasOwn(scopes, scope) ? scopes[scope]!
      : `The hub calls these watts “${visible(scope)}”. This page does not know what is in them.`,
    silent.length === 0 ? '' : `${silent.join(' and ')} ${silent.length > 1 ? 'are' : 'is'} not in it: the agent can `
      + 'read the watts of NVIDIA cards only.',
    cores !== undefined && scope.startsWith('processor')
      ? `The processor contains its cores (${watts(cores)} W), so they are not added again.` : '',
  ];
  const cost = price && perHour(value, price.cents_per_kwh);
  const texts = [
    said.filter(Boolean).join(' '),
    // Somebody has to do something.
    all.some(({ metric }) => metric.reason === 'no_driver') ? REASONS.no_driver!.join(' ') : '',
    cost ? `At ${price.cents_per_kwh} cents per kWh that is ${cost.value} ${inWords(cost.unit)}.` : '',
    old,
  ];
  return note(
    { isEstimated: status === 'estimated', below }, { rows: own, texts, code: visible(sources.join(', ')) },
  );
}

/** Why a card has no value at all, and what brings them back. */
function silence(device: Device, now: number, isKnown: boolean): [why: string, then: string] {
  if (!isKnown) {
    return [`${GONE}, so nobody knows this value now.`, 'It comes back with the next news of the hub.'];
  }
  const { state, last_seen_ms: seen } = device;
  const last = seen === null ? '' : `${isHeard(device) ? 'Last reading' : 'Last seen'} ${clock(seen, now)}. `;
  if (isUnfit(device)) {
    return [
      'Its agent does not fit this hub, so the hub cannot use its readings.',
      `Install the same build on both, the hub first. ${last}`.trim(),
    ];
  }
  switch (state) {
    case 'paused':
      return [
        'Somebody has paused the agent of this machine.', `${last}The values come back by themselves after the pause.`,
      ];
    case 'offline':
      return [
        'The hub has not heard this machine for more than a minute.',
        `${last}The values come back by themselves when it is back.`,
      ];
    default:
      return ['The hub waits for the first readings of this machine.', `${last}They come by themselves.`];
  }
}

/** Whether the agent still sends something, but no readings. */
const isHeard = (device: Device): boolean => device.state === 'paused' || isUnfit(device);

/** When the hub has heard a machine last. */
export function seenAt(device: Device, now: number, isKnown: boolean): string {
  const { state, last_seen_ms: seen } = device;
  if (seen === null) {
    return 'The hub does not know when it heard the machine last.';
  }
  if (isKnown && state === 'online') {
    return `The newest reading came ${exactly(now - seen)} ago.`;
  }
  return `${isKnown && isHeard(device) ? 'Last reading' : 'Last seen'} ${clock(seen, now)}, ${old(now - seen)} ago.`;
}

function stateOf(device: Device, isKnown: boolean, isOld: boolean): Pick<About, 'texts' | 'code'> {
  if (!isKnown) {
    return { texts: [`${GONE}, so nobody knows the state of its machines now.`], code: '' };
  }
  const { state, problems, facts } = device;
  const states: Record<string, string> = {
    online: 'The machine sends its readings each second. After 5 s without one it is stale.',
    stale: 'The hub has had no reading for more than 5 s, or it has just begun to listen. After a minute without one '
      + 'the machine is offline.',
    offline: 'The hub has had no reading for more than a minute. The machine can be off, asleep or away, or its agent '
      + 'does not run. The hub cannot know which.',
    paused: 'Somebody has paused its agent, which says so each second. It reads nothing until the end of the pause.',
  };
  const code = visible(list([state, ...problems]));
  const said = problems.map(problemWord);
  if (isOld) {
    const text = 'The hub is silent, and this is the last state that it knew. After a minute the page says “not '
      + 'known”.';
    return { texts: [text, ...said], code };
  }
  // The state of such a machine says nothing about its agent.
  if (isUnfit(device)) {
    return { texts: said, code };
  }
  const text = Object.hasOwn(states, state) ? states[state]!
    : `This page does not know the state “${visible(state)}” of the hub.`;
  const quiet = state === 'paused' ? 'No alert in a pause.'
    : state === 'offline' && facts.form_factor?.value === 'laptop' ? 'Laptops may sleep, so there is no alert.' : '';
  return { texts: [text, quiet, ...said], code };
}
