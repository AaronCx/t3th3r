// The lines of the graphs of one machine: the history of the hub, and then one point for each new reading. All
// times are by the clock of the hub.

import { clock, old } from './age.ts';
import type { components } from './api.d.ts';
import { percent, watts } from './numbers.ts';
import { breakWord, list } from './words.ts';

type Schemas = components['schemas'];
type Device = Schemas['Device'];
type History = Schemas['History'];
type Metric = Schemas['Metric'] | undefined;

export type Point = [at: number, value: number];

/** A line without a hole. Nobody measured the time between two of them, so they are never joined. */
export interface Piece {
  /** What has to be the same for all points: the source, whether it is an estimate, and so on. */
  key: string;
  points: Point[];
}

export interface Lines {
  cpu: Piece[];
  /** Only the main GPU. */
  gpu: Piece[];
  power: Piece[];
  /** The times without data that the hub knows, from its last answer. */
  breaks: History['breaks'];
  /** When to ask for the history, also for what the agent has sent late. */
  again: number | null;
  /** The question after that one. */
  after: number | null;
  /** `refused` is an answer with 400, because the machine had too many sources. */
  answer: 'waiting' | 'here' | 'refused';
}

/** The end of the question. A metric that a machine does not have is no error. */
export const QUESTION =
  'metric=cpu_usage&metric=active_residency&metric=busiest_engine_usage&metric=power&range=5m';

const SPAN_MS = 300_000;
const GAP_MS = 5_000;
const LATE_MS = 15_000;
/** The same reading comes in several events, and the hub rounds the times of its history. */
const NEXT_MS = 500;
/** After so long the hub calls a machine offline. */
const SILENT_MS = 60_000;

/** A new connection asks for the history at once and again 15 s later. `lines` is null for a new machine and after
 * a clock was set. */
export function begin(lines: Lines | null, now: number): Lines {
  return { cpu: [], gpu: [], power: [], breaks: [], answer: 'waiting', ...lines, again: now, after: now + LATE_MS };
}

/** After the question that `again` wanted. */
export const asked = (lines: Lines): Lines => ({ ...lines, again: lines.after, after: null });

/** After an answer with 400. */
export const refused = (lines: Lines): Lines => ({ ...lines, answer: 'refused' });

/** The lines of all machines, in the order of the cards. */
export type Fleet = ReadonlyMap<string, Lines>;

/** The next event. `isFirst` is true for the first one of a connection. */
export const follow = (before: Fleet, { devices, now_ms }: Schemas['Devices'], isFirst: boolean): Fleet =>
  new Map(devices.map((device) => {
    const known = before.get(device.id);
    const lines = known && !isFirst ? known : begin(known ?? null, now_ms);
    return [device.id, addEvent(lines, device, now_ms)];
  }));

/** The machine whose history the page has to ask for now. The first one of those that have waited longest, because
 * one with many gaps would come before all others each time. */
export function due(fleet: Fleet, now: number): string | null {
  const all = [...fleet].map(([id, { again }]) => ({ id, again: again ?? Infinity }));
  return all.filter(({ again }) => again <= now).sort((a, b) => a.again - b.again)[0]?.id ?? null;
}

const recent = (pieces: Piece[], now: number): Piece[] =>
  pieces.flatMap(({ key, points }) => {
    const rest = points.filter(([at]) => at >= now - SPAN_MS);
    return rest.length > 0 ? [{ key, points: rest }] : [];
  });

const newest = (pieces: Piece[]): number => pieces.at(-1)?.points.at(-1)?.[0] ?? -Infinity;

function add(pieces: Piece[], key: string, point: Point): Piece[] {
  const last = pieces.at(-1);
  const pause = point[0] - newest(pieces);
  if (pause < NEXT_MS) {
    return pieces;
  }
  if (last?.key !== key || pause > GAP_MS) {
    return [...pieces, { key, points: [point] }];
  }
  return [...pieces.slice(0, -1), { key, points: [...last.points, point] }];
}

