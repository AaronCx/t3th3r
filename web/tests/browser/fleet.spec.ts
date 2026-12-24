import type { Locator, Page } from '@playwright/test';
import { alert, attic, desk, type Device, type Devices, extremes, fleet, laptop, nobody, studio, unread }
  from './answers.ts';
import { expect, type Fake, hide, test } from './fake.ts';

const DEVICES = 'GET /t3th3r/v1/devices';
const STREAM = 'GET /t3th3r/v1/stream';
const WIDTHS = [320, 360, 375, 390, 466, 669, 678, 813, 814, 951, 1215, 1216, 1360, 1440];
const LINE = { useInnerText: true, ignoreCase: true };

const cards = (page: Page) => page.getByRole('article');
const cardOf = (page: Page, name: string) =>
  cards(page).filter({ has: page.getByRole('heading', { name, exact: true }) });
/** A part of the card with this name. */
const part = (page: Page, name: string, place: string) => cardOf(page, name).locator(place);
const chip = (page: Page) => page.locator('.state');
const resize = (page: Page, width: number) => page.setViewportSize({ width, height: 860 });

/** Opens the page while its clock stands, so that nothing gets old. */
async function show(page: Page, hub: Fake, devices: Devices) {
  hub.devices = devices;
  await page.clock.setFixedTime(devices.now_ms);
  await page.goto('/');
  await expect(chip(page)).toContainText('Live');
}

/** Opens the page with a clock that only the test moves. */
async function showWithClock(page: Page, hub: Fake, devices: Devices) {
  hub.devices = devices;
  await page.clock.install({ time: devices.now_ms - 1_000 });
  await page.clock.pauseAt(devices.now_ms);
  await page.goto('/');
  await expect(chip(page)).toContainText('Live');
}

const seconds = (page: Page, number: number) => page.clock.runFor(number * 1_000);

const style = (place: Locator, name: string) =>
  place.first().evaluate((one, name) => getComputedStyle(one).getPropertyValue(name), name);
const edges = (place: Locator) => place.first().evaluate((one) => {
  const text = document.createRange();
  text.selectNodeContents(one);
  const { left, right } = text.getBoundingClientRect();
  return { left, right };
});

test('a card has the values of its machine, and the next event changes them', async ({ page, hub }) => {
  await show(page, hub, alert(fleet(studio(), desk(), laptop()), 'Studio'));
  await expect(cards(page)).toHaveCount(3);
  await expect(part(page, 'Desk', 'header p')).toHaveText('8 CPU cores, 1 graphics card with 8 GB, 32 GB', LINE);
  await expect(part(page, 'Desk', '.on')).toHaveText('online', LINE);
  await expect(part(page, 'Desk', '.m')).toHaveText([
    'CPU 93%', 'GPU 98%', 'Heat 65 °C graphics card',
    'RAM 16.0 of 32 GB 50%', 'VRAM 5.0 of 8 GB 62%', 'Power 186 W est. CPU and GPU',
  ], LINE);
  await expect(part(page, 'Desk', '.foot')).toHaveText('GPU fan 1,200 rpm Up 2 h 0 min', LINE);
  await expect(part(page, 'Desk', '.more')).toHaveText('GPU 0%', LINE);
  await expect(part(page, 'Desk', '.ai')).toHaveText('Active streams — Decode — Models loaded —', LINE);
  await expect(part(page, 'Desk', '.bottom')).toHaveText('Clock wrong by over a minute. The readings are right.');
  await expect(part(page, 'Laptop', '.bottom')).toHaveText('not there yet, needs your model servers');
  await expect(cardOf(page, 'Studio')).toHaveClass(/alert/);
  await expect(cardOf(page, 'Desk')).not.toHaveClass(/alert/);

  hub.send(fleet(studio(), desk('Desk', ({ metrics }) => { metrics.cpu_usage.value = 7.9; }), laptop()));
  await expect(part(page, 'Desk', '.m').first()).toHaveText('CPU 7%', LINE);
  await expect(cardOf(page, 'Studio')).not.toHaveClass(/alert/);
  await expect.poll(() => hub.asked).toEqual([DEVICES, STREAM]);
});

