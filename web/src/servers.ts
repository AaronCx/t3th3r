// The model servers of a machine: what its card, the notes and the details say about them. The terminal says the same,
// and `crates/proto/tests/fixtures/shown.json` has the cases for both. What a server does not say has no value here,
// and never a 0.

import { clock, exactly, old } from './age.ts';
import type { components } from './api.d.ts';
import { hasReading, isCard, mainGpu, valueOf } from './card.ts';
import { HIDDEN, visible } from './names.ts';
import { DASH, used, type Shown } from './numbers.ts';
import { list, reasonWord, say, withAnd } from './words.ts';

type Schemas = components['schemas'];
type Device = Schemas['Device'];
type Server = Schemas['Server'];

/** One of the three numbers. */
export interface Part {
  kind: 'streams' | 'decode' | 'models';
  label: string;
  value: string;
  below: string;
}

/** The lower part of a card. */
export interface Served {
  parts: Part[];
  /** `isOld`: nobody knows whether this model is still loaded, because its server does not say it now. */
  names: { kind: string; name: [start: string, end: string]; isOld: boolean }[];
  rows: { kind: string; name: string; text: string; isBright: boolean }[];
  /** Instead of the rows. */
  text: string;
}

/** One server in the details and in the note about the models. */
export interface ServerDetails {
  kind: string;
  name: string;
  about: string;
  text: string;
  isBright: boolean;
  isOld: boolean;
  more: string;
  /** `percent` is null if the memory has no bar. */
  models: { name: string; context: string; memory: Shown | null; percent: number | null }[];
}

/** An agent also has a port in its list on which nobody has said who it is. */
const UNKNOWN = 'unknown';
/** The hub forgets the models of a server without an answer after the same time. */
const GONE_MS = 60_000;

const NAMES = { ollama: 'Ollama', lm_studio: 'LM Studio' };
const TEXTS = { loading: 'busy or loading', bad_answer: 'no usable answer' };
/** Below a dash, if there is a server that could say more. */
export const NOT_REPORTED = 'not reported';
/** In these states the models are those of the last answer. */
const OLD = ['no_answer', 'bad_answer', 'loading'];
const REASONS: Record<string, string> = {
  not_yet: 'Looking for model servers.',
  switched_off: 'Switched off on this machine.',
  read_failed: 'This agent needs a restart to show models.',
};

/** "2+" is at least 2. */
const least = (count: Schemas['Count'] | null | undefined): string =>
  (count ? count.value.toLocaleString('en-US') + (count.at_least ? '+' : '') : DASH);

/** The first ones if not all have room, and how many are missing. */
export const fit = <T>(all: T[], room: number): [shown: T[], more: number] =>
  (all.length > room ? [all.slice(0, room - 1), all.length - room + 1] : [all, 0]);

const kindName = (kind: string): string => visible(say(NAMES, kind));

/** Why "Decode" is a dash. Ollama comes first, and then the others in the order of their names. */
export function noSpeed(kinds: string[]): string {
  const isFirst = (name: string): number => Number(name === NAMES.ollama);
  const names = kinds.map(kindName).sort().sort((a, b) => isFirst(b) - isFirst(a));
  return `${withAnd(names)} report${names.length > 1 ? '' : 's'} no live speed`;
}

/** With its port if there are two of its kind. */
const nameOf = ({ kind, port }: Server, all: Server[]): string => (kind === UNKNOWN ? `port ${port}`
  : kindName(kind) + (all.filter((one) => one.kind === kind).length > 1 ? `, port ${port}` : ''));

/** `age` is the one of its last answer, or undefined if it never gave one. */
export function noAnswer(age: number | undefined, now: number): string {
  if (age === undefined) {
    return 'no answer';
  }
  return age < GONE_MS ? `no answer for ${old(age)}` : `no answer since ${clock(now - age, now)}`;
}

/** Nothing for a server with a model that says all that it can. */
function textOf({ state, age_ms: age, models }: Server, now: number, later: number): string {
  if (state === 'up') {
    return models?.length === 0 ? 'no model loaded' : '';
  }
  return state === 'no_answer' ? noAnswer(age === undefined ? age : age + later, now) : visible(say(TEXTS, state));
}

