import type { Page } from '@playwright/test';
import { desk, fleet, laptop, later, studio } from './answers.ts';
import { expect, type Fake, hide, test } from './fake.ts';
import { cardOf, cards, chip, LINE, misplaced, note, resize, seconds, showWithClock, small, TAB, total, WIDTHS }
  from './look.ts';

const three = () => fleet(studio(), desk(), laptop());
const told = (page: Page) => page.locator('.told');
const again = (page: Page) => page.getByRole('button', { name: 'Try now' });
/** What a screen reader says by itself. */
const spoken = (page: Page) => page.getByRole('status');
/** Time for the page to do something by mistake. */
const moment = (page: Page) => page.evaluate(() => new Promise((done) => { fetch('/icon.png').then(done); }));

test.describe('a hub that does not answer', () => {
  test('the page counts down to the next try, and goes on by itself', async ({ page, hub }) => {
    await showWithClock(page, hub, three());
    hub.leave();
    await seconds(page, 59);
    await expect(chip(page)).toHaveText('Reconnecting');
    await expect(told(page)).toHaveCount(0);
    await seconds(page, 1);
    await expect(chip(page)).toHaveText('Hub unreachable');
    const text = /^No answer from the hub since \d\d:\d\d\.( Is Tailscale on\?)? Next try in (10|\d) s\.\s+Try now$/;
    await expect(told(page).locator('.next')).not.toHaveText('Trying now.');
    await expect(told(page)).toHaveText(text, LINE);
    // Each second has its number.
    const seen: string[] = [];
    for (let second = 0; second < 25; second += 1) {
      await seconds(page, 1);
      await expect(told(page).locator('.next')).not.toHaveText('Trying now.');
      seen.push((await told(page).locator('.next').textContent())!);
    }
    const round = Array.from({ length: 10 }, (_, index) => `Next try in ${10 - index} s.`);
    expect(seen.join(' ')).toContain([...round, ...round.slice(0, 5)].join(' '));
    // Right before a try. A longer jump of the clock would be a silence for a page that is live again.
    await expect.poll(async () => {
      await seconds(page, 1);
      return told(page).locator('.next').textContent();
    }, { intervals: [20] }).toBe('Next try in 1 s.');
    hub.back();
    await seconds(page, 1);
    await expect(chip(page)).toContainText('Live');
    await expect(told(page)).toHaveCount(0);
    await expect(page.locator('.card .on')).toHaveText(['online', 'online', 'offline']);
  });

  test('a click tries at once, and one more changes nothing', async ({ page, hub }) => {
    await showWithClock(page, hub, three());
    hub.leave();
    await seconds(page, 60);
    // Right after a try, so that the next one is far away.
    await expect.poll(async () => {
      await seconds(page, 1);
      return told(page).locator('.next').textContent();
    }, { intervals: [20] }).toBe('Next try in 9 s.');
    let arrive!: (status: number) => void;
    hub.answers = [new Promise((done) => { arrive = done; })];
    hub.back();
    hub.asked = [];
    await again(page).click();
    await expect(told(page).locator('.next')).toHaveText('Trying now.');
    // A second question would end the first one, and on a slow way there would never be an answer.
    await again(page).click();
    await expect.poll(() => hub.asked).toEqual(['GET /t3th3r/v1/devices']);
    arrive(200);
    await expect(chip(page)).toContainText('Live');
    await expect(told(page)).toHaveCount(0);
    expect(hub.asked).toEqual(['GET /t3th3r/v1/devices', 'GET /t3th3r/v1/stream']);
  });

  test('a hub that answers with an error is not a silent one', async ({ page, hub }) => {
    await resize(page, 390);
    await showWithClock(page, hub, three());
    hub.answers = Array.from({ length: 30 }, () => 500);
    hub.drop();
    await expect.poll(() => hub.streams).toBe(0);
    await seconds(page, 60);
    await expect(chip(page)).toHaveText('Hub unreachable');
    const text = /^The hub reports an error \(500\)\. Next try in (10|\d) s\.\s+Try now$/;
    // The clock of the page is faster here than the answers.
    await expect.poll(async () => {
      await seconds(page, 1);
      await moment(page);
      return told(page).innerText();
    }, { intervals: [20] }).toMatch(text);
    await expect(spoken(page)).toHaveText(
      'Hub unreachable. The hub reports an error (500). The page tries again by itself.');
    expect(await page.evaluate(misplaced)).toEqual([]);
    // Now it says nothing at all.
    hub.leave();
    hub.answers = [];
    await seconds(page, 11);
    await expect(told(page)).toContainText('No answer from the hub since');
    await expect(told(page)).toContainText('Is Tailscale on?');
  });

  test('a page that never heard the hub says it without a time', async ({ page, hub }) => {
    hub.devices = three();
    await page.clock.install({ time: hub.devices.now_ms - 1_000 });
    await page.clock.pauseAt(hub.devices.now_ms);
    hub.answers = [null];
    await page.goto('/');
    await seconds(page, 60);
    await expect(told(page)).toContainText('No answer from the hub yet.');
  });

  test('nothing moves while the page counts down, and nothing overlaps', async ({ page, hub }) => {
    test.slow();
    await showWithClock(page, hub, three());
    const places = () => page.locator('.stats, .card, .told, .told > *').evaluateAll((all) => all.map((one) => {
      const { x, y, width, height } = one.getBoundingClientRect();
      return [one.className, x, y, width, height];
    }));
    const top = async () => [
      (await page.locator('.stats').boundingBox())!.y, (await cards(page).first().boundingBox())!.y,
    ];
    const before = new Map<number, number[]>();
    for (const width of WIDTHS) {
      await resize(page, width);
      before.set(width, await top());
    }
    hub.leave();
    await seconds(page, 70);
    await expect(told(page)).toBeVisible();
    await page.mouse.move(5, 800);
    const all = new Map<number, unknown>();
    const texts = new Set<string>();
    for (let second = 0; second < 12; second += 1) {
      for (const width of WIDTHS) {
        await resize(page, width);
        const found = await places();
        expect(found, `${width} px`).toEqual(all.get(width) ?? found);
        all.set(width, found);
      }
      texts.add((await told(page).locator('.next').textContent())!);
      await seconds(page, 1);
      await moment(page);
    }
    expect(texts.size).toBeGreaterThanOrEqual(10);
    for (const width of WIDTHS) {
      await resize(page, width);
      expect(await page.evaluate(misplaced), `${width} px`).toEqual([]);
      // In the bar there is room for it. On a phone it is a box above everything.
      if (width >= 814) expect(await top(), `${width} px`).toEqual(before.get(width));
      else expect((await told(page).boundingBox())!.y).toBeLessThan((await total(page, 'alerts').boundingBox())!.y);
    }
    // "Is Tailscale on?" has a place only on a phone.
    await expect(told(page)).not.toContainText('Tailscale', { useInnerText: true });
    await resize(page, 390);
    await expect(told(page)).toContainText('Is Tailscale on?', { useInnerText: true });
  });

  test('the keyboard alone tries again, and the focus does not get lost', async ({ page, hub }) => {
    for (const width of [1360, 390]) {
      await resize(page, width);
      await showWithClock(page, hub, three());
      hub.leave();
      await seconds(page, 60);
      await chip(page).focus();
      for (let step = 0; step < 6 && !(await again(page).evaluate((one) => one === document.activeElement)); step += 1) {
        await page.keyboard.press(TAB);
      }
      await expect(again(page)).toBeFocused();
      hub.back();
      await page.keyboard.press('Enter');
      await expect(chip(page)).toContainText('Live');
      await expect(told(page)).toHaveCount(0);
      await expect(chip(page)).toBeFocused();
      expect(await chip(page).evaluate((one) => one.matches(':focus-visible'))).toBe(true);
    }
  });

  test('the frame of the focus lies on no text and not on the box', async ({ page, hub }) => {
    await resize(page, 390);
    await showWithClock(page, hub, three());
    hub.leave();
    await seconds(page, 60);
    await page.keyboard.press(TAB);
    await again(page).focus();
    const [box, text, frame, letters] = await told(page).evaluate((one) => {
      const button = one.querySelector('button')!;
      const { outlineOffset, outlineWidth, outlineStyle } = getComputedStyle(button);
      if (outlineStyle === 'none') throw new Error('There is no frame.');
      const letters = document.createRange();
      letters.selectNodeContents(button);
      const more = parseFloat(outlineOffset) + parseFloat(outlineWidth);
      return [one, one.querySelector('p')!, button, letters].map((part) => {
        const { left, right, top, bottom } = part.getBoundingClientRect();
        const by = part === button ? more : 0;
        return { left: left - by, right: right + by, top: top - by, bottom: bottom + by };
      });
    });
    expect(frame.top).toBeGreaterThanOrEqual(text.bottom);
    expect(frame.bottom).toBeLessThan(box.bottom - 1);
    expect(frame.left).toBeGreaterThan(box.left + 1);
    for (const room of [letters.left - frame.left, frame.right - letters.right]) expect(room).toBeGreaterThanOrEqual(5);
    // The words stand below each other.
    expect(letters.left).toBeCloseTo(text.left, 0);
  });

  test('a screen reader says each change once, and never the seconds', async ({ page, hub }) => {
    await page.addInitScript(() => {
      const said: string[] = [];
      Object.assign(window, { said });
      new MutationObserver(() => {
        const text = document.querySelector('[role=status]')?.textContent?.trim() ?? '';
        if (text !== said.at(-1)) said.push(text);
      }).observe(document, { subtree: true, childList: true, characterData: true });
    });
    await showWithClock(page, hub, three());
    hub.leave();
    await seconds(page, 90);
    await expect(spoken(page)).toHaveText(
      /^Hub unreachable\. No answer from the hub since \d\d:\d\d\. The page tries again by itself\.$/);
    const lively = '[role=status], [role=alert], [aria-live]';
    await expect(told(page).locator(lively)).toHaveCount(0);
    expect(await told(page).evaluate((one, lively) => one.closest(lively), lively)).toBeNull();
    // Nobody sees it.
    const box = (await spoken(page).boundingBox())!;
    expect([box.width, box.height]).toEqual([1, 1]);
    // Right after a try. A longer jump of the clock would be a silence for a page that is live again.
    await expect.poll(async () => {
      await seconds(page, 1);
      return told(page).locator('.next').textContent();
    }, { intervals: [20] }).toBe('Next try in 9 s.');
    hub.back();
    await again(page).click();
    await expect(spoken(page)).toHaveText('Live');
    hub.close();
    await expect(spoken(page)).toHaveText(/^This page is open too many times\./);
    const said = await page.evaluate(() => (window as unknown as { said: string[] }).said);
    expect(said.map((text) => text.split('.')[0]).filter((text) => text !== 'Connecting')).toEqual(
      ['', 'Live', 'Reconnecting', 'Hub unreachable', 'Live', 'This page is open too many times'].slice(said[0] ? 1 : 0));
  });

  test.describe('with a finger', () => {
    test.use({ hasTouch: true });
    test('the button is large enough at every width', async ({ page, hub }) => {
      await resize(page, 1360);
      await showWithClock(page, hub, three());
      const bar = async () => (await page.locator('.sub').boundingBox())!.height;
      const before = await bar();
      hub.leave();
      await seconds(page, 60);
      for (const width of WIDTHS) {
        await resize(page, width);
        expect(await page.locator('.told button').evaluateAll(small), `${width} px`).toEqual([]);
        expect(await page.evaluate(misplaced), `${width} px`).toEqual([]);
        if (width >= 814) expect(await bar(), `${width} px`).toBe(before);
      }
    });
  });
});

