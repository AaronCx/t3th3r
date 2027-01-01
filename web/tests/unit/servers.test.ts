import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { about, STREAMS } from '../../src/about.ts';
import type { components } from '../../src/api.d.ts';
import { details } from '../../src/details.ts';
import { fit, served, serversOf, type ServerDetails } from '../../src/servers.ts';
import { source } from '../../src/source.ts';
import { alertLines, rows, totals } from '../../src/totals.ts';

type Devices = components['schemas']['Devices'];
type Server = components['schemas']['Server'];
const GB = 2 ** 30;
const read = (name = 'devices'): Devices =>
  JSON.parse(readFileSync(new URL(`../../../crates/hub/tests/fixtures/${name}.json`, import.meta.url), 'utf8'));
const changed = (change: (all: Devices) => void): Devices => {
  const all = read();
  change(all);
  return all;
};

test('of too many there are the first ones, and the number of the others takes the last place', () => {
  assert.deepEqual(fit([1, 2, 3], 3), [[1, 2, 3], 0]);
  assert.deepEqual(fit([1, 2, 3, 4], 3), [[1, 2], 2]);
  assert.deepEqual(fit([], 3), [[], 0]);
});

test('the sum of the streams has the word that is true for all machines', () => {
  const said = (change: (all: Devices) => void): string[] => {
    const { value, below, phone } = (({ streams }) => streams)(totals(changed(change), read().now_ms, true));
    return [value, below, phone];
  };
  const none = ['—', 'no machine reports it', 'not reported'];
  const sum = (all: Devices, models: number | null) => {
    all.totals.servers!.sum.models = models === null ? null : { value: models };
  };
  assert.deepEqual(said(() => {}), none);
  assert.deepEqual(said((all) => { sum(all, 0); }), ['—', 'no model loaded', 'no model']);
  // The models of a stale machine are on its card, and not in the sum.
  for (const models of [0, 3]) {
    assert.deepEqual(said((all) => { sum(all, models); all.machines.stale = 1; }), none);
  }
  // One machine has not said anything.
  assert.deepEqual(said((all) => { sum(all, 0); all.totals.servers!.machines = 1; }), none);
  const empty = (all: Devices) => {
    sum(all, null);
    for (const { servers } of all.devices) servers?.list.splice(0);
  };
  assert.deepEqual(said(empty), ['—', 'no model server', 'no server']);
  // The port of one machine is silent, so nobody knows whether there is a server.
  assert.deepEqual(said((all) => {
    empty(all);
    all.devices[0]!.servers!.list = read().devices[0]!.servers!.list.slice(1);
  }), none);
  assert.deepEqual(said((all) => { all.totals.servers = null; }), none);
  // Without a machine, both conditions are true by accident.
  for (const models of [0, null]) {
    assert.deepEqual(said((all) => {
      sum(all, models);
      all.machines.online = all.totals.servers!.machines = 0;
      for (const device of all.devices) device.state = 'offline';
    }), none);
  }
});

test('the list behind the streams says for each machine why there is no number', () => {
  const all = read();
  const said = () => rows('streams', all, all.now_ms, true).map(({ value, about }) => [value, about]);
  assert.deepEqual(said(), [['—', 'not reported'], ['—', 'no model'], ['—', 'offline'], ['—', 'paused']]);
  all.devices[0]!.servers = null;
  assert.deepEqual(said()[0], ['—', 'This agent needs an update to show models']);
  const { title, texts } = about('streams', all, all.now_ms, true);
  assert.deepEqual([title, texts], ['Active streams', [STREAMS]]);
});

test('an alert about servers names their ports', () => {
  const said = (since_ms: number | null, ...ports: number[]) => alertLines(changed((all) => {
    all.alerts = [{ kind: 'server_down', device: all.devices[0]!.id, since_ms, ports }];
  }), read().now_ms)[0]!.since;
  const at = read().now_ms - 300_000;
  assert.match(said(at, 8080), /^port 8080, since \d\d:\d\d$/);
  // The hub gives the earliest of their times.
  assert.match(said(at, 8080, 8081), /^ports 8080 and 8081, the first since \d\d:\d\d$/);
  assert.match(said(at, 8080, 8081, 9000), /^ports 8080, 8081 and 9000, the first since/);
  assert.equal(said(null, 8080), 'port 8080, beginning not known');
  assert.match(said(at), /^since/);
});

