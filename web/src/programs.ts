// The table of the programs, and what is known about one of them. `now` is always the clock of the hub.

import { clock, old } from './age.ts';
import type { components } from './api.d.ts';
import { valueOf, type Card } from './card.ts';
import type { Bar } from './details.ts';
import type { Lines } from './lines.ts';
import { visible, type Name } from './names.ts';
import { DASH, memory, partOf, percent, type Shown } from './numbers.ts';
import { reasonWord } from './words.ts';

type Schemas = components['schemas'];
type Device = Schemas['Device'];
type Devices = Schemas['Devices'];

export type Sort = 'cpu' | 'memory' | 'name';

/** What somebody has clicked on. */
export interface Choice {
  /** The `id` of the machine. */
  device: string;
  /** The program, as the machine calls it. Null for the whole machine. */
  name: string | null;
  /** When it was in the list last. */
  seen: number;
}

/** What a person wants to see. */
export interface View {
  sort: Sort;
  /** The `id` of a machine, or null for all. */
  tab: string | null;
  /** Without a limit for the rows. */
  isAll: boolean;
  isHidden: boolean;
  picked: Choice | null;
  /** Somebody is in the table, so that no row may move. */
  isHeld: boolean;
}

export interface Row {
  id: string;
  device: string;
  /** Only for the choice. The page shows the other two. */
  name: string;
  label: string;
  /** The name that the machine has for it. */
  title: string;
  machine: Name;
  cpu: string;
  size: Shown;
  /** 0 to 100. */
  cpuBar: number;
  sizeBar: number;
  isChosen: boolean;
  /** From a silent machine, or not in the list any more. */
  isOld: boolean;
  seen: number;
}

/** A line below the table. */
interface Line {
  before: string;
  names: Name[];
  after: string;
}

export interface Table {
  sort: Sort;
  tab: string | null;
  /** Empty if there is nothing to choose. */
  tabs: { id: string | null; name: Name | null; count: number | null }[];
  rows: Row[];
  /** How many of them somebody sees. */
  length: number;
  /** How many the button below the table offers. 0 without a button. */
  further: number;
  /** When this order began. */
  since: number;
  notes: Line[];
  /** The program that somebody has chosen last, or the first one. */
  program: Choice | null;
  /** Whether somebody has chosen it. */
  isPicked: boolean;
  /** The machine, if the details are about all of it. */
  machine: string | null;
  /** The machines that have switched off the names of their programs, and have sent no list since then. */
  secret: Set<string>;
}

const ORDER_MS = 5_000;
/** The rows of the table if at least so many machines have a list. */
const ROWS = 12;
const MANY = 4;

/** What Windows and macOS call something that most people know by another name. */
const FRIENDLY = new Map([
  ['svchost', 'Windows services'],
  ['msmpeng', 'Microsoft Defender'],
  ['vmmem', 'virtual machine'],
  ['vmmemwsl', 'virtual machine'],
  ['com.apple.webkit.webcontent', 'web pages'],
]);

/** For the note about the head of the column. */
export const SIZES = [
  'The programs do not have to add up to the RAM in use, and the sum can be smaller or larger.',
  'On a Mac this includes what is compressed or on the disk, and on Windows only what is in the RAM.',
  'Memory that programs share can count twice on a Mac, and on Windows it does not count.',
  'A model that a program only opens from its file fills the RAM and still counts little.',
];
const HIDDEN = 'hidden';
const SHOWN_AGAIN = 'Names are hidden in this browser. The h button shows them again.';
const SILENT = 'No list while the hub does not answer.';

const titleOf = (name: string, isHidden: boolean): string => (isHidden ? '' : visible(name).trim());

function labelOf(name: string, isHidden: boolean): string {
  const title = titleOf(name, false);
  if (isHidden) {
    return HIDDEN;
  }
  // One letter at a time, as in `visible`.
  const hasLetter = [...title].some((letter) => /\p{L}/u.test(letter));
  return FRIENDLY.get(title.toLowerCase()) ?? (hasLetter ? title : `unnamed (${title})`);
}

/** Windows does not tell `A.exe` from `a.exe`, so its agent can change the spelling. */
const idOf = ({ id, platform }: Device, name: string): string =>
  `${id} ${platform === 'windows' ? name.toLowerCase() : name}`;

