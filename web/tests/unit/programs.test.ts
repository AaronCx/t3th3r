import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { clock } from '../../src/age.ts';
import type { components } from '../../src/api.d.ts';
import { card } from '../../src/card.ts';
import { begin, type Lines, type Point } from '../../src/lines.ts';
import { nextSort, nextTab, programOf, table, type Table, type View } from '../../src/programs.ts';

type Schemas = components['schemas'];
type Devices = Schemas['Devices'];
type Device = Schemas['Device'];
type Program = Schemas['Program'];
type Programs = Schemas['Programs'];

const file = new URL('../../../crates/hub/tests/fixtures/devices.json', import.meta.url);
const read = (): Devices => JSON.parse(readFileSync(file, 'utf8'));
const NOW = read().now_ms;
const GB = 2 ** 30;
const [MAC, PC] = [0, 1];

type Uses = [name: string, cpu: number, gb: number];
const program = ([name, cpu_percent, gb]: Uses): Program =>
  ({ name, cpu_percent, memory_bytes: Math.round(gb * GB) });

/** The two lists of a machine with these programs. */
function lists(all: Uses[], more: Partial<Programs> = {}): Programs {
  const largest = (by: 1 | 2) => [...all].sort((a, b) => b[by] - a[by]).slice(0, 5).map(program);
  return {
    status: 'measured', source: 'windows_process_list', scope: 'machine', age_ms: 600, window_ms: 5_000,
    by_cpu: largest(1), by_memory: largest(2), ...more,
  };
}
const without = (reason: string): Programs =>
  ({ status: 'unavailable', reason, source: 'windows_process_list', age_ms: 600, by_cpu: [], by_memory: [] });

function machine(kind: number, name: string, programs: Uses[] | Programs | null, change = (_: Device) => {}): Device {
  const device = read().devices[kind]!;
  Object.assign(device, { id: name, name, programs: Array.isArray(programs) ? lists(programs) : programs });
  change(device);
  return device;
}
const pc = (name: string, programs: Uses[] | Programs | null, change?: (device: Device) => void) =>
  machine(PC, name, programs, change);
const mac = (name: string, programs: Uses[] | Programs | null, change?: (device: Device) => void) =>
  machine(MAC, name, programs, change);
const off = (device: Device) => { Object.assign(device, { state: 'offline', programs: null }); };

const VIEW: View = { sort: 'cpu', tab: null, isAll: false, isHidden: false, picked: null, isHeld: false };

/** The table at `seconds` after the first one. */
function at(
  before: Table | null, seconds: number, devices: Device[], view: Partial<View> = {}, isKnown = true,
): Table {
  const all: Devices = { ...read(), alerts: [], now_ms: NOW + seconds * 1_000, devices };
  const cards = devices.map((device) => card(device, all, all.now_ms, isKnown));
  return table(before, all, cards, all.now_ms, isKnown, { ...VIEW, ...view });
}
const first = (devices: Device[], view?: Partial<View>, isKnown?: boolean) => at(null, 0, devices, view, isKnown);

const rows = ({ rows, length }: Table): string[] =>
  rows.slice(0, length).map(({ label, machine, cpu, size, isChosen, isOld }) =>
    `${isChosen ? '> ' : ''}${label} | ${machine.text} | ${cpu} | ${`${size.value} ${size.unit}`.trim()}`
      + (isOld ? ' | old' : ''));
/** Those that are chosen. */
const marked = (all: Table): string[] => rows(all).filter((row) => row.startsWith('>'));
const names = ({ rows }: Table): string => rows.map(({ label }) => label).join(' ');
const notes = ({ notes }: Table): string[] =>
  notes.map(({ before, names, after }) => before + names.map(({ text, number }) => text + number).join('+') + after);
const tabs = ({ tabs }: Table): string[] =>
  tabs.map(({ name, count }) => [name?.text ?? 'All', count].filter((one) => one !== null).join(' '));

