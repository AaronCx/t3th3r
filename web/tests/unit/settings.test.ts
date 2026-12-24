import assert from 'node:assert/strict';
import { test } from 'node:test';
import { load, save } from '../../src/settings.ts';

/** The memory of a browser with this entry. */
function browser(entry: string | null) {
  const all = new Map(entry === null ? [] : [['t3th3r', entry]]);
  const store = {
    getItem: (key: string) => all.get(key) ?? null, setItem: (key: string, value: string) => { all.set(key, value); },
  };
  return { all, store: () => store as Storage };
}

test('a choice comes back', () => {
  const { all, store } = browser(null);
  assert.deepEqual(load(store), { chart: 'usage' });
  save(store, { chart: 'power' });
  assert.deepEqual([...all.keys()], ['t3th3r']);
  assert.deepEqual(load(store), { chart: 'power' });
  save(store, { chart: 'usage' });
  assert.deepEqual(load(store), { chart: 'usage' });
});

test('an entry that nobody can read counts as none', () => {
  for (const entry of ['', '{', 'null', '7', '"power"', '[]', '{}', '{"chart":null}', '{"chart":"future"}']) {
    assert.deepEqual(load(browser(entry).store), { chart: 'usage' }, entry);
  }
  // A newer page has kept more.
  assert.deepEqual(load(browser('{"columns":2,"chart":"power"}').store), { chart: 'power' });
});

test('a browser that keeps nothing still shows the page', () => {
  const store = (): Storage => { throw new Error('SecurityError'); };
  assert.deepEqual(load(store), { chart: 'usage' });
  assert.doesNotThrow(() => save(store, { chart: 'power' }));
  const full = () => ({ setItem: () => { throw new Error('QuotaExceededError'); } }) as unknown as Storage;
  assert.doesNotThrow(() => save(full, { chart: 'power' }));
});
