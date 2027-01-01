// The table of the programs, and the details beside it, below it and in a dialog.
import type { Locator, Page } from '@playwright/test';
import { attic, desk, extremes, flat, fleet, laptop, later, list, studio, sums, type Device, type Devices }
  from './answers.ts';
import { expect, type Fake, hide, test } from './fake.ts';
import { cardOf, isBeside, LINE, misplaced, note, opened, resize, seconds, show, showWithClock, small, style, TAB,
  total, WIDTHS } from './look.ts';

const table = (page: Page) => page.locator('.programs');
const rows = (page: Page) => table(page).locator('[aria-selected].tr');
const row = (page: Page, name: string, machine = '') => rows(page).filter({ hasText: name }).filter({ hasText: machine });
/** The names in the table from top to bottom. */
const names = (page: Page) => table(page).locator('.what bdi');
const lines = (page: Page) => table(page).locator('p');
const tab = (page: Page, name: string) => page.getByRole('tab', { name });
const column = (page: Page, name: string) => page.getByRole('columnheader', { name });
const title = (page: Page) => opened(page).locator('legend');
/** The buttons in the bar. On a phone there is no choice of the columns. */
const inBar = (page: Page, ...all: RegExp[]) => expect(page.locator('.keys').getByRole('button'))
  .toHaveText([...all, ...page.viewportSize()!.width < 814 ? [] : [/Columns/], /Theme/, /Explain/]);
const head = (page: Page, name: string) => cardOf(page, name).getByRole('heading').getByRole('button');
/** What the details say about a program. */
const values = (page: Page) => opened(page).locator('.gauge .value');

const PC = [['model-server', 62.4, 5.2], ['Example Browser', 12.3, 3.1], ['node', 5.2, .4]] as const;
const MAC = [['Example Browser', 9.4, 4.1], ['python3', 6.1, 2.2], ['node', 2.2, 1.4]] as const;
const pc = (...all: (readonly [string, number, number])[]) => list(desk(), ...all.map(([...one]) => one));
const mac = (...all: (readonly [string, number, number])[]) => list(studio(), ...all.map(([...one]) => one));
/** A machine without a list, for this reason. */
const without = (reason: string) => (device: Device) => {
  device.programs = { status: 'unavailable', reason, source: 'windows_process_list', by_cpu: [], by_memory: [] };
};
/** One list of each kind, and a machine that is away. */
const three = () => fleet(mac(...MAC), pc(...PC), laptop());
/** The next event, some seconds later. Its number of cores shows that the page has it. */
async function next(page: Page, hub: Fake, all: Devices, after = 1) {
  await seconds(page, after);
  const { now_ms, totals } = hub.devices;
  const value = totals.cpu_cores!.value + 1;
  hub.send(sums(later({ ...all, now_ms }, after * 1_000), { cpu_cores: { ...totals.cpu_cores!, value } }));
  await expect(total(page, 'cores')).toContainText(`${value}`);
}
/** With a finger or on a narrow window, the details came in a dialog. */
async function closed(page: Page) {
  if (await note(page).count() > 0) await note(page).getByRole('button', { name: 'Close' }).click();
  await expect(note(page)).toHaveCount(0);
  await page.mouse.move(2, 2);
}

test('the table has the programs of all machines, and the details stand beside it or below', async ({ page, hub }) => {
  hub.past = (id) => (id === 'Desk' ? flat('0000:01:00.0', 'windows_pdh', 186) : []);
  await resize(page, 1360);
  await show(page, hub, three());
  await expect(table(page).getByRole('tab')).toHaveText(['All 6', 'Studio 3', 'Desk 3']);
  await expect(table(page)).toContainText('the largest, not all');
  await expect(page.getByRole('columnheader')).toHaveText(['Program', 'Machine', '▼ CPU', 'Memory'], LINE);
  await expect(column(page, 'CPU')).toHaveAttribute('aria-sort', 'descending');
  await expect(rows(page)).toHaveText([
    '▶ model-server Desk 62% 5.2 GB', 'Example Browser Desk 12% 3.1 GB', 'Example Browser Studio 9% 4.1 GB',
    'python3 Studio 6% 2.2 GB', 'node Desk 5% 0.4 GB', 'node Studio 2% 1.4 GB',
  ], LINE);
  await expect(lines(page)).toHaveText(
    ['On Studio only the programs of one account.', 'Laptop is offline, so it has no list.']);
  await expect(rows(page).first()).toHaveAttribute('aria-selected', 'true');
  expect(await style(rows(page), 'background-color')).toBe('rgb(29, 98, 201)');
  expect(await style(column(page, 'CPU').getByRole('button'), 'color')).toBe('rgb(143, 208, 98)');
  // The bars have the parts of the whole machine.
  const parts = await rows(page).nth(2).locator('.bar').evaluateAll((all) =>
    all.map((bar) => Math.round((bar.firstElementChild!.getBoundingClientRect().width * 100) / bar.clientWidth)));
  expect(parts).toEqual([9, 9]);
  // The CPU of the machine is the one of the same seconds.
  await expect(title(page)).toHaveText('model-server');
  await expect(values(page)).toHaveText(['62%', '5.2 of 16.0 GB'], LINE);
  await expect(opened(page)).toContainText('Middle part: everything else in use. Average of 5 s, read 3 s ago. '
    + 'GPU and VRAM are not measured per program.');
  await expect(opened(page)).toContainText('Desk, power 186 W est.');
  await expect(opened(page).locator('.line')).toHaveText(
    [/^Graphics card\s120 W\smeasured/, /^Processor\s65\.4 W\sestimate/, /^Page file\s0 GB\smeasured/], LINE);
  await expect(opened(page).getByRole('img', { name: /^Graph of the last 5 minutes: Power/ })).toBeVisible();
  const places = async () => {
    const [one, other] = [await table(page).boundingBox(), await page.locator('#details').boundingBox()];
    return { one: one!, other: other! };
  };
  const { one, other } = await places();
  expect(one.x).toBe(24);
  expect(other.x + other.width).toBeCloseTo(1336, 0);
  expect(other.y).toBe(one.y);
  expect(other.height).toBeCloseTo(one.height, 0);
  expect(one.width / other.width).toBeCloseTo(2, 1);
  for (const width of [1215, 900, 390]) {
    await resize(page, width);
    const { one, other } = await places();
    expect([other.x, other.width], `${width} px`).toEqual([one.x, one.width]);
    expect(other.y, `${width} px`).toBeGreaterThan(one.y + one.height);
  }
});

