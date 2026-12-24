import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { about, alertsTitle, connection } from '../../src/about.ts';
import { clock } from '../../src/age.ts';
import type { components } from '../../src/api.d.ts';
import type { Behind } from '../../src/totals.ts';

type Devices = components['schemas']['Devices'];

// The hub compares its own answer with the same file.
const file = new URL('../../../crates/hub/tests/fixtures/devices.json', import.meta.url);
const read = (change: (all: Devices) => void = () => {}): Devices => {
  const all = JSON.parse(readFileSync(file, 'utf8'));
  change(all);
  return all;
};
const NOW = read().now_ms;
const of = (kind: Behind, change?: (all: Devices) => void, isKnown = true) => about(kind, read(change), NOW, isKnown);

const LEAST = 'At least this much. The loss in power supplies, monitors, parts of a PC that nobody measures, '
  + 'and fixed fees are not in it.';
const MONTH = 'For the month: only if they draw this much for 30 days. It is no forecast.';
const PRICE = '20 cents per kWh since 2026-01-01.';
const SET = 'If you have not set a price yet, do it on the computer with the hub, in dollars for a kilowatt-hour:';

test('the note of the cost says it in words, with the price and what is not in it', () => {
  const { title, sum, rows, texts, command } = of('cost');
  assert.equal(title, 'Cost');
  assert.deepEqual([sum.value, sum.unit, sum.isEstimated], ['4.1', 'cents an hour', true]);
  assert.equal(sum.below, '$29 a month est. at this draw');
  assert.equal(rows.length, 4);
  assert.deepEqual(texts, [LEAST, MONTH, PRICE]);
  assert.equal(command, '');
  const large = of('cost', (all) => { all.totals.power!.value = 6_000; }).sum;
  assert.deepEqual([large.value, large.unit], ['$1.20', 'an hour']);
});

test('the note of the energy has the cost of today', () => {
  const { title, sum, rows, texts, command } = of('energy');
  assert.equal(title, 'Energy today');
  assert.deepEqual([sum.value, sum.unit], ['0.5', 'kWh']);
  assert.match(sum.below, /^11 cents est\. since /);
  assert.equal(rows.length, 4);
  assert.deepEqual(texts, [LEAST, PRICE]);
  assert.equal(command, '');
});

test('without a price a note shows the command, and no list of dashes', () => {
  const none = (all: Devices): void => { all.price = null; };
  assert.deepEqual(of('cost', none).texts, [SET]);
  assert.equal(of('cost', none).command, 't3th3r hub price 0.20');
  assert.deepEqual(of('cost', none).rows, []);
  assert.deepEqual(of('energy', none).texts, [SET]);
  assert.equal(of('energy', none).rows.length, 4);
});

test('a missing cost is not called "at least this much"', () => {
  const none = (all: Devices): void => { Object.assign(all.totals, { power: null, energy_today: null }); };
  for (const kind of ['cost', 'energy'] as const) {
    assert.deepEqual(of(kind, none).texts, [PRICE]);
    assert.deepEqual(of(kind, () => {}, false).texts, [PRICE]);
    assert.equal(of(kind, none).sum.value, '—');
  }
  assert.equal(of('cost', none).sum.unit, '');
});

test('a price is written as the hub gives it', () => {
  const price = (cents_per_kwh: number): string =>
    of('cost', (all) => { all.price = { cents_per_kwh, from: '2027-01-01' }; }).texts.at(-1)!;
  assert.equal(price(17.123), '17.123 cents per kWh since 2027-01-01.');
  assert.equal(price(1), '1 cent per kWh since 2027-01-01.');
});

test('the other notes have the number, the whole line and all machines', () => {
  const titles = { machines: 'Machines online', cores: 'CPU cores', gpu: 'GPU', memory: 'Memory', power: 'Power' };
  for (const [kind, title] of Object.entries(titles)) {
    const one = of(kind as Behind);
    assert.equal(one.title, title);
    assert.equal(one.rows.length, 4);
    assert.deepEqual(one.texts, []);
  }
  assert.equal(of('power').sum.below, 'PCs: CPU and GPU only');
});

test('the title counts the alerts, if somebody knows them', () => {
  assert.deepEqual([0, 1, 4].map((count) => alertsTitle(count, true)), ['No alert', '1 alert', '4 alerts']);
  assert.equal(alertsTitle(0, false), 'Alerts');
});

test('the note of the connection has the time', () => {
  const time = clock(NOW, NOW);
  assert.equal(connection('live', NOW, NOW),
    `The hub sends new readings each second. Its clock shows ${time}.`);
  const later = NOW + 30_000;
  assert.equal(connection('reconnecting', NOW, later),
    `No news from the hub since ${time}. The page connects again by itself.`);
  assert.equal(connection('unreachable', NOW, later), connection('reconnecting', NOW, later));
  assert.equal(connection('connecting', null, later), 'Waiting for the first readings of the hub.');
  assert.match(connection('closed', NOW, later), /^This page is open too many times\./);
});
