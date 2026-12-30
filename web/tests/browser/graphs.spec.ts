import type { Locator, Page } from '@playwright/test';
import {
  alert, attic, desk, type Device, type Devices, extremes, flat, fleet, laptop, later, nobody, past, studio, unread,
} from './answers.ts';
import { expect, hide, test } from './fake.ts';
import {
  cardOf, cards, LINE, misplaced, note, part, resize, seconds, show, showWithClock, style, total, WIDTHS,
} from './look.ts';

const three = () => fleet(studio(), desk(), laptop());
const CPU = (value: number) => studio('Studio', ({ metrics }) => { metrics.cpu_usage.value = value; });
const key = (page: Page) => page.getByRole('button', { name: /^Chart/ });
const bar = (page: Page) => page.locator('.keys');
const caption = (page: Page, name: string) => part(page, name, '.cap i');
/** The points of each piece, as numbers: how many seconds from the left, and the height from the top. */
const pieces = (page: Page, name: string, kind = 'cpu') =>
  part(page, name, `.chart .${kind} polyline`).evaluateAll((all) => all.map((one) =>
    one.getAttribute('points')!.split(' ').map((point) => point.split(',').map(Number))));
/** The heights only. */
const heights = async (page: Page, name: string, kind?: string) =>
  (await pieces(page, name, kind)).map((piece) => piece.map(([, y]) => y));
/** A value in percent as a height. */
const y = (value: number) => Number((76 - value * 0.74).toFixed(1));

/** Lets the page work through the answers that it has got. */
const settle = (page: Page) => page.evaluate(() => new Promise((done) => { fetch('/icon.png').then(done); }));
/** One event each second. */
async function live(page: Page, send: (second: number) => void, number: number) {
  for (let second = 1; second <= number; second += 1) {
    await seconds(page, 1);
    send(second);
    await settle(page);
  }
}

test('the history and the stream make one line', async ({ page, hub }) => {
  hub.past = (device) => (device === 'Studio' ? past([[300, 10], [299, 20], [2, 30], [1.5, 40]], [[1, 50]]) : []);
  await show(page, hub, fleet(CPU(60), desk()));
  // The pieces of the history stay as they are, and the newest reading goes behind them.
  await expect.poll(() => pieces(page, 'Studio')).toEqual([
    [[0, y(10)], [1, y(20)], [298, y(30)], [298.5, y(40)]], [[298, y(50)], [299, y(50)]],
  ]);
  await expect(caption(page, 'Studio')).toHaveText('last 5 minutes');
  expect(hub.questions).toEqual(['Studio', 'Desk']);

  hub.send(later(fleet(CPU(70), desk()), 1_000));
  await expect.poll(() => pieces(page, 'Studio')).toEqual([
    [[0, y(20)], [297, y(30)], [297.5, y(40)]], [[298, y(50)], [299.4, y(70)]],
  ]);
  // The other machine has only its two events.
  expect(await pieces(page, 'Desk')).toHaveLength(1);
  expect(hub.questions).toEqual(['Studio', 'Desk']);
});

test('no line goes over a gap, and the page asks again 15 s later', async ({ page, hub }) => {
  await showWithClock(page, hub, fleet(CPU(10)));
  const all = hub.devices;
  /** Nothing new comes between the third and the last second. The age says so. */
  const send = (gap: number) => (second: number) => {
    const at = Math.min(second, 2) + (second >= 2 + gap ? second - 2 : 0);
    const [device] = fleet(CPU(10)).devices;
    device.metrics.cpu_usage.age_ms = 612 + (second - at) * 1_000;
    hub.send(later({ ...all, devices: [device] }, second * 1_000));
  };
  await live(page, send(5), 8);
  expect((await pieces(page, 'Studio')).map((piece) => piece.length)).toEqual([5]);
  await live(page, (second) => {
    const [device] = fleet(CPU(10)).devices;
    const stands = second < 6;
    device.metrics.cpu_usage.age_ms = 612 + (stands ? second * 1_000 : 0);
    hub.send(later({ ...all, devices: [device] }, 8_000 + second * 1_000));
  }, 6);
  expect((await pieces(page, 'Studio')).map((piece) => piece.length)).toEqual([5, 2]);
  // Once at the start.
  expect(hub.questions).toEqual(['Studio']);
  // And 15 s later. What the agent has sent late fills the gap.
  hub.past = () => past(Array.from({ length: 28 }, (_, index) => [28.6 - index, 20]));
  await live(page, (second) => hub.send(later(all, 14_000 + second * 1_000)), 1);
  await expect.poll(() => hub.questions).toEqual(['Studio', 'Studio']);
  await expect.poll(async () => (await pieces(page, 'Studio')).length).toBe(1);
  await live(page, (second) => hub.send(later(all, 15_000 + second * 1_000)), 30);
  // One more for the gap itself, and then none.
  expect(hub.questions).toEqual(['Studio', 'Studio', 'Studio']);
});

