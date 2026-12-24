import assert from 'node:assert/strict';
import { test } from 'node:test';
import * as numbers from '../../src/numbers.ts';

const { count, degrees, duration, energy, installed, memory, percent, rpm, used, watts } = numbers;
const GB = 2 ** 30;

test('a percent is cut, so it is never more than it is', () => {
  const cases: [number, string][] = [
    [0, '0%'], [0.4, '<1%'], [0.99, '<1%'], [1, '1%'], [89.99, '89%'], [90, '90%'], [99.99, '99%'], [100, '100%'],
  ];
  for (const [value, text] of cases) {
    assert.equal(percent(value), text);
  }
});

test('a temperature is cut to a whole number', () => {
  assert.equal(degrees(84.99), '84');
  assert.equal(degrees(85), '85');
});

test('a missing value is a dash and never 0', () => {
  for (const missing of [null, undefined]) {
    assert.equal(percent(missing), '—');
    assert.equal(degrees(missing), '—');
    assert.deepEqual(memory(missing), { value: '—', unit: '' });
    assert.deepEqual(installed(missing), { value: '—', unit: '' });
    assert.equal(watts(missing), '—');
    assert.deepEqual(energy(missing), { value: '—', unit: '' });
    assert.equal(rpm(missing), '—');
    assert.equal(duration(missing), '—');
  }
});

test('memory has one decimal below 100 GB', () => {
  const cases: [number, string, string][] = [
    [0, '0', 'GB'], [1, '<0.1', 'GB'], [0.04 * GB, '<0.1', 'GB'], [0.05 * GB, '0.1', 'GB'],
    [14.94 * GB, '14.9', 'GB'], [63.1 * GB, '63.1', 'GB'], [99.94 * GB, '99.9', 'GB'], [99.95 * GB, '100', 'GB'],
    [100 * GB, '100', 'GB'], [999 * GB, '999', 'GB'], [999.6 * GB, '1.0', 'TB'], [1008 * GB, '1.0', 'TB'],
    [4096 * GB, '4.0', 'TB'],
  ];
  for (const [bytes, value, unit] of cases) {
    assert.deepEqual(memory(bytes), { value, unit });
  }
});

test('installed memory is a whole number of GB', () => {
  const cases: [number, string, string][] = [
    [15.99, '16', 'GB'], [31.2, '31', 'GB'], [4, '4', 'GB'], [3.5, '3.5', 'GB'], [2, '2.0', 'GB'], [128, '128', 'GB'],
    [1008, '1.0', 'TB'], [1536, '1.5', 'TB'],
  ];
  for (const [total, value, unit] of cases) {
    assert.deepEqual(installed(total * GB), { value, unit });
  }
});

test('used memory never looks larger than all of it', () => {
  const cases: [number, number, string, string][] = [
    [14.9, 16, '14.9', 'of 16 GB'], [15.98, 15.99, '16.0', 'of 16 GB'], [31.19, 31.2, '31.0', 'of 31 GB'],
    [0, 8, '0', 'of 8 GB'], [0.01, 8, '<0.1', 'of 8 GB'], [127.9, 128, '128', 'of 128 GB'],
    // Both have the unit of the larger one.
    [900, 1008, '0.9', 'of 1.0 TB'], [1008, 1008, '1.0', 'of 1.0 TB'],
    // The two come from different places. If they do not fit, nobody hides it.
    [9.1, 8, '9.1', 'of 8 GB'],
  ];
  for (const [part, total, value, unit] of cases) {
    assert.deepEqual(used(part * GB, total * GB), { value, unit });
  }
});

test('the size stays when nobody knows how much is in use, and the other way round', () => {
  assert.deepEqual(used(undefined, 16 * GB), { value: '—', unit: 'of 16 GB' });
  assert.deepEqual(used(3 * GB, undefined), { value: '3.0', unit: 'GB' });
  assert.deepEqual(used(undefined, undefined), { value: '—', unit: '' });
});

test('watts have one decimal below 100', () => {
  const cases: [number, string][] = [
    [0, '0'], [0.03, '<0.1'], [12.44, '12.4'], [99.94, '99.9'], [99.95, '100'], [286.4, '286'], [4250, '4,250'],
  ];
  for (const [value, text] of cases) {
    assert.equal(watts(value), text);
  }
});

test('energy is in Wh below 0.1 kWh', () => {
  const cases: [number, string, string][] = [
    [0, '0', 'Wh'], [0.3, '<1', 'Wh'], [51.25, '51', 'Wh'], [99.4, '99', 'Wh'], [99.5, '0.1', 'kWh'],
    [541.8, '0.5', 'kWh'], [3100, '3.1', 'kWh'], [1234560, '1,234.6', 'kWh'],
  ];
  for (const [wattHours, value, unit] of cases) {
    assert.deepEqual(energy(wattHours), { value, unit });
  }
});

test('the speed of a fan, also if it stands', () => {
  assert.equal(rpm(2140), '2,140 rpm');
  assert.equal(rpm(0), '0 rpm');
});

test('a duration has at most two parts', () => {
  const minute = 60;
  const hour = 60 * minute;
  const day = 24 * hour;
  const cases: [number, string][] = [
    [0, '0 min'], [59, '0 min'], [12 * minute + 59, '12 min'], [5 * hour + 12 * minute, '5 h 12 min'],
    [day, '1 d 0 h'], [10 * day + 20 * hour + 59 * minute, '10 d 20 h'],
  ];
  for (const [seconds, text] of cases) {
    assert.equal(duration(seconds), text);
  }
});

test('one thing has no s at its end', () => {
  assert.equal(count(1, 'graphics card'), '1 graphics card');
  assert.equal(count(2, 'GPU'), '2 GPUs');
});
