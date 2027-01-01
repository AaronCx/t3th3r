// The model servers of the machines: on the cards, in the notes and in the details.
import type { Page } from '@playwright/test';
import { desk, type Device, laptop, lmStudio, ollama, port, serve, served, type Server, studio } from './answers.ts';
import { expect, test } from './fake.ts';
import { cardOf, cards, LINE, misplaced, note, opened, part, resize, show, style, WIDTHS } from './look.ts';

const GB = 2 ** 30;
const CODER = 'Example-Coder-30B-A3B-Instruct-GGUF:Q4_K_M';
const some = (count: number) => Array.from({ length: count }, (_, index) => `example-${index}:8b`);
/** The longest that the hub lets through, or a trap: many parts, no place to break, wide letters, from right to left,
 * and one that turns the line. */
const LONG = [
  `Example-${'Coder-'.repeat(19)}Q4_K_M`, 'W'.repeat(128), '\u6a21'.repeat(42), '\u05d0\u05d1-\u05d2\u05d3'.repeat(14),
  '\u202Eledom',
];
/** An end that is wider than the card. */
const WIDE = ['\ufdfd', '\u6a21'].map((letter) => `example-long-name:${letter.repeat(9)}:${letter.repeat(9)}`);
/** The longest word and the longest reason that the hub lets through. */
const WORD = 'w'.repeat(32);
const REASON = 'w'.repeat(64);
const DAYS_MS = 3 * 24 * 3_600_000;
const gone = (more: Partial<Server> = {}) =>
  ({ ...ollama([], { state: 'no_answer', age_ms: DAYS_MS, on_disk: undefined, ...more }), models: null });
const without = (device: Device, reason: string): Device => {
  serve(device);
  Object.assign(device.servers!, { status: 'unavailable', reason });
  return device;
};
/** Each card as high as its own content, and not as the highest one of its row. */
const heights = async (page: Page) => {
  await page.locator('.cards').evaluate((grid) => { grid.style.alignItems = 'start'; });
  return cards(page).evaluateAll((all) => all.map((one) => one.getBoundingClientRect().height));
};

test('a card has its models, its servers and what each one lacks', async ({ page, hub }) => {
  await show(page, hub, served(
    serve(studio(), ollama(['example-chat:8b', CODER]), port()), serve(studio('Rack'), ollama()),
    without(studio('New'), 'not_yet'), studio('Old', (device) => { device.servers = null; }), laptop(),
  ));
  await expect(part(page, 'Studio', '.say')).toHaveText(
    ['Active streams — not reported', 'Decode — not reported', 'Models loaded 2 7 on disk'], LINE);
  await expect(part(page, 'Studio', '.chip')).toHaveText(['example-chat:8b', CODER]);
  await expect(part(page, 'Studio', '.server')).toHaveText(['port 8080 no answer', 'Ollama'], LINE);
  // Nobody knows what is behind a port, so it has no shape.
  await expect(part(page, 'Studio', '.server .kind')).toHaveCount(1);
  expect(await style(part(page, 'Studio', '.server i'), 'color')).toBe('rgb(245, 245, 244)');
  await expect(part(page, 'Rack', '.served')).toHaveText('Ollama no model loaded', LINE);
  await expect(part(page, 'New', '.served')).toHaveText('Looking for model servers.', LINE);
  await expect(part(page, 'Old', '.served')).toHaveText('This agent needs an update to show models.', LINE);
  await expect(part(page, 'Laptop', '.served')).toHaveText('');
  // What a screen reader says for the same.
  await expect(part(page, 'Studio', '.served')).toHaveAccessibleName(
    `Model servers: example-chat:8b, ${CODER}, port 8080 no answer, Ollama`);
  await expect(part(page, 'Studio', '.say').first()).toHaveAccessibleName('Active streams: no value, not reported');
  await expect(part(page, 'Laptop', '.served')).toHaveAccessibleName('Model servers: not known now');
  // A problem of the machine is not one of its servers.
  hub.send(served(serve(studio('Studio', (device) => { device.problems = ['wrong_clock']; }), ollama())));
  await expect(part(page, 'Studio', '.served')).toHaveAccessibleName(
    'Clock wrong by over a minute. The readings are right. Model servers: Ollama no model loaded');
  // It takes the place of the sentence, which is still true.
  hub.send(served(serve(studio('Studio', (device) => { device.problems = ['wrong_clock']; }))));
  await expect(part(page, 'Studio', '.served')).toHaveText('Clock wrong by over a minute. The readings are right.', LINE);
  await expect(part(page, 'Studio', '.served')).toHaveAccessibleName(
    'Clock wrong by over a minute. The readings are right. Model servers: No model server found here.');
});

