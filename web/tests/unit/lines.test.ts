import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { clock } from '../../src/age.ts';
import type { components } from '../../src/api.d.ts';
import {
  QUESTION, addEvent, addHistory, asked, begin, draw, due, follow, graph, lastGap, refused, scale,
  type Chart, type Fleet, type Lines, type Piece, type Point,
} from '../../src/lines.ts';

type Schemas = components['schemas'];
type Device = Schemas['Device'];
type History = Schemas['History'];

// The hub compares its own answers with the same files.
const read = (name: string) =>
  JSON.parse(readFileSync(new URL(`../../../crates/hub/tests/fixtures/${name}.json`, import.meta.url), 'utf8'));
const HISTORY: History = read('history');
const { devices: [MAC, PC] }: { devices: [Device, Device] } = read('devices');
const CARD = PC.main_gpu;
const NOW = 1_800_000_100_000;

/** A Mac that has only its CPU. */
function cpu(value: number, age_ms = 0, source = 'mach_cpu'): Device {
  const cpu_usage = { ...MAC.metrics.cpu_usage!, value, age_ms, source };
  return { ...MAC, metrics: { cpu_usage }, gpus: [], main_gpu: null, power: null };
}
/** Its points, each so many milliseconds after `NOW`. */
const events = (lines: Lines, points: [number, number][]): Lines =>
  points.reduce((before, [ms, value]) => addEvent(before, cpu(value), NOW + ms), lines);
const past = (pieces: number[][][], change: Partial<Schemas['Series']> = {}): History => ({
  ...HISTORY,
  from_ms: NOW,
  series: [{
    metric: 'cpu_usage', gpu: null, sources: ['mach_cpu'], unit: 'percent', status: 'measured', pieces, ...change,
  }],
});
/** Only the times after `NOW`, and the values. */
const plain = (pieces: Piece[]): Point[][] =>
  pieces.map(({ points }) => points.map(([at, value]) => [at - NOW, value]));
const start = (): Lines => begin(null, NOW);
/** After both questions of a new connection. */
const idle = (points: [number, number][] = [[0, 1]]): Lines => asked(asked(events(start(), points)));
/** What a machine without any reading sends. */
const off = (change: Partial<Device> = {}): Device =>
  ({ ...MAC, state: 'offline', metrics: {}, gpus: [], main_gpu: null, power: null, ...change });

test('the question fits a Mac and a PC', () => {
  assert.equal(QUESTION,
    'metric=cpu_usage&metric=active_residency&metric=busiest_engine_usage&metric=power&range=5m');
});

test('the frozen history of the hub', () => {
  const lines = addHistory(start(), HISTORY, null);
  const from = HISTORY.from_ms;
  const points = (pieces: Piece[]): number[][][] =>
    pieces.map((piece) => piece.points.map(([at, value]) => [(at - from) / 1_000, value]));
  // Of the four numbers of a stored step only the average counts, and its hole of 7.5 s is no gap.
  assert.deepEqual(points(lines.cpu), [
    [[12.5, 10.36], [20, 11.43]],
    [[35, 13.57], [40, 14.29], [45, 15], [50, 15.71], [55, 16.43], [60, 17.14], [65, 17.86]],
  ]);
  assert.deepEqual(points(lines.power), [
    [[12.5, 182.5], [20, 190]], [[35, 205], [40, 210], [45, 215], [50, 220], [55, 225]], [[65, 235]],
  ]);
  assert.deepEqual(lines.gpu, []);
});

test('an event adds a point at the time of its reading', () => {
  const now = read('devices').now_ms;
  const mac = addEvent(start(), MAC, now);
  assert.deepEqual(mac.cpu.map(({ points }) => points), [[[now - 612, 12.35]]]);
  assert.deepEqual(mac.gpu.map(({ points }) => points), [[[now - 612, 100]]]);
  assert.deepEqual(mac.power.map(({ points }) => points), [[[now - 600, 18.5]]]);
  // The line of the GPU is the main one, which is the second in the list.
  const pc = addEvent(start(), PC, now);
  assert.deepEqual(pc.gpu.map(({ points }) => points), [[[now - 812, 98.7]]]);
  assert.deepEqual(pc.power.map(({ points }) => points), [[[now - 1_800, 185.56]]]);
});