test('the CPU of the machine stands behind that of its program', async ({ page, hub }) => {
  hub.past = () => [{
    metric: 'cpu_usage', gpu: null, sources: ['windows_pdh'], unit: 'percent', status: 'measured',
    // Only those of the 5 s before the reading count.
    pieces: [Array.from({ length: 300 }, (_, index) => [index, index > 291 && index <= 297 ? 87 : 10])],
  }];
  await show(page, hub, fleet(pc(...PC), mac(...MAC)));
  await expect(values(page)).toHaveText(['62% of 87%', '5.2 of 16.0 GB'], LINE);
  const widths = await opened(page).locator('.gauge.cpu .bar b').evaluateAll((all) =>
    all.map((one) => one.getBoundingClientRect().width / one.parentElement!.clientWidth));
  for (const [index, part] of [.62, .25].entries()) expect(widths[index]).toBeCloseTo(part, 1);
  await row(page, 'Example Browser', 'Studio').click();
  await expect(values(page)).toHaveText(['9% of 87%', '4.1 GB'], LINE);
  await expect(opened(page)).toContainText('Middle part of the CPU: everything else in use.');
  await expect(opened(page)).toContainText('Memory includes what is compressed or on the disk.');
  await expect(opened(page)).toContainText('Studio, power 18.5 W');
  await expect(opened(page).locator('.line').last()).toHaveText(/^Swap\s0 GB\smeasured/, LINE);
});

test('a program with more than the whole has one color and no whole', async ({ page, hub }) => {
  hub.past = (id) => flat('0000:01:00.0', 'windows_pdh', id === 'Desk' ? 186 : 18);
  // The Mac uses 30 of 48 GB, and the PC 16 of 32 GB. Both have a CPU usage of 50%.
  await show(page, hub, fleet(pc(['large', 90, 17]), mac(['huge', 80, 60])));
  for (const [name, texts, width] of [['large', ['90%', '17.0 GB'], 53], ['huge', ['80%', '60.0 GB'], 100]] as const) {
    await row(page, name).click();
    await expect(title(page)).toHaveText(name);
    await expect(values(page)).toHaveText([...texts]);
    await expect(opened(page)).not.toContainText('Middle part');
    const bar = opened(page).locator('.gauge.ram .bar');
    await expect(bar.locator('b')).toHaveCount(1);
    expect(await bar.evaluate((one) =>
      Math.round((one.firstElementChild!.getBoundingClientRect().width * 100) / one.clientWidth))).toBe(width);
    await page.keyboard.press('Escape');
  }
});

test('a head of the table and a key sort it, and the browser remembers that', async ({ page, hub }) => {
  await show(page, hub, three());
  const byCpu = ['model-server', 'Example Browser', 'Example Browser', 'python3', 'node', 'node'];
  const byMemory = ['model-server', 'Example Browser', 'Example Browser', 'python3', 'node', 'node'];
  const byName = ['Example Browser', 'Example Browser', 'model-server', 'node', 'node', 'python3'];
  await expect(names(page)).toHaveText(byCpu);
  const key = page.locator('.keys').getByRole('button', { name: /^Sort/ });
  await expect(key).toHaveAccessibleName('Sort: by memory');
  await column(page, 'Memory').getByRole('button').click();
  await expect(names(page)).toHaveText(byMemory);
  await expect(rows(page).nth(1)).toContainText('Studio');
  await expect(column(page, 'Memory')).toHaveAttribute('aria-sort', 'descending');
  await expect(column(page, 'CPU')).not.toHaveAttribute('aria-sort');
  await page.keyboard.press('s');
  await expect(names(page)).toHaveText(byName);
  await expect(column(page, 'Program')).toHaveAttribute('aria-sort', 'ascending');
  // The choice goes with its program.
  await expect(row(page, 'model-server')).toHaveAttribute('aria-selected', 'true');
  await page.reload();
  await expect(names(page)).toHaveText(byName);
  await key.click();
  await expect(names(page)).toHaveText(byCpu);
  await expect(rows(page).nth(1)).toContainText('Desk');
});

test('the note on the memory says what the sizes are', async ({ page, hub }) => {
  await showWithClock(page, hub, three());
  const button = column(page, 'Memory').getByRole('button');
  const says = async () => {
    await expect(note(page)).toHaveAccessibleName('Memory of a program');
    await expect(note(page)).toContainText('do not have to add up to the RAM in use');
  };
  if (await isBeside(page)) {
    await button.hover();
    await seconds(page, 1);
    await says();
    await page.mouse.move(5, 5);
    await seconds(page, 1);
    await expect(note(page)).toHaveCount(0);
  }
  // The first one sorts, and nothing covers the numbers then: with a mouse that has just come, and with one that
  // waited until the note was there.
  for (const wait of [.1, 1]) {
    await column(page, 'CPU').getByRole('button').click();
    await seconds(page, 1);
    if (await isBeside(page)) await button.hover();
    await seconds(page, wait);
    await button.click();
    await seconds(page, 1);
    await expect(column(page, 'Memory')).toHaveAttribute('aria-sort', 'descending');
    await expect(note(page)).toHaveCount(0);
  }
  await button.click();
  await says();
  expect(await page.evaluate(misplaced)).toEqual([]);
  await page.keyboard.press('Escape');
  await expect(note(page)).toHaveCount(0);
  await expect(column(page, 'Memory')).toHaveAttribute('aria-sort', 'descending');
});