test('each new value opens its own note, and Escape gives the focus back', async ({ page, hub }) => {
  await show(page, hub, served(serve(studio(), ollama(['example-chat:8b']))));
  for (const [place, title, text] of [
    ['.streams', 'Active streams', 'T3TH3R does not ask for them yet.'],
    ['.decode', 'Decode', 'Ollama reports no live speed.'],
    ['.models', 'Models loaded', 'Memory as the server reports it.'],
    ['.served', 'Models loaded', 'Memory as the server reports it.'],
  ] as const) {
    const button = cardOf(page, 'Studio').locator(`button${place}`);
    await button.click();
    await expect(cardOf(page, 'Studio').locator('[aria-expanded=true]')).toHaveCount(1);
    await expect(button).toHaveAttribute('aria-expanded', 'true');
    await expect(note(page)).toHaveAccessibleName(new RegExp(`^${title}`));
    await expect(note(page)).toContainText(text);
    await page.keyboard.press('Escape');
    await expect(note(page)).toHaveCount(0);
    await expect(button).toBeFocused();
  }
});

test('each kind of server has its name and its shape, and one that the page does not know has none', async ({ page, hub }) => {
  const chat = 'example/example-chat-8b';
  await show(page, hub, served(
    serve(studio(), lmStudio([chat, `${chat}:2`]), ollama(['example-chat:8b'], { port: 8080 })),
    // That is a word of JavaScript too.
    serve(studio('New'), ollama(['example-chat:8b'], { kind: 'constructor' })),
  ));
  await expect(part(page, 'Studio', '.server')).toHaveText(['LM Studio', 'Ollama'], LINE);
  const shapes = (place: string) =>
    part(page, 'Studio', `${place} path`).evaluateAll((all) => all.map((one) => one.getAttribute('d')));
  const [first, second, third] = await shapes('.chip');
  expect([first === second, first === third]).toEqual([true, false]);
  expect(await shapes('.server')).toEqual([first, third]);
  await expect(part(page, 'New', '.server')).toHaveText('constructor', LINE);
  await expect(part(page, 'New', '.kind')).toHaveCount(0);

  for (const width of [320, 390, 1360]) {
    await resize(page, width);
    await cardOf(page, 'Studio').locator('button.decode').click();
    await expect(note(page)).toContainText('Ollama and LM Studio report no live speed.');
    expect(await page.evaluate(misplaced), `${width} px`).toEqual([]);
    await page.keyboard.press('Escape');
  }
  await cardOf(page, 'Studio').locator('.served').click();
  await expect(note(page).locator('.row')).toHaveText([
    `${chat} — LM Studio, port 1234, 3.2 s ago`, `${chat}:2 — LM Studio, port 1234, 3.2 s ago`,
    'example-chat:8b 6.0 of 48 GB Ollama, 0.41.0, port 8080, 3.2 s ago',
  ], LINE);
  await page.keyboard.press('Escape');
  await cardOf(page, 'Studio').locator('.head').click();
  await expect(opened(page).locator('h4')).toHaveText(
    ['LM Studio port 1234, 3.2 s ago', 'Ollama 0.41.0, port 8080, 3.2 s ago'], LINE);
  await expect(opened(page).locator('.room .gauge')).toHaveText(
    ['Context up to 16.4K', 'Context up to 16.4K', 'Context up to 32.8K', 'Memory 6.0 of 48 GB'], LINE);
});