test('a machine without a value adds nothing', () => {
  assert.deepEqual(plain(events(start(), [[0, 5]]).cpu), [[[0, 5]]]);
  assert.deepEqual(plain(addEvent(events(start(), [[0, 5]]), off(), NOW + 1_000).cpu), [[[0, 5]]]);
  const failed = cpu(0);
  const { unit, source } = failed.metrics.cpu_usage!;
  failed.metrics.cpu_usage = { status: 'unavailable', reason: 'read_failed', unit, source, age_ms: 9 };
  assert.deepEqual(addEvent(start(), failed, NOW).cpu, []);
});

test('the same reading in several events is one point', () => {
  const lines = events(start(), [[0, 10], [499, 99], [500, 11]]);
  assert.deepEqual(plain(lines.cpu), [[[0, 10], [500, 11]]]);
  // After a failed read the last value stays for a while, with a larger age.
  const stays = addEvent(lines, cpu(11, 1_000), NOW + 1_500);
  assert.deepEqual(plain(stays.cpu), [[[0, 10], [500, 11]]]);
});

test('5 s without a point are no gap, and more are one', () => {
  assert.deepEqual(plain(events(start(), [[0, 1], [5_000, 2]]).cpu), [[[0, 1], [5_000, 2]]]);
  assert.deepEqual(plain(events(start(), [[0, 1], [6_000, 2]]).cpu), [[[0, 1]], [[6_000, 2]]]);
  assert.equal(events(start(), [[0, 1], [5_001, 2]]).cpu.length, 2);
});

test('a new connection asks for the history at once and again 15 s later', () => {
  const begun = events(start(), [[-600, 1], [400, 1]]);
  assert.equal(begun.again, NOW);
  assert.equal(asked(begun).again, NOW + 15_000);
  assert.equal(asked(asked(begun)).again, null);
  // The next one does the same, and it is later than all gaps before.
  const next = begin(events(idle(), [[6_000, 1], [12_000, 1]]), NOW + 13_000);
  assert.equal(next.again, NOW + 13_000);
  assert.equal(asked(next).again, NOW + 28_000);
  assert.equal(asked(asked(next)).again, null);
});

test('15 s after a gap the page asks for the history again', () => {
  assert.equal(idle().again, null);
  assert.equal(events(idle(), [[1_000, 1], [6_000, 1]]).again, null);
  const gap = events(idle(), [[6_000, 1]]);
  assert.equal(gap.again, NOW + 21_000);
  assert.equal(asked(gap).again, null);
  // Also if the machine was away for so long that no old point is left.
  const away = addEvent(idle(), off(), NOW + 1_000_000);
  assert.deepEqual(away.cpu, []);
  assert.equal(events(away, [[1_001_000, 1]]).again, NOW + 1_016_000);
});

test('a gap that comes while a question waits gets one of its own after it', () => {
  const gaps = events(idle(), [[6_000, 1], [12_000, 1], [18_000, 1]]);
  assert.equal(gaps.again, NOW + 21_000);
  // The newest gap counts for the others too.
  assert.equal(asked(gaps).again, NOW + 33_000);
  assert.equal(asked(asked(gaps)).again, null);
  // One that comes before the first answer does not make the second question earlier.
  const begun = events(start(), [[0, 1], [6_000, 1]]);
  assert.equal(begun.again, NOW);
  assert.equal(asked(begun).again, NOW + 21_000);
});

test('readings that are lost in one event get one question', () => {
  const now = read('devices').now_ms;
  const quiet = asked(asked(addEvent(begin(null, now), PC, now)));
  // The watts are older than the rest.
  const gap = addEvent(quiet, PC, now + 9_000);
  assert.equal(gap.again, now + 9_000 - 812 + 15_000);
  assert.equal(asked(gap).again, null);
});

/** The seconds in which the page asks for the history. `event` is what comes in each of them. */
function asks(seconds: number, event: (second: number) => Device | null): number[] {
  let lines = start();
  return Array.from({ length: seconds }, (_, second) => second).filter((second) => {
    const [now, device] = [NOW + second * 1_000, event(second)];
    lines = device ? addEvent(lines, device, now) : lines;
    const isDue = lines.again !== null && now >= lines.again;
    lines = isDue ? asked(lines) : lines;
    return isDue;
  });
}