test.describe('an update of the hub', () => {
  /** How often the page has loaded, and how often it asked which page the hub has. */
  function count(page: Page) {
    const seen = { loads: 0, questions: 0 };
    page.on('request', (request) => {
      if (new URL(request.url()).pathname !== '/') return;
      if (request.isNavigationRequest()) seen.loads += 1;
      else seen.questions += 1;
    });
    return seen;
  }

  /** The clocks of the page and of the hub go on, and an event comes each second. */
  async function pass(page: Page, hub: Fake, number: number) {
    for (let second = 0; second < number; second += 1) {
      await seconds(page, 1);
      hub.send(later(hub.devices, 1_000));
      await moment(page);
    }
  }

  test('an open page follows each one, and loads itself again once for each', async ({ page, hub }) => {
    const seen = count(page);
    await showWithClock(page, hub, three());
    await expect.poll(() => seen).toEqual({ loads: 1, questions: 1 });
    for (const [index, version] of ['aaa', 'bbb'].entries()) {
      hub.version = version;
      hub.drop();
      await expect.poll(() => hub.streams).toBe(0);
      await seconds(page, 1);
      // Two of them in one minute. The page waits before the second one, but does not forget it.
      if (index > 0) {
        await expect.poll(() => hub.streams).toBe(1);
        await pass(page, hub, 57);
        expect(seen.loads).toBe(index + 1);
        await seconds(page, 3);
      }
      await expect.poll(() => seen.loads).toBe(index + 2);
      await expect(page.locator('script[type=module]')).toHaveAttribute('src', `/page.js?v=${version}`);
      await expect(chip(page)).toContainText('Live');
    }
    for (let round = 0; round < 3; round += 1) {
      const { questions } = seen;
      hub.drop();
      await expect.poll(() => hub.streams).toBe(0);
      await seconds(page, 1);
      await expect.poll(() => seen.questions).toBe(questions + 1);
      await moment(page);
    }
    expect(seen.loads).toBe(3);
  });

  test('the page stays where somebody reads it', async ({ page, hub }) => {
    const seen = count(page);
    await resize(page, 390);
    await showWithClock(page, hub, three());
    // The old page goes on for a moment after `reload`, and with a clock that stands still nobody would see it.
    await page.clock.resume();
    await page.evaluate(() => scrollTo(0, 900));
    hub.version = 'aaa';
    hub.drop();
    await expect.poll(() => seen.loads).toBe(2);
    await expect(chip(page)).toContainText('Live');
    await expect.poll(() => page.evaluate(() => scrollY)).toBe(900);
    // Only this time.
    expect(await page.evaluate(() => history.state)).toBeNull();
  });

  /** Something between the hub and the page keeps an old page: a load gives this one, and a question another. */
  const never = (page: Page) => page.route(({ pathname }) => pathname === '/', (route) =>
    (route.request().isNavigationRequest()
      ? route.continue()
      : route.fulfill({ contentType: 'text/html', body: '<script type="module" src="/page.js?v=zzz"></script>' })));

  test('a page that never fits loads itself again only once', async ({ page, hub }) => {
    const seen = count(page);
    await never(page);
    await showWithClock(page, hub, three());
    await expect.poll(() => seen.loads).toBe(2);
    for (let round = 0; round < 4; round += 1) {
      await expect(chip(page)).toContainText('Live');
      await expect.poll(() => hub.streams).toBe(1);
      hub.drop();
      await expect.poll(() => hub.streams).toBe(0);
      await seconds(page, 1);
      await expect.poll(() => hub.streams).toBe(1);
      await moment(page);
    }
    expect(seen.loads).toBe(2);
    expect(seen.questions).toBeGreaterThanOrEqual(5);
  });

  test('two versions in turn load the page only once a minute', async ({ page, hub }) => {
    const seen = count(page);
    await page.route(({ pathname }) => pathname === '/', (route) => {
      if (route.request().isNavigationRequest()) return route.continue();
      const version = seen.questions % 2 ? 'yyy' : 'zzz';
      return route.fulfill({ contentType: 'text/html', body: `<script src="/page.js?v=${version}"></script>` });
    });
    await showWithClock(page, hub, three());
    await expect.poll(() => seen.loads).toBe(2);
    await expect(chip(page)).toContainText('Live');
    await pass(page, hub, 57);
    expect(seen.loads).toBe(2);
    await seconds(page, 4);
    await expect.poll(() => seen.loads).toBe(3);
  });

  test('a browser that keeps nothing never loads the page again', async ({ page, hub }) => {
    const seen = count(page);
    await never(page);
    await page.addInitScript(() => {
      Object.defineProperty(window, 'sessionStorage', { get: () => { throw new DOMException('no', 'SecurityError'); } });
    });
    await showWithClock(page, hub, three());
    await expect.poll(() => seen.questions).toBe(1);
    await moment(page);
    expect(seen.loads).toBe(1);
    await expect(cards(page)).toHaveCount(3);
  });

  for (const [name, answer] of [
    ['an error', { status: 500, body: '<script src="/page.js?v=zzz"></script>' }],
    ['nothing', { body: '' }],
    ['another page', { body: '<h1>Sign in to this network</h1>' }],
    ['no answer', null],
  ] as const) {
    test(`${name} instead of the page changes nothing`, async ({ page, hub }) => {
      const seen = count(page);
      await page.route(({ pathname }) => pathname === '/', (route) => {
        if (route.request().isNavigationRequest()) return route.continue();
        return answer ? route.fulfill(answer) : route.abort();
      });
      await showWithClock(page, hub, three());
      await expect.poll(() => seen.questions).toBe(1);
      await moment(page);
      hub.send(later(three(), 1_000));
      await expect(chip(page)).toContainText('Live');
      expect(seen).toEqual({ loads: 1, questions: 1 });
    });
  }

  test('the question ends after 10 s and with its connection', async ({ page, hub }) => {
    const seen = count(page);
    const ended: string[] = [];
    page.on('requestfailed', (request) => { ended.push(new URL(request.url()).pathname); });
    const late: (() => Promise<void>)[] = [];
    await page.route(({ pathname }) => pathname === '/', (route) => {
      if (route.request().isNavigationRequest()) return route.continue();
      late.push(() => route.fulfill({ body: '<script src="/page.js?v=zzz"></script>' }).catch(() => {}));
    });
    const start = three();
    await showWithClock(page, hub, start);
    await expect.poll(() => late).toHaveLength(1);
    for (let second = 1; second <= 10; second += 1) {
      expect(ended).toEqual([]);
      await seconds(page, 1);
      hub.send(later(start, second * 1_000));
      await moment(page);
    }
    await expect.poll(() => ended).toEqual(['/']);
    await late[0]();
    // It asks only once, and the connection stays.
    await expect(chip(page)).toContainText('Live');
    expect(hub.streams).toBe(1);
    expect(seen.questions).toBe(1);

    hub.drop();
    await expect.poll(() => hub.streams).toBe(0);
    await seconds(page, 1);
    await expect.poll(() => late).toHaveLength(2);
    // Another connection begins before the answer.
    hub.drop();
    await expect.poll(() => ended).toHaveLength(2);
    await late[1]();
    await seconds(page, 1);
    await expect.poll(() => late).toHaveLength(3);
    await moment(page);
    expect(seen.loads).toBe(1);
    // The answer for this one counts.
    await late[2]();
    await expect.poll(() => seen.loads).toBe(2);
  });

  test('a note that somebody reads stays open, and the page loads itself again after it', async ({ page, hub }) => {
    const seen = count(page);
    await showWithClock(page, hub, three());
    await total(page, 'power').click();
    await expect(note(page)).toBeVisible();
    hub.version = 'aaa';
    hub.drop();
    await expect.poll(() => hub.streams).toBe(0);
    await seconds(page, 1);
    await expect.poll(() => seen.questions).toBe(2);
    await moment(page);
    await expect(note(page)).toBeVisible();
    expect(seen.loads).toBe(1);
    await page.keyboard.press('Escape');
    await expect.poll(() => seen.loads).toBe(2);
    await expect(chip(page)).toContainText('Live');
    await expect(note(page)).toHaveCount(0);
  });

  test('a page whose hub has gone does not load itself into nothing', async ({ page, hub }) => {
    const seen = count(page);
    await showWithClock(page, hub, three());
    await total(page, 'power').click();
    hub.version = 'aaa';
    hub.drop();
    await expect.poll(() => hub.streams).toBe(0);
    await seconds(page, 1);
    await expect.poll(() => seen.questions).toBe(2);
    await moment(page);
    hub.leave();
    await seconds(page, 7);
    await expect(chip(page)).toHaveText('Reconnecting');
    await page.keyboard.press('Escape');
    await expect(note(page)).toHaveCount(0);
    await moment(page);
    expect(seen.loads).toBe(1);
    // It is there again.
    hub.back();
    // Not in one go, or the new stream is silent for too long before its first state can come.
    await expect(async () => {
      await seconds(page, 1);
      expect(seen.loads).toBe(2);
    }).toPass({ timeout: 10_000 });
  });

  test('nobody loses a half typed code', async ({ page, hub }) => {
    const seen = count(page);
    await showWithClock(page, hub, three());
    hub.answers = [401, 401, 401];
    hub.version = 'aaa';
    hub.drop();
    await expect.poll(() => hub.streams).toBe(0);
    await seconds(page, 1);
    const field = page.getByRole('textbox');
    await field.pressSequentially('wdjbm');
    await seconds(page, 60);
    // The page asks again when somebody comes back to it, for example from the program with the code.
    for (const left of [1, 0]) {
      await hide(page, true);
      await hide(page, false);
      await expect.poll(() => hub.answers).toHaveLength(left);
    }
    await moment(page);
    await expect(field).toHaveValue('WDJB-M');
    await expect(field).toBeFocused();
    expect(seen.loads).toBe(1);
  });
});