test('the two lists of a machine become one, and equal names on two machines stay two programs', () => {
  const all = first([
    pc('Desk', [
      ['a', 50, 0.1], ['b', 40, 0.2], ['c', 30, 0.3], ['d', 20, 0.4], ['e', 10, 0.5], ['f', 0, 9], ['g', 0, 0],
    ]),
    mac('Studio', lists([['a', 45, 2], ['b', 40, 0.2]], { scope: 'machine' })),
  ]);
  assert.deepEqual(rows(all), [
    '> a | Desk | 50% | 0.1 GB', 'a | Studio | 45% | 2.0 GB', 'b | Desk | 40% | 0.2 GB', 'b | Studio | 40% | 0.2 GB',
    // "g" is in none of the two lists.
    'c | Desk | 30% | 0.3 GB', 'd | Desk | 20% | 0.4 GB', 'e | Desk | 10% | 0.5 GB', 'f | Desk | 0% | 9.0 GB',
  ]);
  assert.deepEqual(tabs(all), ['All 8', 'Desk 6', 'Studio 2']);
  assert.deepEqual(notes(all), []);
  assert.deepEqual(rows(first([pc('Desk', [['a', 50, 1]]), mac('Studio', [['b', 45, 2]])], { tab: 'Studio' })),
    ['> b | Studio | 45% | 2.0 GB']);
});

test('the bars show the part of the whole machine', () => {
  const [row] = first([pc('Desk', [['a', 50.5, 8], ['b', 0.2, 64]])]).rows;
  assert.deepEqual([row!.cpuBar, row!.sizeBar.toFixed(1)], [50.5, '25.0']);
  // Something small is not nothing.
  const [small, nothing] = first([pc('Desk', [['a', 0.2, 0.01], ['b', 0, 0]])]).rows;
  assert.deepEqual([small!.cpuBar, small!.sizeBar, nothing!.cpuBar, nothing!.sizeBar], [1, 1, 0, 0]);
  // More than the RAM of the machine.
  const [large] = first([mac('Desk', [['b', 103, 640]])]).rows;
  assert.deepEqual([large!.cpuBar, large!.sizeBar], [100, 100]);
  // Nobody knows how much there is.
  const [none] = first([pc('Desk', [['a', 50, 8]], ({ metrics }) => { delete metrics.memory_total; })]).rows;
  assert.equal(none!.sizeBar, 0);
});

test('the order follows the numbers that somebody can see', () => {
  const desk = pc('Desk', [['b', 12.1, 1], ['a', 12.9, 1.04], ['d', 0.9, 3], ['c', 0.1, 3], ['e', 0, 2000], ['f', 12.5, 2]]);
  assert.equal(names(first([desk])), 'f a b c d e');
  assert.equal(names(first([desk], { sort: 'memory' })), 'e c d f a b');
  assert.equal(names(first([desk], { sort: 'name' })), 'a b c d e f');
  const same: Uses[] = [['Web', 0.5, 1], ['app', 0.7, 1]];
  const two = [pc('Desk', same), pc('Studio', same)];
  const all = ['app | Desk', 'app | Studio', 'Web | Desk', 'Web | Studio'];
  for (const sort of ['cpu', 'memory', 'name'] as const) {
    assert.deepEqual(rows(first(two, { sort })).map((row) => row.split(' | ').slice(0, 2).join(' | ').replace('> ', '')),
      all, sort);
  }
  assert.deepEqual([nextSort('cpu', false), nextSort('memory', false), nextSort('name', false)], ['memory', 'name', 'cpu']);
});

test('there is a new order only with a new list, and at most every 5 s', () => {
  const [one, other, third] = [[['a', 9, 1], ['b', 8, 1]], [['a', 7, 1], ['b', 8, 1]], [['a', 9, 1], ['b', 8, 1]]] as Uses[][];
  let all = first([pc('Desk', one!)]);
  // Nothing has changed for a while, so the next one counts at once.
  all = at(all, 20, [pc('Desk', one!)]);
  all = at(all, 21, [pc('Desk', other!)]);
  assert.deepEqual(rows(all), ['b | Desk | 8% | 1.0 GB', '> a | Desk | 7% | 1.0 GB']);
  all = at(all, 23, [pc('Desk', third!)]);
  // The numbers are new, and the rows stay.
  assert.deepEqual(rows(all), ['b | Desk | 8% | 1.0 GB', '> a | Desk | 9% | 1.0 GB']);
  assert.equal(names(at(all, 25.9, [pc('Desk', third!)])), 'b a');
  assert.equal(names(at(all, 26, [pc('Desk', third!)])), 'a b');
  // Somebody has asked for these.
  assert.equal(names(at(all, 23, [pc('Desk', third!)], { sort: 'name' })), 'a b');
  assert.equal(names(at(all, 23, [pc('Desk', third!)], { tab: 'Desk' })), 'a b');
});

