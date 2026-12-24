import assert from 'node:assert/strict';
import { test } from 'node:test';
import { cents, dollars, monthly, perHour } from '../../src/cost.ts';

/** The cost of an hour that draws so much, at 20 cents. */
const hour = (watts: number): string => {
  const { value, unit } = perHour(watts, 20);
  return `${value} ${unit}`;
};
/** The watts that cost so many cents in an hour, at 20 cents. */
const watts = (cents: number): number => cents * 50;

test('an hour at 20 cents', () => {
  assert.equal(hour(225), '4.5 ¢/h');
  assert.equal(hour(9.2), '0.18 ¢/h');
  assert.equal(hour(0.2), '<0.01 ¢/h');
  assert.equal(hour(0), '0 ¢/h');
});

test('the rounded number of an hour decides how it is written', () => {
  const cases: [number, string][] = [
    [0.0049, '<0.01 ¢/h'], [0.005, '0.01 ¢/h'], [0.994, '0.99 ¢/h'], [0.996, '1.0 ¢/h'], [9.96, '10.0 ¢/h'],
    [99.94, '99.9 ¢/h'], [99.96, '$1.00 /h'], [1234, '$12.34 /h'],
  ];
  for (const [cents, text] of cases) {
    assert.equal(hour(watts(cents)), text);
  }
});

test('a month has 720 hours, and is not made from a rounded hour', () => {
  const cases: [number, string][] = [
    [225, '$32'], [9.2, '$1.32'], [0.02, '<$0.01'], [0, '$0'], [69.4, '$9.99'], [69.42, '$10'], [10_000, '$1,440'],
  ];
  for (const [watts, text] of cases) {
    assert.equal(monthly(watts, 20), text);
  }
});

test('an amount in dollars, for the head', () => {
  const cases: [number, string][] = [
    [0, '$0.00'], [0.3, '<$0.01'], [0.5, '$0.01'], [1, '$0.01'], [47.4, '$0.47'], [99.6, '$1.00'], [12345, '$123.45'],
    [123_456, '$1,234.56'],
  ];
  for (const [amount, text] of cases) {
    assert.equal(dollars(amount), text);
  }
});

test('an amount in words has whole cents, and dollars from 100 on', () => {
  const cases: [number, string][] = [
    [0, '0 cents'], [0.3, 'less than 1 cent'], [0.5, '1 cent'], [1, '1 cent'], [1.5, '2 cents'], [10.836, '11 cents'],
    [99.4, '99 cents'], [99.6, '$1.00'], [123, '$1.23'],
  ];
  for (const [amount, text] of cases) {
    assert.equal(cents(amount), text);
  }
});
