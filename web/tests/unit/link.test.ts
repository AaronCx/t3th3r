import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { freshness, hubNow } from '../../src/age.ts';
import type { components } from '../../src/api.d.ts';
import { card } from '../../src/card.ts';
import { chip, newLink, newPage, step, untilNext, type Event, type Link } from '../../src/link.ts';
import { rows, totals } from '../../src/totals.ts';

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
/** The own clock when the page opens, and the clock of the hub at that moment. */
const OPENED = 1_800_010_000_000;
const HUB = OPENED - 7_000;

/** A page with an own clock. The hub answers at once, but only when a test says it. */
class Page {
  ms = 0;
  link: Link = newLink(OPENED);

  constructor() {
    this.send({ kind: 'start' });
  }

  get time(): number {
    return OPENED + this.ms;
  }

  get hub(): number {
    return HUB + this.ms;
  }

  send(event: Event): this {
    this.link = step(this.link, event, this.time);
    return this;
  }

  answer(status = 200, start = this.link.start): this {
    return this.send({ kind: 'answer', start, status, now_ms: status === 200 ? this.hub : null });
  }

  event(start = this.link.start, now_ms = this.hub): this {
    return this.send({ kind: 'event', start, now_ms });
  }

  failed(start = this.link.start): this {
    return this.send({ kind: 'failed', start });
  }

  /** The clock goes on, with a tick at every second. */
  wait(ms: number): this {
    for (const end = this.ms + ms; this.ms < end;) {
      this.ms = Math.min(this.ms + 1_000, end);
      this.send({ kind: 'tick' });
    }
    return this;
  }

  /** The same with an event each second. */
  live(ms: number): this {
    for (const end = this.ms + ms; this.ms < end;) {
      this.wait(1_000).event();
    }
    return this;
  }

  get chip(): string {
    return chip(this.link, this.time);
  }

  get values(): string {
    return freshness(this.link.times, this.time);
  }
}

const open = (): Page => new Page().answer().event();

test('the first picture comes before the stream', () => {
  const page = new Page();
  assert.deepEqual([page.link.phase, page.chip, page.values], ['ask', 'connecting', 'gone']);
  page.answer();
  assert.deepEqual([page.link.phase, page.chip, page.values], ['open', 'connecting', 'new']);
  page.event();
  assert.deepEqual([page.link.phase, page.chip, page.values], ['live', 'live', 'new']);
  assert.equal(page.link.paired, true);
  page.live(3 * MINUTE);
  assert.deepEqual([page.link.phase, page.chip, page.link.start], ['live', 'live', 1]);
});

test('a browser that is not paired asks nothing more', () => {
  const page = new Page().answer(401);
  assert.deepEqual([page.link.phase, page.link.paired], ['pairing', false]);
  const { start } = page.link;
  page.wait(HOUR);
  assert.deepEqual([page.link.phase, page.link.start], ['pairing', start]);
  // Somebody has paired it.
  page.send({ kind: 'start' });
  assert.deepEqual([page.link.phase, page.link.paired, page.chip], ['ask', false, 'connecting']);
  assert.equal(page.answer().link.paired, true);
});

test('a browser that has just paired is paired before the hub says it', () => {
  const page = new Page().answer(401).send({ kind: 'hidden' }).send({ kind: 'paired' });
  assert.deepEqual([page.link.phase, page.link.paired], ['hidden', true]);
  page.send({ kind: 'start' }).answer(500);
  assert.equal(page.link.paired, true);
});

test('a hub that has thrown this browser out leaves no value on the page', () => {
  const page = open().live(5_000).failed().wait(1_000).answer(401);
  assert.deepEqual([page.link.phase, page.values], ['pairing', 'gone']);
});

test('after an error the page tries again after 1, 2, 4, 8 and then every 10 s', () => {
  const page = new Page();
  const waits: number[] = [];
  for (let index = 0; index < 7; index += 1) {
    page.failed();
    const failed = page.ms;
    assert.equal(page.link.phase, 'wait');
    assert.ok(page.link.next! > page.time);
    while (page.link.phase === 'wait') {
      page.wait(1_000);
    }
    assert.deepEqual([page.link.phase, page.link.next], ['ask', null]);
    waits.push((page.ms - failed) / 1_000);
  }
  assert.deepEqual(waits, [1, 2, 4, 8, 10, 10, 10]);
  // After an event it begins with 1 s again.
  page.answer().event().failed();
  assert.equal(page.link.next, page.time + 1_000);
});

