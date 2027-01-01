import type { Locator, Page } from '@playwright/test';
import {
  alert, attic, desk, type Devices, extremes, fleet, laptop, nobody, ollama, serve, served, studio, sums,
} from './answers.ts';
import { expect, test } from './fake.ts';
import {
  cardOf, cards, chip, edges, LINE, misplaced, note, part, resize, seconds, show, showWithClock, style, total, WIDTHS,
} from './look.ts';

const KINDS = ['machines', 'cores', 'gpu', 'memory', 'power', 'cost', 'energy', 'streams', 'alerts'];
const three = () => fleet(studio(), desk(), laptop());
const totals = (page: Page) => page.locator('.st');
const unpriced = (all: Devices): Devices => ({ ...all, price: null });
/** The sum of the watts, at the price of the frozen answer. */
const drawing = (all: Devices, watts: number): Devices =>
  sums(all, { power: { ...all.totals.power!, value: watts } });
/** Only one of the two machines that are online has watts. */
const half = (name: string, watts: number): Devices => {
  const all = fleet(...three().devices.map((one) => (one.name === name ? one : { ...one, power: null })));
  return sums(all, { power: { ...all.totals.power!, value: watts, machines: 1 } });
};
/** A Mac that is alone, and everything about it is measured. */
const quiet = (watts: number): Devices => {
  const all = fleet(studio(), desk('Desk', (device) => { device.state = 'offline'; device.power = null; }));
  const power = { ...all.totals.power!, value: watts, status: 'measured', machines: 1 };
  return sums(all, { power }, { machines: { online: 1, stale: 0, paused: 0, offline: 1 } });
};
/** The price is there and nobody measures. */
const unmeasured = (all: Devices): Devices => sums(all, { power: null, energy_today: null });
/** In one zone of the world, the day of the example begins at midnight. */
const TODAY = /^Energy today\s0\.5 kWh\sest\.\s11 cents est\. since \S+( \S+)?,\s?partly measured$/i;

/** A mouse rests on a total for longer than a note needs to open, and there is none. */
async function waits(page: Page, kind: string) {
  await total(page, kind).hover({ force: true });
  await page.waitForTimeout(400);
  await expect(note(page)).toHaveCount(0);
}

test('the row of totals has the sums, and the next event changes them', async ({ page, hub }) => {
  await resize(page, 1360);
  await show(page, hub, alert(three(), 'Studio', 'Desk'));
  await expect(totals(page)).toHaveText([
    'Machines online 2 of 3 1 paused, 1 offline', 'CPU cores 20', 'GPU 20 cores and 2 other GPUs',
    'Memory 88 GB RAM and VRAM', 'Power 204 W est. PCs: CPU and GPU only',
    'Cost 4.1 ¢/h est. $29 a month est. at this draw', TODAY, 'Active streams — no machine reports it',
    'Alerts 2 Studio is offline, 1 more',
  ], LINE);
  await expect(page.locator('.spend')).toHaveText('$0.11 est. today', LINE);
  expect(await style(total(page, 'alerts').locator('.big'), 'color')).toBe('rgb(249, 115, 22)');

  hub.send(drawing(three(), 225));
  await expect(total(page, 'power')).toHaveText('Power 225 W est. PCs: CPU and GPU only', LINE);
  await expect(total(page, 'cost')).toHaveText('Cost 4.5 ¢/h est. $32 a month est. at this draw', LINE);
  await expect(total(page, 'alerts')).toHaveText('Alerts 0', LINE);
  expect(await style(total(page, 'alerts').locator('.big'), 'color')).toBe('rgb(245, 245, 244)');
});