test('the page asks for one machine after the other, and again only after 15 s', async ({ page, hub }) => {
  const go: Record<string, () => void> = {};
  const waits = Object.fromEntries(['Studio', 'Desk', 'Laptop'].map((name) =>
    [name, new Promise<void>((done) => { go[name] = done; })]));
  hub.past = async (device) => { await waits[device]; return []; };
  await showWithClock(page, hub, three());
  const all = hub.devices;
  await expect.poll(() => hub.questions).toEqual(['Studio']);
  for (const expected of [['Studio', 'Desk'], ['Studio', 'Desk', 'Laptop']]) {
    await live(page, (second) => hub.send(later(all, second * 10)), 1);
    expect(hub.questions).toHaveLength(expected.length - 1);
    go[expected.at(-2)!]();
    await expect.poll(() => hub.questions).toEqual(expected);
  }
  go.Laptop();
  hub.past = () => [];
  await live(page, (second) => hub.send(later(all, 2_000 + second * 1_000)), 12);
  expect(hub.questions).toHaveLength(3);
  await live(page, (second) => hub.send(later(all, 14_000 + second * 1_000)), 1);
  await expect.poll(() => hub.questions).toHaveLength(6);
  await live(page, (second) => hub.send(later(all, 15_000 + second * 1_000)), 40);
  expect(hub.questions).toHaveLength(6);
});

test('the page does not ask each second for a machine that has been off for long', async ({ page, hub }) => {
  // The hub was away, and calls it stale for a minute.
  const off = (second: number) => studio('Studio', (device) => {
    device.state = 'stale';
    device.last_seen_ms = nobody().now_ms - 3_600_000;
    device.metrics.cpu_usage.age_ms = 3_600_000 + second * 1_000;
  });
  await showWithClock(page, hub, fleet(off(0)));
  await live(page, (second) => hub.send(later(fleet(off(second)), second * 1_000)), 40);
  expect(hub.questions).toEqual(['Studio', 'Studio']);
});

test('the line of the GPU has the history of the main GPU', async ({ page, hub }) => {
  const { gpus: [other], main_gpu } = desk();
  const usage = (gpu: string, value: number) => ({
    ...past([[3, value], [2, value]])[0], metric: 'busiest_engine_usage', gpu, sources: ['windows_pdh'],
  });
  hub.past = () => [usage(other.key, 10), usage(main_gpu!, 40)];
  await show(page, hub, fleet(desk('Desk', ({ gpus }) => { gpus[1].metrics.busiest_engine_usage.value = 50; })));
  await expect.poll(() => heights(page, 'Desk', 'gpu')).toEqual([[y(40), y(40), y(50)]]);
});

test('each event draws the graphs once, and without one they go on', async ({ page, hub }) => {
  await showWithClock(page, hub, fleet(CPU(10)));
  const all = hub.devices;
  await live(page, (second) => hub.send(later(all, second * 1_000)), 3);
  const before = await pieces(page, 'Studio');
  await seconds(page, 1);
  expect(await pieces(page, 'Studio')).toEqual(before);
  await seconds(page, 1);
  expect(await pieces(page, 'Studio')).toEqual(before.map((piece) => piece.map(([x, y]) => [x - 2, y])));
});