/** Counts what the page has open. */
function watch() {
  const streams: EventSource[] = [];
  const timers = new Set<number>();
  const open = { questions: 0, listeners: 0 };
  Object.assign(window, {
    open: () => ({
      ...open, timers: timers.size, streams: streams.filter(({ readyState }) => readyState !== 2).length,
      elements: document.querySelectorAll('*').length,
    }),
    EventSource: class extends EventSource {
      constructor(address: string) {
        super(address);
        streams.push(this);
      }
    },
  });
  const { fetch, setTimeout, clearTimeout, setInterval } = window;
  window.fetch = async (...all) => {
    open.questions += 1;
    try {
      return await fetch(...all);
    } finally {
      open.questions -= 1;
    }
  };
  window.setTimeout = ((work: () => void, ms: number) => {
    const timer = setTimeout(() => {
      timers.delete(timer);
      work();
    }, ms);
    timers.add(timer);
    return timer;
  }) as typeof window.setTimeout;
  window.clearTimeout = (timer) => {
    timers.delete(timer!);
    clearTimeout(timer);
  };
  window.setInterval = ((work: () => void, ms: number) => {
    const timer = setInterval(work, ms);
    timers.add(timer);
    return timer;
  }) as typeof window.setInterval;
  for (const place of [window, document] as EventTarget[]) {
    const { addEventListener, removeEventListener } = place;
    place.addEventListener = (...all: Parameters<EventTarget['addEventListener']>) => {
      open.listeners += 1;
      addEventListener.apply(place, all);
    };
    place.removeEventListener = (...all: Parameters<EventTarget['removeEventListener']>) => {
      open.listeners -= 1;
      removeEventListener.apply(place, all);
    };
  }
}