test('a machine with a gap every few seconds gets its history, but not all the time', () => {
  for (const every of [6, 14, 16]) {
    const times = asks(301, (second) => (second % every === 0 ? cpu(1) : null));
    const pauses = times.slice(1).map((second, index) => second - times[index]!);
    assert.equal(times[0], 0);
    assert.ok(pauses.every((pause) => pause >= 10 && pause <= 30), `every ${every} s: ${times.join(', ')}`);
    assert.ok(times.at(-1)! > 270, `every ${every} s: ${times.join(', ')}`);
  }
});

test('a reading from before the last 5 minutes is not a new gap in each event', () => {
  // After a break the hub calls a silent machine stale again for a minute, and sends its last values.
  for (const age of [299_000, 301_000, 8 * 3_600_000]) {
    assert.deepEqual(asks(60, (second) => cpu(1, age + second * 1_000)), [0, 15], `${age} ms old`);
  }
});

test('another source, status or scope begins a new piece', () => {
  const first = events(start(), [[0, 1]]);
  assert.equal(addEvent(first, cpu(2, 0, 'future_source'), NOW + 1_000).cpu.length, 2);
  const estimated = cpu(2);
  estimated.metrics.cpu_usage!.status = 'estimated';
  assert.equal(addEvent(first, estimated, NOW + 1_000).cpu.length, 2);
  const watts = (scope: string): Device => ({ ...cpu(1), power: { ...MAC.power!, scope, age_ms: 0 } });
  const power = addEvent(addEvent(start(), watts('chip'), NOW), watts('chip'), NOW + 1_000);
  assert.equal(power.power.length, 1);
  assert.equal(addEvent(power, watts('machine'), NOW + 2_000).power.length, 2);
  // Another main GPU, for example after somebody has changed the card.
  const now = read('devices').now_ms;
  const other = { ...PC, main_gpu: PC.gpus[0]!.key };
  assert.equal(addEvent(addEvent(start(), PC, now), other, now + 1_000).gpu.length, 2);
});

test('history replaces the line, and only newer points go behind it', () => {
  const own = events(start(), [[1_000, 91], [2_000, 92], [3_000, 93], [4_000, 94]]);
  const lines = addHistory(own, past([[[0, 80], [1, 81], [2, 82]]]), null);
  assert.deepEqual(plain(lines.cpu), [[[0, 80], [1_000, 81], [2_000, 82], [3_000, 93], [4_000, 94]]]);
  // The hub has nothing about this metric.
  assert.deepEqual(plain(addHistory(own, past([], { metric: 'power' }), null).cpu), plain(own.cpu));
});

test('where history and events meet, no point comes twice and none is joined over a gap', () => {
  const history = past([[[0, 80], [2.1, 82]]]);
  // The hub rounds the times of its history to 0.1 s.
  const near = addHistory(events(start(), [[2_140, 92], [3_140, 93]]), history, null);
  assert.deepEqual(plain(near.cpu), [[[0, 80], [2_100, 82], [3_140, 93]]]);
  const far = addHistory(events(start(), [[7_140, 97], [8_140, 98]]), history, null);
  assert.deepEqual(plain(far.cpu), [[[0, 80], [2_100, 82]], [[7_140, 97], [8_140, 98]]]);
  // The other way round: first the history, then the event.
  const later = events(addHistory(start(), history, null), [[2_140, 92], [3_140, 93], [9_000, 99]]);
  assert.deepEqual(plain(later.cpu), [[[0, 80], [2_100, 82], [3_140, 93]], [[9_000, 99]]]);
});

test('a source that changed in the past is a new piece at its place', () => {
  const history = past([[[3, 83], [4, 84]]]);
  history.series.push({ ...history.series[0]!, sources: ['old_source'], pieces: [[[0, 80], [1, 81], [2, 82]]] });
  const lines = addHistory(events(start(), [[5_000, 95]]), history, null);
  assert.deepEqual(plain(lines.cpu), [[[0, 80], [1_000, 81], [2_000, 82]], [[3_000, 83], [4_000, 84], [5_000, 95]]]);
});

