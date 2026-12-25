// What somebody has chosen in the table of the programs or with the head of a card, and whether somebody is in the
// table right now.
import { tick } from 'svelte';
import { note } from './note.svelte.ts';
import type { Choice } from './programs.ts';

/** How long the rows still stay where they are. */
const HOLD_MS = 2_000;
/** Somebody can leave the mouse on the table and only look at it, for hours. */
const REST_MS = 30_000;

/** The details stand below the table, or somebody uses a finger and sees only a part of the page. */
const below = matchMedia('(max-width: 1215px), (pointer: coarse)');

class Chosen {
  /** Null before the first click, and after the way back to the programs. */
  picked: Choice | null = $state.raw(null);
  /** The `id` of a machine, or null for all. */
  tab: string | null = $state(null);
  /** All rows and not only the first ones. */
  isAll = $state(false);
  #isIn = $state(false);
  /** The last movement in the table, by the own clock. No state, because the page looks each second anyway. */
  #moved = 0;

  /** Whether the details open above the page. */
  hasDialog = $state(below.matches);

  constructor() {
    below.onchange = () => { this.hasDialog = below.matches; };
  }

  /** A pointer, a finger or a key came into the table, moves in it or has left it. */
  hold(isIn: boolean) {
    this.#moved = Date.now();
    this.#isIn = isIn;
  }

  /** Behind an open note nothing moves either, because the focus goes back to its row. */
  isHeld(time: number): boolean {
    // Somebody can set the clock back, and `time` is the one of the last second.
    const isSince = (then: number, ms: number) => Math.abs(time - then) < ms;
    return isSince(this.#moved, this.#isIn ? REST_MS : HOLD_MS)
      || note.open?.from.matches('.tr') || isSince(note.closed, HOLD_MS);
  }

  /** A click on a row or on the head of a card. */
  async pick(choice: Choice, from: HTMLElement) {
    this.picked = choice;
    const isMachine = choice.name === null;
    if (this.hasDialog) {
      note.hold(isMachine ? 'machine' : 'program', choice.device, from);
      return;
    }
    await tick();
    const panel = document.getElementById('details')!;
    // Beside a row its upper part is visible already, and the row must stay under the mouse.
    if (isMachine || panel.getBoundingClientRect().top < 0) panel.scrollIntoView({ block: 'nearest' });
    // From a row the arrows still have to work.
    if (isMachine) panel.focus({ preventScroll: true });
  }
}

export const chosen = new Chosen();