test('the seconds until the next try go down to 1, and a try has none', () => {
  const page = new Page();
  const seconds = () => untilNext(page.link);
  assert.equal(seconds(), null);
  for (const wait of [1, 2, 4, 8, 10, 10]) {
    // The ticks do not come at the moment of the error.
    page.ms += 400;
    page.failed();
    page.ms += 600;
    const seen: (number | null)[] = [seconds()];
    while (page.link.phase === 'wait') {
      page.wait(1_000);
      if (page.link.phase === 'wait') seen.push(seconds());
    }
    assert.deepEqual(seen, Array.from({ length: wait }, (_, index) => wait - index));
    assert.equal(seconds(), null);
  }
  assert.equal(untilNext(page.answer().link), null);
  assert.equal(untilNext(page.event().link), null);
});

test('the countdown leaves out no number, although no tick comes after exactly a second', () => {
  const round = Array.from({ length: 10 }, (_, index) => 10 - index);
  // How long after a tick the try fails. Mostly at once, but not on a slow way or after a click.
  for (const behind of [0, 3, 250, 490, 500, 510, 750, 999]) {
    for (const second of [997, 1_000, 1_003]) {
      const page = new Page();
      for (let wait = 0; wait < 5; wait += 1) page.failed().wait(10_000);
      const tick = page.ms;
      page.ms += behind;
      page.failed();
      const seen = [untilNext(page.link)];
      for (let number = Math.ceil((behind + 1) / second); ; number += 1) {
        page.ms = tick + number * second;
        page.send({ kind: 'tick' });
        if (page.link.phase !== 'wait') break;
        seen.push(untilNext(page.link));
      }
      // The last one can stay for one more tick, but not after a try that has failed at once.
      const more = seen.length - round.length;
      assert.deepEqual(more ? seen.slice(0, -1) : seen, round, `${behind} ms, ${second} ms`);
      if (behind <= 3) assert.equal(more, 0, `${behind} ms, ${second} ms`);
      assert.ok(page.ms - tick - behind >= 9_800);
    }
  }
});

test('the page knows whether the hub was silent or answered with an error', () => {
  const page = open();
  const errors = [500, 431].map((status) => page.failed().wait(10_000).answer(status).link.error);
  assert.deepEqual(errors, [500, 431]);
  // During the next try it still counts.
  assert.equal(page.wait(10_000).link.error, 431);
  assert.equal(page.failed().link.error, null);
});

test('any other answer is an error', () => {
  for (const status of [403, 404, 500, 503]) {
    const page = new Page();
    page.send({ kind: 'answer', start: page.link.start, status, now_ms: page.hub });
    assert.equal(page.link.phase, 'wait');
  }
  // A 200 without readings, for example from another program behind this address.
  const page = new Page();
  page.send({ kind: 'answer', start: page.link.start, status: 200, now_ms: null });
  assert.equal(page.link.phase, 'wait');
});

test('an answer and an event without a time are errors', () => {
  // The type says that it is always there, but it says so about the JSON of any program behind this address.
  for (const now_ms of [undefined, '1800010000000', NaN] as unknown as number[]) {
    const page = new Page();
    page.send({ kind: 'answer', start: page.link.start, status: 200, now_ms });
    assert.deepEqual([page.link.phase, page.link.times], ['wait', null]);
    const other = open().live(5_000);
    const { times, start } = other.link;
    other.send({ kind: 'event', start, now_ms });
    assert.deepEqual([other.link.phase, other.link.times], ['wait', times]);
    const first = new Page().answer();
    assert.equal(first.send({ kind: 'event', start: first.link.start, now_ms }).link.phase, 'wait');
  }
});

test('a question or a stream without an answer ends after 10 s', () => {
  const page = new Page().wait(9_000);
  assert.equal(page.link.phase, 'ask');
  assert.equal(page.wait(1_000).link.phase, 'wait');
  page.wait(1_000).answer().wait(9_000);
  assert.equal(page.link.phase, 'open');
  assert.equal(page.wait(1_000).link.phase, 'wait');
});

test('a stream that is silent for 5 s ends', () => {
  const page = open().live(10_000).wait(4_000);
  assert.deepEqual([page.link.phase, page.chip, page.values], ['live', 'live', 'new']);
  const { start } = page.link;
  page.wait(1_000);
  assert.deepEqual([page.link.phase, page.chip, page.values], ['wait', 'reconnecting', 'old']);
  // What still comes from it is old.
  assert.notEqual(page.link.start, start);
  assert.deepEqual(page.event(start).link.phase, 'wait');
  assert.equal(page.chip, 'reconnecting');
});

test('a short error is not worth a word', () => {
  const page = open().live(5_000).failed();
  assert.equal(page.chip, 'live');
  page.wait(1_000).answer().event();
  assert.deepEqual([page.link.phase, page.chip], ['live', 'live']);
});