test('a source that came for some seconds does not hide the end of the other one', () => {
  // The hub joins 50 and 53, because 3 s are no hole, and the other source has a piece of its own.
  const history = past([[[49, 1], [50, 1], [53, 1], [54, 1], [55, 1]]]);
  history.series.push({ ...history.series[0]!, sources: ['future_source'], pieces: [[[51, 9], [52, 9]]] });
  const lines = addHistory(events(start(), [[53_000, 95], [54_000, 95], [56_000, 96]]), history, null);
  assert.deepEqual(plain(lines.cpu), [
    [[51_000, 9], [52_000, 9]],
    [[49_000, 1], [50_000, 1], [53_000, 1], [54_000, 1], [55_000, 1], [56_000, 96]],
  ]);
  assert.deepEqual(plain(events(lines, [[57_000, 97]]).cpu)[1]!.at(-1), [57_000, 97]);
});

test('the history of another GPU is not in the line', () => {
  const series = { metric: 'busiest_engine_usage', unit: 'percent' };
  const history = past([[[0, 1]]], { ...series, gpu: PC.gpus[0]!.key });
  history.series.push({ ...history.series[0]!, gpu: CARD, pieces: [[[0, 97]]] });
  assert.deepEqual(plain(addHistory(start(), history, CARD).gpu), [[[0, 97]]]);
  const mac = past([[[0, 40]]], { metric: 'active_residency', gpu: 'apple' });
  assert.deepEqual(plain(addHistory(start(), mac, 'apple').gpu), [[[0, 40]]]);
});

test('everything older than 5 minutes goes', () => {
  const lines = events(start(), [[0, 1], [1_000, 2], [301_000, 3]]);
  assert.deepEqual(plain(lines.cpu), [[[1_000, 2]], [[301_000, 3]]]);
  const old = { ...past([[[0, 1], [10, 2]]]), to_ms: NOW + 305_000 };
  assert.deepEqual(plain(addHistory(start(), old, null).cpu), [[[10_000, 2]]]);
});

test('a page follows the machines of the hub', () => {
  const all = (now_ms: number, ...devices: Device[]) => ({ ...read('devices'), now_ms, devices });
  const [desk, studio] = [{ ...cpu(1), id: 'desk' }, { ...cpu(2), id: 'studio' }];
  const first = follow(new Map(), all(NOW, desk, studio), true);
  assert.deepEqual([...first.keys()], ['desk', 'studio']);
  assert.equal(due(first, NOW), 'desk');
  const quiet: Fleet = new Map([...first].map(([id, lines]) => [id, asked(asked(lines))]));
  assert.equal(due(quiet, NOW + 1_000_000), null);
  // Another name changes nothing. A new machine is asked for at once, and one that is gone never again.
  const next = follow(quiet, all(NOW + 1_000, { ...studio, name: 'Bench' }, { ...desk, id: 'new' }), false);
  assert.deepEqual([...next.keys()], ['studio', 'new']);
  assert.deepEqual(plain(next.get('studio')!.cpu), [[[0, 2], [1_000, 2]]]);
  assert.equal(due(next, NOW + 999), null);
  assert.equal(due(next, NOW + 1_000), 'new');
  // A new connection keeps the points and asks for all again.
  const again = follow(quiet, all(NOW + 3_000, desk, studio), true);
  assert.deepEqual(plain(again.get('desk')!.cpu), [[[0, 1], [3_000, 1]]]);
  assert.equal(due(again, NOW + 3_000), 'desk');
  // The page was hidden for an hour.
  const back = follow(quiet, all(NOW + 3_600_000, desk, studio), true);
  assert.deepEqual(plain(back.get('desk')!.cpu), [[[3_600_000, 1]]]);
});

test('the machine that has waited longest gets the next question', () => {
  const wait = (again: number | null): Lines => ({ ...start(), again });
  const all: Fleet = new Map([['a', wait(NOW - 1)], ['b', wait(null)], ['c', wait(NOW - 9)], ['d', wait(NOW - 9)]]);
  assert.equal(due(all, NOW), 'c');
  assert.equal(due(new Map([...all].slice(0, 2)), NOW), 'a');
  assert.equal(due(new Map([...all].slice(1, 2)), NOW), null);
});