test('while somebody is in the table no row goes anywhere', () => {
  const before = first([pc('Desk', [['a', 9, 1], ['b', 8, 1], ['c', 7, 1]])]);
  const other = [pc('Desk', [['c', 9, 1], ['d', 8, 1], ['a', 7, 1]])];
  let all = at(at(before, 8, [pc('Desk', [['a', 9, 1], ['b', 8, 1], ['c', 7, 1]])]), 9, other, { isHeld: true });
  // One that is not in the list any more keeps its place and its last numbers for a moment.
  assert.deepEqual(rows(all),
    ['> a | Desk | 7% | 1.0 GB', 'b | Desk | 8% | 1.0 GB | old', 'c | Desk | 9% | 1.0 GB']);
  all = at(all, 15, other, { isHeld: true });
  assert.equal(rows(all)[1], 'b | Desk | — | — | old');
  assert.deepEqual([all.rows[1]!.cpuBar, all.rows[1]!.sizeBar], [0, 0]);
  assert.equal(names(at(all, 16, other)), 'c d a');
  // There is nothing that could go away.
  assert.equal(names(at(first([pc('Desk', [])]), 1, other, { isHeld: true })), 'c d a');
});

test('the choice begins with the first row and follows the program', () => {
  const [one, other] = [[['a', 9, 1], ['b', 8, 1]], [['b', 9, 1], ['a', 8, 1]]] as Uses[][];
  const start = first([pc('Desk', one!), pc('Studio', one!)]);
  assert.deepEqual([start.machine, start.program], [null, { device: 'Desk', name: 'a', seen: NOW }]);
  let all = at(start, 6, [pc('Desk', other!), pc('Studio', one!)]);
  assert.equal(all.program?.name, 'a');
  assert.deepEqual(marked(all), ['> a | Desk | 8% | 1.0 GB']);
  const picked = { device: 'Studio', name: 'b', seen: NOW };
  all = at(all, 7, [pc('Desk', other!), pc('Studio', one!)], { picked });
  assert.deepEqual(marked(all), ['> b | Studio | 8% | 1.0 GB']);
});

test('while nobody has chosen a program, each tab begins with its first row', () => {
  const list: Uses[] = [['a', 9, 1], ['b', 8, 1]];
  const two = [pc('Desk', list), pc('Studio', [['c', 5, 1], ['d', 4, 1]])];
  let all = at(first(two), 1, two, { tab: 'Studio' });
  assert.deepEqual(marked(all), ['> c | Studio | 5% | 1.0 GB']);
  assert.deepEqual(marked(at(all, 2, two)), ['> a | Desk | 9% | 1.0 GB']);
  // One that ends stays until the next order.
  const less = [pc('Desk', list), pc('Studio', [['d', 4, 1]])];
  all = at(all, 4, less, { tab: 'Studio' });
  assert.deepEqual([all.program?.name, marked(all)], ['c', []]);
  all = at(all, 6, less, { tab: 'Studio' });
  assert.deepEqual([all.program?.name, marked(all)], ['d', ['> d | Studio | 4% | 1.0 GB']]);
  // Somebody has chosen this one, so it stays also in the tab of another machine and after the details of a machine.
  const picked = { device: 'Desk', name: 'b', seen: NOW };
  all = at(all, 7, two, { tab: 'Studio', picked });
  assert.deepEqual([all.program?.name, marked(all)], ['b', []]);
  all = at(all, 8, two, { tab: 'Studio', picked: { device: 'Studio', name: null, seen: 0 } });
  assert.deepEqual([all.machine, all.program?.name], ['Studio', 'b']);
  all = at(all, 20, two, { tab: 'Studio' });
  assert.deepEqual([all.machine, all.program?.name, marked(all)], [null, 'b', []]);
  // This tab has nothing to choose from.
  all = at(first(two), 1, [two[0]!, pc('Studio', null, off)], { tab: 'Studio' });
  assert.deepEqual([all.machine, all.program], ['Studio', null]);
});

test('a chosen program that leaves the list keeps its name, and no other row is marked', () => {
  const picked = { device: 'Desk', name: 'a', seen: NOW };
  const view = { picked };
  let all = first([pc('Desk', [['a', 9, 1], ['b', 8, 1]])], view);
  all = at(all, 4, [pc('Desk', [['a', 9, 1], ['b', 8, 1]])], view);
  for (const seconds of [6, 12]) {
    all = at(all, seconds, [pc('Desk', [['b', 8, 1], ['c', 1, 1]])], view);
    assert.deepEqual(all.program, { device: 'Desk', name: 'a', seen: NOW + 4_000 });
    assert.deepEqual(marked(all), []);
  }
  // Also if the whole machine goes away, or is only silent.
  all = at(all, 80, [pc('Desk', null, off), pc('Studio', [['z', 1, 1]])], view);
  assert.deepEqual([all.machine, all.program], [null, { device: 'Desk', name: 'a', seen: NOW + 4_000 }]);
  // It is there again.
  all = at(all, 90, [pc('Desk', [['b', 8, 1], ['a', 1, 1]])], view);
  assert.deepEqual([all.program?.seen, rows(all)[1]], [NOW + 90_000, '> a | Desk | 1% | 1.0 GB']);
});

