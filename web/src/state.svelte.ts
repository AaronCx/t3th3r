// The connection to the hub and what came through it. `link.ts` says what has to be open, and this opens
// it and ends it.
import { hubNow } from './age.ts';
import type { components } from './api.d.ts';
import { limited } from './ask.ts';
import { addHistory, asked, due, follow, QUESTION, refused, type Fleet, type Lines } from './lines.ts';
import { newLink, newPage, step, type Event } from './link.ts';
import { lastPage } from './settings.ts';

type Schemas = components['schemas'];
type Devices = Schemas['Devices'];

/** The version of this page. */
const OWN = new URL(import.meta.url).searchParams.get('v') ?? '';

class Hub {
  /** The own clock when something happened last. */
  time = $state(Date.now());
  link = $state.raw(newLink(this.time));
  /** The newest answer or event. */
  all: Devices | null = $state.raw(null);
  /** The graphs. */
  lines: Fleet = $state.raw(new Map());
  /** The version of the page that the hub has now, if this one has to load itself again for it. */
  newer: string | null = $state(null);
  /** Ends the open question or stream. */
  #end = new AbortController();
  /** Ends the open question for a history. There is never more than one, because the hub lets them wait for
   * each other. */
  #question: AbortController | null = null;

  /** Takes everything that happens, and what came with it. */
  send(event: Event, all?: Devices) {
    const { start, phase, clears } = this.link;
    this.time = Date.now();
    this.link = step(this.link, event, this.time);
    const isNew = this.link.start !== start;
    if (isNew) {
      this.#end.abort();
      this.#end = new AbortController();
      this.#question?.abort();
      this.#question = null;
      this.newer = null;
    }
    // A clock was set, so the old points have wrong times.
    if (this.link.clears !== clears) this.lines = new Map();
    if (!isNew && all && 'start' in event && event.start === start) {
      this.all = all;
      this.#follow(all, event.kind === 'event' && phase !== 'live');
    }
    if (isNew || this.link.phase !== phase) {
      if (this.link.phase === 'ask') this.#ask();
      if (this.link.phase === 'open') this.#listen();
      if (this.link.phase === 'live') this.#compare();
    }
    this.#past();
  }

  #follow(all: Devices, isFirst: boolean) {
    try {
      this.lines = follow(this.lines, all, isFirst);
    } catch {
      // The hub is newer than this page. The page says so, and the connection goes on.
      this.lines = new Map();
    }
  }

  /** Asks for the history of the next machine that needs it. */
  async #past() {
    const { phase, times } = this.link;
    const id = phase === 'live' && times && !this.#question ? due(this.lines, hubNow(times, this.time)) : null;
    if (id === null) return;
    const question = new AbortController();
    this.#question = question;
    this.#change(id, asked);
    let past: Schemas['History'] | undefined;
    let isRefused = false;
    try {
      const address = `/t3th3r/v1/history?device=${encodeURIComponent(id)}&${QUESTION}`;
      // After the limit the next machine gets its turn.
      past = await limited(async (signal) => {
        const answer = await fetch(address, { signal });
        isRefused = answer.status === 400;
        return answer.status === 200 ? answer.json() : undefined;
      }, question);
    } catch {
      // The line stays as it is.
    }
    // Another connection has begun, and it asks for itself.
    if (this.#question !== question) return;
    this.#question = null;
    if (isRefused) this.#change(id, refused);
    const main = this.all?.devices.find((device) => device.id === id)?.main_gpu ?? null;
    try {
      if (past) this.#change(id, (lines) => addHistory(lines, past, main));
    } catch {
      // It is no history.
    }
    this.#past();
  }

  /** The machine can be gone meanwhile. */
  #change(id: string, change: (lines: Lines) => Lines) {
    const lines = this.lines.get(id);
    if (lines) this.lines = new Map(this.lines).set(id, change(lines));
  }

  async #ask() {
    const { start } = this.link;
    let event: Event = { kind: 'failed', start };
    let all: Devices | undefined;
    try {
      const answer = await fetch('/t3th3r/v1/devices', { signal: this.#end.signal });
      const { status } = answer;
      if (status === 200) all = await answer.json();
      event = { kind: 'answer', start, status, now_ms: all?.now_ms ?? null };
    } catch {
      // There is no answer, or it is no JSON.
    }
    this.send(event, all);
  }

  /** Somebody can have updated the hub since this page has loaded. */
  async #compare() {
    const question = new AbortController();
    this.#end.signal.addEventListener('abort', () => question.abort());
    let html = '';
    try {
      html = await limited(async (signal) => {
        const answer = await fetch('/', { signal });
        return answer.status === 200 ? answer.text() : '';
      }, question);
    } catch {
      // Then nobody knows.
    }
    this.newer = newPage(html, OWN, lastPage(() => sessionStorage));
  }

  // The browser would open the stream again by itself. After `closed` that ends another page, and after a 401
  // it gives up without a reason.
  #listen() {
    const { start } = this.link;
    const stream = new EventSource('/t3th3r/v1/stream');
    this.#end.signal.addEventListener('abort', () => stream.close());
    stream.onmessage = ({ data }) => {
      const all: Devices = JSON.parse(data);
      this.send({ kind: 'event', start, now_ms: all.now_ms }, all);
    };
    stream.addEventListener('closed', () => this.send({ kind: 'closed', start }));
    stream.onerror = () => this.send({ kind: 'failed', start });
  }
}

export const hub = new Hub();
