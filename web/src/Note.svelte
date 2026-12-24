<script lang="ts">
  import { flushSync, onMount, type Snippet, untrack } from 'svelte';
  import { isSheet, note } from './note.svelte.ts';

  /** `news` is what can change while the note is open. `isOld`: the hub has been silent for some seconds. */
  let { title, news, isOld, children }: {
    title: string; news: unknown; isOld: boolean; children: Snippet<[() => void]>;
  } = $props();

  const WIDTH = 340;
  /** What stays free at the sides of the window. */
  const EDGE = 12;
  // Another button opens another note.
  const from = untrack(() => note.open!.from);
  const isHeld = () => note.open?.isHeld === true;
  const hasSheet = isSheet();
  const { left, bottom } = from.getBoundingClientRect();
  const page = document.documentElement;
  const top = bottom + 6;
  let box: HTMLDialogElement;
  let inner: HTMLElement;
  /** Whether the last press began outside. A text that somebody selects can end there. */
  let isOutside = false;
  /** Whether a key came after the last press. Only then the button gets a frame with the focus. */
  let hasKey = false;

  onMount(() => {
    if (hasSheet) {
      box.showModal();
      // That gave the focus to the first button, and WebKit draws a frame around it also after a tap.
      box.focus();
    } else {
      // Without show(), which takes the focus also when only the mouse is there.
      box.open = true;
    }
  });
  // Also if the line with the focus is gone after an event.
  $effect(() => {
    void news;
    if (isHeld() && !box.contains(document.activeElement)) box.focus();
  });

  function close() {
    if (note.open?.from !== from) return;
    const wasHeld = isHeld();
    const { activeElement: active } = document;
    const isFree = active === document.body || box.contains(active);
    note.close();
    // Nothing behind an open sheet can take the focus.
    flushSync();
    // WebKit would draw the frame also after a tap. TypeScript does not know the second one yet.
    const how = { preventScroll: true, focusVisible: hasKey };
    if (wasHeld && isFree) from.focus(how);
  }

  function onpointerdown({ target }: PointerEvent) {
    hasKey = false;
    const isInside = inner.contains(target as Node);
    // Somebody can select a text here and then leave with the mouse.
    if (isInside && !isHeld()) note.hold(note.open!.kind, from);
    isOutside = !isInside && !from.contains(target as Node);
  }

  /** The focus goes on to something else. A click can also give it to the own button. */
  function onfocusin({ target }: FocusEvent) {
    if (!hasSheet && isHeld() && ![box, from].some((one) => one.contains(target as Node))) close();
  }
</script>

<svelte:window
  {onpointerdown} {onfocusin}
  onclick={() => { if (isOutside) close(); }}
  onkeydown={({ key }) => { hasKey = true; if (key === 'Escape') close(); }}
  onresize={() => { if (!hasSheet) close(); }}
/>

<!-- A sheet covers the page. A box under a value lets it live. -->
<dialog
  bind:this={box} tabindex="-1" class={['note', hasSheet && 'sheet', isOld && 'old']} aria-labelledby="note" onclose={close}
  style:left={hasSheet ? null : `${Math.max(EDGE, Math.min(left - 1, page.clientWidth - WIDTH - 2 * EDGE))}px`}
  style:top={hasSheet ? null : `${top + scrollY}px`}
  style:max-height={hasSheet ? null : `${Math.max(200, innerHeight - top - EDGE)}px`}
  onpointerenter={note.stay} onpointerleave={note.leave}
>
  <div class="in" bind:this={inner}>
    <header>
      <h3 id="note">{title}</h3>
      <button class="cross" onclick={close} aria-label="Close">
        <svg width="18" height="18" viewBox="0 0 16 16" aria-hidden="true"><path d="M3 3l10 10M13 3 3 13" /></svg>
      </button>
    </header>
    {@render children(close)}
  </div>
</dialog>