test('a gray row that somebody chooses says when it has left', () => {
  const start = first([pc('Desk', [['a', 9, 1], ['b', 8, 1]])]);
  const less = [pc('Desk', [['a', 9, 1]])];
  let all = at(at(start, 3, [pc('Desk', [['a', 9, 1], ['b', 8, 1]])]), 60, less, { isHeld: true });
  const { device, name, seen } = all.rows[1]!;
  all = at(all, 61, less, { isHeld: true, picked: { device, name, seen } });
  assert.deepEqual(all.program, { device: 'Desk', name: 'b', seen: NOW + 3_000 });
});

test('without a machine there are no details of it', () => {
  const picked = { device: 'Desk', name: 'a', seen: NOW };
  let all = first([pc('Desk', [['a', 9, 1]]), pc('Studio', [['z', 5, 1], ['y', 4, 1]])], { picked });
  all = at(all, 6, [pc('Studio', [['z', 5, 1], ['y', 4, 1]])], { picked });
  assert.deepEqual([all.machine, all.program?.device, all.program?.name], [null, 'Studio', 'z']);
  // The choice stays with this one, although nobody has clicked on it.
  all = at(all, 12, [pc('Studio', [['z', 5, 1], ['y', 6, 1]])], { picked });
  assert.equal(all.program?.name, 'z');
  const whole = { device: 'Desk', name: null, seen: NOW };
  assert.equal(at(all, 13, [pc('Studio', [['z', 5, 1]])], { picked: whole }).machine, null);
});

test('the first machine is there if there is no list, and a click on another one', () => {
  const none = [pc('Desk', null), mac('Studio', null)];
  assert.deepEqual([first(none).machine, first(none).program], ['Desk', null]);
  const picked = { device: 'Studio', name: null, seen: NOW };
  assert.equal(first(none, { picked }).machine, 'Studio');
  // The first list comes later. Then only a machine that somebody has chosen stays.
  const now = [pc('Desk', null), mac('Studio', [['a', 1, 1]])];
  assert.deepEqual([at(first(none), 1, now).machine, at(first(none), 1, now).program?.name], [null, 'a']);
  assert.equal(at(first(none), 1, now, { picked }).machine, 'Studio');
  // The way back leads to the program from before.
  const before = first([pc('Desk', [['a', 9, 1], ['b', 8, 1]])], { picked: { device: 'Desk', name: 'b', seen: NOW } });
  const whole = at(before, 1, [pc('Desk', [['a', 9, 1], ['b', 8, 1]])], { picked: { device: 'Desk', name: null, seen: 0 } });
  assert.deepEqual([whole.machine, whole.program?.name], ['Desk', 'b']);
  assert.deepEqual(marked(whole), []);
  const back = at(whole, 2, [pc('Desk', [['a', 9, 1], ['b', 8, 1]])]);
  assert.deepEqual([back.machine, back.program?.name], [null, 'b']);
});

test('Windows can write one name in two ways, and a Mac has two programs then', () => {
  const picked = { device: 'Desk', name: 'Example-Server', seen: NOW };
  const all = first([pc('Desk', [['Example-Server', 9, 1], ['b', 8, 1]])], { picked });
  const next = at(all, 6, [pc('Desk', [['b', 9, 1], ['example-server', 8, 1]])], { picked });
  assert.deepEqual(rows(next), ['b | Desk | 9% | 1.0 GB', '> example-server | Desk | 8% | 1.0 GB']);
  const two = first([mac('Studio', lists([['Tool', 9, 1], ['tool', 8, 1]], { scope: 'machine' }))]);
  assert.deepEqual(rows(two), ['> Tool | Studio | 9% | 1.0 GB', 'tool | Studio | 8% | 1.0 GB']);
});

