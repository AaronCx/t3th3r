// A small server with the built files, which sends the same headers as the hub. The test gives the
// answers of the API and the events of the stream. Every test here also fails on an error in the
// console, on something that the policy of the page blocks, and on a request to another address.
import { expect, type Page, test as base } from '@playwright/test';
import { readFileSync } from 'node:fs';
import { createServer, type ServerResponse } from 'node:http';
import type { AddressInfo } from 'node:net';
import { text } from 'node:stream/consumers';
import { type Devices, type History, nobody, type Series } from './answers.ts';

const read = (file: string) => readFileSync(new URL(`../../../crates/hub/src/server/${file}`, import.meta.url));
// Rust leaves out what stands between a backslash at the end of a line and the next word.
const rules = (name: string) =>
  read('routes.rs').toString().match(new RegExp(`${name}: &str = "([^"]+)"`))![1].replace(/\\\s+/g, '');
const POLICY = rules('PAGE_POLICY');
/** What a paired browser sends with every request to the API. */
export const COOKIE = 't3th3r=invented';
const SET_COOKIE = `${COOKIE}; ${rules('COOKIE_RULES')}`;
const FILES: Record<string, [string, Buffer]> = {
  '/': ['text/html; charset=utf-8', read('page.html')],
  '/page.js': ['text/javascript; charset=utf-8', read('page.js')],
  '/scheme.js': ['text/javascript; charset=utf-8', read('scheme.js')],
  '/page.css': ['text/css; charset=utf-8', read('page.css')],
  '/icon.png': ['image/png', read('icon.png')],
};

/** The status of an answer. A null means that the hub is gone from now on, because WebKit asks again by
 * itself if a connection breaks. A promise is a late answer. */
export type Answer = number | null | Promise<number | null>;

/** What the hub knows about the last 5 minutes of a machine. A number is the status of another answer, and a text
 * is one that nobody can read. */
export type Past = Series[] | number | string;

export class Fake {
  /** What the API answers, one after the other, and then always 200. */
  answers: Answer[] = [];
  /** What it knows. A new stream begins with it. */
  devices: Devices = nobody();
  /** The past of each machine. A promise is a late answer. */
  past: (device: string) => Past | Promise<Past> = () => [];
  /** The times without data of each machine in it. */
  breaks: (device: string) => History['breaks'] = () => [];
  /** What the page asked, without the questions for the past. */
  asked: string[] = [];
  /** The machines of those questions. */
  questions: string[] = [];
  /** The most of them that were open at once. */
  most = 0;
  /** The last request that brought something. */
  sent: { type?: string; origin?: string; body: string } | undefined;
  /** The cookie of the last request to the API. */
  cookie: string | undefined;
  /** What the page is called after an update of the hub. Null is the built one. */
  version: string | null = null;
  address = '';
  #isGone = false;
  #open = 0;
  #streams = new Set<ServerResponse>();
  #server = createServer(async (request, response) => {
    const path = new URL(request.url!, 'http://hub').pathname;
    // Without this, Chromium sends a request again if a used connection breaks.
    response.setHeader('Connection', 'close');
    response.setHeader('Cache-Control', 'no-store');
    response.setHeader('X-Content-Type-Options', 'nosniff');
    response.setHeader('Cross-Origin-Resource-Policy', 'same-origin');
    if (FILES[path]) {
      const [type, file] = FILES[path];
      response.setHeader('Content-Type', type);
      response.setHeader('Content-Security-Policy', POLICY);
      response.setHeader('Referrer-Policy', 'no-referrer');
      const isNew = path === '/' && this.version !== null;
      response.end(isNew ? file.toString().replace(/\?v=\w+/g, `?v=${this.version}`) : file);
      return;
    }
    this.cookie = request.headers.cookie;
    const body = await text(request);
    if (body) {
      const { origin, 'content-type': type } = request.headers;
      this.sent = { type, origin, body };
    }
    if (path.endsWith('/stream') && !this.#isGone) {
      response.setHeader('Content-Type', 'text/event-stream');
      response.write('retry: 1000\n\n');
      this.#streams.add(response);
      response.on('close', () => { this.#streams.delete(response); });
      this.send();
      return;
    }
    if (path.endsWith('/history') && !this.#isGone) {
      await this.#answer(new URL(request.url!, 'http://hub').searchParams.get('device')!, response);
      return;
    }
    const status = this.answers.length > 0 ? await this.answers.shift()! : 200;
    this.#isGone ||= status === null;
    if (this.#isGone) {
      request.socket.destroy();
      return;
    }
    response.statusCode = status!;
    response.setHeader('Content-Type', 'application/json');
    if (request.method === 'POST' && status === 200) response.setHeader('Set-Cookie', SET_COOKIE);
    response.end(status === 200 ? JSON.stringify(this.devices) : '{}');
  });