test('each machine with a list has a tab', async ({ page, hub }) => {
  await show(page, hub, three());
  await tab(page, 'Studio').click();
  await expect(tab(page, 'Studio')).toHaveAttribute('aria-selected', 'true');
  await expect(names(page)).toHaveText(['Example Browser', 'python3', 'node']);
  await expect(lines(page)).toHaveText(['On Studio only the programs of one account.']);
  await expect(lines(page)).toHaveCSS('color', 'rgb(168, 162, 158)');
  // Nobody has chosen a program, so the details have the first one of this tab.
  await expect(page.locator('.tr.sel')).toHaveText('▶ Example Browser Studio 9% 4.1 GB', LINE);
  await expect(title(page)).toHaveText('Example Browser');
  await expect(opened(page).locator('h3').first()).toHaveText('Studio');
  const key = page.locator('.keys').getByRole('button', { name: /^Machine/ });
  await expect(key).toHaveAccessibleName('Machine: show the programs of Desk');
  await page.keyboard.press('m');
  await expect(names(page)).toHaveText(['model-server', 'Example Browser', 'node']);
  await expect(page.locator('.tr.sel')).toContainText('model-server');
  await key.click();
  await expect(tab(page, 'All')).toHaveAttribute('aria-selected', 'true');
  await expect(rows(page)).toHaveCount(6);
  // This one is a choice, so it stays.
  await row(page, 'node', 'Desk').click();
  await closed(page);
  await tab(page, 'Studio').click();
  await expect(rows(page)).toHaveCount(3);
  await expect(page.locator('.tr.sel')).toHaveCount(0);
  await expect(title(page)).toHaveText('node');
  await expect(opened(page).locator('h3').first()).toHaveText('Desk');
  // This machine stops to send, and somebody looks at it.
  await tab(page, 'Desk').click();
  hub.send(fleet(mac(...MAC), desk(), laptop()));
  await expect(lines(page)).toHaveText(['Desk does not send its programs. Somebody has switched that off there.']);
  await expect(tab(page, 'Desk')).toHaveText('Desk');
  await expect(rows(page)).toHaveCount(0);
  // Now it is all that the table has to say.
  await expect(lines(page)).toHaveCSS('color', 'rgb(245, 245, 244)');
});

test('one machine with a list and two without', async ({ page, hub }) => {
  await show(page, hub, fleet(pc(...PC), studio('Studio', (device) => { device.programs = null; }), laptop()));
  // There is nothing to choose.
  await expect(page.getByRole('tab')).toHaveCount(0);
  await inBar(page, /Sort/, /Chart/, /Hide/);
  await expect(rows(page)).toHaveCount(3);
  await expect(lines(page)).toHaveText(
    ['The agent of Studio is older or cannot do this.', 'Laptop is offline, so it has no list.']);
  await expect(title(page)).toHaveText('model-server');
  // The tabs come with the second list, and the rows stay where they are.
  const first = async () => await topOf(rows(page).first()) - await topOf(table(page));
  const before: number[] = [];
  for (const width of [390, 700, 1360]) {
    await resize(page, width);
    before.push(await first());
  }
  hub.send(three());
  await expect(page.getByRole('tab')).toHaveCount(3);
  for (const [index, width] of [390, 700, 1360].entries()) {
    await resize(page, width);
    expect(await first(), `${width} px`).toBeCloseTo(before[index]!, 0);
  }
});

test('every reason has its words', async ({ page, hub }) => {
  await show(page, hub, fleet(desk('A', without('no_window')), desk('B', without('read_failed')),
    desk('C', without('<b>new_reason')), list(desk('D')), desk('E', without('switched_off')), laptop('F'), attic('G'),
    desk('H', (device) => { device.programs = null; }), desk('I', without('switched_off'))));
  await expect(lines(page)).toHaveText([
    'A: The first list comes in a few seconds.', 'B: The system did not give the list.', 'C: <b>new_reason.',
    'D: No program in the list.', 'E and I do not send their programs. Somebody has switched that off there.',
    'F is offline, so it has no list.', 'G is paused, so it has no list.',
    'The agent of H is older or cannot do this.',
  ]);
  await expect(rows(page)).toHaveCount(0);
  // Without a program these are the details of the first machine, and no key sorts or hides anything.
  await expect(title(page)).toHaveText('A');
  await expect(page.getByRole('button', { name: 'Back to the programs' })).toHaveCount(0);
  await inBar(page, /Chart/);
  for (const width of WIDTHS) {
    await resize(page, width);
    expect(await page.evaluate(misplaced), `${width} px`).toEqual([]);
  }
  hub.send(fleet(desk('H', (device) => { device.programs = null; }), laptop('F')));
  await expect(lines(page)).toHaveText(['No machine sends its programs yet.']);
});

test('from four machines on the table begins with 12 rows', async ({ page, hub }) => {
  const some = (name: string, start: number, length = 5) => list(desk(name), ...Array.from({ length }, (_, index) =>
    [`${name} ${index}`, start - index * 4, 1] as [string, number, number]));
  const all = ['A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J'].map((name, index) => some(name, 60 + index));
  await showWithClock(page, hub, fleet(...all.slice(0, 3)));
  await expect(rows(page)).toHaveCount(15);
  // After 5 s without an event the page looks for another stream.
  for (const after of [2, 3]) await next(page, hub, fleet(...all.slice(0, 4)), after);
  await expect(rows(page)).toHaveCount(12);
  const more = table(page).getByRole('button', { name: /show all|first ones/ });
  await expect(more).toHaveText('8 more programs, show all');
  for (const after of [2, 3]) await next(page, hub, fleet(...all), after);
  await expect(more).toHaveText('38 more programs, show all');
  await expect(tab(page, 'All')).toHaveText('All 50');
  await more.click();
  await expect(rows(page)).toHaveCount(50);
  await expect(more).toHaveText('Show only the first ones');
  await tab(page, 'J').click();
  await expect(rows(page)).toHaveCount(5);
  await expect(more).toHaveCount(0);
  await tab(page, 'All').click();
  await more.click();
  await expect(rows(page)).toHaveCount(12);
  await page.mouse.move(2, 2);
  const few = [some('A', 60, 4), ...['B', 'C', 'D'].map((name) => some(name, 50, 3))];
  for (let event = 0; event < 3; event += 1) await next(page, hub, fleet(...few), 3);
  await expect(more).toHaveText('1 more program, show all');
});

