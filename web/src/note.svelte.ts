// Which note is open, and what opens it: a click, or a mouse that waits on a button.
import type { Behind } from './totals.ts';

export type Kind = Behind | 'alerts' | 'views' | 'hub';

export interface Open {
  kind: Kind;
  /** The button. The focus goes back to it. */
  from: HTMLElement;
  /** After a click the note stays open when the mouse goes away. */
  isHeld: boolean;
}

const WAIT_MS = 300;

/** A small window and a finger get a sheet from below. */
export const isSheet = (): boolean => matchMedia('(max-width: 813px), (pointer: coarse)').matches;

class Note {
  open: Open | null = $state.raw(null);
  #timer: ReturnType<typeof setTimeout> | undefined;

  /** After a click. The next one on the same button closes the note. */
  hold(kind: Kind, from: HTMLElement) {
    if (this.open?.from === from && this.open.isHeld) {
      this.close();
      from.focus({ preventScroll: true });
      return;
    }
    this.stay();
    this.open = { kind, from, isHeld: true };
  }

  /** The mouse is on the button. */
  wait(kind: Kind, from: HTMLElement) {
    if (isSheet() || this.open?.isHeld) return;
    this.stay();
    this.#timer = setTimeout(() => { this.open = { kind, from, isHeld: false }; }, WAIT_MS);
  }

  /** The mouse has gone from the button or from the note. */
  leave = () => {
    this.stay();
    this.#timer = setTimeout(() => { if (!this.open?.isHeld) this.close(); }, WAIT_MS);
  };

  stay = () => clearTimeout(this.#timer);

  close() {
    this.stay();
    this.open = null;
  }
}

export const note = new Note();