test('from six models or three servers on there is a number, and everything is one tap away', async ({ page, hub }) => {
  await show(page, hub, served(...[5, 6, 32].map((count) =>
    serve(studio(`${count}`), ollama(some(count)), ...(count === 6 ? [port(), port(9000)] : [])))));
  await expect(part(page, '5', '.chip')).toHaveText(some(5));
  await expect(part(page, '6', '.chip')).toHaveText([...some(4), '2 more']);
  await expect(part(page, '32', '.chip')).toHaveText([...some(4), '28 more']);
  await expect(part(page, '6', '.server')).toHaveText('port 8080 no answer', LINE);
  await expect(part(page, '6', '.served > :last-child')).toHaveText('2 more servers');
  await expect(part(page, '6', '.served')).toHaveAccessibleName(
    `Model servers: ${some(4).join(', ')}, 2 more, port 8080 no answer, 2 more servers`);
  // An agent sends no more, so there can be others.
  await expect(part(page, '32', '.models .n2')).toHaveText('32+');
  await cardOf(page, '32').locator('.served').click();
  await expect(note(page)).toHaveAccessibleName('Models loaded, 32');
  await expect(note(page).locator('.row')).toHaveCount(32);
  await expect(note(page).locator('.row').first())
    .toHaveText('example-0:8b 6.0 of 48 GB Ollama, 0.41.0, port 11434, 3.2 s ago', LINE);
});

test('the end of a long name stays, and the page shows it whole in the details', async ({ page, hub }) => {
  await show(page, hub, served(serve(studio(), ollama([CODER]))));
  for (const width of [320, 390]) {
    await resize(page, width);
    const [start, end] = await part(page, 'Studio', '.chip bdi').evaluateAll((all) =>
      all.map((one) => one.scrollWidth - one.clientWidth));
    expect(start, `${width} px`).toBeGreaterThan(0);
    expect(end, `${width} px`).toBe(0);
    // Both parts are one name.
    const gap = await part(page, 'Studio', '.chip bdi').evaluateAll(([start, end]) =>
      end!.getBoundingClientRect().left - start!.getBoundingClientRect().right);
    expect(Math.abs(gap), `${width} px`).toBeLessThan(1);
  }
  await cardOf(page, 'Studio').locator('.head').click();
  await expect(opened(page).locator('.model')).toHaveText(CODER);
});

test('a name is cut only if it has no room, and then behind a whole letter', async ({ page, hub }) => {
  await show(page, hub, served(serve(studio(), ollama([CODER]))));
  const wrong = await part(page, 'Studio', '.chips').evaluate((chips) => {
    const [start, end] = chips.querySelectorAll('bdi') as unknown as [HTMLElement, HTMLElement];
    const width = (text: string) => {
      start.textContent = text;
      return start.getBoundingClientRect().width;
    };
    const letter = (width('W'.repeat(20)) - width('W'.repeat(10))) / 10;
    return Array.from({ length: 200 }, (_, index) => 250 + index).filter((size) => {
      chips.style.width = `${size}px`;
      // 43 px are the sign and the edges.
      const room = (size - 43) / letter - end.textContent.length;
      const letters = Math.floor(room);
      const whole = letters * letter;
      const fits = width('W'.repeat(letters));
      const cut = width('W'.repeat(99));
      // With a little less room, WebKit leaves out one more letter. With more, a gap stands before the end.
      return room - letters > .05 && (fits < whole - 1 || cut < whole + .1 || cut > whole + 1);
    });
  });
  expect(wrong).toEqual([]);
});

test('one model that comes or goes moves nothing, and neither does a silent machine', async ({ page, hub }) => {
  const one = (name: string, change: (device: Device) => void = () => {}, ...names: string[]) =>
    studio(name, (device) => { device.problems = []; serve(device, ollama(names)); change(device); });
  const off = (state: string) => (device: Device) => { device.state = state; device.servers = null; };
  await show(page, hub, served(
    one('0'), one('1', undefined, CODER), one('2', off('offline')), one('3', off('paused')),
    one('4', (device) => { device.servers = null; }), one('5', (device) => { without(device, 'read_failed'); }),
    one('6', (device) => { device.state = 'stale'; }, CODER), one('7', (device) => { serve(device, gone()); }),
    one('8', (device) => { serve(device, ollama(), port()); }), one('9', (device) => { serve(device); }),
  ));
  for (const width of WIDTHS) {
    await resize(page, width);
    const all = await heights(page);
    expect(new Set(all).size, `${width} px: ${all}`).toBe(1);
  }
});

