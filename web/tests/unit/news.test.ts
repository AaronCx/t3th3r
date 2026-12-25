import assert from 'node:assert/strict';
import { test } from 'node:test';
import { news } from '../../src/news.ts';
import { type Devices, fleet, studio } from '../browser/answers.ts';

/** Machines with these states, and the alerts as "kind machine". */
function hub(states: Record<string, string>, ...alerts: string[]): Devices {
  return {
    ...fleet(...Object.entries(states).map(([name, state]) => studio(name, (device) => { device.state = state; }))),
    alerts: alerts.map((alert) => {
      const [kind, device] = alert.split(' ') as [string, string];
      return { kind, device, since_ms: null };
    }),
  };
}

test('each new state is said once, and a number never', () => {
  const before = hub({ Desk: 'online', Studio: 'online' });
  assert.equal(news(before, before), '');
  const busy = structuredClone(before);
  busy.now_ms += 1_000;
  busy.devices[0]!.metrics.cpu_usage!.value = 99;
  assert.equal(news(before, busy), '');
  assert.equal(news(before, hub({ Studio: 'online', Desk: 'online' })), '');
  assert.equal(news(before, hub({ Desk: 'offline', Studio: 'online' })), 'Desk: offline.');
  assert.equal(news(before, hub({ Desk: 'stale', Studio: 'paused' })), 'Desk: stale. Studio: paused.');
  // The word of a newer hub.
  assert.equal(news(before, hub({ Desk: 'asleep', Studio: 'online' })), 'Desk: asleep.');
});

test('a new machine is news, and one that is gone too', () => {
  const [one, two] = [hub({ Desk: 'online' }), hub({ Desk: 'online', 'Studio (2)': 'offline' })];
  assert.equal(news(one, two), 'Studio (2): offline.');
  assert.equal(news(two, one), 'Studio (2): not in the list any more.');
});

test('an alert is news when it begins and when it ends', () => {
  const states = { Desk: 'online', Studio: 'online' };
  const [none, hot] = [hub(states), hub(states, 'heat Studio')];
  assert.equal(news(none, hot), 'Alert: Studio is hot.');
  assert.equal(news(hot, hot), '');
  // Another time is no other alert.
  assert.equal(news(hot, { ...hot, alerts: [{ ...hot.alerts[0]!, since_ms: 7 }] }), '');
  assert.equal(news(hot, hub(states, 'heat Studio', 'memory_pressure Studio')), 'Alert: Memory tight on Studio.');
  assert.equal(news(hot, none), 'This alert is over: Studio is hot.');
  assert.equal(news(hot, hub(states, 'heat Desk')), 'Alert: Desk is hot. This alert is over: Studio is hot.');
});

test('two machines whose names look equal have two alerts', () => {
  const states = { Desk: 'online', 'Desk\u200b': 'online' };
  const [one, two] = [hub(states, 'heat Desk'), hub(states, 'heat Desk', 'heat Desk\u200b')];
  assert.equal(news(one, two), 'Alert: Desk is hot.');
  assert.equal(news(two, one), 'This alert is over: Desk is hot.');
});

test('names are said without the letters that nobody can see', () => {
  const name = '\u202eDesk\u200b';
  const [before, now] = [hub({ [name]: 'online' }), hub({ [name]: 'offline' })];
  assert.equal(news(before, now), 'Desk: offline.');
});