test('a history that never comes holds up nothing', async ({ page, hub }) => {
  hub.past = (device) => (device === 'Studio' ? new Promise(() => {}) : past([[20, 30], [19, 30]]));
  await showWithClock(page, hub, fleet(studio(), laptop()));
  const all = hub.devices;
  await live(page, (second) => hub.send(later(all, second * 1_000)), 9);
  expect(hub.questions).toEqual(['Studio']);
  // The line grows meanwhile.
  expect((await pieces(page, 'Studio'))[0]).toHaveLength(10);
  await live(page, (second) => hub.send(later(all, 9_000 + second * 1_000)), 2);
  await expect.poll(() => hub.questions).toEqual(['Studio', 'Laptop']);
  await expect.poll(async () => (await pieces(page, 'Laptop')).length).toBe(1);
  // The second question of each comes too, and then it is quiet.
  await live(page, (second) => hub.send(later(all, 11_000 + second * 1_000)), 45);
  expect(hub.questions).toEqual(['Studio', 'Laptop', 'Studio', 'Laptop']);
  expect((await pieces(page, 'Studio'))[0]).toHaveLength(57);
});

for (const [name, answer, text] of [
  ['400', 400, 'no graph'], ['404', 404, 'last 5 minutes'], ['500', 500, 'last 5 minutes'],
  ['no JSON', 'no JSON', 'last 5 minutes'], ['something else', '{"series":7}', 'last 5 minutes'],
] as const) {
  test(`the rest of the card works after an answer that is no history: ${name}`, async ({ page, hub }) => {
    hub.past = (device) => (device === 'Studio' ? answer : past([[2, 30], [1, 30]]));
    await show(page, hub, fleet(CPU(10), laptop()));
    await expect.poll(async () => (await pieces(page, 'Laptop')).length).toBe(1);
    await expect(caption(page, 'Studio')).toHaveText(text);
    hub.send(later(fleet(CPU(20), laptop()), 1_000));
    await expect(part(page, 'Studio', '.m').first()).toHaveText('CPU 20%', LINE);
    expect(await pieces(page, 'Studio')).toHaveLength(answer === 400 ? 0 : 1);
    await expect(part(page, 'Studio', '.cap')).toHaveText(`CPU GPU ${text}`, LINE);
    expect(hub.questions).toEqual(['Studio', 'Laptop']);
  });
}

test('an answer for an older start puts no old point back', async ({ page, hub }) => {
  let old: ((all: ReturnType<typeof past>) => void) | undefined;
  hub.past = () => new Promise((done) => { old = done; });
  await showWithClock(page, hub, fleet(CPU(10)));
  // The page has asked, and the hub has read the question.
  await expect.poll(() => old).toBeDefined();
  hub.past = () => past([[20, 40], [19, 40]]);
  await hide(page, true);
  await hide(page, false);
  await expect.poll(() => hub.questions).toHaveLength(2);
  await expect.poll(() => heights(page, 'Studio')).toEqual([[y(40), y(40)], [y(10), y(10)]]);
  old!(past([[50, 99], [49, 99]]));
  await settle(page);
  expect(await heights(page, 'Studio')).toEqual([[y(40), y(40)], [y(10), y(10)]]);
});

test('a page that was hidden for an hour has only the last 5 minutes', async ({ page, hub }) => {
  hub.past = () => past([[200, 40], [199, 40], [1, 40]]);
  await showWithClock(page, hub, fleet(CPU(10)));
  await expect.poll(() => heights(page, 'Studio')).toEqual([[y(40), y(40), y(40)]]);
  const all = hub.devices;
  await hide(page, true);
  await page.clock.fastForward(3_600_000);
  hub.devices = later(all, 3_600_000);
  let arrive: (() => void) | undefined;
  hub.past = () => new Promise((done) => { arrive = () => done(past([[100, 70], [99, 70]])); });
  await hide(page, false);
  await expect.poll(() => arrive).toBeDefined();
  expect(hub.questions).toHaveLength(2);
  expect(await heights(page, 'Studio')).toEqual([[y(10), y(10)]]);
  arrive!();
  await expect.poll(() => heights(page, 'Studio')).toEqual([[y(70), y(70)], [y(10), y(10)]]);
});