test('the hub is unreachable after 60 s without an event', () => {
  const page = open().live(10_000).wait(59_000);
  assert.deepEqual([page.chip, page.values], ['reconnecting', 'old']);
  page.wait(1_000);
  assert.deepEqual([page.chip, page.values], ['unreachable', 'gone']);
  // A click tries at once, and nobody has heard the hub yet.
  page.send({ kind: 'start' });
  assert.deepEqual([page.link.phase, page.chip], ['ask', 'unreachable']);
  assert.equal(page.answer().event().chip, 'live');

  const never = new Page().wait(59_000);
  assert.equal(never.chip, 'connecting');
  assert.equal(never.wait(1_000).chip, 'unreachable');
});

test('a stream that the hub has closed stays closed', () => {
  const page = open().live(5_000);
  const { start } = page.link;
  page.send({ kind: 'closed', start });
  assert.deepEqual([page.link.phase, page.chip, page.values], ['closed', 'closed', 'new']);
  assert.notEqual(page.link.start, start);
  // The browser reports the end of the stream too, and that is no error.
  page.failed(start).wait(HOUR);
  assert.deepEqual([page.link.phase, page.chip, page.values], ['closed', 'closed', 'gone']);
  page.send({ kind: 'start' });
  assert.deepEqual([page.link.phase, page.chip], ['ask', 'reconnecting']);
});

test('a hidden page has no stream, and the hub is not unreachable when it comes back', () => {
  const page = open().live(5_000);
  const { start } = page.link;
  page.send({ kind: 'hidden' });
  assert.equal(page.link.phase, 'hidden');
  // Another number ends the stream.
  assert.notEqual(page.link.start, start);
  assert.equal(page.event(start).failed(start).link.phase, 'hidden');
  page.ms += HOUR;
  assert.equal(page.send({ kind: 'tick' }).link.phase, 'hidden');
  page.send({ kind: 'start' });
  assert.deepEqual([page.link.phase, page.chip, page.values], ['ask', 'reconnecting', 'gone']);
  page.wait(59_000);
  assert.equal(page.chip, 'reconnecting');
  assert.equal(page.wait(1_000).chip, 'unreachable');
});

test('after sleep the page starts at once, also if nobody has told it', () => {
  const page = open().live(5_000);
  const { start } = page.link;
  page.ms += HOUR;
  page.send({ kind: 'tick' });
  assert.deepEqual([page.link.phase, page.chip, page.values], ['ask', 'reconnecting', 'gone']);
  assert.notEqual(page.link.start, start);
  // An event that has waited for the whole hour comes first.
  const other = open().live(5_000);
  const { start: old } = other.link;
  other.ms += HOUR;
  other.event(old, HUB + 6_000);
  assert.deepEqual([other.link.phase, other.values], ['ask', 'gone']);
});

test('two starts at once leave one stream', () => {
  const page = open();
  page.send({ kind: 'hidden' }).send({ kind: 'start' });
  const before = page.link.start;
  page.send({ kind: 'start' });
  const { start } = page.link;
  assert.notEqual(start, before);
  assert.equal(page.answer(200, before).link.phase, 'ask');
  assert.equal(page.answer(200, start).link.phase, 'open');
  assert.equal(page.event(before).link.phase, 'open');
  assert.equal(page.failed(before).link.phase, 'open');
});

test('an old 401 after a new 200 is no news', () => {
  const page = new Page();
  const { start: old } = page.link;
  page.wait(10_000).wait(1_000).answer();
  const { start } = page.link;
  page.answer(401, old);
  assert.deepEqual([page.link.phase, page.link.paired, page.link.start], ['open', true, start]);
});

test('a clock that somebody has set starts again without the old points', () => {
  for (const jump of [HOUR, -HOUR]) {
    // The clock of the hub.
    const page = open().live(5_000).wait(1_000);
    const { start, clears } = page.link;
    page.event(start, page.hub + jump);
    assert.equal(page.link.phase, 'ask');
    assert.equal(page.link.clears, clears + 1);
    // An answer to an older question, such as one for the history, is old now.
    assert.notEqual(page.link.start, start);

    // The clock of this computer.
    const own = open().live(5_000);
    const { clears: before } = own.link;
    own.ms += jump;
    own.send({ kind: 'tick' });
    assert.deepEqual([own.link.phase, own.values, own.chip], ['ask', 'gone', 'reconnecting']);
    // The hub did not make the jump.
    own.send({ kind: 'answer', start: own.link.start, status: 200, now_ms: own.hub - jump });
    assert.deepEqual([own.link.phase, own.values, own.link.clears], ['open', 'new', before + 1]);
  }
});

