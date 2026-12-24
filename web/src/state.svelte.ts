// The connection to the hub and what came through it. `link.ts` says what has to be open, and this opens
// it and ends it.
import type { components } from './api.d.ts';
import { newLink, step, type Event } from './link.ts';

type Devices = components['schemas']['Devices'];

class Hub {
  /** The own clock when something happened last. */
  time = $state(Date.now());
  link = $state.raw(newLink(this.time));
  /** The newest answer or event. */
  all: Devices | null = $state.raw(null);
  /** Ends the open question or stream. */
  #end = new AbortController();

  /** Takes everything that happens, and what came with it. */
  send(event: Event, all?: Devices) {
    const { start, phase } = this.link;
    this.time = Date.now();
    this.link = step(this.link, event, this.time);
    const isNew = this.link.start !== start;
    if (isNew) {
      this.#end.abort();
      this.#end = new AbortController();
    } else if (all && 'start' in event && event.start === start) {
      this.all = all;
    }
    if (isNew || this.link.phase !== phase) {
      if (this.link.phase === 'ask') this.#ask();
      if (this.link.phase === 'open') this.#listen();
    }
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