test('the bar is as long as the number', async ({ page, hub }) => {
  await show(page, hub, fleet(desk('Desk', ({ metrics }) => { metrics.cpu_usage.value = 25; })));
  const shares = await part(page, 'Desk', '.m .bar').evaluateAll((bars) => bars.map((bar) =>
    Math.round((bar.firstElementChild!.getBoundingClientRect().width / bar.getBoundingClientRect().width) * 1_000)));
  expect(shares).toEqual([250, 987, 500, 625]);
});

test('each state has its word and its sign', async ({ page, hub }) => {
  const now = nobody().now_ms;
  await show(page, hub, fleet(
    desk(),
    studio('Garage', (device) => { device.state = 'stale'; device.last_seen_ms = now - 22_000; }),
    laptop(),
    attic(),
    laptop('Bench', (device) => { device.problems = ['unsupported_version']; }),
    laptop('New', (device) => { device.state = 'stale'; }),
    studio('Later', (device) => { device.state = 'future_state'; }),
  ));
  await expect(page.locator('.on')).toHaveText(
    ['online', 'stale 22 s', 'offline', 'paused', 'update needed', 'waiting', 'future_state'], LINE);
  // A shape for each one, because not everybody sees the colors.
  const signs = await page.locator('.on svg').evaluateAll((all) =>
    all.map((sign) => new XMLSerializer().serializeToString(sign)));
  expect(new Set(signs).size).toBe(6);
  await expect(cardOf(page, 'Garage')).toHaveClass(/dim/);
  await expect(cardOf(page, 'Desk')).not.toHaveClass(/dim/);
  await expect(part(page, 'Laptop', '.foot')).toHaveText(/^Last seen .+Laptops may sleep, no alert$/);
  await expect(part(page, 'Attic', '.foot')).toHaveText(/^Paused since .+No alert in a pause$/);
  await expect(part(page, 'Bench', '.bottom')).toHaveText(/^Its agent does not fit this hub\./);
});

test('a name is text and never HTML', async ({ page, hub }) => {
  const name = '<img src=x onerror=alert(1)>';
  await show(page, hub, fleet(desk(name), studio(`<b>${name}</b> (2)`)));
  await expect(page.locator('h2')).toHaveText([name, `<b>${name}</b> (2)`]);
  await expect(page.locator('h2')).toHaveCount(2);
  await expect(page.locator('img, h2 b')).toHaveCount(0);
  await expect.poll(() => hub.asked).toEqual([DEVICES, STREAM]);
});

/** Texts that leave their place or run into another one, and a page that is too wide. */
function misplaced(): string[] {
  const { scrollWidth, clientWidth } = document.documentElement;
  const found = scrollWidth > clientWidth ? [`the page has ${scrollWidth} px`] : [];
  for (const box of document.querySelectorAll('.card, .top, .sub, .box')) {
    const { left, right, bottom } = box.getBoundingClientRect();
    const { paddingLeft, paddingRight } = getComputedStyle(box);
    const place = { left: left + parseFloat(paddingLeft) - 2, right: right - parseFloat(paddingRight) + 2, bottom };
    const all: { node: Node; text: string; left: number; right: number; top: number; bottom: number }[] = [];
    const nodes = document.createTreeWalker(box, NodeFilter.SHOW_TEXT);
    while (nodes.nextNode()) {
      const node = nodes.currentNode;
      const text = node.textContent!.trim();
      const range = document.createRange();
      range.selectNodeContents(node);
      for (const rect of range.getClientRects()) {
        let { left, right } = rect;
        // The part behind "…" is not there.
        for (let one = node.parentElement!; one !== box; one = one.parentElement!) {
          if (getComputedStyle(one).overflowX === 'visible') continue;
          const clip = one.getBoundingClientRect();
          [left, right] = [Math.max(left, clip.left), Math.min(right, clip.right)];
        }
        const [top, bottom] = [rect.top + 1, rect.bottom - 1];
        if (right - left > 1) all.push({ node, text, left, right, top, bottom });
      }
    }
    for (const [index, one] of all.entries()) {
      if (one.left < place.left || one.right > place.right || one.bottom > place.bottom) {
        found.push(`"${one.text}" leaves its place`);
      }
      for (const other of all.slice(index + 1)) {
        if (one.node !== other.node && one.left < other.right - 1 && other.left < one.right - 1
          && one.top < other.bottom && other.top < one.bottom) found.push(`"${one.text}" runs into "${other.text}"`);
      }
    }
  }
  return found;
}