/** An event of the stream. */
export function addEvent(lines: Lines, device: Device, now_ms: number): Lines {
  const machine: Record<string, Metric> = device.metrics;
  const main = device.gpus.find(({ key }) => key === device.main_gpu);
  const gpu: Record<string, Metric> = main?.metrics ?? {};
  let gap = -Infinity;
  const next = (pieces: Piece[], key: string, value: number | undefined, age_ms = 0): Piece[] => {
    const at = now_ms - age_ms;
    // An old one would leave the line at once, and each event would find the same gap again.
    if (value === undefined || at < now_ms - SPAN_MS) {
      return recent(pieces, now_ms);
    }
    if (at - newest(pieces) > GAP_MS) {
      gap = Math.max(gap, at);
    }
    return recent(add(pieces, key, [at, value]), now_ms);
  };
  const usage = (pieces: Piece[], metric: Metric, of: string | null): Piece[] =>
    next(pieces, keyOf(of, [metric?.source ?? ''], metric?.status), metric?.value, metric?.age_ms);
  const { power } = device;
  const watts = keyOf(null, power?.sources ?? [], power?.status, power?.scope);
  const added = {
    cpu: usage(lines.cpu, machine.cpu_usage, null),
    gpu: usage(lines.gpu, gpu.active_residency ?? gpu.busiest_engine_usage, device.main_gpu),
    power: next(lines.power, watts, power?.value, power?.age_ms),
  };
  return { ...lines, ...added, ...questions(lines, gap + LATE_MS) };
}

/** A question that waits stays where it is. Otherwise a machine with a gap every few seconds would never get
 * its history. */
function questions({ again, after }: Lines, due: number): Pick<Lines, 'again' | 'after'> {
  if (due === -Infinity) {
    return { again, after };
  }
  return again === null ? { again: due, after } : { again, after: due > again ? Math.max(due, after ?? 0) : after };
}

const keyOf = (gpu: string | null, sources: string[], status = '', scope = ''): string =>
  JSON.stringify([gpu, sources, status, scope]);

/** The answer to `QUESTION`. It replaces the lines, and only newer points stay behind it. */
export function addHistory(lines: Lines, history: History, main_gpu: string | null): Lines {
  const { from_ms, to_ms, series } = history;
  const merge = (own: Piece[], metrics: string[], of: string | null): Piece[] => {
    const past = series
      .filter(({ metric, gpu }) => metrics.includes(metric) && gpu === of)
      .flatMap(({ gpu, sources, status, scope, pieces }) => pieces.map((piece): Piece => ({
        key: keyOf(gpu, sources, status, scope),
        // A stored step has its lowest and highest value too.
        points: piece.map(([seconds = 0, value = 0]) => [from_ms + seconds * 1_000, value]),
      })))
      // By their ends, because a short piece of another source can lie inside of a long one.
      .sort((a, b) => a.points.at(-1)![0] - b.points.at(-1)![0]);
    let pieces = past;
    for (const { key, points } of own) {
      for (const point of points) {
        // It takes only points that are newer than the last one.
        pieces = add(pieces, key, point);
      }
    }
    return recent(pieces, to_ms);
  };
  return {
    ...lines,
    cpu: merge(lines.cpu, ['cpu_usage'], null),
    gpu: merge(lines.gpu, ['active_residency', 'busiest_engine_usage'], main_gpu),
    power: merge(lines.power, ['power'], null),
    breaks: history.breaks,
    answer: 'here',
  };
}

/** The last time without data in the graph. Its lines have holes too, but one of them can miss only one reading, and
 * only the hub knows a reason. After a gap the page asks it. */
export function lastGap({ breaks }: Lines, now: number): string {
  // How long the one at the end gets, nobody knows. The caption has its beginning.
  const all = breaks.filter(({ kind, to_ms }) => kind !== 'no_data' && to_ms >= now - SPAN_MS);
  const last = all.sort((a, b) => a.to_ms - b.to_ms).at(-1);
  if (!last) {
    return '';
  }
  const { kind, to_ms, ms } = last;
  const why = kind === 'missing' ? '' : breakWord(kind);
  return `Gap at ${clock(to_ms - ms, now)}: ${list([why, `no data for ${old(ms)}`])}.`;
}

/** The size of the picture. It is one wide for each second, and its last line is at the bottom. */
export const WIDTH = SPAN_MS / 1_000;
export const HEIGHT = 77;