test('values that are gone do not look new when the own clock shows their time again', () => {
  const cases: [string, (page: Page) => Page][] = [
    ['a closed stream', (page) => page.send({ kind: 'closed', start: page.link.start })],
    ['a hidden page', (page) => page.send({ kind: 'hidden' })],
    ['a hub that does not answer', (page) => page],
  ];
  for (const [name, change] of cases) {
    for (const back of [30_000, HOUR]) {
      const page = change(open().live(5_000));
      const { clears } = page.link;
      page.ms -= back;
      for (let second = 1; second <= 7_200; second += 1) {
        page.wait(1_000);
        assert.equal(page.values, 'gone', `${name}, ${back} ms back, after ${second} s`);
        assert.notEqual(page.chip, 'live', `${name}, ${back} ms back, after ${second} s`);
      }
      // The next answer makes them new, and the points of before are gone.
      page.send({ kind: 'start' });
      page.send({ kind: 'answer', start: page.link.start, status: 200, now_ms: page.hub + back });
      assert.deepEqual([page.values, page.link.clears], ['new', clears + 1]);
    }
  }
  // Something else than a tick can come first after the jump.
  for (const event of [{ kind: 'hidden' }, { kind: 'start' }] as const) {
    const page = open().live(5_000);
    page.ms -= HOUR;
    page.send(event);
    page.ms += HOUR;
    assert.equal(page.values, 'gone');
  }
  // A page that has never heard the hub does not say that it had.
  const never = new Page();
  never.ms -= HOUR;
  assert.equal(never.send({ kind: 'tick' }).chip, 'connecting');
  // A clock that is corrected a little says nothing about the age.
  const little = open().live(5_000);
  little.ms -= 10_000;
  assert.deepEqual([little.send({ kind: 'tick' }).values, little.link.clears], ['new', 0]);
});

test('a clock that is set between two connections clears the points too', () => {
  const page = open().live(5_000).failed().wait(1_000);
  const { clears } = page.link;
  page.send({ kind: 'answer', start: page.link.start, status: 200, now_ms: page.hub + HOUR });
  assert.equal(page.link.clears, clears + 1);
  // Sleep alone does not.
  const slept = open().live(5_000);
  slept.ms += HOUR;
  assert.equal(slept.send({ kind: 'tick' }).answer().event().link.clears, 0);
});

test('an event that has waited 8 s makes the ages larger, and one of more than 10 s starts again', () => {
  const page = open().live(5_000);
  page.event(page.link.start, page.hub - 8_000);
  assert.equal(page.link.phase, 'live');
  assert.equal(hubNow(page.link.times!, page.time), page.hub);
  page.event(page.link.start, page.hub - 10_001);
  assert.equal(page.link.phase, 'ask');
});

test('a slow connection counts its first event from its own beginning', () => {
  const page = new Page().wait(2_000);
  page.answer().wait(4_000);
  page.event(page.link.start, page.hub - 4_000);
  assert.equal(hubNow(page.link.times!, page.time), page.hub);
});

// The hub compares its own answer with the same file.
const file = new URL('../../../crates/hub/tests/fixtures/devices.json', import.meta.url);
const all: components['schemas']['Devices'] = JSON.parse(readFileSync(file, 'utf8'));

test('nothing on the page looks alive an hour after the last event', () => {
  const shown = ({ link, time }: Page): string => {
    const now = link.times ? hubNow(link.times, time) : all.now_ms;
    const isKnown = freshness(link.times, time) !== 'gone';
    const cards = all.devices.map((device) => card(device, all, now, isKnown));
    return JSON.stringify([cards, totals(all, now, isKnown), rows('energy', all, now, isKnown)]);
  };
  const isAlive = /\d%|°C|rpm|"online"|"isAlert":true|"tone":"(normal|high)"|¢|\$|Wh|"first":\{/;
  const hidden = open();
  assert.match(shown(hidden), isAlive);
  hidden.send({ kind: 'hidden' });
  hidden.ms += HOUR;
  assert.doesNotMatch(shown(hidden.send({ kind: 'start' })), isAlive);
  assert.match(shown(hidden.answer()), isAlive);

  const closed = open();
  closed.send({ kind: 'closed', start: closed.link.start });
  assert.doesNotMatch(shown(closed.wait(HOUR)), isAlive);
});

test('the page follows every update of the hub, and never reloads for ever', () => {
  const page = (version: string): string => `<script type="module" src="/page.js?v=${version}"></script>`;
  assert.equal(newPage(page('aaa'), 'aaa', null), null);
  assert.equal(newPage(page('bbb'), 'aaa', null), 'bbb');
  // It has loaded itself again for this one, and still is not it.
  assert.equal(newPage(page('bbb'), 'aaa', 'bbb'), null);
  // The next update, and the one after that.
  assert.equal(newPage(page('ccc'), 'bbb', 'bbb'), 'ccc');
  assert.equal(newPage(page('bbb'), 'ccc', 'ccc'), 'bbb');
  // A page without a version is none of ours.
  assert.equal(newPage('<h1>Sign in to this network</h1>', 'aaa', null), null);
});
