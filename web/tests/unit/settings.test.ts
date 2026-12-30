import assert from 'node:assert/strict';
import { test } from 'node:test';
import { keepPage, lastPage, load, save, type Settings } from '../../src/settings.ts';

/** The memory of a browser with this entry. */
function browser(entry: string | null) {
  const all = new Map(entry === null ? [] : [['t3th3r', entry]]);
  const store = {
    getItem: (key: string) => all.get(key) ?? null, setItem: (key: string, value: string) => { all.set(key, value); },
    removeItem: (key: string) => { all.delete(key); },
  };
  return { all, store: () => store as Storage };
}

/** What a browser shows that has kept nothing. */
const START: Settings = { columns: 3, chart: 'usage', sort: 'cpu', hide: false, scheme: '' };

test('a choice comes back', () => {
  const { all, store } = browser(null);
  assert.deepEqual(load(store), START);
  for (const some of [
    { chart: 'power' }, { sort: 'memory' }, { sort: 'name' }, { hide: true }, { columns: 1 }, { columns: 2 },
    { scheme: 'dracula' }, { scheme: 'flexoki-light' }, {},
  ] as const) {
    save(store, { ...START, ...some });
    assert.deepEqual(load(store), { ...START, ...some });
  }
  assert.deepEqual([...all.keys()], ['t3th3r']);
});

test('an entry that nobody can read counts as none', () => {
  for (const entry of [
    '', '{', 'null', '7', '"power"', '[]', '{}', '{"chart":null}', '{"chart":"future"}', '{"sort":7}',
    '{"sort":"constructor"}', '{"hide":"no"}', '{"hide":0}', '{"scheme":7}', '{"scheme":"future"}',
    '{"columns":0}', '{"columns":4}', '{"columns":2.5}', '{"columns":-1}', '{"columns":"2"}', '{"columns":[2]}',
    '{"columns":null}', '{"columns":true}',
  ]) {
    assert.deepEqual(load(browser(entry).store), START, entry);
  }
  // A newer page has kept more, and an older one less.
  assert.deepEqual(load(browser('{"zoom":2,"chart":"power"}').store), { ...START, chart: 'power' });
});

test('a browser that keeps nothing still shows the page', () => {
  const store = (): Storage => { throw new Error('SecurityError'); };
  assert.deepEqual(load(store), START);
  assert.doesNotThrow(() => save(store, START));
  const full = () => ({ setItem: () => { throw new Error('QuotaExceededError'); } }) as unknown as Storage;
  assert.doesNotThrow(() => save(full, START));
});

test('what a browser cannot say stays as it is', () => {
  const now: Settings = { columns: 1, chart: 'power', sort: 'name', hide: true, scheme: 'lime' };
  // Otherwise another key would show the names again.
  for (const entry of [null, '{', '{}', '{"hide":0,"sort":7,"chart":null,"columns":9,"scheme":"future"}']) {
    assert.deepEqual(load(browser(entry).store, now), now, `${entry}`);
  }
  assert.deepEqual(load((): Storage => { throw new Error('SecurityError'); }, now), now);
  assert.deepEqual(
    load(browser('{"chart":"usage","hide":false}').store, now), { ...now, chart: 'usage', hide: false });
  // An old entry does not come back if the browser cannot keep the new one.
  const { store } = browser('{"hide":false}');
  const full = () => Object.assign(store(), { setItem: () => { throw new Error('QuotaExceededError'); } });
  save(full, now);
  assert.deepEqual(load(full, now), now);
});

const MINUTE = 60_000;

test('a tab knows for which version it has loaded itself again', () => {
  const { all, store } = browser(null);
  assert.equal(lastPage(store), null);
  assert.equal(keepPage(store, 'aaa', 5 * MINUTE), true);
  assert.equal(lastPage(store), 'aaa');
  assert.equal(keepPage(store, 'bbb', 6 * MINUTE), true);
  assert.equal(lastPage(store), 'bbb');
  assert.equal(all.size, 1);
});

test('a tab loads itself again at most once a minute', () => {
  const { store } = browser(null);
  assert.equal(keepPage(store, 'aaa', 5 * MINUTE), true);
  assert.equal(keepPage(store, 'bbb', 5 * MINUTE + 1), false);
  assert.equal(keepPage(store, 'bbb', 6 * MINUTE - 1), false);
  // It has not loaded itself for this one.
  assert.equal(lastPage(store), 'aaa');
  assert.equal(keepPage(store, 'bbb', 6 * MINUTE), true);
  // Somebody has set the clock back.
  assert.equal(keepPage(store, 'aaa', MINUTE), true);
});

test('a tab that keeps nothing never loads itself again', () => {
  // Otherwise a page that never fits would do it for ever.
  const blocked = (): Storage => { throw new Error('SecurityError'); };
  const full = () => ({ setItem: () => { throw new Error('QuotaExceededError'); } }) as unknown as Storage;
  const forgetful = () => ({ setItem: () => {}, getItem: () => null }) as unknown as Storage;
  for (const store of [blocked, full, forgetful]) {
    assert.equal(keepPage(store, 'aaa', 5 * MINUTE), false);
  }
  assert.equal(lastPage(blocked), null);
});
