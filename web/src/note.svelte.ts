// Which note is open, and what opens it: a click, or a mouse that waits on a button.
import type { Place } from './source.ts';
import type { Behind } from './totals.ts';

/** `machine` and `program` have the details of one, a `Place` is a value on a card, `size` explains the memory of the
 * programs, `keys` the whole page, and `theme` is the list of the colors. */
export type Kind = Behind | Place | 'machine' | 'program' | 'size' | 'alerts' | 'views' | 'hub' | 'keys' | 'theme';

export interface Open {
  kind: Kind;
  /** The `id` of the machine. Null if the note is about all of them. */
  device: string | null;
  /** The button. The focus goes back to it. */
  from: HTMLElement;
  /** After a click the note stays open when the mouse goes away. */
  isHeld: boolean;
  /** It covers the page, and nobody can use or hear what is behind it. */
  isModal: boolean;
}

const WAIT_MS = 300;

/** What needs more room than there is under a value. */
export const isLarge = (kind: Kind): boolean => ['machine', 'program', 'keys'].includes(kind);

/** A small window and a finger get a sheet from below. */
export const isSheet = (): boolean => matchMedia('(max-width: 813px), (pointer: coarse)').matches;

class Note {
  open: Open | null = $state.raw(null);
  /** When the last one closed, by the own clock. */
  closed = 0;
  /** Whether a key came after the last press. */
  hasKey = false;
  #timer: ReturnType<typeof setTimeout> | undefined;
  /** The button that the mouse has come to. */
  #over: HTMLElement | null = null;
  #mouse: { x: number; y: number } | null = null;

  /** After a click. The next one on the same button closes the note. */
  hold(kind: Kind, device: string | null, from: HTMLElement) {
    if (this.open?.from === from && this.open.kind === kind && this.open.isHeld) {
      this.close();
      from.focus({ preventScroll: true });
      return;
    }
    this.stay();
    this.open = { kind, device, from, isHeld: true, isModal: isSheet() || isLarge(kind) };
  }

  /** The mouse moves on the button. If the page has moved and the mouse rests, nobody has asked for a note, but WebKit
   * reports a movement too, to the same place. */
  wait(kind: Kind, device: string | null, event: PointerEvent & { currentTarget: HTMLElement }) {
    const { currentTarget: from, pointerType, clientX: x, clientY: y } = event;
    if (pointerType !== 'mouse' || this.#over === from || (x === this.#mouse?.x && y === this.#mouse.y)) return;
    this.#over = from;
    if (isSheet() || this.open?.isHeld) return;
    this.stay();
    this.#timer = setTimeout(() => { this.open = { kind, device, from, isHeld: false, isModal: false }; }, WAIT_MS);
  }

  /** How something gets the focus: with a frame only after a key. WebKit would draw it also after a tap. TypeScript
   * does not know the second one yet. */
  get how() {
    return { preventScroll: true, focusVisible: this.hasKey };
  }

  /** After each movement on the page. */
  moved = ({ clientX: x, clientY: y }: PointerEvent) => { this.#mouse = { x, y }; };

  /** The mouse has gone from the button or from the note. */
  leave = () => {
    this.#over = null;
    this.stay();
    this.#timer = setTimeout(() => { if (!this.open?.isHeld) this.close(); }, WAIT_MS);
  };

  stay = () => clearTimeout(this.#timer);

  close() {
    this.stay();
    this.closed = Date.now();
    this.open = null;
  }

  /** One under a value goes when its value moves away. */
  closeSmall() {
    if (!this.open || this.open.isModal) return;
    const { from, isHeld } = this.open;
    this.close();
    if (isHeld) from.focus({ preventScroll: true });
  }
}

export const note = new Note();
