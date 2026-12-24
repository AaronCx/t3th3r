// A small server with the built files, which sends the same headers as the hub. The test gives the
// answers of the API and the events of the stream. Every test here also fails on an error in the
// console, on something that the policy of the page blocks, and on a request to another address.
import { expect, type Page, test as base } from '@playwright/test';
import { readFileSync } from 'node:fs';
import { createServer, type ServerResponse } from 'node:http';
import type { AddressInfo } from 'node:net';
import { text } from 'node:stream/consumers';
import { type Devices, nobody } from './answers.ts';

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
  '/page.css': ['text/css; charset=utf-8', read('page.css')],
  '/icon.png': ['image/png', read('icon.png')],
};

/** The status of an answer. A null means that the hub is gone from now on, because WebKit asks again by
 * itself if a connection breaks. A promise is a late answer. */
export type Answer = number | null | Promise<number | null>;

export class Fake {
  /** What the API answers, one after the other, and then always 200. */
  answers: Answer[] = [];
  /** What it knows. A new stream begins with it. */
  devices: Devices = nobody();
  /** What the page asked. */
  asked: string[] = [];
  /** The last request that brought something. */
  sent: { type?: string; origin?: string; body: string } | undefined;
  /** The cookie of the last request to the API. */
  cookie: string | undefined;
  address = '';
  #isGone = false;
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
      response.end(file);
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

export const test = base.extend<{ hub: Fake; faults: string[] }>({
  hub: async ({}, use) => {
    const hub = new Fake();
    await hub.start();
    await use(hub);
    hub.stop();
  },
  baseURL: ({ hub }, use) => use(hub.address),
  faults: [async ({ page, hub }, use) => {
    const faults: string[] = [];
    page.on('pageerror', (error) => { faults.push(error.message); });
    page.on('console', (message) => {
      // The browser reports an answer like 401 itself.
      const isAnswer = message.location().url.startsWith(`${hub.address}/t3th3r/`);
      if (message.type() === 'error' && !isAnswer) faults.push(message.text());
    });
    page.on('request', (request) => {
      const { origin, pathname } = new URL(request.url());
      if (origin !== hub.address) faults.push(request.url());
      if (pathname.startsWith('/t3th3r/')) hub.asked.push(`${request.method()} ${pathname}`);
    });
    await page.addInitScript(() => {
      addEventListener('securitypolicyviolation', ({ effectiveDirective, blockedURI }) => {
        console.error(`blocked by ${effectiveDirective}: ${blockedURI}`);
      });
    });
    await use(faults);
    expect(faults).toEqual([]);
  }, { auto: true }],
});
export { expect };