test('nothing leaves its place on a card, with every number of models and servers', async ({ page, hub }) => {
  await show(page, hub, served(
    ...[2, 4, 5, 6, 32].map((count) => serve(studio(`${count}`), ollama(some(count)))),
    serve(studio('long'), ollama(LONG)), serve(desk('three'), ollama([CODER]), port(), gone({ port: 65_535 })),
    serve(studio('two'), ollama([CODER]), gone({ port: 65_535 })),
    serve(studio('raw'), ollama([CODER], { kind: WORD, state: WORD }),
      ollama([], { kind: WORD, state: WORD, port: 65_535 })),
    serve(studio('wide'), ollama(WIDE, { on_disk: 2 ** 32 - 1 })), without(studio('why'), REASON),
  ));
  // Without the sign, half a number looks like a smaller one.
  await expect(part(page, 'wide', '.models .s')).toHaveCSS('text-overflow', 'ellipsis');
  for (const width of WIDTHS) {
    await resize(page, width);
    expect(await page.evaluate(misplaced), `${width} px`).toEqual([]);
    const all = await heights(page);
    // On a part of a pixel, WebKit leaves out the thin lines of the next card.
    expect(all.filter((height) => height % 1 !== 0), `${width} px`).toEqual([]);
    // If a name and its text have no room beside each other, the text stays.
    const cut = await part(page, 'two', '.server i').evaluateAll((all) =>
      all.filter((one) => one.scrollWidth > one.clientWidth).map((one) => one.textContent));
    expect(cut, `${width} px`).toEqual([]);
    // And both stay on one line.
    expect(await part(page, 'two', '.server').evaluateAll((all) => all.map((one) => one.clientHeight)), `${width} px`)
      .toEqual([18, 18]);
  }
});

test('the details have each server and each model, and nothing leaves its place', async ({ page, hub }) => {
  test.slow();
  await show(page, hub, served(serve(
    desk('Desk', (device) => { device.problems = []; }),
    ollama([], { version: '0.40.26', more_from: '0.41', models: [
      { name: 'example-chat:8b', memory_bytes: 6.1 * GB, context: 32_768 },
      { name: CODER, memory_bytes: 18.4 * GB, context: 131_072 }, { name: 'example-small:3b' },
    ] }),
    gone({ port: 8080 }), port(9000),
  ), serve(studio(), ollama(LONG),
    ollama([CODER], { kind: WORD, state: WORD, version: LONG[1]!, more_from: LONG[1]! })),
  without(studio('Rack'), REASON)));
  await cardOf(page, 'Desk').locator('.head').click();
  const own = opened(page);
  await expect(own.locator('h4')).toHaveText(
    ['Ollama 0.40.26, port 11434, 3.2 s ago', 'Ollama 0.41.0, port 8080', 'port 9000'], LINE);
  await expect(own).toContainText('memory from version 0.41 on');
  await expect(own.locator('.model')).toHaveText(['example-chat:8b', CODER, 'example-small:3b']);
  await expect(own.locator('.room .gauge')).toHaveText(
    ['Context up to 32.8K', 'Memory 6.1 of 8 GB', 'Context up to 131K', 'Memory 18.4 GB'], LINE);
  // A bar only if the model fits, and never an empty one.
  await expect(own.locator('.room .bar')).toHaveCount(1);
  // A limit is no value of now.
  expect(await style(own.locator('.context b'), 'font-weight')).toBe('400');
  // All values of the details end at one line, and only a bar in the smallest window has its value below it.
  const values = () => own.locator('.room .gauge').evaluateAll((all) => all.map((one) => {
    const [word, value, end] = [one.firstElementChild!, one.lastElementChild!, one.closest('.panel')!.querySelector('hr')!]
      .map((part) => part.getBoundingClientRect());
    return [Math.round(value!.right - end!.right), Math.abs(value!.top - word!.top) < 2];
  }));
  await page.keyboard.press('Escape');
  for (const width of [320, 390, 813, 814, 1216, 1440]) {
    await resize(page, width);
    await cardOf(page, 'Desk').locator('.head').click();
    expect(await values(), `${width} px`).toEqual([[0, true], [0, width > 320], [0, true], [0, true]]);
    await page.keyboard.press('Escape');
    for (const [name, place] of [
      ['Studio', '.head'], ['Studio', '.served'], ['Studio', '.streams'], ['Studio', '.decode'], ['Rack', '.head'],
      ['Rack', '.served'],
    ] as const) {
      await cardOf(page, name).locator(place).click();
      expect(await page.evaluate(misplaced), `${width} px, ${name} ${place}`).toEqual([]);
      await page.keyboard.press('Escape');
      await expect(note(page)).toHaveCount(0);
    }
  }
});