test('a model has a bar only in a memory that is large enough', () => {
  const memoryOf = (index: number, bytes: number | undefined, change = (_: Devices['devices'][number]) => {}) => {
    const all = read();
    const device = all.devices[index]!;
    change(device);
    device.servers!.list[0]!.models = [{ name: 'example-chat:8b', memory_bytes: bytes }];
    const { memory, percent } = serversOf(device, all.now_ms, 0, false)[0]!.models[0]!;
    return [memory && `${memory.value} ${memory.unit}`, percent];
  };
  assert.deepEqual(memoryOf(0, 12 * GB), ['12.0 of 48 GB', 25]);
  // The memory of the graphics card, and not the one of the PC.
  assert.deepEqual(memoryOf(1, 6 * GB), ['6.0 of 8 GB', 75]);
  assert.deepEqual(memoryOf(1, 9 * GB), ['9.0 GB', null]);
  // A processor can have a GPU with a little memory of its own.
  const small = (device: Devices['devices'][number]) => {
    for (const { metrics } of device.gpus) metrics.vram_total!.value = 2 ** 29;
  };
  assert.deepEqual(memoryOf(1, 8 * GB, small)[0], '8.0 of 32 GB');
  assert.deepEqual(memoryOf(0, undefined), [null, null]);
});

/** A note about the first machine. */
const noteOf = (
  place: 'streams' | 'decode' | 'models', change: (servers: Server[], all: Devices) => void = () => {}, isHidden = false,
  isOld = false,
) => {
  const all = changed((all) => { change(all.devices[0]!.servers!.list, all); });
  const { sum, rows, texts, command } = source(place, all.devices[0]!, all, all.now_ms, true, isOld, isHidden)!;
  return { sum, rows: rows.map(({ name, value, about }) => [name.text, value, about]), texts, command };
};
const MEMORY = 'Memory as the server reports it. A dash means that it does not say it.';
const LOST = 'Start it, or take the port off the list on that machine:';

test('the note about the models has each one and each server without one', () => {
  const { sum, rows, texts, command } = noteOf('models');
  assert.deepEqual([sum.value, sum.below], ['2', '7 on disk']);
  assert.deepEqual(rows, [
    ['example-chat:8b', '6.1 of 48 GB', 'Ollama, 0.40.26, port 11434, 4.4 s ago'],
    ['example-small:3b', '—', 'Ollama, 0.40.26, port 11434, 4.4 s ago'],
    ['port 8080', '', 'no answer'],
  ]);
  // Somebody has added this port, so there is something to do.
  assert.deepEqual([texts, command], [[MEMORY, LOST], 't3th3r agent servers remove 8080']);
  assert.equal(noteOf('models', ([, one]) => { one!.state = 'up'; }).command, '');
  assert.deepEqual(noteOf('models', () => {}, true).rows.map(([name]) => name), ['hidden', 'hidden', 'port 8080']);
  // Without a list, each of the three notes says why.
  for (const place of ['streams', 'decode', 'models'] as const) {
    const { below } = noteOf(place, (_, all) => { all.devices[0]!.servers = null; }).sum;
    assert.equal(below, 'This agent needs an update to show models.');
  }
  // The machine is offline, so its note says that.
  const all = read();
  assert.match(source('models', all.devices[2]!, all, all.now_ms, true, false, false)!.sum.below, /has not heard/);
});

test('no old model looks like a new one in its note', () => {
  const silent = (state: string, age_ms: number, models: Server['models']) => (list: Server[]) => {
    Object.assign(list[0]!, { state, age_ms, models });
    list.pop();
  };
  const one = [{ name: 'example-chat:8b' }];
  assert.deepEqual(noteOf('models', silent('no_answer', 20_000, one)).rows,
    [['example-chat:8b', '—', 'Ollama, 0.40.26, port 11434, no answer for 20 s']]);
  assert.deepEqual(noteOf('models', silent('loading', 20_000, one)).rows,
    [['example-chat:8b', '—', 'Ollama, 0.40.26, port 11434, 20 s ago, busy or loading']]);
  // Nobody has added this one, so there is nothing to take off a list.
  const { rows, texts, command } = noteOf('models', silent('no_answer', 300_000, null));
  assert.match(rows.join(), /^Ollama,,0\.40\.26, port 11434, no answer since \d\d:\d\d$/);
  assert.deepEqual([texts, command], [[], '']);
  // The whole machine is silent, or the hub.
  const stale = noteOf('models', (_, all) => { all.devices[0]!.state = 'stale'; }).texts;
  assert.match(stale[1]!, /^The machine is silent, and this is the last value\./);
  assert.match(noteOf('models', () => {}, false, true).texts[1]!, /^The hub is silent, and this is the last value\./);
  // A dash is no last value.
  const gone = (isOld: boolean, state = 'stale') => noteOf('models', (list, all) => {
    Object.assign(list[0]!, { state: 'no_answer', age_ms: 300_000, models: null });
    Object.assign(all.devices[0]!, { state }).servers!.sum.models = null;
  }, false, isOld);
  assert.deepEqual(gone(false).texts, []);
  // No advice about a port from an old value. "Start it" would sound like the hub or the machine.
  for (const { texts, command } of [
    noteOf('models', (_, all) => { all.devices[0]!.state = 'stale'; }), noteOf('models', () => {}, false, true),
    gone(false), gone(true, 'online'),
  ]) {
    assert.deepEqual([texts.includes(LOST), command], [false, '']);
  }
  assert.equal(gone(false, 'online').command, 't3th3r agent servers remove 8080');
});

