// The page with a real hub. The other tests have invented answers, and these show that the hub gives the same ones.
import type { Page } from '@playwright/test';
import { createServer, request, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { pipeline } from 'node:stream';
import { expect, Hub, pair, test as base } from './hub.ts';
import { cardOf, cards, chip, LINE, note, opened, part, total } from './look.ts';

const test = base.extend<object, { silent: Hub }>({
  /** Its machines soon stop. */
  silent: [async ({}, use) => {
    const hub = new Hub();
    try {
      await hub.start();
      await hub.connect();
      setTimeout(() => hub.silence(), 2_000);
      await use(hub);
    } finally {
      hub.remove();
    }
  }, { scope: 'worker' }],
});

test.skip(process.platform === 'linux', 'The hub does not run there yet.');

const DAY_S = 86_400;
const field = (page: Page) => page.getByRole('textbox');
const button = (page: Page) => page.getByRole('button', { name: 'Pair this browser' });
/** The page of a paired browser. */
async function shows(page: Page, ...names: string[]) {
  await expect(cards(page).getByRole('heading')).toHaveText(names);
  await expect(chip(page)).toContainText('Live');
}

// One after the other. A machine is offline after a minute, and that minute runs during the other tests.
test.describe.configure({ mode: 'default' });

test('a link pairs the browser, and it stays paired', async ({ page, hub, context }) => {
  await pair(page, hub);
  await shows(page, 'Desk', 'Studio');
  expect(page.url()).toBe(`${hub.address}/`);
  const [cookie, ...others] = await context.cookies(`${hub.address}/t3th3r/v1/devices`);
  expect(others).toEqual([]);
  expect(cookie).toMatchObject({ path: '/t3th3r', httpOnly: true, sameSite: 'Strict' });
  // As the page says it.
  expect((cookie.expires - Date.now() / 1_000) / DAY_S).toBeCloseTo(400, 1);
  await page.reload();
  await shows(page, 'Desk', 'Studio');
});

test('a typed code pairs the browser, and it stays paired', async ({ page, hub }) => {
  await page.goto('/');
  const code = (await hub.code('Phone')).replace('-', '').toLowerCase();
  // No code has this letter.
  await field(page).pressSequentially(`${code.slice(0, 7)}a`);
  await expect(page.getByText('No code has “A”')).toBeVisible();
  await page.keyboard.press('Backspace');
  await page.keyboard.type(code.slice(7));
  await button(page).click();
  await shows(page, 'Desk', 'Studio');
  await page.reload();
  await shows(page, 'Desk', 'Studio');
});

test('the browser gets gzip, and each event in its second', async ({ page, hub }) => {
  const names = ['/', '/page.js', '/page.css', '/t3th3r/v1/stream', '/scheme.js'];
  const answers = names.map((name) => page.waitForResponse((answer) => new URL(answer.url()).pathname === name));
  await pair(page, hub);
  await shows(page, 'Desk', 'Studio');
  const said = (await Promise.all(answers)).map((answer) => answer.headers()['content-encoding']);
  // One is so small that gzip makes it larger.
  expect(said).toEqual(names.map((name) => (name === '/scheme.js' ? undefined : 'gzip')));
  // The hub and the browser have the same clock here.
  const waited = await page.evaluate(() => new Promise<number[]>((done) => {
    const [all, stream]: [number[], EventSource] = [[], new EventSource('/t3th3r/v1/stream')];
    stream.onmessage = ({ data }) => {
      if (all.push(Date.now() - JSON.parse(data).now_ms) === 6) {
        stream.close();
        done(all);
      }
    };
  }));
  // If gzip kept each event until the next one, all would wait a second. A slow computer can hold up one or two.
  expect(waited.filter((ms) => ms < 900).length, `${waited}`).toBeGreaterThan(3);
});

test.describe('in one browser', { tag: '@once' }, () => {
  // This starts it.
  test.beforeAll(({ silent }) => { expect(silent.address).toBeTruthy(); });

  test('the cards show what the machines send', async ({ page, hub }) => {
    await pair(page, hub);
    await shows(page, 'Desk', 'Studio');
    await expect(part(page, 'Desk', '.on')).toHaveText('online');
    await expect(part(page, 'Studio', '.on')).toHaveText('online');
    await expect(part(page, 'Desk', 'header p')).toHaveText('8 CPU cores, 1 graphics card with 8 GB, 32 GB', LINE);
    await expect(part(page, 'Studio', 'header p')).toHaveText('Example Chip, 12 CPU cores, 20 GPU cores, 48 GB', LINE);
    await expect(part(page, 'Desk', '.m')).toHaveText([
      'CPU 33%', 'GPU 98%', 'Heat 65 °C graphics card', 'RAM 16.0 of 32 GB 50%', 'VRAM 5.0 of 8 GB 62%',
      'Power 186 W est. CPU and GPU',
    ], LINE);
    await expect(part(page, 'Studio', '.m')).toHaveText([
      'CPU 12%', 'GPU 100%', 'Heat 51 °C warm', 'RAM 30.0 of 48 GB 62% est.', 'Swap 0 GB',
      'Power 18.5 W whole machine',
    ], LINE);
    await expect(part(page, 'Desk', '.foot')).toHaveText('GPU fan 1,200 rpm Up 2 h 0 min', LINE);
    // A tower has two fans, and a laptop nothing round.
    await expect(cardOf(page, 'Desk').locator('.picture circle')).toHaveCount(4);
    await expect(cardOf(page, 'Studio').locator('.picture circle')).toHaveCount(0);
    await expect(total(page, 'machines').locator('.big')).toHaveText('2 of 2', LINE);
    await expect(total(page, 'power').locator('.big')).toHaveText('204 W est.', LINE);
    // The hub adds the servers up and sorts the models.
    await expect(part(page, 'Studio', '.say')).toHaveText(
      ['Active streams — not reported', 'Decode — not reported', 'Models loaded 2 7 on disk'], LINE);
    await expect(part(page, 'Studio', '.chip')).toHaveText(['example-chat:8b', 'Example-Small:3b']);
    await expect(part(page, 'Desk', '.served')).toHaveText('This agent needs an update to show models.', LINE);
    await expect(total(page, 'streams').locator('.s')).toHaveText('no machine reports it');
    // The graph grows, so the events come.
    await expect(cardOf(page, 'Desk').locator('.chart .cpu polyline').first()).toBeAttached();
    await cardOf(page, 'Desk').locator('button.power').click();
    await expect(note(page).locator('.row')).toHaveText([
      /^Graphics card\s120 W\smeasured, NVIDIA driver, \d.* ago$/,
      /^Processor\s65\.4 W\sestimate, Windows counters, \d.* ago$/,
    ], LINE);
    await page.keyboard.press('Escape');
    for (const [name, count] of [['Desk', 21], ['Studio', 20]] as const) {
      await cardOf(page, name).getByRole('heading').getByRole('button').click();
      await expect(opened(page).locator('legend')).toHaveText(name);
      const all = opened(page).getByRole('button', { name: `All ${count} readings with source and age` });
      if (await all.getAttribute('aria-expanded') === 'false') await all.click();
      await expect(opened(page).locator('.reading')).toHaveCount(count);
    }
  });

  test('the table shows the programs that the machines send, and a restart keeps them', async ({ page, hub }) => {
    await pair(page, hub);
    await shows(page, 'Desk', 'Studio');
    const rows = page.locator('.programs [aria-selected].tr');
    const all = [
      '▶ model-server Desk 24% 5.3 GB', 'Example Browser Desk 8% 3.5 GB', 'Example Browser Studio 6% 4.0 GB',
      'python3 Studio 2% 0.5 GB',
    ];
    await expect(rows).toHaveText(all, LINE);
    await expect(page.getByRole('tab')).toHaveText(['All 4', 'Desk 2', 'Studio 2']);
    await expect(page.locator('.programs p')).toHaveText('On Studio only the programs of one account.');
    await expect(opened(page).locator('legend')).toHaveText('model-server');
    // The page has the CPU usage of the machine after some events.
    await expect(opened(page).locator('.gauge .value')).toHaveText(['24% of 33%', '5.3 of 16.0 GB'], LINE);
    await expect(opened(page)).toContainText(/Average of 5 s, read \d(\.\d)? s ago\./);
    await rows.nth(3).click();
    await expect(opened(page).locator('.gauge .value')).toHaveText(['2% of 12%', '0.5 GB'], LINE);
    await hub.stop();
    await expect(opened(page)).toContainText('The hub is silent. These are its last values.', { timeout: 15_000 });
    await hub.start();
    await shows(page, 'Desk', 'Studio');
    await expect(opened(page)).not.toContainText('The hub is silent.');
    await expect(rows).toHaveText([all[0]!.slice(2), all[1]!, all[2]!, `▶ ${all[3]}`], LINE);
    await expect(opened(page).locator('legend')).toHaveText('python3');
  });

  test('after five wrong codes only a new one works', async ({ page, hub }) => {
    const code = await hub.code('Phone');
    // Only its last letter is another one.
    const wrong = code.slice(0, 8) + (code[8] === 'B' ? 'C' : 'B');
    await page.goto(`/#${wrong}`);
    await button(page).click();
    for (let more = 0; more < 4; more += 1) {
      await expect(page.getByRole('alert')).toContainText('The hub refused that code.');
      await expect(field(page)).toHaveValue('');
      await field(page).fill(wrong);
      await button(page).click();
    }
    await expect(field(page)).toHaveValue('');
    await field(page).fill(code);
    await button(page).click();
    await expect(field(page)).toHaveValue('');
    await expect(page.getByRole('alert')).toBeVisible();
    // The code of a machine is no way in either.
    await field(page).fill(await hub.code());
    await button(page).click();
    await expect(field(page)).toHaveValue('');
    await field(page).fill(await hub.code('Phone'));
    await button(page).click();
    await shows(page, 'Desk', 'Studio');
  });

  test('a browser that loses its place gets the pairing page, and comes back', async ({ page, hub }) => {
    await pair(page, hub, 'Phone');
    await shows(page, 'Desk', 'Studio');
    await hub.revoke('Phone');
    await expect(page.getByRole('heading', { name: 'This browser is not paired' })).toBeVisible({ timeout: 10_000 });
    await expect(cards(page)).toHaveCount(0);
    await field(page).fill(await hub.code('Phone'));
    await button(page).click();
    await shows(page, 'Desk', 'Studio');
  });

  test('the page goes on by itself after each restart of the hub', async ({ page, hub }) => {
    await pair(page, hub);
    await shows(page, 'Desk', 'Studio');
    const loads: string[] = [];
    page.on('load', () => { loads.push(page.url()); });
    for (let restart = 0; restart < 3; restart += 1) {
      await hub.stop();
      if (restart === 0) await expect(chip(page)).toHaveText('Reconnecting', { timeout: 10_000 });
      const stream = page.waitForRequest('**/stream');
      await hub.start();
      await stream;
      await shows(page, 'Desk', 'Studio');
      await expect(page.locator('.card .on')).toHaveText(['online', 'online']);
    }
    // It is the same page, so there is no reason to load it again.
    expect(loads).toEqual([]);
  });

  test('five pages do not fight for the four places', async ({ page, hub, context }) => {
    await pair(page, hub);
    await shows(page, 'Desk', 'Studio');
    const pages = [page];
    for (let more = 0; more < 4; more += 1) {
      const next = await context.newPage();
      await next.goto('/');
      await shows(next, 'Desk', 'Studio');
      pages.push(next);
    }
    const words = () => Promise.all(pages.map(async (one) => (await chip(one).innerText()).replace(/ [\d:]+$/, '')));
    const live = ['Live', 'Live', 'Live', 'Live'];
    await expect.poll(words).toEqual(['Open elsewhere', ...live]);
    // Longer than each of them waits before it tries again.
    await page.waitForTimeout(3_000);
    expect(await words()).toEqual(['Open elsewhere', ...live]);
    await page.getByRole('button', { name: 'Go on here' }).click();
    await expect.poll(words).toEqual(['Live', 'Open elsewhere', ...live.slice(1)]);
  });

  test.describe('under another address', () => {
    // No computer has this one. The browser asks a proxy for it, and that asks the hub.
    const FAR = 'http://192.0.2.1:8080';
    let proxy: Server;
    test.use({
      baseURL: FAR,
      proxy: async ({ hub }, use) => {
        const { host, port } = new URL(hub.address);
        proxy = createServer((from, to) => {
          const headers = { ...from.headers, host, ...(from.headers.origin === FAR && { origin: hub.address }) };
          const path = from.url!.slice(FAR.length);
          const own = request({ host: '127.0.0.1', port, path, method: from.method, headers }, (answer) => {
            // The page can have ended its question meanwhile.
            if (to.destroyed) {
              answer.destroy();
              return;
            }
            to.writeHead(answer.statusCode!, answer.headers);
            pipeline(answer, to, () => {});
          });
          pipeline(from, own, (error) => { if (error) to.destroy(); });
        });
        await new Promise<void>((done) => { proxy.listen(0, '127.0.0.1', done); });
        await use({ server: `http://127.0.0.1:${(proxy.address() as AddressInfo).port}` });
        proxy.closeAllConnections();
        proxy.close();
      },
    });

    test('the page needs no HTTPS', async ({ page, hub }) => {
      await page.goto(`/#${await hub.code('Phone')}`);
      expect(await page.evaluate(() => isSecureContext)).toBe(false);
      await button(page).click();
      await shows(page, 'Desk', 'Studio');
      await hub.revoke('Phone');
      await expect(field(page)).toBeVisible({ timeout: 10_000 });
      await field(page).fill(await hub.code('Phone'));
      await button(page).click();
      await shows(page, 'Desk', 'Studio');
      await page.reload();
      await shows(page, 'Desk', 'Studio');
      await expect(page.locator('.card .on')).toHaveText(['online', 'online']);
    });
  });

  test.describe('a minute later', () => {
    test.use({ hub: ({ silent }, use) => use(silent) });
    test('silent machines are offline, and only the desktop has an alert', async ({ page, hub }) => {
      test.setTimeout(100_000);
      await pair(page, hub);
      await expect(page.locator('.card .on')).toHaveText([/^(offline|silent)/, /^offline/], { timeout: 80_000 });
      await expect(total(page, 'alerts').locator('.big')).toHaveText('1', LINE);
      await expect(total(page, 'machines').locator('.big')).toHaveText('0 of 2', LINE);
      await expect(cardOf(page, 'Desk')).toHaveClass(/alert/);
      await expect(part(page, 'Studio', '.foot')).toHaveText(/^Last seen \d\d:\d\dLaptops may sleep, no alert$/);
      await expect(total(page, 'energy').locator('.big')).toHaveText(/^(<1|[1-9]) Wh/);
    });
  });
});