test('h hides the names of the models everywhere, also if no machine sends its programs', async ({ page, hub }) => {
  const device = serve(studio(), ollama(['secret-model:8b']));
  device.programs = null;
  await show(page, hub, served(device));
  const has = async () => (await page.content()).includes('secret');
  expect(await has()).toBe(true);
  await page.keyboard.press('h');
  await expect(part(page, 'Studio', '.chip')).toHaveText('hidden');
  for (const width of [1360, 390]) {
    await resize(page, width);
    for (const place of ['.head', '.served', '.models', '.streams', '.decode']) {
      await cardOf(page, 'Studio').locator(place).first().click();
      expect(await has(), `${width} px, ${place}`).toBe(false);
      await page.keyboard.press('Escape');
    }
  }
  await page.keyboard.press('h');
  await expect(part(page, 'Studio', '.chip')).toHaveText('secret-model:8b');
  // Without any name there is nothing to hide.
  const key = page.locator('.keys').getByRole('button', { name: /names/ });
  await expect(key).toHaveCount(1);
  hub.send(served(serve(device, ollama())));
  await expect(key).toHaveCount(0);
});

test('a tap on a server says what is wrong with it, and what helps', async ({ page, hub }) => {
  await show(page, hub, served(serve(studio(), gone({ version: '0.41.0' }), port(), port(65_535)), studio('Other')));
  for (const width of [390, 320, 1360]) {
    await resize(page, width);
    await part(page, 'Studio', '.server').first().click();
    await expect(note(page).locator('.row')).toHaveText([
      /^Ollama\s0\.41\.0, port 11434, no answer since \w{3} \d\d:\d\d$/, /^port 8080\sno answer$/,
      /^port 65535\sno answer$/,
    ], LINE);
    await expect(note(page).locator('p').last()).toHaveText('Start it, or take the port off the list on that machine:');
    await expect(note(page).locator('.cmd')).toHaveText('t3th3r agent servers remove 8080');
    expect(await page.evaluate(misplaced), `${width} px`).toEqual([]);
    await page.keyboard.press('Escape');
    await expect(note(page)).toHaveCount(0);
  }
});