test('a page that is open for days keeps nothing of its old connections', async ({ page, hub }) => {
  test.slow();
  const start = three();
  hub.devices = start;
  await page.clock.install({ time: start.now_ms - 1_000 });
  await page.clock.pauseAt(start.now_ms);
  await page.addInitScript(watch);
  await page.goto('/');
  let now = 0;
  /** The clock of the hub goes on too. Otherwise the page thinks that somebody has set it. */
  const pass = (number: number) => {
    now += number;
    hub.devices = later(start, now * 1_000);
    return seconds(page, number);
  };
  const ways = [
    async () => hub.drop(),
    async () => {
      hub.leave();
      await pass(7);
      hub.back();
    },
    async () => {
      await hide(page, true);
      await pass(30);
      await hide(page, false);
    },
    async () => {
      hub.close();
      await page.getByRole('button', { name: 'Go on here' }).click();
    },
    // The computer sleeps, and nobody tells the page.
    async () => {
      now += 8 * 3_600;
      hub.devices = later(start, now * 1_000);
      await page.clock.fastForward(8 * 3_600_000);
    },
    async () => {
      hub.leave();
      await pass(65);
      await again(page).click();
      hub.back();
    },
  ];
  const rounds = async (number: number) => {
    for (let round = 0; round < number; round += 1) {
      for (const way of ways) {
        await way();
        await expect.poll(async () => {
          await pass(1);
          hub.send();
          return `${hub.streams} ${await chip(page).textContent()}`;
        }, { intervals: [10] }).toMatch(/^1\s+Live/);
      }
    }
    // The last history comes 15 s after the first event.
    for (let second = 0; second < 17; second += 1) {
      await pass(1);
      hub.send();
      await moment(page);
    }
  };
  const open = async () => {
    // Svelte sets a timer without a delay at an event, and here it ends only when the clock moves.
    await page.clock.runFor(1);
    return page.evaluate(() => (window as unknown as { open: () => object }).open());
  };
  await rounds(1);
  // The timer is the tick of the page.
  await expect.poll(open).toMatchObject({ streams: 1, questions: 0, timers: 1 });
  const before = await open();
  await rounds(12);
  await expect.poll(open).toEqual(before);
  expect(hub.streams).toBe(1);
  await expect(cardOf(page, 'Desk').locator('.on')).toHaveText('online');
});