test('a phone has short names, the alerts first, and the lines that say what is missing', async ({ page, hub }) => {
  await resize(page, 390);
  const all = three();
  const { power, energy_today } = all.totals;
  const less = { power: { ...power!, machines: 1 }, energy_today: { ...energy_today!, machines: 2 } };
  await show(page, hub, sums(all, less));
  await expect(totals(page)).toHaveText([
    'Online 2 of 3', 'CPU cores 20', 'GPU 20 cores', 'Memory 88 GB', 'Power 204 W est. 1 of 2 machines',
    'Cost 4.1 ¢/h est. 1 of 2 machines', 'Energy today 0.5 kWh est. 2 of 3 machines, partly measured',
    'Streams — not reported', 'Alerts 0',
  ], LINE);
  const places = await totals(page).evaluateAll((all) => all.map((one) => {
    const { x, y } = one.getBoundingClientRect();
    return { kind: one.classList[1], x, y };
  }));
  const order = places.sort((a, b) => a.y - b.y || a.x - b.x).map(({ kind }) => kind);
  expect(order).toEqual(['alerts', ...KINDS.slice(0, -1)]);
});

test('without a price there is no amount, and with one but no watts it does not say so', async ({ page, hub }) => {
  await resize(page, 1360);
  await show(page, hub, unpriced(three()));
  await expect(total(page, 'cost')).toHaveText('Cost — no price for today', LINE);
  await expect(total(page, 'energy')).not.toContainText(/cent/);
  await expect(page.locator('.spend')).toHaveText('— today', LINE);
  await expect(part(page, 'Desk', '.power')).toHaveText('Power 186 W est. CPU and GPU', LINE);
  await resize(page, 390);
  await expect(total(page, 'cost')).toHaveText('Cost — no price', LINE);
  await expect(page.locator('.spend')).toBeHidden();
  await expect(chip(page)).toHaveText(/^Live\s\d\d:\d\d$/, LINE);

  hub.send(unmeasured(three()));
  await expect(total(page, 'cost')).toHaveText('Cost —', LINE);
  // Nobody would know what a dash alone means.
  await expect(page.locator('.spend')).toBeHidden();
  await expect(chip(page)).toHaveText(/^Live\s\d\d:\d\d$/, LINE);
  await resize(page, 1360);
  await expect(total(page, 'cost')).toHaveText('Cost — not measured', LINE);
  await expect(page.locator('.spend')).toHaveText('— today', LINE);
});

test('the head of a phone has the amount and the time as far as there is room', async ({ page, hub }) => {
  await showWithClock(page, hub, three());
  const time = page.locator('.state .at');
  const amount = page.locator('.spend');
  for (const [width, hasTime, hasAmount] of
    [[320, true, false], [389, true, false], [390, false, true], [429, false, true], [430, true, true],
      [813, true, true], [814, false, true]] as const) {
    await resize(page, width);
    await expect(time, `${width} px`).toBeVisible({ visible: hasTime });
    await expect(amount, `${width} px`).toBeVisible({ visible: hasAmount });
  }
  await resize(page, 430);
  await expect(amount).toHaveText('$0.11 est.', LINE);
  // Another word than "Live" needs the place.
  hub.answers = [null];
  await seconds(page, 5);
  await expect(chip(page)).toHaveText('Reconnecting');
  await expect(amount).toBeHidden();
  await resize(page, 1360);
  await expect(amount).toHaveText('$0.11 est. today', LINE);
});

test('the cents of a machine stand between its watts and what they cover', async ({ page, hub }) => {
  await show(page, hub, three());
  await expect(part(page, 'Desk', '.power')).toHaveText('Power 186 W est. 3.7 ¢/h est. CPU and GPU', LINE);
  await expect(part(page, 'Laptop', '.power')).toHaveText('Power —', LINE);
  const middle = async (place: Locator) => {
    const { y, height } = (await place.boundingBox())!;
    return y + height / 2;
  };
  for (const width of WIDTHS) {
    await resize(page, width);
    await expect(part(page, 'Desk', '.cost'), `${width} px`).toBeVisible({ visible: width >= 390 });
    if (width >= 390) {
      const percent = await middle(part(page, 'Desk', '.ram .s'));
      const line = await middle(part(page, 'Desk', '.power .s').last());
      expect(Math.abs(line - percent), `${width} px`).toBeLessThanOrEqual(1);
    }
  }
});