test('nothing overlaps at any width, also with the longest values', async ({ page, hub }) => {
  await show(page, hub, extremes());
  await expect(cards(page)).toHaveCount(10);
  for (const width of WIDTHS) {
    await resize(page, width);
    expect(await page.evaluate(misplaced), `${width} px`).toEqual([]);
  }
});

test('a card has the same height in every state', async ({ page, hub }) => {
  const states: ((device: Device) => void)[] = [
    () => {},
    (device) => { device.state = 'stale'; },
    (device) => { device.state = 'paused'; },
    (device) => { device.state = 'offline'; },
    (device) => { device.state = 'offline'; device.last_seen_ms! -= 400 * 24 * 3_600_000; },
    (device) => { device.state = 'offline'; device.last_seen_ms = null; device.facts.form_factor = null; },
    (device) => { device.problems = ['unsupported_version']; },
    (device) => { device.problems = ['wrong_clock']; },
    unread,
    ({ power }) => { power!.value = 4_250; power!.status = 'estimated'; },
  ];
  const all = [studio, desk].flatMap((one, kind) => states.map((state, index) => one(`${kind} ${index}`, state)));
  await show(page, hub, alert(fleet(...all), '0 3', '1 4'));
  // Without this, the cards of a row are as high as the highest one.
  await page.locator('.cards').evaluate((grid) => { grid.style.alignItems = 'start'; });
  for (const width of WIDTHS) {
    await resize(page, width);
    const heights = await cards(page).evaluateAll((all) => all.map((one) => one.getBoundingClientRect().height));
    expect(new Set(heights.slice(0, 10)).size, `${width} px: ${heights}`).toBe(1);
    expect(new Set(heights.slice(10)).size, `${width} px: ${heights}`).toBe(1);
    // On a part of a pixel, WebKit leaves out the thin lines of the next card.
    expect(heights.filter((height) => height % 1 !== 0), `${width} px`).toEqual([]);
  }
});

test('estimated watts stay in one line, and only a long number makes them tight', async ({ page, hub }) => {
  const three = (watts: number) =>
    fleet(...['1', '2', '3'].map((name) => desk(name, ({ power }) => { power!.value = watts; })));
  const number = part(page, '1', '.power .n');
  const isOneLine = async () => (await number.boundingBox())!.height < 40;
  await show(page, hub, three(286));
  await expect(number).toHaveText('286 W est.', LINE);
  for (const width of WIDTHS.filter((width) => width >= 360)) {
    await resize(page, width);
    expect(await isOneLine(), `${width} px`).toBe(true);
    for (const [name, place] of [['letter-spacing', ' small'], ['column-gap', '']]) {
      expect(await style(part(page, '1', `.power .n${place}`), name), `${width} px`)
        .toBe(await style(part(page, '1', `.ram .n${place}`), name));
    }
  }
  hub.send(three(88));
  await expect(number).toHaveText('88.0 W est.', LINE);
  await resize(page, 1360);
  expect(await isOneLine()).toBe(true);
});

test('a size is not longer than its bar', async ({ page, hub }) => {
  await show(page, hub, fleet(...['1', '2', '3'].map((name) => studio(name, ({ metrics }) => {
    metrics.memory_total.value = 128 * 2 ** 30;
    metrics.memory_used.value = 99.4 * 2 ** 30;
  }))));
  await expect(part(page, '1', '.ram .n')).toHaveText('99.4 of 128 GB', LINE);
  for (const width of WIDTHS) {
    await resize(page, width);
    const bar = (await part(page, '1', '.ram .bar').boundingBox())!;
    expect((await edges(part(page, '1', '.ram .n'))).right, `${width} px`).toBeLessThan(bar.x + bar.width + 1);
  }
});