test('a list gets older while the hub sends nothing', () => {
  const all = read();
  const [device, later] = [all.devices[0]!, 7_000];
  const one = () => serversOf(device, all.now_ms + later, later, false)[0]!;
  assert.equal(one().about, '0.40.26, port 11434, 11 s ago');
  Object.assign(device.servers!.list[0]!, { state: 'no_answer', age_ms: 20_000 });
  assert.equal(one().text, 'no answer for 27 s');
  const { servers } = details(device, all, all.now_ms + later, true, false, false);
  assert.equal(servers!.all[0]!.text, 'no answer for 27 s');
});

test('a dash has one reason, and only if it is true', () => {
  const why = (...more: Parameters<typeof noteOf>): string | undefined => noteOf(...more).texts[1];
  assert.deepEqual(noteOf('streams').texts,
    ['A stream is one answer that a model writes right now. T3TH3R does not ask for them yet.']);
  assert.equal(why('decode'), 'Ollama reports no live speed.');
  const kinds = (...kinds: string[]) => (_: Server[], all: Devices) => {
    all.devices[0]!.servers!.sum.silent_kinds = kinds;
  };
  assert.equal(why('decode', kinds('lm_studio', 'ollama')), 'Ollama and LM Studio report no live speed.');
  // The explanation has the same words for it.
  const explained = readFileSync(new URL('../../src/Explain.svelte', import.meta.url), 'utf8');
  assert.ok(explained.includes(noteOf('decode').texts[0]!));
  // Without a model there is no speed that somebody could report.
  assert.equal(why('decode', ([one]) => { Object.assign(one!, { models: [], is_silent: false }); }), undefined);
  assert.equal(why('decode', ([one]) => { Object.assign(one!, { models: null, state: 'bad_answer' }); }), undefined);
  assert.equal(why('decode', ([one]) => { one!.state = 'no_answer'; }), undefined);
});

test('the words of a newer hub are shown as they came, and no word is one of JavaScript', () => {
  const said = (change: (servers: NonNullable<Devices['devices'][number]['servers']>) => void) => {
    const all = read();
    change(all.devices[0]!.servers!);
    return served(all.devices[0]!, all.now_ms, 0, false, false);
  };
  for (const word of ['some_word', 'constructor']) {
    const { parts, rows } = said(({ list }) => { Object.assign(list[0]!, { kind: word, state: word }); });
    assert.deepEqual([parts[1]!.below, rows[1]!.name, rows[1]!.text], ['not reported', word, word]);
    const { text } = said((servers) => { Object.assign(servers, { status: 'unavailable', reason: word, list: [] }); });
    assert.equal(text, `Model servers not known: ${word}.`);
  }
  // No letter that nobody can see, also not in a version or a whole name.
  const all = read();
  Object.assign(all.devices[0]!.servers!.list[0]!, { version: '0.\u202E41', models: [{ name: 'exam\u202Eple' }] });
  const [{ about, models }] = serversOf(all.devices[0]!, all.now_ms, 0, false) as [ServerDetails];
  assert.deepEqual([about, models[0]!.name], ['0.41, port 11434, 4.4 s ago', 'example']);
});

test('a machine that has said nothing yet has no part about model servers in its details', () => {
  const of = (change: (device: Devices['devices'][number]) => void) => {
    const all = read();
    change(all.devices[0]!);
    return details(all.devices[0]!, all, all.now_ms, true, false, false).servers;
  };
  assert.equal(of(() => {})!.all.length, 2);
  assert.equal(of((device) => { device.servers = null; })!.text, 'This agent needs an update to show models.');
  assert.equal(of((device) => { Object.assign(device, { servers: null, metrics: {}, gpus: [] }); }), null);
  assert.equal(of((device) => { device.state = 'offline'; }), null);
});