test('nobody loses the place on the page when a card gets higher', async ({ page, hub }) => {
  const at = (count: number, problems: string[] = [], ...more: Server[]) =>
    served(serve(studio('Studio', (device) => { device.problems = problems; }),
      ollama(some(count).map((name) => `${name}-with-a-long-name`)), ...more), laptop());
  await resize(page, 390);
  await show(page, hub, at(0));
  const table = page.locator('.low');
  const top = () => table.evaluate((one) => one.getBoundingClientRect().top);
  await table.evaluate((one) => scrollBy(0, one.getBoundingClientRect().top - 200));
  const height = () => page.locator('.cards').evaluate((one) => one.getBoundingClientRect().height);
  const [before, low] = [await top(), await height()];
  for (const count of [1, 3, 5, 2, 0]) {
    hub.send(at(count));
    await expect(part(page, 'Studio', '.chip')).toHaveCount(count);
    if (count === 5) expect(await height()).toBeGreaterThan(low + 100);
    expect(Math.abs(await top() - before), `${count} models`).toBeLessThan(1);
  }
  // A second server needs room too, and so does a problem of the machine.
  let last = 0;
  for (const [text, all] of Object.entries({
    Ollama: at(1), 'port 8080': at(1, [], port()), 'Clock wrong': at(1, ['wrong_clock'], port()),
  })) {
    hub.send(all);
    await expect(part(page, 'Studio', '.chip')).toHaveCount(1);
    await expect(part(page, 'Studio', '.served')).toContainText(text);
    expect(await height(), text).toBeGreaterThan(last);
    expect(Math.abs(await top() - before), text).toBeLessThan(1);
    last = await height();
  }
});

test('the models of a server that is silent are pale', async ({ page, hub }) => {
  const at = (state: string) => serve(studio(state), ollama(['example-chat:8b'], { state, age_ms: 20_000 }));
  await show(page, hub, served(at('up'), at('no_answer'), at('loading'), at('bad_answer')));
  const colors = async (name: string) =>
    [await style(part(page, name, '.chip'), 'color'), await style(part(page, name, '.models .n2'), 'color')];
  const quiet = await style(part(page, 'up', '.say .s'), 'color');
  for (const name of ['no_answer', 'loading', 'bad_answer']) expect(await colors(name), name).toEqual([quiet, quiet]);
  expect(await colors('up')).not.toContain(quiet);
  await expect(part(page, 'no_answer', '.server')).toHaveText('Ollama no answer for 20 s', LINE);
  // Only the names of that server. A number is old if a part of it is.
  hub.send(served(serve(studio('two'), ollama(['example-new:8b']),
    ollama(['example-old:8b'], { state: 'no_answer', age_ms: 20_000, port: 8080 }))));
  await expect(part(page, 'two', '.chip')).toHaveText(['example-new:8b', 'example-old:8b']);
  expect(await style(part(page, 'two', '.chip:nth-child(2)'), 'color')).toBe(quiet);
  expect((await colors('two')).map((color) => color === quiet)).toEqual([false, true]);
  // The note has the same number, and a value for each model.
  await cardOf(page, 'two').locator('.served').click();
  for (const [place, isQuiet] of [['.big', [true]], ['.row b', [false, true]]] as const) {
    const all = await note(page).locator(place).evaluateAll((all) => all.map((one) => getComputedStyle(one).color));
    expect(all.map((color) => color === quiet), place).toEqual(isQuiet);
  }
  await page.keyboard.press('Escape');
  // And in the details its numbers too, but not what is wrong with it.
  await cardOf(page, 'two').locator('.head').click();
  for (const [place, isQuiet] of [
    ['.model', [false, true]], ['.vram .value b', [false, true]], ['h4 ~ .problem', [false]],
  ] as const) {
    const all = await opened(page).locator(place).evaluateAll((all) => all.map((one) => getComputedStyle(one).color));
    expect(all.map((color) => color === quiet), place).toEqual(isQuiet);
  }
  expect(await opened(page).locator('.room .bar').evaluateAll((all) => all.map((one) => getComputedStyle(one).opacity)))
    .toEqual(['1', '0.45']);
  await page.keyboard.press('Escape');
  // Of a machine that is silent itself everything is old, also what somebody should look at.
  const stale = (device: Device) => { device.problems = []; device.state = 'stale'; };
  hub.send(served(serve(studio('Rack', stale), ollama(['example-chat:8b']), port())));
  expect(await colors('Rack')).toEqual([quiet, quiet]);
  expect(await style(part(page, 'Rack', '.server i'), 'color')).toBe(quiet);
  await cardOf(page, 'Rack').locator('.head').click();
  for (const place of ['.model', 'h4 ~ .problem']) {
    expect(await style(opened(page).locator(place), 'color'), place).toBe(quiet);
  }
});