test('the uptime stands on the right, also without a fan', async ({ page, hub }) => {
  await show(page, hub, fleet(studio(), laptop()));
  await expect(part(page, 'Studio', '.foot')).toHaveText('Up 1 d 1 h', LINE);
  for (const width of [390, 814, 1360]) {
    await resize(page, width);
    for (const [name, side] of [['Studio', 'right'], ['Laptop', 'left']] as const) {
      const line = (await part(page, name, '.foot').boundingBox())!;
      const edge = side === 'left' ? line.x : line.x + line.width;
      expect((await edges(part(page, name, '.foot')))[side], `${name} at ${width} px`).toBeCloseTo(edge, 0);
    }
  }
});

test('the colors say what is high, missing or an alert', async ({ page, hub }) => {
  const away = (device: Device) => { device.state = 'offline'; };
  await show(page, hub, alert(fleet(desk(), studio('Garage', away), desk('Rack', away)), 'Garage'));
  const color = (name: string, place: string) => style(part(page, name, place), 'color');
  const [white, orange, gray] = ['rgb(245, 245, 244)', 'rgb(249, 115, 22)', 'rgb(168, 162, 158)'];
  expect(await color('Desk', '.cpu .n')).toBe(orange);
  expect(await color('Desk', '.gpu .n')).toBe(white);
  expect(await color('Desk', '.gpu .icon')).toBe('rgb(195, 157, 238)');
  expect(await color('Desk', '.more .icon')).toBe('rgb(195, 157, 238)');
  expect(await color('Rack', '.gpu .icon')).toBe(gray);
  expect(await color('Rack', '.more .icon')).toBe(gray);
  expect(await color('Garage', '.foot .high b')).toBe(orange);
  expect(await color('Desk', '.foot b')).toBe(white);
  expect(await style(cardOf(page, 'Garage'), 'border-top-color')).toBe(orange);
  expect(await style(cardOf(page, 'Rack'), 'border-top-color')).not.toBe(orange);
});

test('a stale machine has gray values, and a silent hub makes the state gray too', async ({ page, hub }) => {
  const now = nobody().now_ms;
  await showWithClock(page, hub, fleet(
    desk(), studio('Garage', (device) => { device.state = 'stale'; device.last_seen_ms = now - 22_000; })));
  const colors = async (name: string) => {
    const texts = ['.on', '.swap .n, .vram .n', '.power .s', '.foot b', '.n2'];
    const found = await Promise.all(texts.map((place) => style(part(page, name, place), 'color')));
    return [...found.map((color) => (color === 'rgb(168, 162, 158)' ? 'gray' : 'white')),
      await style(part(page, name, '.sign'), 'opacity'), await style(part(page, name, '.bar'), 'opacity')];
  };
  expect(await colors('Desk')).toEqual(['white', 'white', 'gray', 'white', 'white', '1', '1']);
  expect(await colors('Garage')).toEqual(['white', 'gray', 'gray', 'gray', 'gray', '1', '0.45']);
  await expect(part(page, 'Garage', '.on')).toHaveText('stale 22 s');
  // The age goes on without an event.
  await seconds(page, 3);
  await expect(part(page, 'Garage', '.on')).toHaveText('stale 25 s');
  hub.answers = [null];
  await seconds(page, 2);
  await expect(page.locator('.dim')).toHaveCount(2);
  for (const name of ['Desk', 'Garage']) {
    expect(await colors(name)).toEqual(['gray', 'gray', 'gray', 'gray', 'gray', '0.45', '0.45']);
  }
});