/** All programs of a machine by their `id`. The same one can be in both lists. */
const programsOf = (device: Device): Map<string, Schemas['Program']> => {
  const { by_cpu, by_memory } = device.programs!;
  return new Map([...by_cpu, ...by_memory].map((one) => [idOf(device, one.name), one]));
};

function rowsOf(device: Device, { name: machine, isDimmed }: Card, now: number): Row[] {
  const total = valueOf(device.metrics, 'memory_total');
  return [...programsOf(device)].map(([id, { name, cpu_percent: cpu, memory_bytes: bytes }]) => ({
    id, device: device.id, name, label: '', title: '', machine, cpu: percent(cpu), size: memory(bytes),
    cpuBar: seen(Math.min(cpu, 100)), sizeBar: seen(share(bytes, total)), isChosen: false, isOld: isDimmed, seen: now,
  }));
}

/** The bars are short, and nobody would see less than this. */
const seen = (percent: number): number => (percent > 0 ? Math.max(percent, 1) : 0);

const share = (part: number, whole: number | undefined): number =>
  (whole ? Math.min((part * 100) / whole, 100) : 0);

/** The number that a text shows. Those with the same text are equal, so that their rows do not jump. */
const shown = (text: string, unit = ''): number =>
  parseFloat(text.replace(/[<,]/g, '')) * (text.startsWith('<') ? .5 : 1) * (unit === 'TB' ? 1_024 : 1);

function sorted(rows: Row[], sort: Sort): Row[] {
  const by = {
    cpu: (a: Row, b: Row) => shown(b.cpu) - shown(a.cpu),
    memory: (a: Row, b: Row) => shown(b.size.value, b.size.unit) - shown(a.size.value, a.size.unit),
    name: (a: Row, b: Row) => labelOf(a.name, false).localeCompare(labelOf(b.name, false)),
  };
  const all = { cpu: [by.cpu, by.memory, by.name], memory: [by.memory, by.cpu, by.name], name: [by.name] }[sort];
  // Equal ones stay in the order of the machines.
  return [...rows].sort((a, b) => all.reduce((sum, next) => sum || next(a, b), 0));
}

/** What the `s` key does. With hidden names nobody could see an order by name. */
export const nextSort = (sort: Sort, isHidden: boolean): Sort =>
  (sort === 'cpu' ? 'memory' : sort === 'memory' && !isHidden ? 'name' : 'cpu');

/** What the `m` key does. */
export const nextTab = ({ tab, tabs }: Table): string | null =>
  tabs[tabs.findIndex(({ id }) => id === tab) + 1]?.id ?? null;

const both = (text: string): [string, string] => [text, text];
const NO_AGENT = ['The agent of {} is older or cannot do this.', 'The agents of {} are older or cannot do this.'];
const REASONS: Record<string, [one: string, several: string]> = {
  switched_off: [
    '{} does not send its programs. Somebody has switched that off there.',
    '{} do not send their programs. Somebody has switched that off there.',
  ],
  no_window: both('{}: The first list comes in a few seconds.'),
  read_failed: both('{}: The system did not give the list.'),
};

/** What has to be said about the list of one machine, and the same for several. The names stand at `{}`. */
function lineOf({ programs, state }: Device, { isSilent, state: { word } }: Card): string[] | null {
  if (isSilent) {
    return word === state ? [`{} is ${word}, so it has no list.`, `{} are ${word}, so they have no list.`]
      : [`{} has no list: ${word}.`, `{} have no list: ${word}.`];
  }
  if (!programs) {
    return NO_AGENT;
  }
  const { status, reason = '', scope, by_cpu, by_memory } = programs;
  if (status !== 'measured') {
    return Object.hasOwn(REASONS, reason) ? REASONS[reason]! : both(`{}: ${visible(reasonWord(reason))}.`);
  }
  return by_cpu.length + by_memory.length === 0 ? both('{}: No program in the list.')
    : scope === 'account' ? both('On {} only the programs of one account.') : null;
}

/** What the page knows about the programs of one machine. */
interface Programs {
  id: string;
  name: Name;
  hasList: boolean;
  /** Null if there is no list now. */
  rows: Row[] | null;
  line: string[] | null;
  isSilent: boolean;
}

const plain = (before: string): Line => ({ before, names: [], after: '' });