// The numbers of the last list become the first ones.
const turned = () => fleet(mac(['node', 40, 1.4], ['python3', 30, 2.2], ['Example Browser', 1, 4.1]),
  pc(['node', 70, .4], ['Example Browser', 12, 3.1], ['model-server', .5, 5.2]), laptop());
const FIRST = ['model-server', 'Example Browser', 'Example Browser', 'python3', 'node', 'node'];
const THEN = ['node', 'node', 'python3', 'Example Browser', 'Example Browser', 'model-server'];

test('a new order comes only each 5 s, and the numbers at once', async ({ page, hub }) => {
  await showWithClock(page, hub, three());
  await expect(names(page)).toHaveText(FIRST);
  await next(page, hub, turned());
  await expect(rows(page).first()).toHaveText('▶ model-server Desk <1% 5.2 GB', LINE);
  await expect(names(page)).toHaveText(FIRST);
  for (let second = 0; second < 3; second += 1) await next(page, hub, turned());
  await expect(names(page)).toHaveText(FIRST);
  await next(page, hub, turned());
  await expect(names(page)).toHaveText(THEN);
  await expect(row(page, 'model-server')).toHaveAttribute('aria-selected', 'true');
  await expect(title(page)).toHaveText('model-server');
});

test('a click during a new order takes the row under the pointer', async ({ page, hub }) => {
  await showWithClock(page, hub, three());
  const button = rows(page).nth(3);
  await expect(button).toContainText('python3');
  await button.scrollIntoViewIfNeeded();
  const { x, y, width, height } = (await button.boundingBox())!;
  await page.mouse.move(x + width / 2, y + height / 2);
  await page.mouse.down();
  // The new order is due since a long time.
  for (let event = 0; event < 3; event += 1) await next(page, hub, turned(), 4);
  await expect(rows(page).first()).toContainText('<1%');
  await expect(names(page)).toHaveText(FIRST);
  await page.mouse.up();
  await expect(title(page)).toHaveText('python3');
  await expect(row(page, 'python3')).toHaveAttribute('aria-selected', 'true');
  await expect(names(page)).toHaveText(FIRST);
  if (await note(page).count() > 0) {
    // A sheet comes from its row, and somebody goes back there.
    await page.mouse.move(2, 2);
    await next(page, hub, turned(), 4);
    await expect(names(page)).toHaveText(FIRST);
  }
  await closed(page);
  await next(page, hub, turned());
  await expect(names(page)).toHaveText(FIRST);
  await next(page, hub, turned());
  await expect(names(page)).toHaveText(THEN);
  await expect(row(page, 'python3')).toHaveAttribute('aria-selected', 'true');
});

test('a mouse that only rests on the table holds the rows for half a minute', async ({ page, hub }) => {
  await showWithClock(page, hub, three());
  test.skip(!(await isBeside(page)), 'A finger does not rest there.');
  const place = async () => {
    const { x, y } = (await rows(page).nth(2).boundingBox())!;
    return [x + 200, y + 10] as const;
  };
  await rows(page).nth(2).scrollIntoViewIfNeeded();
  await page.mouse.move(...await place());
  for (let event = 0; event < 7; event += 1) await next(page, hub, turned(), 4);
  await expect(rows(page).first()).toContainText('<1%');
  await expect(names(page)).toHaveText(FIRST);
  // Somebody has left the mouse there, and still wants to see what uses the most.
  await next(page, hub, turned(), 4);
  await expect(names(page)).toHaveText(THEN);
  // A movement begins again.
  const [x, y] = await place();
  await page.mouse.move(x + 3, y);
  for (let event = 0; event < 4; event += 1) await next(page, hub, three(), 4);
  await expect(names(page)).toHaveText(THEN);
});

test('the rows stay behind the explanation, because the focus goes back to one of them', async ({ page, hub }) => {
  await showWithClock(page, hub, three());
  await rows(page).nth(3).focus();
  await page.keyboard.press('?');
  await expect(note(page)).toHaveAccessibleName('Keys, signs and words');
  for (let event = 0; event < 4; event += 1) await next(page, hub, turned(), 4);
  await expect(rows(page).first()).toContainText('<1%');
  await expect(names(page)).toHaveText(FIRST);
  await page.keyboard.press('Escape');
  await expect(rows(page).nth(3)).toBeFocused();
  await expect(rows(page).nth(3)).toContainText('python3');
});

test('a clock that goes back does not hold the rows', async ({ page, hub }) => {
  await showWithClock(page, hub, three());
  await page.clock.setSystemTime(hub.devices.now_ms - 600_000);
  for (let event = 0; event < 10; event += 1) {
    await seconds(page, 1);
    hub.send(later({ ...turned(), now_ms: hub.devices.now_ms }, 1_000));
  }
  await expect(names(page)).toHaveText(THEN);
});