test('the number of columns follows the width and the machines', async ({ page, hub }) => {
  const columns = () => cards(page).evaluateAll((all) => new Set(all.map((one) => one.offsetLeft)).size);
  await show(page, hub, nobody());
  for (const [machines, ...expected] of [[1, 1, 1, 1], [2, 1, 2, 2], [3, 1, 2, 3], [4, 1, 2, 2], [10, 1, 2, 3]]) {
    hub.send(fleet(...Array.from({ length: machines }, (_, index) => desk(`${index}`))));
    await expect(cards(page)).toHaveCount(machines);
    const found = [];
    for (const width of [813, 814, 1215, 1216]) {
      await resize(page, width);
      found.push(await columns());
    }
    expect(found, `${machines} machines`).toEqual([expected[0], expected[1], expected[1], expected[2]]);
  }
});

test('a wide card shares its width between the three fields', async ({ page, hub }) => {
  await show(page, hub, fleet(desk()));
  const bar = async (width: number) => {
    await resize(page, width);
    return (await part(page, 'Desk', '.bar').first().boundingBox())!.width;
  };
  expect(await bar(1360)).toBeGreaterThan(400);
  expect(await bar(669)).toBeGreaterThan(190);
  expect(await bar(390)).toBe(114);
});

test('old values are dimmed after 5 s and gone after 60 s', async ({ page, hub }) => {
  await showWithClock(page, hub, alert(fleet(studio(), desk(), laptop()), 'Studio'));
  const height = async () => (await cardOf(page, 'Desk').boundingBox())!.height;
  const before = await height();
  hub.answers = [null];
  await seconds(page, 4);
  await expect(page.locator('.dim')).toHaveCount(0);
  await seconds(page, 1);
  await expect(page.locator('.dim')).toHaveCount(3);
  await expect(chip(page)).toHaveText('Reconnecting');
  await seconds(page, 54);
  await expect(part(page, 'Desk', '.m').first()).toHaveText('CPU 93%', LINE);
  await seconds(page, 1);
  await expect(chip(page)).toHaveText('Hub unreachable');
  await expect(page.locator('.on')).toHaveText(['not known', 'not known', 'not known']);
  await expect(part(page, 'Desk', '.m')).toHaveText(
    ['CPU —', 'GPU —', 'Heat —', 'RAM — of 32 GB', 'VRAM — of 8 GB', 'Power —'], LINE);
  await expect(page.locator('.alert, .dim')).toHaveCount(0);
  await expect(part(page, 'Desk', '.foot')).toHaveText(/^Last seen/);
  // The names and the hardware stay, and the card does not jump.
  await expect(part(page, 'Desk', 'header p')).toHaveText('8 CPU cores, 1 graphics card with 8 GB, 32 GB', LINE);
  expect(await height()).toBe(before);
});

test('a stream that ends or is silent is replaced by one new one', async ({ page, hub }) => {
  await showWithClock(page, hub, fleet(desk()));
  hub.drop();
  await expect.poll(() => hub.streams).toBe(0);
  await expect(chip(page)).toContainText('Live');
  await seconds(page, 1);
  await expect.poll(() => hub.streams).toBe(1);
  await expect.poll(() => hub.asked).toEqual([DEVICES, STREAM, DEVICES, STREAM]);
  // The page gives a silent one back.
  await seconds(page, 5);
  await expect.poll(() => hub.streams).toBe(0);
  await seconds(page, 1);
  await expect.poll(() => hub.streams).toBe(1);
  await expect(chip(page)).toContainText('Live');
});

test('after an error the page asks again by itself', async ({ page, hub }) => {
  hub.devices = fleet(desk());
  hub.answers = [500, 500, 200];
  await page.clock.install({ time: hub.devices.now_ms - 1_000 });
  await page.clock.pauseAt(hub.devices.now_ms);
  await page.goto('/');
  await expect(page.getByRole('main')).toHaveText('Waiting for the first readings of the hub.');
  await expect(chip(page)).toHaveText('Connecting');
  await expect(chip(page).locator('svg')).toHaveClass('sign unknown');
  await expect.poll(async () => {
    await seconds(page, 1);
    return hub.asked.length;
  }).toBe(4);
  await expect(chip(page)).toContainText('Live');
  await expect(cards(page)).toHaveCount(1);
  await expect.poll(() => hub.asked).toEqual([DEVICES, DEVICES, DEVICES, STREAM]);
});