test('the right edge is now, and 100% is the upper line', () => {
  const { cpu: pieces } = events(start(), [[0, 0], [1_000, 50], [10_000, 100]]);
  assert.deepEqual(draw(pieces, NOW + 10_000, 100), [
    { line: '290.0,76.0 291.0,39.0', area: '290.0,76 290.0,76.0 291.0,39.0 291.0,76' },
    // One point alone is 1 s wide.
    { line: '299.0,2.0 300.0,2.0', area: '299.0,76 299.0,2.0 300.0,2.0 300.0,76' },
  ]);
  // Without new points the line moves to the left and out of the picture.
  const lines = events(start(), [[0, 0], [1_000, 50], [10_000, 100]]);
  const [left] = shown(lines, { ms: 301_000 }).parts;
  assert.deepEqual(left!.shapes.map(({ line }) => line), ['0.0,39.0 1.0,39.0', '8.0,2.0 9.0,2.0']);
  assert.deepEqual(shown(lines, { ms: 311_000 }).parts[0]!.shapes, []);
});

test('the scale of the watts has round steps', () => {
  const upTo = (value: number): number => scale([{ key: '', points: [[NOW, 3], [NOW + 1_000, value]] }]);
  const cases: [number, number][] = [
    [0, 10], [10, 10], [10.1, 20], [21, 50], [51, 100], [101, 150], [186, 200], [201, 300], [301, 400], [401, 500],
    [501, 750], [751, 1_000], [1_000, 1_000], [1_001, 1_500], [4_250, 4_500],
  ];
  for (const [value, expected] of cases) {
    assert.equal(upTo(value), expected, `${value} W`);
  }
  assert.equal(scale([]), 10);
});

const shown = (lines: Lines, change: { chart?: Chart; seen?: number | null; hasGpu?: boolean; ms?: number } = {}) => {
  const { chart = 'usage', seen = NOW, hasGpu = true, ms = 0 } = change;
  return graph(lines, chart, { seen, hasGpu }, NOW + ms);
};

test('the caption says what the line cannot', () => {
  const lines = events(addHistory(start(), past([]), null), [[0, 1]]);
  const caption = (ms: number, change = {}): string => shown(lines, { ms, ...change }).caption;
  assert.equal(caption(1_000), 'last 5 minutes');
  assert.equal(caption(59_999), 'last 5 minutes');
  assert.equal(caption(60_000), `no data since ${clock(NOW, NOW)}`);
  // The points are gone, but the hub knows when the last one was.
  assert.equal(caption(300_001), `no data since ${clock(NOW, NOW)}`);
  assert.equal(caption(300_001, { seen: null }), 'no data in the last 5 minutes');
  // This machine is there and has no watts.
  assert.equal(caption(1_000, { chart: 'power' }), 'no data in the last 5 minutes');
  // Before the first answer nobody knows that, except for a machine that is off.
  assert.equal(shown(start()).caption, '');
  assert.equal(shown(start(), { seen: NOW - 3_600_000 }).caption, `no data since ${clock(NOW - 3_600_000, NOW)}`);
});

test('the caption of a silent machine has the time that stands above the graph', () => {
  // The last reading is a bit older than the message that has brought it, and here a minute is between them.
  const minute = Math.ceil(NOW / 60_000) * 60_000;
  const lines: Lines = { ...start(), answer: 'here', cpu: [{ key: '', points: [[minute - 600, 1]] }] };
  const caption = (seen: number): string => graph(lines, 'usage', { seen, hasGpu: true }, minute + 90_000).caption;
  assert.equal(caption(minute + 200), `no data since ${clock(minute, minute)}`);
  // The machine is there, and only this value is missing.
  assert.equal(caption(minute + 89_000), `no data since ${clock(minute - 600, minute)}`);
  assert.equal(caption(minute + 29_000), `no data since ${clock(minute - 600, minute)}`);
});

test('the newest of CPU and GPU counts for the caption', () => {
  const lines = addHistory(start(), past([]), null);
  const gpu: Piece[] = [{ key: '', points: [[NOW, 1]] }];
  assert.equal(shown({ ...lines, gpu }).caption, 'last 5 minutes');
});