  /** How many streams are open. */
  get streams() {
    return this.#streams.size;
  }

  /** One event for each open stream. */
  send(devices = this.devices) {
    this.devices = devices;
    this.#write(`data: ${JSON.stringify(devices)}\n\n`);
  }

  /** Ends the streams, as the hub does with the oldest one if there are too many. */
  close() {
    this.#write('event: closed\ndata: {"error":"too_many_streams"}\n\n');
    this.drop();
  }

  /** Ends the streams without a word. */
  drop() {
    for (const stream of this.#streams) stream.end();
  }

  /** The hub stops. It still has the files, so that the page can load. */
  leave() {
    this.#isGone = true;
    this.drop();
  }

  /** It runs again. */
  back() {
    this.#isGone = false;
  }

  async #answer(device: string, response: ServerResponse) {
    // The end of the one before can still be on its way.
    if (this.#open > 0) await new Promise((done) => { setTimeout(done, 100); });
    this.#open += 1;
    this.most = Math.max(this.most, this.#open);
    let isOpen = true;
    // Also if the page gives up.
    const end = () => {
      if (isOpen) this.#open -= 1;
      isOpen = false;
    };
    response.on('close', end);
    const past = await this.past(device);
    end();
    const { now_ms: to_ms } = this.devices;
    const breaks = this.breaks(device);
    const history: History = { device, from_ms: to_ms - 300_000, to_ms, step_ms: 1_000, series: [], breaks };
    response.setHeader('Content-Type', 'application/json');
    if (typeof past === 'number') response.statusCode = past;
    const all = typeof past === 'number' ? {} : { ...history, series: past };
    response.end(typeof past === 'string' ? past : JSON.stringify(all));
  }

  #write(event: string) {
    for (const stream of this.#streams) stream.write(event);
  }

  async start() {
    await new Promise<void>((done) => { this.#server.listen(0, '127.0.0.1', done); });
    this.address = `http://127.0.0.1:${(this.#server.address() as AddressInfo).port}`;
  }

  stop() {
    this.#server.close();
    this.#server.closeAllConnections();
  }
}

/** The browser shows another tab, or this one again. */
export async function hide(page: Page, isHidden: boolean) {
  await page.evaluate((isHidden) => {
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => isHidden });
    document.dispatchEvent(new Event('visibilitychange'));
  }, isHidden);
}

/** Collects what no page may do: an error, something that the policy blocks, a question to another address. */
export async function watch(page: Page, address: string): Promise<string[]> {
  const faults: string[] = [];
  page.on('pageerror', (error) => { faults.push(error.message); });
  page.on('console', (message) => {
    // The browser reports an answer like 401 itself. The page also asks for `/`.
    const { url } = message.location();
    const isAnswer = url.startsWith(`${address}/t3th3r/`)
      || (url === `${address}/` && message.text().startsWith('Failed to load resource'));
    if (message.type() === 'error' && !isAnswer) faults.push(message.text());
  });
  page.on('request', (request) => {
    if (new URL(request.url()).origin !== address) faults.push(request.url());
  });
  await page.addInitScript(() => {
    addEventListener('securitypolicyviolation', ({ effectiveDirective, blockedURI }) => {
      console.error(`blocked by ${effectiveDirective}: ${blockedURI}`);
    });
  });
  return faults;
}

export const test = base.extend<{ hub: Fake; faults: string[] }>({
  hub: async ({}, use) => {
    const hub = new Fake();
    await hub.start();
    await use(hub);
    hub.stop();
  },
  baseURL: ({ hub }, use) => use(hub.address),
  faults: [async ({ page, hub }, use) => {
    const faults = await watch(page, hub.address);
    page.on('request', (request) => {
      const { pathname, search, searchParams } = new URL(request.url());
      if (pathname.endsWith('/history')) hub.questions.push(searchParams.get('device')!);
      else if (pathname.startsWith('/t3th3r/')) hub.asked.push(`${request.method()} ${pathname}${search}`);
    });
    await use(faults);
    expect(faults).toEqual([]);
    // The hub lets the questions of one browser wait for each other.
    expect(hub.most).toBeLessThanOrEqual(1);
  }, { auto: true }],
});
export { expect };