test('names that nobody knows have better ones, and the note keeps the real one', () => {
  const all = first([pc('Desk', [
    ['svchost', 9, 1], ['MsMpEng', 8, 1], ['vmmemWSL', 7, 1], ['vmmem', 6, 1], ['1.2.3', 5, 1],
  ]), mac('Studio', lists([
    ['com.apple.WebKit.WebContent', 4, 1], ['<img src=x onerror=alert(1)>', 3, 1], ['\u202Eevil\u200B  tool ', 2, 1],
    ['\u{FB01}\u200Bn', 1, 1], ['constructor', 0, 1],
  ], { scope: 'machine' }))]);
  assert.deepEqual(all.rows.map(({ label, title }) => [label, title]), [
    ['Windows services', 'svchost'], ['Microsoft Defender', 'MsMpEng'], ['virtual machine', 'vmmemWSL'],
    ['virtual machine', 'vmmem'], ['unnamed (1.2.3)', '1.2.3'], ['web pages', 'com.apple.WebKit.WebContent'],
    ['<img src=x onerror=alert(1)>', '<img src=x onerror=alert(1)>'], ['evil tool', 'evil tool'],
    ['\u{FB01}n', '\u{FB01}n'], ['constructor', 'constructor'],
  ]);
});

test('hidden names are nowhere', () => {
  const devices = [pc('Desk', [['svchost', 9, 1], ['1.2.3', 8, 1], ['secret', 7, 1]])];
  const all = first(devices, { isHidden: true, sort: 'name' });
  assert.deepEqual(rows(all), ['> hidden | Desk | 9% | 1.0 GB', 'hidden | Desk | 8% | 1.0 GB', 'hidden | Desk | 7% | 1.0 GB']);
  // The order by name would tell something, and nobody could see what it follows.
  assert.equal(all.sort, 'cpu');
  assert.deepEqual([nextSort('cpu', true), nextSort('memory', true)], ['memory', 'cpu']);
  assert.deepEqual(notes(all), ['Names are hidden in this browser. The h button shows them again.']);
  const { rows: [{ name: _, id: __, ...seen }] } = all as { rows: [Table['rows'][number]] };
  assert.doesNotMatch(JSON.stringify(seen), /svchost|Windows services/);
  // Also of one that has left the list while somebody is in the table.
  const held = at(first(devices), 9, [pc('Desk', [['other', 1, 1]])], { isHidden: true, isHeld: true });
  assert.deepEqual(held.rows.map(({ label, title }) => label + title), ['hidden', 'hidden', 'hidden']);
  assert.deepEqual(notes(first([pc('Desk', [])], { isHidden: true })), ['No program in the list.']);
});

test('names that somebody switches off on a machine go at once, and no row moves', () => {
  const start = first([pc('Desk', [['svchost', 9, 1]]), mac('Studio', [['b', 8, 1]])]);
  const all = at(start, 1, [pc('Desk', without('switched_off')), mac('Studio', [['b', 8, 1]])], { isHeld: true });
  assert.deepEqual(rows(all), ['hidden | Desk | 9% | 1.0 GB | old', 'b | Studio | 8% | 1.0 GB']);
  assert.deepEqual(all.rows.map(({ title }) => title), ['', 'b']);
});

test('they do not come back when that machine goes away or the hub starts again', () => {
  const picked = { device: 'Desk', name: 'svchost', seen: NOW };
  const studio = mac('Studio', [['b', 8, 1]]);
  const desk = [['svchost', 9, 1], ['a', 8, 2]] as Uses[];
  let all = first([pc('Desk', desk), studio], { picked });
  assert.equal(all.secret.has('Desk'), false);
  for (const [seconds, machine] of [
    [1, pc('Desk', without('switched_off'))], [2, pc('Desk', null)], [3, pc('Desk', null, off)],
    // Another list that somebody cannot read is no list.
    [4, pc('Desk', without('no_window'))], [60, pc('Desk', null, off)],
  ] as const) {
    all = at(all, seconds, [machine, studio], { picked, isHeld: seconds < 60 });
    assert.deepEqual([all.program?.name, all.secret.has('Desk')], ['svchost', true], `${seconds} s`);
    assert.doesNotMatch(rows(all).join() + all.rows.map(({ title }) => title), /Windows|svchost|a \|/, `${seconds} s`);
  }
  // Somebody has switched them on again there.
  all = at(all, 70, [pc('Desk', desk), studio], { picked });
  assert.deepEqual([all.secret.has('Desk'), marked(all)], [false, ['> Windows services | Desk | 9% | 1.0 GB']]);
});