test('a graph has the lines of its kind', () => {
  const now = read('devices').now_ms;
  const lines = addEvent(begin(null, now), PC, now);
  const of = (chart: Chart, hasGpu = true) =>
    graph(lines, chart, { seen: now, hasGpu }, now).parts.map((part) => [part.kind, part.label, part.shapes.length]);
  assert.deepEqual(of('usage'), [['cpu', 'CPU', 1], ['gpu', 'GPU', 1]]);
  assert.deepEqual(of('usage', false), [['cpu', 'CPU', 1]]);
  // The upper line of the watts is not always the same.
  assert.deepEqual(of('power'), [['power', 'Power, 0–200 W', 1]]);
  const large = { ...lines, power: [{ key: '', points: [[now, 1_250] as Point] }] };
  assert.equal(graph(large, 'power', { seen: now, hasGpu: true }, now).parts[0]!.label, 'Power, 0–1,500 W');
  assert.deepEqual(shown(start(), { chart: 'power' }).parts, [{ kind: 'power', label: 'Power', shapes: [] }]);
});

test('after a 400 there is no graph, until a later question works', () => {
  const lines = refused(events(start(), [[0, 1]]));
  const { parts, caption, sentence } = shown(lines);
  assert.deepEqual(parts.map(({ shapes }) => shapes), [[], []]);
  assert.deepEqual([caption, sentence], ['no graph', 'No graph for this machine']);
  // A new connection does not know better.
  assert.equal(shown(begin(lines, NOW)).caption, 'no graph');
  assert.equal(shown(addHistory(lines, past([]), null)).caption, 'last 5 minutes');
});

test('one sentence says what the lines show', () => {
  const lines = events(start(), [[0, 7.9], [1_000, 57.2], [2_000, 0.4]]);
  assert.equal(shown(lines, { ms: 2_000 }).sentence, 'Graph of the last 5 minutes: CPU between <1% and 57%');
  assert.equal(shown(lines, { ms: 70_000 }).sentence,
    `Graph of the last 5 minutes: CPU between <1% and 57%, no data since ${clock(NOW + 2_000, NOW)}`);
  const now = read('devices').now_ms;
  const both = addEvent(begin(null, now), PC, now);
  const say = (chart: Chart): string => graph(both, chart, { seen: now, hasGpu: true }, now).sentence;
  assert.equal(say('usage'), 'Graph of the last 5 minutes: CPU between 93% and 93%, GPU between 98% and 98%');
  assert.equal(say('power'), 'Graph of the last 5 minutes: Power between 186 W and 186 W');
  assert.equal(shown(addHistory(lines, past([]), null), { chart: 'power' }).sentence,
    'Graph: no data in the last 5 minutes');
  assert.equal(shown(start()).sentence, 'Graph: no data yet');
});

test('the last gap is the one that the hub knows, and only a known reason has a word', () => {
  const gap = (...breaks: [kind: string, from: number, to: number, ms?: number][]): string => {
    const history = { ...past([]), breaks: breaks.map(([kind, from, to, ms = to - from]) => (
      { kind, from_ms: NOW + from, to_ms: NOW + to, ms })) };
    return lastGap(addHistory(start(), history, null), NOW + 300_000);
  };
  const at = (ms: number): string => clock(NOW + ms, NOW);
  assert.equal(gap(), '');
  assert.equal(gap(['missing', 100_000, 109_400]), `Gap at ${at(100_000)}: no data for 9 s.`);
  assert.equal(gap(['asleep', 10_000, 70_000], ['stopped', 200_000, 212_000]),
    `Gap at ${at(200_000)}: agent stopped, no data for 12 s.`);
  // It began before the first point of the graph.
  assert.equal(gap(['asleep', 0, 5_000, 725_000]), `Gap at ${at(-720_000)}: slept, no data for 12 min.`);
  assert.equal(gap(['future_kind', 0, 9_000]), `Gap at ${at(0)}: future_kind, no data for 9 s.`);
  // Nobody knows yet how long this one is, and the state of the machine says it.
  assert.equal(gap(['missing', 100_000, 109_000], ['no_data', 200_000, 300_000]),
    `Gap at ${at(100_000)}: no data for 9 s.`);
  // It has left the graph since the answer.
  const breaks = [{ kind: 'missing', from_ms: NOW, to_ms: NOW + 9_000, ms: 9_000 }];
  const old = addHistory(start(), { ...past([]), breaks }, null);
  assert.equal(lastGap(old, NOW + 309_000), `Gap at ${at(0)}: no data for 9 s.`);
  assert.equal(lastGap(old, NOW + 309_001), '');
  assert.equal(lastGap(start(), NOW), '');
});