test('a hub that starts again keeps the line, and one with another clock begins a new one', async ({ page, hub }) => {
  hub.past = () => past([[20, 40], [19, 40]]);
  await showWithClock(page, hub, fleet(CPU(10)));
  await expect.poll(async () => (await pieces(page, 'Studio')).length).toBe(2);
  const all = hub.devices;
  // Its memory is empty, and the machine has not sent anything yet.
  hub.past = () => [];
  const waits = laptop('Studio', (device) => { device.state = 'stale'; });
  hub.drop();
  await expect.poll(() => hub.streams).toBe(0);
  hub.devices = later({ ...all, devices: [waits] }, 1_000);
  await seconds(page, 1);
  await expect.poll(() => hub.questions).toHaveLength(2);
  await settle(page);
  expect(await heights(page, 'Studio')).toEqual([[y(40), y(40)], [y(10), y(10)]]);
  // Somebody has set its clock.
  hub.drop();
  await expect.poll(() => hub.streams).toBe(0);
  hub.devices = later({ ...all, devices: [CPU(20)] }, 100_000);
  await seconds(page, 1);
  await expect.poll(() => hub.questions).toHaveLength(3);
  await expect.poll(() => heights(page, 'Studio')).toEqual([[y(20), y(20)]]);
});

test('a new machine gets its history at once, and one with another name keeps it', async ({ page, hub }) => {
  hub.past = () => past([[20, 40], [19, 40]]);
  await show(page, hub, fleet(CPU(10)));
  await expect.poll(() => hub.questions).toEqual(['Studio']);
  const named = CPU(10);
  named.name = 'Bench';
  hub.send(later(fleet(laptop(), named), 1_000));
  await expect.poll(() => hub.questions).toEqual(['Studio', 'Laptop']);
  await expect.poll(async () => (await pieces(page, 'Laptop')).length).toBe(1);
  expect((await pieces(page, 'Bench')).map((piece) => piece.length)).toEqual([2, 2]);
  // Gone, and back later. The time without it is a gap.
  hub.send(later(fleet(laptop()), 2_000));
  await expect(cards(page)).toHaveCount(1);
  hub.past = () => [];
  hub.send(later(fleet(CPU(10)), 9_000));
  await expect.poll(() => hub.questions).toEqual(['Studio', 'Laptop', 'Studio']);
  expect((await pieces(page, 'Studio')).map((piece) => piece.length)).toEqual([2]);
});

test('an answer that the page cannot read does not stop the stream', async ({ page, hub }) => {
  await show(page, hub, fleet(CPU(10)));
  const broken = fleet(studio('Studio', (device) => { (device as { metrics: unknown }).metrics = null; }));
  hub.send(later(broken, 1_000));
  await expect(page.getByRole('main')).toHaveText('This page does not fit the hub any more. Reload it.');
  await expect(key(page)).toHaveCount(0);
  hub.send(later(fleet(CPU(10)), 2_000));
  await expect(caption(page, 'Studio')).toHaveText('last 5 minutes');
});

test('the captions say when there is nothing', async ({ page, hub }) => {
  const now = nobody().now_ms;
  hub.past = (device) => (device === 'Laptop' ? past([[250, 10], [240, 10]]) : []);
  await showWithClock(page, hub, fleet(
    laptop('Laptop', (device) => { device.last_seen_ms = now - 240_000; }), attic(),
    laptop('Garage', (device) => { device.last_seen_ms = null; }),
    desk('Rack', (device) => { device.gpus = []; device.main_gpu = null; device.metrics.gpu_count.value = 0; }),
  ));
  await expect(part(page, 'Laptop', '.cap')).toHaveText(/^CPU\s*GPU\s*no data since \d\d:\d\d$/, LINE);
  await expect(caption(page, 'Attic')).toHaveText(/^no data since \d\d:\d\d$/);
  await expect(caption(page, 'Garage')).toHaveText('no data in the last 5 minutes');
  await expect(part(page, 'Rack', '.cap')).toHaveText(/^CPU\s*last 5 minutes$/, LINE);
  await expect(part(page, 'Laptop', '.chart')).toHaveRole('img');
  await expect(part(page, 'Laptop', '.chart'))
    .toHaveAccessibleName(/^Graph of the last 5 minutes: CPU between 10% and 10%, no data since \d\d:\d\d$/);
  await expect(part(page, 'Garage', '.chart')).toHaveAccessibleName('Graph: no data in the last 5 minutes');
  // The hub is silent. The line goes on to the left, and it ends at its last point.
  hub.answers = [null];
  await seconds(page, 60);
  await expect(caption(page, 'Rack')).toHaveText(/^no data since \d\d:\d\d$/);
  expect((await pieces(page, 'Rack')).at(-1)!.at(-1)![0]).toBeCloseTo(239.2, 1);
});