test('from four machines on the table has 12 rows until somebody wants all', () => {
  const uses = (count: number): Uses[] => Array.from({ length: count }, (_, index) => [`p${index}`, 50 - index, 1]);
  /** How many rows there are, and how many more the button offers. */
  const count = (all: Table) => [rows(all).length, all.further];
  assert.deepEqual(count(first(['A', 'B', 'C'].map((name) => pc(name, uses(5))))), [15, 0]);
  const four = ['A', 'B', 'C', 'D'].map((name) => pc(name, uses(5)));
  assert.deepEqual([...count(first(four)), first(four).rows.length], [12, 8, 20]);
  assert.deepEqual(count(first(four, { isAll: true })), [20, 8]);
  assert.deepEqual(count(first(four, { tab: 'B' })), [5, 0]);
  // Four machines, but only three with a list. And four with few programs.
  assert.deepEqual(count(first([...four.slice(1), pc('E', null)])), [15, 0]);
  assert.deepEqual(count(first(['A', 'B', 'C', 'D'].map((name) => pc(name, uses(3))))), [12, 0]);
  const ten = first(Array.from({ length: 10 }, (_, index) => pc(`M${index}`, uses(5))));
  assert.deepEqual([...count(ten), tabs(ten)[0], tabs(ten).length], [12, 38, 'All 50', 11]);
  // While the order waits, the tab and the button still count the same programs.
  const more = at(first(four), 1, [pc('A', [...uses(5), ['x', 1, 9], ['y', 1, 8]]), ...four.slice(1)]);
  assert.deepEqual([...count(more), tabs(more)[0]], [12, 10, 'All 22']);
  // The rows that are gone are still there for a moment.
  const less = at(first(four), 1, ['A', 'B', 'C', 'D'].map((name) => pc(name, uses(3))));
  assert.deepEqual([...count(less), tabs(less)[0]], [12, 8, 'All 12']);
});

test('each machine without a list says why', () => {
  const list: Uses[] = [['a', 1, 1]];
  const say = (...devices: Device[]) => notes(first([pc('Desk', list), ...devices]));
  assert.deepEqual(say(mac('Studio', null)), ['The agent of Studio is older or cannot do this.']);
  assert.deepEqual(say(mac('Studio', null), mac('Attic', null)), ['The agents of Studio+Attic are older or cannot do this.']);
  assert.deepEqual(say(mac('Studio', without('no_window'))), ['Studio: The first list comes in a few seconds.']);
  assert.deepEqual(say(mac('Studio', without('switched_off'))),
    ['Studio does not send its programs. Somebody has switched that off there.']);
  assert.deepEqual(say(mac('Studio', without('switched_off')), pc('Rack', without('switched_off'))),
    ['Studio+Rack do not send their programs. Somebody has switched that off there.']);
  assert.deepEqual(say(mac('Studio', without('read_failed'))), ['Studio: The system did not give the list.']);
  assert.deepEqual(say(mac('Studio', without('access_denied'))), ['Studio: not allowed.']);
  assert.deepEqual(say(mac('Studio', without('future\u202E reason'))), ['Studio: future reason.']);
  assert.deepEqual(say(mac('Studio', [])), ['Studio: No program in the list.']);
  assert.deepEqual(say(mac('Studio', null, off)), ['Studio is offline, so it has no list.']);
  assert.deepEqual(say(mac('Studio', null, off), pc('Rack', null, off)), ['Studio+Rack are offline, so they have no list.']);
  assert.deepEqual(say(mac('Studio', null, (device) => { device.state = 'paused'; })),
    ['Studio is paused, so it has no list.']);
  assert.deepEqual(say(mac('Studio', null, (device) => {
    Object.assign(device, { state: 'offline', problems: ['unsupported_version'] });
  })), ['Studio has no list: update needed.']);
  assert.deepEqual(say(mac('Studio', lists(list, { scope: 'account' }))), ['On Studio only the programs of one account.']);
  // One line for each reason.
  assert.deepEqual(say(mac('Studio', lists(list, { scope: 'account' })), pc('Rack', null, off), mac('Attic', lists(list, { scope: 'account' }))),
    ['On Studio+Attic only the programs of one account.', 'Rack is offline, so it has no list.']);
});

test('one machine alone needs no name in its line', () => {
  assert.deepEqual(notes(first([pc('Desk', without('no_window'))])), ['The first list comes in a few seconds.']);
  assert.deepEqual(notes(first([pc('Desk', without('read_failed'))])), ['The system did not give the list.']);
  assert.deepEqual(notes(first([pc('Desk', [])])), ['No program in the list.']);
  assert.deepEqual(notes(first([pc('Desk', without('switched_off'))])),
    ['Desk does not send its programs. Somebody has switched that off there.']);
  assert.deepEqual(tabs(first([pc('Desk', [['a', 1, 1]])])), []);
});