test('the totals turn gray after 5 s and are gone after 60 s', async ({ page, hub }) => {
  await resize(page, 1360);
  await showWithClock(page, hub, alert(three(), 'Studio'));
  const color = (place: string) => style(page.locator(place), 'color');
  const gray = 'rgb(168, 162, 158)';
  hub.answers = [null];
  await seconds(page, 4);
  expect(await color('.power .big')).toBe('rgb(245, 245, 244)');
  await seconds(page, 1);
  for (const place of ['.st.power .big', '.st.alerts .big', '.st.alerts .s', '.spend b']) {
    expect(await color(place), place).toBe(gray);
  }
  await expect(total(page, 'power')).toContainText('204');
  await seconds(page, 55);
  await expect(totals(page)).toHaveText([
    'Machines online — of 3', 'CPU cores —', 'GPU —', 'Memory —', 'Power —', 'Cost —', 'Energy today —',
    'Active streams —', 'Alerts — not known now',
  ], LINE);
  await expect(page.locator('.spend')).toHaveText('— today', LINE);
  // Nothing says "since" about a time that nobody knows, also not in the note.
  await total(page, 'power').click();
  await expect(note(page).locator('.row')).toHaveText(
    ['Studio — not known', 'Desk — not known', 'Laptop — not known'], LINE);
  await page.keyboard.press('Escape');
  // The machine can be back since then.
  await total(page, 'alerts').click();
  await expect(note(page).getByRole('heading')).toHaveText('Alerts');
  await expect(note(page).locator('.row')).toHaveCount(0);
  await expect(note(page)).toContainText('No news from the hub since');
});

test('before the first answer there are only dashes, and no note about them', async ({ page, hub }) => {
  hub.devices = three();
  let arrive!: (status: number) => void;
  hub.answers = [new Promise((done) => { arrive = done; })];
  await resize(page, 1360);
  await page.goto('/');
  await expect(chip(page)).toHaveText('Connecting');
  await expect(totals(page)).toHaveText([
    'Machines online —', 'CPU cores —', 'GPU —', 'Memory —', 'Power —', 'Cost —', 'Energy today —',
    'Active streams —', 'Alerts — not known now',
  ], LINE);
  await expect(total(page, 'power')).toBeDisabled();
  await expect(total(page, 'streams')).toBeDisabled();
  await waits(page, 'power');
  await expect(page.locator('.spend')).toHaveText('— today', LINE);
  // The connection has one already.
  await chip(page).click();
  await expect(note(page)).toContainText('Waiting for the first readings of the hub.');
  await page.keyboard.press('Escape');
  arrive(200);
  await expect(total(page, 'machines')).toContainText('2 of 3');
  await expect(total(page, 'power')).toBeEnabled();
});

test('without a machine there is nothing to add up', async ({ page, hub }) => {
  await resize(page, 1360);
  await show(page, hub, nobody());
  await expect(totals(page)).toHaveText([
    'Machines online 0 of 0', 'CPU cores —', 'GPU —', 'Memory —', 'Power —', 'Cost —',
    'Energy today —', 'Active streams — no machine reports it', 'Alerts 0',
  ], LINE);
  await expect(page.locator('.spend')).toHaveText('— today', LINE);
});

test('nine totals stand in one row, in two, or in three columns', async ({ page, hub }) => {
  await show(page, hub, three());
  const rows = () => totals(page).evaluateAll((all) =>
    new Set(all.map((one) => Math.round(one.getBoundingClientRect().top))).size);
  for (const width of WIDTHS) {
    await resize(page, width);
    expect(await rows(), `${width} px`).toBe(width >= 1360 ? 1 : width >= 814 ? 2 : 3);
  }
});