test('a choice that leaves the list keeps its name, and comes back', async ({ page, hub }) => {
  await showWithClock(page, hub, three());
  await row(page, 'python3').click();
  await closed(page);
  const height = () => table(page).locator('.tabs + [role="grid"]').evaluate((one) =>
    one.parentElement!.parentElement!.getBoundingClientRect().height);
  const before = await height();
  const without = () => fleet(mac(MAC[0], MAC[2]), pc(...PC), laptop());
  await next(page, hub, without());
  // The row stays until the next order, in gray.
  await expect(row(page, 'python3')).toHaveClass(/old/);
  await expect(title(page)).toHaveText('python3');
  await expect(values(page)).toHaveText(['—', '—']);
  await expect(opened(page)).toContainText(
    /Not in the list since \d\d:\d\d\. It can still run, because the list has only the largest ones\./);
  for (let event = 0; event < 3; event += 1) await next(page, hub, without(), 3);
  await expect(rows(page)).toHaveCount(5);
  await expect(page.locator('.tr.sel')).toHaveCount(0);
  await expect(title(page)).toHaveText('python3');
  // Nothing below the table jumps.
  expect(await height()).toBe(before);
  for (let event = 0; event < 3; event += 1) await next(page, hub, three(), 3);
  await expect(row(page, 'python3')).toHaveAttribute('aria-selected', 'true');
  await expect(values(page).last()).toHaveText('2.2 GB');
});

test('the machine of the chosen program goes away', async ({ page, hub }) => {
  await showWithClock(page, hub, three());
  await row(page, 'python3').click();
  const away = laptop('Studio');
  await next(page, hub, fleet(away, pc(...PC), laptop()));
  await expect(title(page)).toHaveText('python3');
  await expect(opened(page).locator('.on')).toHaveText('offline');
  await expect(values(page)).toHaveText(['—', '—']);
  await expect(opened(page)).toContainText(/Not in the list since \d\d:\d\d\./);
  await expect(opened(page)).not.toContainText('can still run');
  await expect(lines(page).first()).toHaveText('Studio and Laptop are offline, so they have no list.');
  // Now somebody revokes it.
  await next(page, hub, fleet(pc(...PC), laptop()));
  if (await note(page).count() > 0) {
    await expect(note(page)).toContainText('The hub does not have this machine any more.');
    await page.keyboard.press('Escape');
  }
  await expect(title(page)).toHaveText('model-server');
  await expect(row(page, 'model-server')).toHaveAttribute('aria-selected', 'true');
});

test('names that were switched off stay hidden when their machine goes away', async ({ page, hub }) => {
  await showWithClock(page, hub, three());
  await row(page, 'python3').click();
  await expect(title(page)).toHaveText('python3');
  for (const one of [studio('Studio', without('switched_off')), laptop('Studio')]) {
    await next(page, hub, fleet(one, pc(...PC), laptop()));
    await expect(title(page)).toHaveText('hidden');
    expect(await page.content()).not.toContain('python3');
  }
});

test('a machine that goes takes its tab with it', async ({ page, hub }) => {
  await show(page, hub, three());
  await tab(page, 'Studio').click();
  await expect(rows(page)).toHaveCount(3);
  hub.send(fleet(pc(...PC), laptop()));
  await expect(page.getByRole('tab')).toHaveCount(0);
  await expect(names(page)).toHaveText(['model-server', 'Example Browser', 'node']);
});

test('a silent hub leaves gray values, and after a minute none', async ({ page, hub }) => {
  await showWithClock(page, hub, three());
  const gray = 'rgb(168, 162, 158)';
  hub.answers = [null];
  await seconds(page, 6);
  expect(await style(table(page).locator('.bar').nth(3), 'opacity')).toBe('0.45');
  expect(await style(opened(page).locator('.value b'), 'color')).toBe(gray);
  await expect(opened(page)).toContainText('The hub is silent. These are its last values.');
  await head(page, 'Desk').click();
  await expect(opened(page)).toContainText('The hub is silent. These are its last values.');
  await page.keyboard.press('Escape');
  await seconds(page, 60);
  // As pale as those on the cards.
  for (const place of [page.locator('.card').first(), opened(page)]) {
    expect(await style(place.locator('.chart'), 'opacity')).toBe('0.45');
  }
  await expect(rows(page)).toHaveCount(0);
  await expect(lines(page)).toHaveText(['No list while the hub does not answer.']);
  await expect(page.getByRole('tab')).toHaveText(['All', 'Studio', 'Desk']);
  await expect(opened(page)).not.toContainText('These are its last values');
  expect(await page.evaluate(misplaced)).toEqual([]);
});

test('hidden names are nowhere on the page', async ({ page, hub }) => {
  const secret = ['model-server', 'Example Browser', 'python3', 'svchost', 'Windows services', 'node', 'invented-tool',
    'example-chat', 'example-small'];
  const all = fleet(mac(...MAC), pc(...PC, ['svchost', 1, 1], ['invented-tool', 0, .1]), laptop());
  await show(page, hub, all);
  const found = async () => {
    const html = await page.content();
    // With each value that a field, a title or a label can have.
    return secret.filter((name) => html.includes(name));
  };
  expect(await found()).toEqual(secret);
  const key = page.locator('.keys').getByRole('button', { name: /names/ });
  await expect(key).toHaveAccessibleName(
    'Hide names: in this browser, the names of all programs and models become “hidden”');
  await page.keyboard.press('h');
  await expect(names(page).first()).toHaveText('hidden');
  expect(await found()).toEqual([]);
  await expect(title(page)).toHaveText('hidden');
  await expect(lines(page).first()).toHaveText('Names are hidden in this browser. The h button shows them again.');
  await expect(key).toHaveText(page.viewportSize()!.width < 814 ? 'h Show' : 'h Show names', LINE);
  await expect(key).toHaveAccessibleName(
    'Show names: in this browser, the names of all programs and models are hidden now');
  // Nobody can see an order by name.
  await expect(column(page, 'Program').getByRole('button')).toBeDisabled();
  await page.keyboard.press('s');
  await expect(column(page, 'Memory')).toHaveAttribute('aria-sort', 'descending');
  await page.keyboard.press('s');
  await expect(column(page, 'CPU')).toHaveAttribute('aria-sort', 'descending');
  for (const index of [0, 3]) {
    await rows(page).nth(index).click();
    await expect(title(page)).toHaveText('hidden');
    expect(await found()).toEqual([]);
    expect(await page.title()).not.toMatch(new RegExp(secret.join('|')));
    await page.keyboard.press('Escape');
  }
  // The first moment of the next page has none either.
  await page.reload();
  await expect(names(page).first()).toHaveText('hidden');
  expect(await found()).toEqual([]);
  // An order by name from before hides nothing and shows nothing.
  await key.click();
  await expect(names(page).first()).toHaveText('model-server');
  await page.keyboard.press('s');
  await page.keyboard.press('s');
  await expect(names(page).first()).toHaveText('Example Browser');
  await page.keyboard.press('h');
  await expect(column(page, 'CPU')).toHaveAttribute('aria-sort', 'descending');
  expect(await found()).toEqual([]);
});