test('a hub that is away for a moment is found again soon', async ({ page, hub }) => {
  hub.devices = fleet(desk());
  let questions = 0;
  await page.route('**/devices', (route) => {
    questions += 1;
    if (questions === 1) return route.abort('connectionrefused');
    // Another program at this address.
    return questions === 2 ? route.fulfill({ body: 'no JSON' }) : route.continue();
  });
  await page.clock.install({ time: hub.devices.now_ms - 1_000 });
  await page.clock.pauseAt(hub.devices.now_ms);
  await page.goto('/');
  let waited = 0;
  await expect.poll(async () => {
    await seconds(page, 1);
    waited += 1;
    return hub.streams;
  }, { intervals: [100] }).toBe(1);
  expect(questions).toBe(3);
  // A question that waits for its answer gives up after 10 s.
  expect(waited).toBeLessThanOrEqual(7);
});

test('an answer that the page cannot read leaves no old value', async ({ page, hub }) => {
  await show(page, hub, fleet(desk(), studio()));
  // A newer hub can have another format.
  hub.send(fleet(desk(), studio('Studio', (device) => { (device as { facts: unknown }).facts = null; })));
  await expect(page.getByRole('main')).toHaveText('This page does not fit the hub any more. Reload it.');
  await expect(cards(page)).toHaveCount(0);
  hub.send(fleet(desk()));
  await expect(cards(page)).toHaveCount(1);
});

test('a page that the hub has closed waits for a click', async ({ page, hub }) => {
  await showWithClock(page, hub, fleet(desk()));
  hub.close();
  await expect(chip(page)).toHaveText('Open elsewhere');
  await expect(page.locator('.told')).toHaveText('This page is open too many times. '
    + 'The hub has ended the oldest one, and that is this one. Go on here', LINE);
  await expect(cardOf(page, 'Desk')).not.toHaveClass(/dim/);
  // Another try would end the next page.
  await seconds(page, 60);
  await expect(page.locator('.on')).toHaveText('not known');
  await expect(chip(page)).toHaveText('Open elsewhere');
  await expect.poll(() => hub.asked).toEqual([DEVICES, STREAM]);
  await page.getByRole('button', { name: 'Go on here' }).click();
  await expect(chip(page)).toContainText('Live');
  await expect(page.locator('.told')).toHaveCount(0);
  await expect(page.locator('.on')).toHaveText('online');
  await expect.poll(() => hub.asked).toEqual([DEVICES, STREAM, DEVICES, STREAM]);
});

test('a hidden page has no stream, and shows no old value when it comes back', async ({ page, hub }) => {
  await showWithClock(page, hub, fleet(desk()));
  await hide(page, true);
  await expect.poll(() => hub.streams).toBe(0);
  await page.clock.fastForward(3_600_000);
  let arrive!: (status: number) => void;
  hub.answers = [new Promise((done) => { arrive = done; })];
  await hide(page, false);
  await expect(page.locator('.on')).toHaveText('not known');
  await expect(part(page, 'Desk', '.m').first()).toHaveText('CPU —', LINE);
  await expect(chip(page)).toHaveText('Reconnecting');
  arrive(200);
  await expect(page.locator('.on')).toHaveText('online');
  await expect.poll(() => hub.streams).toBe(1);
});

test('a page that comes back is asked for twice and starts once', async ({ page, hub }) => {
  await showWithClock(page, hub, fleet(desk()));
  const streams = () => hub.asked.filter((one) => one === STREAM).length;
  await page.evaluate(() => {
    for (const isHidden of [true, false]) {
      Object.defineProperty(document, 'hidden', { configurable: true, get: () => isHidden });
      document.dispatchEvent(new Event('visibilitychange'));
    }
    dispatchEvent(new PageTransitionEvent('pageshow', { persisted: true }));
  });
  // The clock stands, so no retry helps.
  await expect.poll(streams).toBe(2);
  await expect.poll(() => hub.streams).toBe(1);
  expect(streams()).toBe(2);
});