test('no machine sends a list', () => {
  assert.deepEqual(notes(first([pc('Desk', null)])), ['No machine sends its programs yet.']);
  assert.deepEqual(notes(first([pc('Desk', null), mac('Studio', null), mac('Laptop', null, off)])),
    ['No machine sends its programs yet.']);
  // Some of them have more to say.
  assert.deepEqual(notes(first([pc('Desk', null), mac('Studio', without('switched_off'))])), [
    'The agent of Desk is older or cannot do this.',
    'Studio does not send its programs. Somebody has switched that off there.',
  ]);
  assert.deepEqual(notes(first([pc('Desk', null, off)])), ['Desk is offline, so it has no list.']);
});

test('there is a tab for each machine with a list', () => {
  const list: Uses[] = [['a', 1, 1]];
  // Both tabs would show the same.
  assert.deepEqual(tabs(first([pc('Desk', list), mac('Studio', null), mac('Attic', without('no_window'))])), []);
  const three = [pc('Desk', list), mac('Studio', list), mac('Attic', null)];
  assert.deepEqual(tabs(first(three)), ['All 2', 'Desk 1', 'Studio 1']);
  assert.deepEqual([nextTab(first(three)), nextTab(first(three, { tab: 'Desk' })), nextTab(first(three, { tab: 'Studio' }))],
    ['Desk', 'Studio', null]);
  // The tab that somebody looks at stays, and says what is missing.
  const less = first([pc('Desk', list), mac('Studio', null, off), mac('Attic', null)], { tab: 'Studio' });
  assert.deepEqual(tabs(less), ['All 1', 'Desk 1', 'Studio']);
  assert.deepEqual([rows(less), notes(less)], [[], ['Studio is offline, so it has no list.']]);
  // Nobody has paired this one any more.
  assert.equal(first([pc('Desk', list)], { tab: 'Studio' }).tab, null);
});

test('values from before a silence are gray, and after a minute there are none', () => {
  const list: Uses[] = [['a', 1, 1]];
  const stale = mac('Studio', list, (device) => { device.state = 'stale'; });
  assert.deepEqual(rows(first([pc('Desk', list), stale])), ['> a | Desk | 1% | 1.0 GB', 'a | Studio | 1% | 1.0 GB | old']);
  const two = [pc('Desk', list), pc('Studio', list)];
  const gone = at(first(two), 70, two, { isHeld: true }, false);
  assert.deepEqual([rows(gone), notes(gone), tabs(gone)],
    [[], ['No list while the hub does not answer.'], ['All', 'Desk', 'Studio']]);
  assert.deepEqual(gone.program, { device: 'Desk', name: 'a', seen: NOW });
});

/** The past of the CPU usage of a machine, one point each second until `end`. */
const past = (value: number | Point[], end = NOW - 600): Lines => ({
  ...begin(null, NOW),
  cpu: [{
    key: 'x', points: Array.isArray(value) ? value
      : Array.from({ length: 60 }, (_, index): Point => [end - (59 - index) * 1_000, value]),
  }],
});

function one(device: Device, name: string, lines: Lines, { later = 0, isKnown = true, isHidden = false, seen = NOW } = {}) {
  const all: Devices = { ...read(), alerts: [], devices: [device] };
  const now = NOW + later;
  const own = card(device, all, now, isKnown);
  const { label, bars, texts } = programOf({ device: device.id, name, seen }, device, own, lines, all, now, isKnown, isHidden);
  return {
    label, texts,
    bars: bars.map(({ label, value, unit, percent, rest }) =>
      `${label} ${[value, unit].filter(Boolean).join(' ')} | ${percent.toFixed(1)} + ${rest.toFixed(1)}`),
  };
}

test('the details of a program on a PC show its part of everything in use', () => {
  // The PC has 32 GB, and 16 of them are in use.
  const desk = pc('Desk', [['model-server', 62.4, 5.2], ['svchost', 2, 0.9]]);
  assert.deepEqual(one(desk, 'model-server', past(87.9), { later: 2_500 }), {
    label: 'model-server',
    bars: ['CPU 62% of 87% | 62.4 + 25.5', 'RAM 5.2 of 16.0 GB | 16.3 + 33.8'],
    texts: ['Middle part: everything else in use. Average of 5 s, read 3 s ago. GPU and VRAM are not measured per program.'],
  });
  assert.deepEqual(one(desk, 'svchost', past(87.9)).texts.slice(1), ['Its real name is “svchost”.']);
  assert.deepEqual(one(desk, 'svchost', past(87.9), { isHidden: true }), {
    ...one(desk, 'svchost', past(87.9)), label: 'hidden',
    texts: ['Middle part: everything else in use. Average of 5 s, read <1 s ago. GPU and VRAM are not measured per program.'],
  });
});