test('two pages of one browser hide the names together', async ({ page, hub }) => {
  await show(page, hub, three());
  const other = await page.context().newPage();
  await show(other, hub, three());
  await page.keyboard.press('h');
  await expect(names(page).first()).toHaveText('hidden');
  await expect(names(other).first()).toHaveText('hidden');
  await other.keyboard.press('c');
  await expect(other.locator('.keys').getByRole('button', { name: /^Chart/ })).toHaveAccessibleName(/CPU and GPU/);
  await page.reload();
  await expect(names(page).first()).toHaveText('hidden');
  // A page does not hear what others do while it is asleep, and never what it does itself.
  const keep = (isHidden: boolean) => page.evaluate((hide) => {
    localStorage.setItem('t3th3r', JSON.stringify({ chart: 'power', sort: 'cpu', hide }));
  }, isHidden);
  await keep(false);
  await page.keyboard.press('s');
  await expect(names(page).first()).toHaveText('model-server');
  await expect(column(page, 'Memory')).toHaveAttribute('aria-sort', 'descending');
  await keep(true);
  await hide(page, true);
  await hide(page, false);
  await expect(names(page).first()).toHaveText('hidden');
});

test('names that nobody knows have better ones, and the real one is not lost', async ({ page, hub }) => {
  await show(page, hub, fleet(pc(['svchost', 20, 1], ['1.2.3', 10, 1], ['\u202Eedoc\u202C\u200B', 5, 1])));
  await expect(names(page)).toHaveText(['Windows services', 'unnamed (1.2.3)', 'edoc']);
  expect(await names(page).last().evaluate((one) => one.textContent)).toBe('edoc');
  await expect(rows(page).first().locator('.what')).toHaveAttribute('title', 'svchost');
  await rows(page).first().click();
  await expect(title(page)).toHaveText('Windows services');
  await expect(opened(page)).toContainText('Its real name is “svchost”.');
});

test('the longest and the strangest names stay in their places', async ({ page, hub }) => {
  test.slow();
  const strange: [string, number, number][] = [
    ['<img src=x onerror=alert(1)>', 99, 99.9], ['W'.repeat(64), 98, 1_000], ['\u202Eedisni eht morf', 97, 0],
    ['\u{FDFD}'.repeat(12), 96, .01], ['خادم النماذج', 95, 1],
  ];
  const all = extremes();
  for (const device of all.devices) if (device.state === 'online') list(device, ...strange);
  await show(page, hub, all);
  await expect(page.locator('img')).toHaveCount(0);
  await expect(rows(page)).toHaveCount(12);
  await table(page).getByRole('button', { name: /show all/ }).click();
  const heights = (all: Element[]) => [...new Set(all.map((one) => one.getBoundingClientRect().height))];
  for (const width of WIDTHS) {
    await resize(page, width);
    expect(await page.evaluate(misplaced), `${width} px`).toEqual([]);
    expect(await rows(page).evaluateAll(heights), `${width} px`).toHaveLength(1);
  }
  // Each name in the details, too.
  await resize(page, 1000);
  for (let index = 0; index < 5; index += 1) {
    await rows(page).nth(index).click();
    for (const width of [320, 390, 669, 1000, 1216, 1360]) {
      await resize(page, width);
      if (width < 814) await expect(note(page)).toHaveClass(/sheet/);
      expect(await page.evaluate(misplaced), `${index} at ${width} px`).toEqual([]);
    }
    await resize(page, 1000);
    await page.keyboard.press('Escape');
    await expect(note(page)).toHaveCount(0);
  }
});

test('the table is one stop for the Tab key, and the arrows go through it', async ({ page, hub }) => {
  await showWithClock(page, hub, three());
  await tab(page, 'All').focus();
  // The tabs are one stop as well.
  await page.keyboard.press('ArrowRight');
  await expect(tab(page, 'Studio')).toBeFocused();
  await expect(rows(page)).toHaveCount(3);
  await page.keyboard.press('End');
  await expect(tab(page, 'Desk')).toBeFocused();
  await page.keyboard.press('Home');
  await expect(tab(page, 'All')).toBeFocused();
  await expect(rows(page)).toHaveCount(6);
  await page.keyboard.press(TAB);
  await expect(rows(page).first()).toBeFocused();
  // White on the blue row.
  expect(await style(rows(page), 'outline-color')).toBe('rgb(255, 255, 255)');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowDown');
  await expect(rows(page).nth(2)).toBeFocused();
  // The focus alone chooses nothing.
  await expect(rows(page).first()).toHaveAttribute('aria-selected', 'true');
  // No event takes the focus away, and no row goes to another place.
  for (let event = 0; event < 3; event += 1) await next(page, hub, turned(), 4);
  await expect(rows(page).nth(2)).toBeFocused();
  await expect(names(page)).toHaveText(FIRST);
  await page.keyboard.press('Enter');
  await expect(rows(page).nth(2)).toHaveAttribute('aria-selected', 'true');
  await expect(title(page)).toHaveText('Example Browser');
  await expect(opened(page).locator('h3').first()).toHaveText('Studio');
  if (await note(page).count() > 0) {
    await expect(note(page)).toBeFocused();
    await expect(note(page)).toHaveAccessibleName('Details Example Browser');
    await page.keyboard.press('Escape');
  }
  await expect(rows(page).nth(2)).toBeFocused();
  await page.keyboard.press('End');
  await expect(rows(page).last()).toBeFocused();
  await page.keyboard.press('ArrowDown');
  await expect(rows(page).last()).toBeFocused();
  await page.keyboard.press('Home');
  await expect(rows(page).first()).toBeFocused();
  await page.keyboard.press(TAB);
  await expect(page.locator('.keys button').first()).toBeFocused();
  // The order goes on when nobody is there any more.
  await next(page, hub, turned(), 3);
  await expect(names(page)).toHaveText(THEN);
  // A screen reader hears nothing of all that.
  expect(await page.locator('.low').locator('[aria-live], [role="status"], [role="alert"]').count()).toBe(0);
});

