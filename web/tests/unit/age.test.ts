import assert from 'node:assert/strict';
import { test } from 'node:test';
import { arrive, clock, exactly, freshness, hubNow, old, type Times } from '../../src/age.ts';

const HOUR = 3_600_000;
/** The clock of the hub and the one of this browser do not agree. */
const HUB = 1_800_000_000_000;
const OWN = HUB + 250_000;

/** An event that the hub sent and that arrived so many milliseconds after the first one was sent. */
function event(before: Times | null, sent: number, arrived: number, asked = arrived): Times {
  const times = arrive(before, HUB + sent, OWN + arrived, OWN + asked);
  assert.ok(times);
  return times;
}

/** What the page adds to each age, so long after the first event was sent. */
const added = (times: Times, ms: number): number => hubNow(times, OWN + ms) - times.hub;

test('the clocks do not have to agree', () => {
  const times = event(null, 0, 20, 0);
  assert.equal(added(times, 20), 0);
  assert.equal(added(times, 3_020), 3_000);
});

test('an event that has waited 8 s is 8 s old', () => {
  const first = event(null, 0, 20);
  const late = event(first, 1_000, 9_020);
  assert.equal(added(late, 9_020), 8_000);
  assert.equal(added(late, 9_520), 8_500);
  // The next one was quick again.
  assert.equal(added(event(late, 10_000, 10_020), 10_020), 0);
});

test('a quicker event shows that the ones before have waited', () => {
  const first = event(null, 0, 2_000);
  const quick = event(first, 3_000, 3_020);
  assert.equal(added(quick, 3_020), 0);
  assert.equal(added(event(quick, 4_000, 6_000), 6_000), 1_980);
});

test('the time to a slow first event counts for the whole connection', () => {
  const slow = event(null, 0, 7_000, 0);
  assert.equal(added(slow, 7_000), 7_000);
  assert.equal(added(event(slow, 1_000, 8_000), 8_000), 7_000);
  assert.equal(added(event(null, 0, 3_000, 0), 3_000), 0);
});

test('a quicker event shows how much of the time to the first one was the network', () => {
  const slow = event(null, 0, 7_000, 0);
  const better = event(slow, 1_000, 3_000);
  assert.equal(added(better, 3_000), 2_000);
  // A slow one after it has waited for the difference.
  assert.equal(added(event(better, 2_000, 9_000), 9_000), 7_000);
  assert.equal(added(event(better, 4_000, 4_020), 4_020), 20);
  // Somebody has corrected a clock a little.
  assert.equal(added(event(slow, 9_000, 8_000), 8_000), 0);
});

test('a clock that somebody has set needs a new connection', () => {
  const first = event(null, 0, 20);
  assert.equal(arrive(first, HUB + 1_000, OWN + 1_020 + HOUR, OWN), null);
  assert.equal(arrive(first, HUB + 1_000, OWN + 1_020 - HOUR, OWN), null);
  assert.equal(arrive(first, HUB + 1_000 + HOUR, OWN + 1_020, OWN), null);
  assert.equal(arrive(first, HUB + 1_000 - HOUR, OWN + 1_020, OWN), null);
});

test('an event that has waited more than 10 s needs a new connection', () => {
  const first = event(null, 0, 20);
  assert.ok(arrive(first, HUB + 1_000, OWN + 11_020, OWN));
  assert.equal(arrive(first, HUB + 1_000, OWN + 11_021, OWN), null);
});

test('an age is never negative', () => {
  assert.equal(added(event(null, 0, 20), -400), 0);
  assert.equal(added(event(null, 0, 20), -HOUR), 0);
});

test('the values are dimmed after 5 s without an event and gone after 60 s', () => {
  const times = event(null, 0, 0);
  const cases: [number, string][] = [
    [0, 'new'], [4_999, 'new'], [5_000, 'old'], [59_999, 'old'], [60_000, 'gone'], [HOUR, 'gone'],
    // The clock went back a little, or somebody has set it back. Then nobody knows how old they are.
    [-400, 'new'], [-HOUR, 'gone'],
  ];
  for (const [ms, expected] of cases) {
    assert.equal(freshness(times, OWN + ms), expected, `after ${ms} ms`);
  }
  assert.equal(freshness(null, OWN), 'gone');
});

test('a time of another day has the weekday or the date', () => {
  // In the zone of the computer that runs the test, like in the browser.
  const now = new Date(2026, 11, 23, 14, 15).getTime();
  const cases: [Date, string][] = [
    [new Date(2026, 11, 23, 14, 10), '14:10'], [new Date(2026, 11, 23, 0, 0), '00:00'],
    [new Date(2026, 11, 22, 23, 59), 'Tue 23:59'], [new Date(2026, 11, 17, 9, 5), 'Thu 09:05'],
    [new Date(2026, 11, 16, 23, 0), '16 Dec'], [new Date(2025, 11, 23, 14, 10), '23 Dec 2025'],
    // The clock of the hub was wrong, or is now.
    [new Date(2026, 11, 24, 9, 5), 'Thu 09:05'], [new Date(2026, 11, 31, 9, 5), '31 Dec'],
  ];
  for (const [at, text] of cases) {
    assert.equal(clock(at.getTime(), now), text);
  }
});

test('an age in words', () => {
  const cases: [number, string][] = [
    [-5, '<1 s'], [999, '<1 s'], [1_000, '1 s'], [22_900, '22 s'], [59_999, '59 s'], [60_000, '1 min'],
    [5 * HOUR, '5 h 0 min'],
  ];
  for (const [ms, text] of cases) {
    assert.equal(old(ms), text);
  }
});

test('the age of a reading has a tenth below 10 s', () => {
  const ages: [number, string][] =
    [[-50, '0.0 s'], [0, '0.0 s'], [612, '0.6 s'], [9_999, '9.9 s'], [10_000, '10 s'], [59_999, '59 s'],
      [60_000, '1 min']];
  for (const [ms, text] of ages) assert.equal(exactly(ms), text);
});