/** The points of a line and of the area below it, for each piece. `highest` is the value of the upper line. */
export function draw(pieces: Piece[], now: number, highest: number): { line: string; area: string }[] {
  const bottom = HEIGHT - 1;
  return pieces.map(({ points }) => {
    const places = points.map(([at, value]): [x: number, y: number] => {
      const y = bottom - (value / highest) * (bottom - 2);
      return [WIDTH - (now - at) / 1_000, y];
    });
    if (places.length === 1) {
      // Nobody would see a single point, so it is one second wide.
      const [[x, y]] = places as [[number, number]];
      places.splice(0, 1, [Math.max(x - 1, 0), y], [Math.max(x, 1), y]);
    }
    const line = places.map((place) => place.map((number) => number.toFixed(1)).join(',')).join(' ');
    const [first, last] = [places[0]!, places.at(-1)!].map(([x]) => x.toFixed(1));
    return { line, area: `${first},${bottom} ${line} ${last},${bottom}` };
  });
}

const STEPS = [10, 20, 50, 100, 150, 200, 300, 400, 500, 750, 1_000];

/** The upper line of a graph of watts. */
export function scale(pieces: Piece[]): number {
  const most = Math.max(0, ...pieces.flatMap(({ points }) => points.map(([, value]) => value)));
  return STEPS.find((step) => most <= step) ?? Math.ceil(most / 500) * 500;
}

/** What the graph of a card shows. */
export interface Graph {
  parts: { kind: Kind; label: string; shapes: Shape[] }[];
  caption: string;
  /** For a screen reader. */
  sentence: string;
}

export type Chart = 'usage' | 'power';
type Kind = 'cpu' | 'gpu' | 'power';
/** The points of a line and of the area below it. */
type Shape = ReturnType<typeof draw>[number];

const LABELS: Record<Kind, string> = { cpu: 'CPU', gpu: 'GPU', power: 'Power' };

/** `seen` is when the hub has heard the machine last. */
export function graph(
  lines: Lines, chart: Chart, { seen, hasGpu }: { seen: number | null; hasGpu: boolean }, now: number,
): Graph {
  const kinds: Kind[] = chart === 'power' ? ['power'] : hasGpu ? ['cpu', 'gpu'] : ['cpu'];
  const all = kinds.map((kind) => ({ kind, pieces: lines.answer === 'refused' ? [] : recent(lines[kind], now) }));
  const highest = chart === 'power' ? scale(all[0]!.pieces) : 100;
  const parts = all.map(({ kind, pieces }) => {
    // Without a line nobody has to know how high it can be.
    const upTo = chart === 'power' && pieces.length > 0 ? `, 0–${highest.toLocaleString('en-US')} W` : '';
    return { kind, label: LABELS[kind] + upTo, shapes: draw(pieces, now, highest) };
  });
  const end = Math.max(...all.map(({ pieces }) => newest(pieces)));
  const caption = captionOf(lines, end, seen ?? -Infinity, now);
  const said = all.filter(({ pieces }) => pieces.length > 0).map(({ kind, pieces }) => {
    const values = pieces.flatMap(({ points }) => points.map(([, value]) => value));
    const [least, most] = [Math.min(...values), Math.max(...values)]
      .map((value) => (chart === 'power' ? `${watts(value)} W` : percent(value)));
    return `${LABELS[kind]} between ${least} and ${most}`;
  });
  const nothing = lines.answer === 'refused' ? 'No graph for this machine' : `Graph: ${caption || 'no data yet'}`;
  const sentence = said.length === 0
    ? nothing
    : `Graph of the last 5 minutes: ${[...said, ...(caption === LIVE ? [] : [caption])].join(', ')}`;
  return { parts, caption, sentence };
}

const LIVE = 'last 5 minutes';

/** `end` is the time of the newest point. */
function captionOf({ answer }: Lines, end: number, seen: number, now: number): string {
  if (answer === 'refused') {
    return 'no graph';
  }
  if (now - end < SILENT_MS) {
    return LIVE;
  }
  // A machine that is off says since when, also without a point. The message with the last point came a bit later
  // than its reading, and the card shows the time of the message too.
  const isOff = now - seen >= SILENT_MS && (end === -Infinity || seen - end <= GAP_MS);
  const last = isOff ? seen : end;
  if (last !== -Infinity) {
    return `no data since ${clock(last, now)}`;
  }
  return answer === 'waiting' ? '' : 'no data in the last 5 minutes';
}