test('a key and a button change all graphs to the watts and back', async ({ page, hub }) => {
  hub.past = (device) => (device === 'Desk' ? flat('0000:01:00.0', 'windows_pdh', 140) : []);
  await show(page, hub, three());
  await expect.poll(async () => (await pieces(page, 'Desk', 'gpu')).length).toBeGreaterThan(0);
  const legends = page.locator('.card .cap span');
  const isUsage = () => expect(legends).toHaveText(['CPU', 'GPU', 'CPU', 'GPU', 'CPU', 'GPU']);
  const isPower = () => expect(legends).toHaveText(['Power, 0–20 W', 'Power, 0–150 W', 'Power']);
  await isUsage();
  await page.keyboard.press('c');
  await isPower();
  expect((await pieces(page, 'Desk', 'power'))[0][100][1]).toBe(Number((76 - (140 / 150) * 74).toFixed(1)));
  await expect(part(page, 'Desk', '.chart'))
    .toHaveAccessibleName(/^Graph of the last 5 minutes: Power between 140 W and/);
  await expect(key(page)).toHaveAccessibleName('Chart: show CPU and GPU');
  await key(page).click();
  await isUsage();
  await expect(key(page)).toHaveAccessibleName('Chart: show power');
  await page.keyboard.press('Shift+C');
  await isPower();
  // Another browser window begins with the same choice.
  await page.reload();
  await isPower();
  // It needs no request.
  expect(hub.questions).toEqual(['Studio', 'Desk', 'Laptop', 'Studio', 'Desk', 'Laptop']);
});

test('a copy and a letter that somebody types change no graph', async ({ page, hub }) => {
  await show(page, hub, three());
  const legend = page.locator('.card .cap span').first();
  await expect(legend).toHaveText('CPU');
  for (const held of ['Meta', 'Control', 'Alt']) await page.keyboard.press(`${held}+c`);
  await expect(legend).toHaveText('CPU');
  // The page has no field yet.
  await page.evaluate(() => { document.body.append(document.createElement('input')); });
  await page.locator('input').pressSequentially('cC');
  await expect(page.locator('input')).toHaveValue('cC');
  await expect(legend).toHaveText('CPU');
  await page.locator('input').blur();
  await page.keyboard.press('c');
  await expect(legend).toHaveText(/^Power/);
});

test('the key changes nothing behind an open sheet', async ({ page, hub }) => {
  await resize(page, 390);
  await show(page, hub, three());
  const legend = page.locator('.card .cap span').first();
  await total(page, 'power').click();
  await expect(note(page)).toBeVisible();
  await page.keyboard.press('c');
  await expect(legend).toHaveText('CPU');
  await page.keyboard.press('Escape');
  await expect(note(page)).toHaveCount(0);
  await page.keyboard.press('c');
  await expect(legend).toHaveText(/^Power/);
});

test('the frame of the focus is not cut off at the end of the page', async ({ page, hub }) => {
  await resize(page, 1360);
  await show(page, hub, three());
  // Tab leads to no button in Safari, unless somebody has switched that on.
  await key(page).focus();
  const found = await key(page).evaluate((one) => {
    const { outlineStyle, outlineOffset, outlineWidth } = getComputedStyle(one);
    const room = one.querySelector('b')!.getBoundingClientRect().left - one.getBoundingClientRect().left;
    return { outlineStyle, outside: parseFloat(outlineOffset) + parseFloat(outlineWidth), room: Math.round(room) };
  });
  expect(found).toEqual({ outlineStyle: 'solid', outside: 0, room: 7 });
  await page.keyboard.press('Enter');
  await expect(page.locator('.card .cap span').first()).toHaveText(/^Power/);
});