/** `cards` are those of the same machines. `before` is the table from before this event. */
export function table(
  before: Table | null, { devices }: Devices, cards: Card[], now: number, isKnown: boolean,
  { sort: wanted, tab: asked, isAll, isHidden, picked, isHeld }: View,
): Table {
  const sort = isHidden && wanted === 'name' ? 'cpu' : wanted;
  const isPaired = (id: string | null): boolean => devices.some((device) => device.id === id);
  const tab = isPaired(asked) ? asked : null;
  const lists = devices.map((device, index): Programs => {
    const card = cards[index]!;
    const hasList = device.programs?.status === 'measured';
    const rows = hasList && !card.isSilent ? rowsOf(device, card, now) : null;
    return { id: device.id, name: card.name, hasList, rows, line: lineOf(device, card), isSilent: card.isSilent };
  });
  const all = lists.flatMap(({ rows }) => rows ?? []);
  const newest = new Map(all.map((row) => [row.id, row]));
  const own = lists.filter(({ id }) => tab === null || id === tab);
  const next = own.flatMap(({ rows }) => rows ?? []);

  let rows: Row[];
  let since = now;
  if (before && before.sort === sort && before.tab === tab && before.rows.length > 0 && next.length > 0) {
    ({ rows, since } = before);
    if (!isHeld && Math.abs(now - since) >= ORDER_MS) {
      const other = sorted(next, sort);
      if (other.length !== rows.length || other.some(({ id }, index) => id !== rows[index]!.id)) {
        [rows, since] = [other, now];
      }
    }
    rows = rows.map((row) => newest.get(row.id) ?? {
      ...row, isOld: true,
      ...(now - row.seen > ORDER_MS ? { cpu: DASH, size: memory(null), cpuBar: 0, sizeBar: 0 } : {}),
    });
  } else {
    rows = sorted(next, sort);
  }

  const placeOf = ({ device, name }: Choice): string => idOf(devices.find(({ id }) => id === device)!, name!);
  const first = rows.find(({ id }) => newest.has(id));
  const last = before?.program && isPaired(before.program.device) ? before.program : null;
  const isChoice = picked !== null && picked.name !== null && isPaired(picked.device);
  const isPicked = isChoice || (last !== null && before!.isPicked);
  // If nobody has chosen one, it is the first row of the tab, until that is gone with the next order.
  const stays = last !== null && (isPicked
    || (before!.tab === tab && (!first || since === before!.since || newest.has(placeOf(last)))));
  const known = isChoice ? picked : stays ? last
    : first ? { device: first.device, name: first.name, seen: now } : null;
  const place = known && placeOf(known);
  const isSame = known !== null && last?.device === known.device && last.name === known.name;
  const program = known && { ...known, seen: newest.has(place!) ? now : isSame ? last.seen : known.seen };
  const machine = picked?.name === null && isPaired(picked.device) ? picked.device
    : program ? null : tab ?? devices[0]?.id ?? null;

  // Not one of them has more to say.
  const isNone = lists.some(({ line }) => line === NO_AGENT)
    && lists.every(({ line, isSilent }) => isSilent || line === NO_AGENT);
  const count = lists.filter(({ rows }) => rows).length;
  // While the order waits, there can be more or fewer rows than programs, and the tab counts the programs.
  const further = tab === null && count >= MANY && rows.length > ROWS
    ? (all.length > ROWS ? all : rows).length - ROWS : 0;
  const tabs = lists.filter(({ id, hasList }) => hasList || id === tab);
  // Its rows and the choice can still be here, also when it goes away or the hub starts again and says nothing of that.
  const secret = new Set(before?.secret);
  for (const { id, programs } of devices) {
    if (programs?.reason === 'switched_off') secret.add(id);
    else if (programs?.status === 'measured') secret.delete(id);
  }
  const isSecret = (id: string): boolean => isHidden || secret.has(id);
  return {
    sort, tab, since, further, program, isPicked, machine, secret,
    tabs: tabs.length < 2 && tab === null ? [] : [
      { id: null, name: null, count: isKnown ? all.length : null },
      ...tabs.map(({ id, name, rows }) => ({ id, name, count: rows && rows.length })),
    ],
    rows: rows.map((row) => ({
      ...row, label: labelOf(row.name, isSecret(row.device)), title: titleOf(row.name, isSecret(row.device)),
      isChosen: machine === null && row.id === place && newest.has(row.id),
    })),
    length: further > 0 && !isAll ? ROWS : rows.length,
    notes: !isKnown ? [plain(SILENT)] : isNone ? [plain('No machine sends its programs yet.')]
      : [...(isHidden && rows.length > 0 ? [plain(SHOWN_AGAIN)] : []), ...notesOf(own)],
  };
}