/** The end of a long name, such as ":8b", says how the model is packed. The page never cuts it. */
export function splitName(raw: string): [start: string, end: string] {
  const name = visible(raw).trim();
  const [, start = name, end = ''] = /^(.{12,}?)((?:[-:/][^-:/]{1,9}){1,2})$/u.exec(name) ?? [];
  return [start, end];
}

/** Why there is no server. Nothing if there is one, or if the machine has not said anything yet. */
export function whyNone(device: Device): string {
  const { servers } = device;
  if (!servers) {
    return hasReading(device) ? 'This agent needs an update to show models.' : '';
  }
  const { status, reason, list } = servers;
  if (status === 'measured') {
    return list.length === 0 ? 'No model server found here.' : '';
  }
  return reason && Object.hasOwn(REASONS, reason) ? REASONS[reason]!
    : `Model servers not known: ${visible(reasonWord(reason))}.`;
}

/** `later` is the time since the ages were right. `isSilent`: nobody knows anything of this machine now. */
export function served(device: Device, now: number, later: number, isSilent: boolean, isHidden: boolean): Served {
  const servers = isSilent ? null : device.servers;
  const { list: all = [], sum } = servers ?? {};
  const known = all.filter(({ kind }) => kind !== UNKNOWN);
  const silent = known.filter((one) => one.is_silent);
  const below = known.length === 0 || sum?.streams ? '' : silent.length === 0 ? 'no model'
    : silent.every(({ state }) => state === 'no_answer') ? 'no answer' : NOT_REPORTED;
  const disk = sum?.on_disk ? `${least(sum.on_disk)} on disk` : '';
  return {
    parts: [
      { kind: 'streams', label: 'Active streams', value: least(sum?.streams), below },
      { kind: 'decode', label: 'Decode', value: DASH, below },
      { kind: 'models', label: 'Models loaded', value: least(sum?.models), below: disk },
    ],
    names: known.flatMap(({ kind, state, models }) => (models ?? []).map(({ name }) =>
      ({ kind, name: splitName(isHidden ? HIDDEN : name), isOld: OLD.includes(state) }))),
    // What needs somebody comes first.
    rows: [...all].sort((a, b) => Number(!!b.attention) - Number(!!a.attention)).map((one) => ({
      kind: one.kind, name: nameOf(one, all), text: textOf(one, now, later), isBright: !!one.attention,
    })),
    text: isSilent ? '' : whyNone(device),
  };
}

/** 32,768 is "32.8K". */
export function tokens(value: number): string {
  if (value < 1_000) {
    return String(value);
  }
  // Without the second limit, this would be "1000K".
  const [part, unit] = value < 999_500 ? [value / 1e3, 'K'] : [value / 1e6, 'M'];
  return part.toFixed(part < 99.95 ? 1 : 0) + unit;
}

/** All servers of the machine, with the whole names of their models. */
export function serversOf(device: Device, now: number, later: number, isHidden: boolean): ServerDetails[] {
  const { platform, metrics, servers } = device;
  // The models lie in the memory of the graphics card, if there is one.
  const main = mainGpu(device);
  const size = main && isCard(platform, main) ? valueOf(main.metrics, 'vram_total') : valueOf(metrics, 'memory_total');
  return (servers?.list ?? []).map((one) => {
    const { kind, port, version = '', state, age_ms: age, attention, more_from: from, models } = one;
    // Without an answer the text says since when.
    const seen = age === undefined || state === 'no_answer' ? '' : `${exactly(age + later)} ago`;
    return {
      kind, name: nameOf(one, []), about: visible(list([version, kind === UNKNOWN ? '' : `port ${port}`, seen])),
      text: textOf(one, now, later), isBright: !!attention, isOld: OLD.includes(state),
      more: from ? `memory from version ${from} on` : '',
      models: (models ?? []).map(({ name, context, memory_bytes: bytes }) => {
        const isIn = bytes !== undefined && size !== undefined && bytes <= size;
        return {
          name: isHidden ? HIDDEN : visible(name), context: context === undefined ? '' : `up to ${tokens(context)}`,
          memory: bytes === undefined ? null : used(bytes, isIn ? size : null),
          percent: isIn ? (bytes * 100) / size : null,
        };
      }),
    };
  });
}