test('the key does nothing while there is no graph', async ({ page, hub }) => {
  await show(page, hub, nobody());
  await expect(key(page)).toHaveCount(0);
  await page.keyboard.press('c');
  await resize(page, 390);
  await expect(bar(page)).toBeHidden();
  hub.send(three());
  await expect(page.locator('.card .cap span').first()).toHaveText('CPU');
  await expect(key(page)).toBeVisible();
});

for (const [name, entry] of [['broken', '{"chart":'], ['strange', 'null'], ['blocked', null]] as const) {
  test(`the page works with a ${name} memory of the browser`, async ({ page, hub }) => {
    await page.addInitScript((entry) => {
      if (entry !== null) localStorage.setItem('t3th3r', entry);
      else Object.defineProperty(window, 'localStorage', { get() { throw new DOMException('no', 'SecurityError'); } });
    }, entry);
    await show(page, hub, three());
    await expect(page.locator('.card .cap span').first()).toHaveText('CPU');
    await page.keyboard.press('c');
    await expect(page.locator('.card .cap span').first()).toHaveText(/^Power/);
  });
}

test('nothing overlaps below a graph, also with the longest texts', async ({ page, hub }) => {
  const all = extremes();
  hub.past = (device) => (device.startsWith('Archive') ? flat('0000:01:00.0', 'windows_pdh', 4_250) : []);
  await show(page, hub, all);
  await expect.poll(() => hub.questions).toHaveLength(10);
  for (const legend of ['CPU', 'Power, 0–4,500 W']) {
    await expect(page.locator('.card .cap span').first()).toHaveText(legend);
    for (const width of WIDTHS) {
      await resize(page, width);
      expect(await page.evaluate(misplaced), `${legend} at ${width} px`).toEqual([]);
    }
    await page.keyboard.press('c');
  }
});

test('a graph has the same place and height in every state', async ({ page, hub }) => {
  const states: ((device: Device) => void)[] = [
    () => {},
    (device) => { device.state = 'stale'; },
    (device) => { device.state = 'paused'; },
    (device) => { device.state = 'offline'; },
    (device) => { device.state = 'offline'; device.last_seen_ms = null; device.facts.form_factor = null; },
    (device) => { device.problems = ['unsupported_version']; },
    unread,
  ];
  const names = ['refused', 'full', 'empty'];
  hub.past = (name) => (name === 'refused' ? 400 : name === 'full' ? flat('0000:01:00.0', 'windows_pdh', 90) : []);
  const all = [...states.map((state, index) => desk(`${index}`, state)), ...names.map((name) => desk(name))];
  await show(page, hub, alert(fleet(...all), '3'));
  await expect.poll(() => hub.questions).toHaveLength(10);
  const places = () => cards(page).evaluateAll((all) => all.map((one) => {
    const top = one.getBoundingClientRect().top;
    return ['.chart', '.cap', '.ai'].map((place) => {
      const box = one.querySelector(place)!.getBoundingClientRect();
      return [box.top - top, box.height];
    });
  }));
  for (const width of WIDTHS) {
    await resize(page, width);
    const found = [...await places(), ...await page.keyboard.press('c').then(places)];
    expect(new Set(found.map(String)).size, `${width} px: ${found}`).toBe(1);
    expect(found[0]![0]![1], `${width} px`).toBe(58);
    // On a part of a pixel, WebKit leaves out a thin line.
    expect(found[0]!.flat().filter((number) => number % 1 !== 0), `${width} px`).toEqual([]);
  }
});

test('a graph is drawn as in the accepted picture', async ({ page, hub }) => {
  await show(page, hub, fleet(desk()));
  // Two helping lines and the one at the bottom.
  const lines = part(page, 'Desk', '.chart path').evaluateAll((all) => all.map((one) =>
    [one.getAttribute('d'), getComputedStyle(one).stroke]));
  expect(await lines).toEqual([
    ['M0 2H300M0 39H300', 'rgba(255, 255, 255, 0.07)'], ['M0 76.5H300', 'rgba(255, 255, 255, 0.2)'],
  ]);
  const rules = (place: string, ...names: string[]) =>
    Promise.all(names.map((name) => style(part(page, 'Desk', `.chart ${place}`), name)));
  for (const kind of ['cpu', 'gpu', 'power']) {
    if (kind === 'power') await page.keyboard.press('c');
    // The picture is wider than its numbers, and the lines have the same width everywhere.
    expect(await rules(`.${kind} polyline`, 'stroke-width', 'vector-effect', 'fill'), kind)
      .toEqual(['1.7px', 'non-scaling-stroke', 'none']);
  }
  expect(await rules('.power polygon', 'fill', 'fill-opacity')).toEqual(['rgb(249, 213, 68)', '0.25']);
  await page.keyboard.press('c');
  expect(await rules('.cpu polygon', 'fill', 'fill-opacity')).toEqual(['rgb(112, 180, 69)', '0.22']);
  expect(await rules('path', 'vector-effect')).toEqual(['non-scaling-stroke']);
});