test('the details have the newest spelling', () => {
  assert.equal(one(pc('Desk', [['example-server', 1, 1]]), 'Example-Server', past(50)).label, 'example-server');
});

test('the CPU of the machine is the one of the same seconds', () => {
  const desk = pc('Desk', [['a', 10, 1]]);
  const end = NOW - 600;
  const around: Point[] = [[end - 5_000, 90], [end - 4_000, 20], [end - 3_000, 30], [end - 2_000, 20], [end - 1_000, 30], [end, 25], [end + 1_000, 90]];
  assert.equal(one(desk, 'a', past(around)).bars[0], 'CPU 10% of 25% | 10.0 + 15.0');
  // Two of five seconds say too little.
  assert.equal(one(desk, 'a', past(around.slice(4))).bars[0], 'CPU 10% | 10.0 + 0.0');
  assert.equal(one(desk, 'a', begin(null, NOW)).bars[0], 'CPU 10% | 10.0 + 0.0');
});

test('the length of the average is there if anybody knows it', () => {
  const text = (window_ms?: number) => one(pc('Desk', lists([['a', 1, 1]], { window_ms })), 'a', past(50)).texts[0]!;
  assert.match(text(5_400), / Average of 5 s, read <1 s ago\. /);
  assert.match(text(400), / Average of <1 s, read <1 s ago\. /);
  for (const window of [0, undefined]) assert.match(text(window), /^Middle part: everything else in use\. Read <1 s ago\. /);
});

test('on a Mac the memory of a program is no part of the RAM in use', () => {
  // 20 GB of 16.
  const own = lists([['python3', 20, 4.1], ['large', 9, 20]], { scope: 'account', source: 'macos_libproc' });
  const studio = mac('Studio', own, ({ metrics }) => { metrics.memory_total!.value = 16 * GB; });
  const texts = ['Middle part of the CPU: everything else in use. Average of 5 s, read <1 s ago. Memory includes what is '
    + 'compressed or on the disk. The GPU is not measured per program.'];
  assert.deepEqual(one(studio, 'python3', past(23)),
    { label: 'python3', bars: ['CPU 20% of 23% | 20.0 + 3.0', 'RAM 4.1 GB | 25.6 + 0.0'], texts });
  assert.equal(one(studio, 'large', past(23)).bars[1], 'RAM 20.0 GB | 100.0 + 0.0');
});

test('a program with more than the whole has no whole', () => {
  const desk = pc('Desk', [['a', 62, 17]]);
  assert.deepEqual(one(desk, 'a', past(50)), {
    label: 'a', bars: ['CPU 62% | 62.0 + 0.0', 'RAM 17.0 GB | 53.1 + 0.0'],
    // There is no middle part.
    texts: ['Average of 5 s, read <1 s ago. GPU and VRAM are not measured per program.'],
  });
  const unknown = pc('Desk', [['a', 62, 17]], ({ metrics }) => { delete metrics.memory_total; delete metrics.memory_used; });
  assert.equal(one(unknown, 'a', past(70)).bars[1], 'RAM 17.0 GB | 0.0 + 0.0');
});

test('a program that is not in the list has only its name', () => {
  const since = `Not in the list since ${clock(NOW - 120_000, NOW)}.`;
  const bars = ['CPU — | 0.0 + 0.0', 'RAM — | 0.0 + 0.0'];
  const seen = NOW - 120_000;
  const left = one(pc('Desk', [['b', 1, 1]]), '1.2.3', past(50), { seen });
  assert.deepEqual(left, { label: 'unnamed (1.2.3)', bars, texts: [`${since} It can still run, because the list has only the largest ones.`] });
  assert.deepEqual(one(pc('Desk', null, off), 'a', past(50), { seen }).texts, [since]);
  // Its agent has been replaced by an older one.
  assert.deepEqual(one(pc('Desk', null), 'a', past(50), { seen }), { label: 'a', bars, texts: [since] });
  assert.deepEqual(one(pc('Desk', without('read_failed')), 'a', past(50), { seen }).texts, [since]);
  // Somebody does not want to see it any more.
  assert.deepEqual(one(pc('Desk', without('switched_off')), 'svchost', past(50), { seen }), { label: 'hidden', bars, texts: [since] });
  assert.deepEqual(one(pc('Desk', [['a', 1, 1]]), 'a', past(50), { seen, isKnown: false }),
    { label: 'a', bars, texts: ['No list while the hub does not answer.'] });
});
