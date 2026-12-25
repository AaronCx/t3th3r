import assert from 'node:assert/strict';
import { test } from 'node:test';
import { mostColumns } from '../../src/columns.ts';

test('never more columns than machines or than the window has room for, and two for four machines', () => {
  const machines = [0, 1, 2, 3, 4, 5, 10];
  for (const [room, ...expected] of [[1, 0, 1, 1, 1, 1, 1, 1], [2, 0, 1, 2, 2, 2, 2, 2], [3, 0, 1, 2, 3, 2, 3, 3]]) {
    assert.deepEqual(machines.map((number) => mostColumns(number, room)), expected, `room for ${room}`);
  }
});