test('a click on a row changes the details, and a narrow window opens them', async ({ page, hub }) => {
  await show(page, hub, three());
  for (const width of [1360, 900, 390]) {
    await resize(page, width);
    const button = row(page, 'node', 'Desk');
    await button.click();
    await expect(title(page)).toHaveText('node');
    await expect(button).toHaveAttribute('aria-selected', 'true');
    if (await isBeside(page)) {
      expect(width).toBe(1360);
      await expect(note(page)).toHaveCount(0);
      // The arrows go on from here.
      await page.keyboard.press('ArrowDown');
      await expect(rows(page).last()).toBeFocused();
    } else {
      await expect(note(page)).toHaveAccessibleName('Details node');
      await expect(note(page).getByRole('button')).toHaveCount(1);
      expect(await page.evaluate(misplaced), `${width} px`).toEqual([]);
      await note(page).getByRole('button', { name: 'Close' }).click();
      await expect(note(page)).toHaveCount(0);
      await expect(button).toBeFocused();
    }
    await row(page, 'model-server').click();
    await page.keyboard.press('Escape');
  }
});

test('the details of a machine have a way back to the program', async ({ page, hub }) => {
  await resize(page, 1360);
  await show(page, hub, three());
  test.skip(!(await isBeside(page)), 'A finger gets a dialog.');
  await row(page, 'python3').click();
  // In this window the details are below the edge.
  await page.setViewportSize({ width: 1360, height: 600 });
  await page.evaluate(() => { scrollTo(0, 0); });
  await expect(page.locator('#details')).not.toBeInViewport();
  await head(page, 'Desk').click();
  await expect(title(page)).toHaveText('Desk');
  await expect(page.locator('.tr.sel')).toHaveCount(0);
  // These details are much longer, and the frame of the programs ends after its last line.
  const end = async (place: Locator) => { const { y, height } = (await place.boundingBox())!; return y + height; };
  expect(await end(page.locator('#details'))).toBeGreaterThan(await end(table(page)) + 100);
  expect(await end(table(page)) - await end(lines(page).last())).toBeLessThan(20);
  const back = page.getByRole('button', { name: 'Back to the programs' });
  await expect(back).toBeInViewport({ ratio: 1 });
  await page.keyboard.press(TAB);
  await expect(back).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(title(page)).toHaveText('python3');
  await expect(row(page, 'python3')).toBeFocused();
  // A click on a row does the same.
  await head(page, 'Studio').click();
  await expect(title(page)).toHaveText('Studio');
  await row(page, 'model-server').click();
  await expect(title(page)).toHaveText('model-server');
  // All readings of the longest machine have their places here, too.
  hub.send(extremes());
  for (const index of [0, 1, 3]) {
    await page.locator('.card').nth(index).getByRole('heading').getByRole('button').click();
    const all = opened(page).getByRole('button', { name: /^All/ });
    if (await all.getAttribute('aria-expanded') === 'false') await all.click();
    for (const width of WIDTHS.filter((one) => one >= 1216)) {
      await resize(page, width);
      expect(await page.evaluate(misplaced), `${index} at ${width} px`).toEqual([]);
    }
  }
});

test('no number of a row leaves its line when a new one comes', async ({ page, hub }) => {
  await show(page, hub, three());
  await resize(page, 390);
  /** How much lower the numbers and the bars stand than the name in the same row. */
  const lines = () => rows(page).evaluateAll((all) => all.map((one) => {
    const top = (place: Element) => place.getBoundingClientRect().top;
    const name = top(one.querySelector('.what')!);
    return [...one.querySelectorAll('.m > *')].map((part) => top(part) - name);
  }));
  const before = await lines();
  expect(before).toEqual(before.map(() => before[0]));
  for (const all of [turned(), three()]) {
    hub.send(all);
    await expect(row(page, 'python3')).toContainText(all.devices[0]!.programs!.by_cpu[1]!.cpu_percent > 20 ? '30%' : '6%');
    expect(await lines()).toEqual(before);
  }
  await page.keyboard.press('m');
  await expect(rows(page)).toHaveCount(3);
  expect(await lines()).toEqual(before.slice(0, 3));
});

/** What is empty between the last frame and the bar. */
const empty = () => {
  const ends = [...document.querySelectorAll('.low .panel')].map((one) => one.getBoundingClientRect().bottom);
  return Math.round(document.querySelector('.keys')!.getBoundingClientRect().top - Math.max(...ends));
};
const toEnd = (page: Page) => page.evaluate(async () => {
  scrollTo(0, document.documentElement.scrollHeight);
  // The event comes with the next picture.
  await new Promise(requestAnimationFrame);
  await new Promise(requestAnimationFrame);
});
const topOf = async (place: Locator) => (await place.boundingBox())!.y;