test('the lines have the colors of their fields, and are pale while nobody knows more', async ({ page, hub }) => {
  hub.past = (device) => (device === 'Laptop' ? past([[250, 10], [240, 10]]) : []);
  await showWithClock(page, hub, fleet(desk(), studio('Garage', (device) => { device.state = 'stale'; }), laptop()));
  await expect.poll(async () => (await pieces(page, 'Laptop')).length).toBe(1);
  const stroke = (name: string, kind: string) => style(part(page, name, `.chart .${kind} polyline`), 'stroke');
  expect(await stroke('Desk', 'cpu')).toBe('rgb(112, 180, 69)');
  expect(await stroke('Desk', 'gpu')).toBe('rgb(195, 157, 238)');
  expect(await style(part(page, 'Desk', '.cap .gpu b'), 'background-color')).toBe('rgb(195, 157, 238)');
  // Only the CPU has an area.
  await expect(part(page, 'Desk', '.chart polygon')).toHaveCount(1);
  const names = ['Desk', 'Garage', 'Laptop'];
  const pale = () => Promise.all(names.map((name) => style(part(page, name, '.chart'), 'opacity')));
  expect(await pale()).toEqual(['1', '0.45', '1']);
  await page.keyboard.press('c');
  expect(await stroke('Desk', 'power')).toBe('rgb(249, 213, 68)');
  hub.answers = [null];
  await seconds(page, 5);
  expect(await pale()).toEqual(['0.45', '0.45', '0.45']);
  await seconds(page, 55);
  await expect(page.locator('.card .on').first()).toHaveText('not known');
  expect(await pale()).toEqual(['0.45', '0.45', '0.45']);
});

test('a phone has a bar at its end, and the whole height is the button', async ({ page, hub }) => {
  await resize(page, 390);
  await show(page, hub, three());
  await expect(bar(page)).toHaveText(/^s Sort\s*c Chart\s*h Hide\s*t Theme\s*\?$/, LINE);
  const box = async (place: Locator) => (await place.boundingBox())!;
  await key(page).scrollIntoViewIfNeeded();
  const [all, button] = [await box(bar(page)), await box(key(page))];
  expect([all.height, all.width, button.height, button.y]).toEqual([52, 390, 52, all.y]);
  expect(button.width).toBeGreaterThanOrEqual(44);
  expect(all.y + all.height).toBeCloseTo(860, 0);
  await key(page).click();
  await expect(page.locator('.card .cap span').first()).toHaveText(/^Power/);
  // Also with only one machine, and on a small screen of a phone that lies on its side.
  await page.setViewportSize({ width: 678, height: 390 });
  await expect(bar(page)).toBeVisible();
});

test('the watts of a graph are those of the field above it', async ({ page, hub }) => {
  const watts = (value: number): Devices =>
    fleet(desk('Desk', ({ power }) => { power!.value = value; }), studio());
  await show(page, hub, watts(286));
  await page.keyboard.press('c');
  await expect(part(page, 'Desk', '.cap span')).toHaveText('Power, 0–300 W');
  await expect(part(page, 'Desk', '.power .n')).toContainText('286');
  hub.send(later(watts(301), 1_000));
  await expect(part(page, 'Desk', '.cap span')).toHaveText('Power, 0–400 W');
  expect((await pieces(page, 'Desk', 'power'))[0].map(([, height]) => height))
    .toEqual([286, 301].map((value) => Number((76 - (value / 400) * 74).toFixed(1))));
  await expect(total(page, 'power')).toBeVisible();
  await expect(cardOf(page, 'Studio')).toBeVisible();
});