test('no total runs into another one, also with the longest values', async ({ page, hub }) => {
  test.slow();
  const all = extremes();
  await show(page, hub, all);
  await expect(page.locator('.spend')).toContainText('$123.45');
  await expect(total(page, 'cost')).toContainText('99.9');
  const high = drawing(all, 12_345);
  const states = [all, unpriced(all), unmeasured(all), high, unpriced(high), nobody()];
  for (const [index, state] of states.entries()) {
    hub.send(state);
    await expect(total(page, 'cost')).toContainText(index === 0 ? '99.9' : index === 3 ? '$2.47' : '—');
    await expect(cards(page)).toHaveCount(state.devices.length);
    for (const width of WIDTHS) {
      await resize(page, width);
      expect(await page.evaluate(misplaced), `state ${index} at ${width} px`).toEqual([]);
    }
  }
});

test('nothing overlaps with 0, 1, 3, 4 and 10 machines', async ({ page, hub }) => {
  test.slow();
  await show(page, hub, nobody());
  for (const number of [0, 1, 3, 4, 10]) {
    const kinds = [desk, studio, laptop, attic];
    const machines = Array.from({ length: number }, (_, index) => kinds[index % 4](`Rack ${index}`));
    hub.send(alert(fleet(...machines), ...machines.slice(0, 5).map(({ name }) => name)));
    await expect(cards(page)).toHaveCount(number);
    for (const width of WIDTHS) {
      await resize(page, width);
      expect(await page.evaluate(misplaced), `${number} machines at ${width} px`).toEqual([]);
    }
  }
});

test('nothing moves when a number gets another digit', async ({ page, hub }) => {
  test.slow();
  const some = (watts: number) => drawing(three(), watts);
  // 9.9 and 10.0 cents an hour, $9.94 and $10 a month.
  const pairs: [(watts: number) => Devices, number, number][] =
    [[some, 495, 500], [some, 69, 70], [some, 99.9, 100], [quiet, 9.8, 10.1], [quiet, 99.8, 100]];
  await show(page, hub, three());
  for (const width of WIDTHS) {
    await resize(page, width);
    for (const [of, ...pair] of pairs) {
      const places = [];
      for (const watts of pair) {
        hub.send(of(watts));
        await expect(total(page, 'power')).toContainText(`${watts}`);
        const { y } = (await cards(page).first().boundingBox())!;
        expect(y % 1, `${width} px`).toBe(0);
        places.push([y, ...await totals(page).evaluateAll((all) => all.map((one) => one.getBoundingClientRect().x))]);
      }
      expect(places[0], `${pair} W at ${width} px`).toEqual(places[1]);
    }
  }
});

test('nothing moves when a model loads, although the text below the streams is another one', async ({ page, hub }) => {
  const other = { 'no model loaded': served(serve(studio(), ollama())), 'no model server': served(serve(studio())),
    'no machine reports it': served(serve(studio(), ollama(['example-chat:8b']))) };
  await show(page, hub, other['no model loaded']);
  for (const width of [...WIDTHS, 1512, 1728, 1920]) {
    await resize(page, width);
    const places = [];
    for (const [text, all] of Object.entries(other)) {
      hub.send(all);
      await expect(total(page, 'streams').locator('.s')).toHaveText(text);
      places.push([await cards(page).first().evaluate((one) => one.getBoundingClientRect().y),
        ...await totals(page).evaluateAll((all) => all.map((one) => one.getBoundingClientRect().x))]);
    }
    expect(places[1], `${width} px`).toEqual(places[0]);
    expect(places[2], `${width} px`).toEqual(places[0]);
  }
});