for (const status of [401, 200]) {
  test(`a late answer for an older start changes nothing: ${status}`, async ({ page, hub }) => {
    await showWithClock(page, hub, fleet(desk()));
    let arrive!: (status: number) => void;
    hub.answers = [new Promise((done) => { arrive = done; }), 200];
    await hide(page, true);
    await hide(page, false);
    await expect.poll(() => hub.answers).toHaveLength(1);
    await hide(page, true);
    await hide(page, false);
    await expect.poll(() => hub.streams).toBe(1);
    hub.devices = fleet(desk('Desk', ({ metrics }) => { metrics.cpu_usage.value = 11; }));
    arrive(status);
    // Time for the page to use the answer.
    await page.evaluate(() => new Promise((done) => { fetch('/icon.png').then(done); }));
    await expect(part(page, 'Desk', '.m').first()).toHaveText('CPU 93%', LINE);
    expect(hub.streams).toBe(1);
  });
}

test('a browser that the hub has thrown out can pair again', async ({ page, hub }) => {
  await showWithClock(page, hub, fleet(desk()));
  hub.answers = [401];
  hub.drop();
  await expect.poll(() => hub.streams).toBe(0);
  await seconds(page, 1);
  await expect(page.getByText('This browser is not paired.')).toBeVisible();
  await expect(cards(page)).toHaveCount(0);
  await seconds(page, 60);
  expect(hub.asked).toEqual([DEVICES, STREAM, DEVICES]);
});

test('a hub without a machine says how to pair one, and the first one appears by itself', async ({ page, hub }) => {
  await show(page, hub, nobody());
  await expect(page.getByRole('heading', { name: 'No machine yet' })).toBeVisible();
  await expect(page.locator('.cmd')).toHaveText(
    ['t3th3r hub pair', 't3th3r agent pair http://100.64.0.1:7433 WDJB-MJHT']);
  for (const width of WIDTHS) {
    await resize(page, width);
    expect(await page.evaluate(misplaced), `${width} px`).toEqual([]);
  }
  hub.send(fleet(desk()));
  await expect(cards(page)).toHaveCount(1);
  await expect(page.getByText('No machine yet')).toHaveCount(0);
});

test('the head has room for every word of the connection', async ({ page, hub }) => {
  await showWithClock(page, hub, fleet(desk()));
  const fits = async (word: string, sign: string) => {
    await expect(chip(page)).toHaveText(word);
    await expect(chip(page).locator('svg')).toHaveClass(`sign ${sign}`);
    for (const width of WIDTHS) {
      await resize(page, width);
      expect(await page.evaluate(misplaced), `${word} at ${width} px`).toEqual([]);
    }
  };
  await resize(page, 390);
  await expect(chip(page)).toHaveText(/^Live\s\d\d:\d\d$/, LINE);
  await resize(page, 1360);
  await expect(chip(page)).toHaveText('Live', LINE);
  await expect(chip(page).locator('svg')).toHaveClass('sign online');
  hub.close();
  await fits('Open elsewhere', 'paused');
  await resize(page, 390);
  const { height } = (await page.getByRole('button', { name: 'Go on here' }).boundingBox())!;
  expect(height).toBeGreaterThanOrEqual(44);
  hub.answers = [null];
  await page.getByRole('button', { name: 'Go on here' }).click();
  await seconds(page, 5);
  await fits('Reconnecting', 'stale');
  await seconds(page, 55);
  await fits('Hub unreachable', 'look');
});

test.describe('with a finger', () => {
  test.use({ hasTouch: true });
  test('the button is large enough at every width', async ({ page, hub }) => {
    await show(page, hub, fleet(desk()));
    hub.close();
    const button = page.getByRole('button', { name: 'Go on here' });
    await expect(button).toBeVisible();
    expect(await page.evaluate(() => matchMedia('(pointer: coarse)').matches)).toBe(true);
    for (const width of WIDTHS) {
      await resize(page, width);
      expect((await button.boundingBox())!.height, `${width} px`).toBeGreaterThanOrEqual(44);
      expect(await page.evaluate(misplaced), `${width} px`).toEqual([]);
    }
  });
});