function notesOf(lists: Pick<Programs, 'name' | 'line'>[]): Line[] {
  const all = new Map<string, { line: string[]; names: Name[] }>();
  for (const { name, line } of lists) {
    if (!line) continue;
    const same = all.get(line[0]!) ?? { line, names: [] };
    same.names.push(name);
    all.set(line[0]!, same);
  }
  return [...all.values()].map(({ line, names }) => {
    const [before = '', after = ''] = line[names.length > 1 ? 1 : 0]!.split('{}');
    // Everybody knows which machine this is.
    return lists.length === 1 && !before && after.startsWith(': ') ? plain(after.slice(2)) : { before, names, after };
  });
}

/** The details of a program. */
export interface OneProgram {
  label: string;
  bars: Bar[];
  texts: string[];
}

/** The CPU usage of the machine in the same seconds, or nothing if the page has not seen most of them. */
function average({ cpu }: Lines, end: number, window: number): number | undefined {
  const values = cpu.flatMap(({ points }) => points)
    .filter(([at]) => at > end - window && at <= end).map(([, value]) => value);
  return values.length * 2_000 > window ? values.reduce((sum, value) => sum + value) / values.length : undefined;
}

export function programOf(
  { name, seen }: Choice, device: Device, { isSilent }: Card, lines: Lines, all: Devices, now: number,
  isKnown: boolean, isHidden: boolean,
): OneProgram {
  const { metrics, programs } = device;
  const one = programs && !isSilent ? programsOf(device).get(idOf(device, name!)) : undefined;
  // Somebody has just asked for that on the machine.
  const isSecret = isHidden || programs?.reason === 'switched_off';
  const label = labelOf(one?.name ?? name!, isSecret);
  const title = titleOf(one?.name ?? name!, isSecret);
  const real = label.includes(title) ? [] : [`Its real name is “${title}”.`];
  const bar = (kind: Bar['kind'], label: string, shown: Partial<Bar>): Bar =>
    ({ kind, label, value: DASH, unit: '', percent: 0, rest: 0, ...shown });
  if (!one || !programs) {
    const left = `Not in the list since ${clock(seen, now)}.`;
    const hasList = programs?.status === 'measured' && !isSilent;
    const why = !isKnown ? SILENT
      : hasList ? `${left} It can still run, because the list has only the largest ones.` : left;
    return { label, bars: [bar('cpu', 'CPU', {}), bar('ram', 'RAM', {})], texts: [why, ...real] };
  }
  const { cpu_percent: cpu, memory_bytes: bytes } = one;
  const { age_ms, window_ms: window = 0 } = programs;
  const isMac = device.platform === 'macos';
  const total = valueOf(metrics, 'memory_total');
  // The two readings have different times, so a part can be larger than its whole.
  const busy = average(lines, all.now_ms - age_ms, window) ?? 0;
  const ram = isMac ? 0 : valueOf(metrics, 'memory_used') ?? 0;
  const hasBusy = busy >= cpu && busy > 0;
  const hasRam = ram >= bytes && ram > 0;
  const bars = [
    bar('cpu', 'CPU', {
      value: percent(cpu), unit: hasBusy ? `of ${percent(busy)}` : '',
      percent: Math.min(cpu, 100), rest: hasBusy ? busy - cpu : 0,
    }),
    bar('ram', 'RAM', {
      ...(hasRam ? partOf(bytes, ram) : memory(bytes)),
      percent: share(bytes, total), rest: hasRam ? share(ram, total) - share(bytes, total) : 0,
    }),
  ];
  const middle = hasBusy && (isMac || !hasRam) ? 'Middle part of the CPU: everything else in use. '
    : hasBusy || hasRam ? 'Middle part: everything else in use. ' : '';
  const length = window < 1_000 ? '<1 s' : `${Math.round(window / 1_000)} s`;
  const read = `${window ? `Average of ${length}, read` : 'Read'} ${old(now - all.now_ms + age_ms)} ago. `;
  const text = isMac
    ? 'Memory includes what is compressed or on the disk. The GPU is not measured per program.'
    : 'GPU and VRAM are not measured per program.';
  return { label, bars, texts: [middle + read + text, ...real] };
}