test('no row runs away from the mouse when the part below the cards gets lower', async ({ page, hub }) => {
  await resize(page, 1360);
  await show(page, hub, three());
  test.skip(!(await isBeside(page)), 'A finger gets a dialog.');
  const near = async (place: Locator, before: number) =>
    expect(Math.abs(await topOf(place) - before)).toBeLessThanOrEqual(1);
  // The details of a machine are much higher than those of a program.
  for (const leave of [row(page, 'node', 'Studio'), page.getByRole('button', { name: 'Back to the programs' })]) {
    await head(page, 'Desk').click();
    await expect(title(page)).toHaveText('Desk');
    const [at, first] = [await topOf(leave), await topOf(rows(page).first())];
    expect(await page.evaluate(() => scrollY)).toBeGreaterThan(100);
    await leave.click();
    await expect(title(page)).toHaveText('node');
    await near(rows(page).first(), first);
    if (await leave.count() > 0) await near(leave, at);
  }
  // The space below goes away when somebody scrolls up.
  expect(await page.evaluate(empty)).toBeGreaterThan(100);
  await page.evaluate(() => { scrollTo(0, 0); });
  await expect.poll(() => page.evaluate(empty)).toBe(18);
  // At the end of the page: another tab, and a program that leaves the list.
  await toEnd(page);
  const at = await topOf(tab(page, 'Desk'));
  await tab(page, 'Desk').click();
  await expect(rows(page)).toHaveCount(3);
  await near(tab(page, 'Desk'), at);
  await row(page, 'model-server').click();
  await expect(title(page)).toHaveText('model-server');
  const first = await topOf(rows(page).first());
  hub.send(fleet(mac(...MAC), pc(...PC.slice(1)), laptop()));
  await expect(opened(page)).toContainText('Not in the list since');
  await near(rows(page).first(), first);
});

test('there is never a screen without anything', async ({ page, hub }) => {
  const some = (name: string) => list(desk(name), ...Array.from({ length: 10 }, (_, index) =>
    [`${name} ${index}`, index < 5 ? 60 - index : 0, index] as [string, number, number]));
  await show(page, hub, fleet(...['A', 'B', 'C', 'D', 'E'].map(some)));
  for (const width of [390, 1360]) {
    await resize(page, width);
    const more = table(page).getByRole('button', { name: /show all|first ones/ });
    await more.click();
    await expect(rows(page)).toHaveCount(50);
    await toEnd(page);
    await more.click();
    await expect(rows(page)).toHaveCount(12);
    await expect(page.locator('.low .panel').last()).toBeInViewport();
  }
  // The window gets wider, for example when somebody turns a phone.
  await resize(page, 466);
  await toEnd(page);
  await resize(page, 951);
  await expect.poll(() => page.evaluate(empty)).toBe(18);
});

test.describe('with a finger', () => {
  test.use({ hasTouch: true });

  test('every target of the table has at least 44 px', async ({ page, hub }) => {
    const all = ['A', 'B', 'C', 'D'].map((name) => list(desk(name), ...PC.map(([...one]) => one)));
    await show(page, hub, fleet(...all, studio()));
    test.skip(await isBeside(page), 'Only a phone has a coarse pointer.');
    for (const width of WIDTHS) {
      await resize(page, width);
      const found = await page.locator('.low :is(button, .tr:not(.th))').evaluateAll(small);
      expect(found, `${width} px`).toEqual([]);
      expect(await page.locator('.keys button:visible').evaluateAll(small), `${width} px`).toEqual([]);
    }
  });

  test('the tabs of many machines stand in one row, and the chosen one is in it', async ({ page, hub }) => {
    const all = ['Archive in the small room', 'Workbench', 'Kitchen', 'Garage', 'Rack']
      .map((name) => list(desk(name), ...PC.map(([...one]) => one)));
    await page.setViewportSize({ width: 390, height: 844 });
    await show(page, hub, fleet(...all));
    const tops = await page.getByRole('tab').evaluateAll((all) =>
      new Set(all.map((one) => one.getBoundingClientRect().top)).size);
    expect(tops).toBe(1);
    await expect(tab(page, 'Rack')).not.toBeInViewport({ ratio: 1 });
    for (let press = 0; press < all.length; press += 1) await page.keyboard.press('m');
    await expect(tab(page, 'Rack')).toHaveAttribute('aria-selected', 'true');
    // Only the page scrolls to them. The tabs have to do the rest themselves.
    await page.evaluate(() => { scrollBy(0, document.querySelector('.programs')!.getBoundingClientRect().top - 100); });
    await expect(tab(page, 'Rack')).toBeInViewport({ ratio: 1 });
    expect(await page.evaluate(misplaced)).toEqual([]);
  });
});

test('a click on a row moves the page only if the details beside it are out of sight', async ({ page, hub }) => {
  const names = Array.from({ length: 10 }, (_, index) => [`program ${index}`, 20 - index, index + 1] as const);
  await show(page, hub, fleet(mac(...names), pc(...PC), laptop()));
  test.skip(!await isBeside(page), 'The details open above the page.');
  await page.setViewportSize({ width: 1360, height: 700 });
  const top = () => page.evaluate(() => scrollY);
  /** Scrolls until the upper edge of the details stands there. */
  const go = (y: number) => page.locator('#details').evaluate((one, y) => scrollBy(0, one.getBoundingClientRect().top - y), y);
  for (const y of [500, 300, 20]) {
    await go(y);
    const before = await top();
    await rows(page).nth(1).click();
    await rows(page).first().click();
    expect(await top(), `details at ${y} px`).toBe(before);
  }
  await go(-60);
  await rows(page).nth(5).click();
  await expect(page.locator('#details legend')).toBeInViewport({ ratio: 1 });
});
