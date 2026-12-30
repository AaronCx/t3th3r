<script lang="ts">
  import { flushSync, onMount, type Snippet, untrack } from 'svelte';
  import Name from './Name.svelte';
  import type { Name as Names } from './names.ts';
  import { isSheet, note } from './note.svelte.ts';

  /** `name` stands behind the title. `news` is what can change while the note is open. `isOld`: these are values from
   * before a silence. `isLarge`: this needs more room than there is under a value. `more` stands beside the title. */
  let { title, name = null, news, isOld, isLarge = false, more, children }: {
    title: string; name?: Names | null; news: unknown; isOld: boolean; isLarge?: boolean;
    more: Snippet; children: Snippet<[() => void]>;
  } = $props();

  /** What stays free at the edges of the window. */
  const EDGE = 12;
  /** Between the value and the box. */
  const GAP = 6;
  // Another button opens another note.
  const { kind, device, from, isModal } = untrack(() => note.open!);
  const isHeld = () => note.open?.isHeld === true;
  let hasSheet = $state(isSheet());
  let value = from.getBoundingClientRect();
  const page = document.documentElement;
  /** On the page, so that the box moves with its value. The list of the themes stays where it is in the window. */
  let left = $state(0);
  let top = $state(0);
  let box: HTMLDialogElement;
  let inner: HTMLElement;
  /** Whether the last press began outside. A text that somebody selects can end there. */
  let isOutside = false;

  /** Under the value, above it or beside it, wherever there is room. Only a window without any gets the box on the
   * value, which stands in the note too. */
  function place() {
    // An event can have taken the button away.
    if (from.isConnected) value = from.getBoundingClientRect();
    const { offsetWidth: width, offsetHeight: height } = box;
    const end = document.querySelector('.keys')?.getBoundingClientRect().top ?? Infinity;
    const lowest = Math.min(page.clientHeight, end) - EDGE - height;
    const rightmost = page.clientWidth - 2 * EDGE - width;
    let x = Math.max(EDGE, Math.min(value.left - 1, rightmost));
    let y = value.bottom + GAP;
    if (y > lowest) {
      y = value.top - GAP - height;
      if (y < EDGE) {
        y = Math.max(EDGE, Math.min(value.top, lowest));
        if (value.right + GAP <= rightmost) x = value.right + GAP;
        else if (value.left - GAP - width >= EDGE) x = value.left - GAP - width;
      }
    }
    if (kind !== 'theme') [left, top] = [x + scrollX, y + scrollY];
    // From the menu it opens in the place of the menu, and otherwise at the lower right, so that the machines are visible.
    else [left, top] = from.matches('.mode') ? [x, y] : [rightmost + EDGE, Math.max(EDGE, lowest)];
  }

  onMount(() => {
    if (isModal) {
      box.showModal();
      // That gave the focus to the first button, and WebKit draws a frame around it also after a tap.
      box.focus();
      const hidden = value.bottom + GAP - box.getBoundingClientRect().top;
      // The list of the themes has its own place on the page.
      if (isLarge || kind === 'theme' || hidden <= 0) return;
      // The value stays visible above the sheet, if the page is long enough for that.
      const before = scrollY;
      scrollBy(0, Math.min(hidden, value.top - GAP));
      return () => scrollTo(0, before);
    }
    // Without show(), which takes the focus also when only the mouse is there.
    box.open = true;
    place();
    // The text can get longer with an event.
    let last = box.offsetHeight;
    const watcher = new ResizeObserver(() => {
      if (box.offsetHeight !== last) place();
      last = box.offsetHeight;
    });
    watcher.observe(box);
    return () => watcher.disconnect();
  });
  // Also if the line with the focus is gone after an event.
  $effect(() => {
    void news;
    if (isHeld() && !box.contains(document.activeElement)) box.focus({ preventScroll: true });
  });

  function close() {
    if (note.open?.from !== from) return;
    const wasHeld = isHeld();
    const { activeElement: active } = document;
    const isFree = active === document.body || box.contains(active);
    note.close();
    // Nothing behind an open sheet can take the focus.
    flushSync();
    // An event can have taken the button away.
    if (wasHeld && isFree) (from.isConnected ? from : document.querySelector<HTMLElement>('.state'))?.focus(note.how);
  }

  function onpointerdown({ target }: PointerEvent) {
    const isInside = inner.contains(target as Node);
    // Somebody can select a text here and then leave with the mouse.
    if (isInside && !isHeld()) note.hold(kind, device, from);
    isOutside = !isInside && !from.contains(target as Node);
  }

  /** The focus goes on to something else. A click can also give it to the own button. */
  function onfocusin({ target }: FocusEvent) {
    if (!isModal && isHeld() && ![box, from].some((one) => one.contains(target as Node))) close();
  }
</script>

<svelte:window
  {onpointerdown} {onfocusin}
  onclick={() => { if (isOutside) close(); }}
  onkeydown={({ key }) => { if (key === 'Escape') close(); }}
  onresize={() => { if (isLarge) hasSheet = isSheet(); else if (!isModal) close(); }}
/>

<!-- A sheet covers the page. A box beside a value lets it live. -->
<dialog
  bind:this={box} tabindex="-1" aria-labelledby={isLarge && kind !== 'keys' ? 'note panel' : 'note'} onclose={close}
  class={['note', hasSheet && 'sheet', isLarge && 'large', isOld && 'old', kind === 'theme' && 'choose']}
  style:left={isModal ? null : `${left}px`}
  style:top={isModal ? null : `${top}px`}
  style:max-height={isModal ? null : `${page.clientHeight - 2 * EDGE}px`}
  onpointerenter={note.stay} onpointerleave={note.leave}
>
  <div class="in" bind:this={inner}>
    <header>
      <h2 id="note" title={name && name.text + name.number}>{title}{#if name}{', '}<Name {name} />{/if}</h2>
      {@render more()}
      <button class="cross" onclick={close} aria-label="Close">
        <svg width="18" height="18" viewBox="0 0 16 16" aria-hidden="true"><path d="M3 3l10 10M13 3 3 13" /></svg>
      </button>
    </header>
    {@render children(close)}
  </div>
</dialog>