test('a line below a total has at most two rows, and a row of nine keeps its height', async ({ page, hub }) => {
  test.slow();
  const all = three();
  const { energy_today: energy } = all.totals;
  const noDay = { energy_today: { ...energy!, machines: 2 } };
  // The alerts with the longest words.
  const [tight, down] = ['memory_pressure', 'server_down'].map((kind) => {
    const two = alert(fleet(studio(), desk('Windows PC'), laptop()), 'Windows PC', 'Studio');
    return { ...two, alerts: two.alerts.map((one) => ({ ...one, kind })) };
  });
  const states = [
    all, sums(all, noDay), half('Studio', 18.5), half('Desk', 186), sums(half('Desk', 186), noDay), tight, down,
    // The first minutes of a day.
    sums(all, { energy_today: { ...energy!, value: 10 } }),
  ];
  await show(page, hub, all);
  for (const width of WIDTHS.filter((width) => width >= 814)) {
    await resize(page, width);
    const tops = [];
    for (const [index, state] of states.entries()) {
      hub.send(state);
      const { power, energy_today } = state.totals;
      await expect(total(page, 'power')).toContainText(power!.value < 100 ? '18.5' : /186|204/);
      await expect(total(page, 'energy')).toContainText(energy_today!.value === 10 ? '10 Wh' : '0.5');
      await expect(total(page, 'energy')).toContainText(energy_today!.machines === 2 ? '2 of 3' : 'partly');
      const first = state === tight ? 'Memory tight on Windows PC' : state === down ? 'Models down on Windows PC' : /0/;
      await expect(total(page, 'alerts')).toContainText(first);
      const rows = await page.locator('.st .s').evaluateAll((all) =>
        all.map((one) => Math.round(one.getBoundingClientRect().height / parseFloat(getComputedStyle(one).lineHeight))));
      expect(Math.max(...rows), `state ${index} at ${width} px: ${rows}`).toBeLessThanOrEqual(2);
      tops.push((await cards(page).first().boundingBox())!.y);
    }
    if (width >= 1360) expect(new Set(tops).size, `${width} px: ${tops}`).toBe(1);
  }
});

test('a desktop has a bar at the bottom, with its keys and the connection', async ({ page, hub }) => {
  await resize(page, 1360);
  await showWithClock(page, hub, fleet(desk()));
  const bar = page.locator('.keys');
  const word = bar.locator('> span');
  await expect(bar).toHaveText(/^c Chart\s+t Theme\s+\? Explain\s+Live \d\d:\d\d$/, LINE);
  await expect(bar.getByRole('button')).toHaveCount(3);
  const height = await page.evaluate(() => (matchMedia('(pointer: coarse)').matches ? 52 : 34));
  // Below the last machine, or at the lower edge of a window that is higher than the page.
  for (const window of [2_400, 860]) {
    await page.setViewportSize({ width: 1360, height: window });
    const place = (await bar.boundingBox())!;
    const end = await page.evaluate(() => document.documentElement.scrollHeight);
    expect(place.y + place.height).toBeCloseTo(end, 0);
    expect([place.height, place.width]).toEqual([height, 1360]);
    expect(end === window).toBe(window === 2_400);
  }
  expect((await edges(bar.locator('b'))).left).toBeCloseTo(24, 0);
  expect((await edges(word)).right).toBeCloseTo(1336, 0);
  // The head of a phone has the word.
  await resize(page, 813);
  await expect(word).toBeHidden();
  await resize(page, 814);
  hub.answers = [null];
  await seconds(page, 5);
  await expect(word).toHaveText('Reconnecting');
  await seconds(page, 55);
  await expect(word).toHaveText('Hub unreachable');
  expect(await style(word, 'color')).toBe('rgb(249, 115, 22)');
  expect(await style(bar.getByRole('button'), 'color')).toBe('rgb(245, 245, 244)');
});

test('an answer that the page cannot read leaves no old total and no open note', async ({ page, hub }) => {
  await show(page, hub, three());
  await total(page, 'power').click();
  await expect(note(page)).toBeVisible();
  hub.send({ ...three(), totals: null as unknown as Devices['totals'] });
  await expect(page.getByText('This page does not fit the hub any more.')).toBeVisible();
  await expect(note(page)).toHaveCount(0);
  await expect(total(page, 'power')).toHaveText('Power —', LINE);
  await waits(page, 'power');
  hub.send(three());
  await expect(cardOf(page, 'Desk')).toBeVisible();
  await expect(note(page)).toHaveCount(0);
});
