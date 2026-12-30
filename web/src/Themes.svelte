<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { keyOf, step } from './keys.ts';
  import { note } from './note.svelte.ts';
  import { SCHEMES } from './schemes.ts';

  /** `scheme` is the one of the page, and `onscheme` changes it at once. `before` is the one from before the list
   * opened. */
  let { scheme, before = $bindable(), onscheme, close }: {
    scheme: string; before: string; onscheme: (scheme: string) => void; close: () => void;
  } = $props();
  before = untrack(() => scheme);

  let list: HTMLElement;

  const isSheet = () => list.closest('.sheet') !== null;
  /** Above a sheet, the bars of the first card show the colors. */
  function toCard() {
    const card = document.querySelector('.card');
    if (isSheet() && card) scrollBy(0, card.getBoundingClientRect().top - 10);
  }

  onMount(() => {
    // The box around the list has to open first, and takes the focus.
    tick().then(() => list.querySelector<HTMLElement>('[aria-pressed="true"]')?.focus(note.how));
    if (!isSheet()) return;
    const top = scrollY;
    toCard();
    return () => scrollTo(0, top);
  });

  /** The key that opens the list goes on in it, so that one key is enough. */
  function onkeydown(event: KeyboardEvent) {
    // The note closes itself.
    if (event.key === 'Escape') onscheme(before);
    const from = SCHEMES.findIndex(([id]) => id === scheme);
    const to = keyOf(event) === 't' ? (from + 1) % SCHEMES.length
      : step(event, ['ArrowUp', 'ArrowDown'], from, SCHEMES.length);
    if (to === null) return;
    event.preventDefault();
    event.stopPropagation();
    onscheme(SCHEMES[to]![0]);
    list.querySelectorAll('button')[to]!.focus();
  }

  function onclick({ currentTarget }: MouseEvent & { currentTarget: HTMLElement }, id: string) {
    if (id === scheme) {
      close();
      return;
    }
    onscheme(id);
    // WebKit on a Mac gives a button no focus at a click, and Enter would not keep the theme then.
    currentTarget.focus(note.how);
  }
</script>

<svelte:window onkeydowncapture={onkeydown} onresize={toCard} />

<!-- Enter or a click on the one that is chosen already closes the list. -->
<ul class="themes" bind:this={list}>
  {#each SCHEMES as [id, name] (id)}
    <li>
      <button
        class={['theme', id || 'first']} aria-pressed={id === scheme}
        onclick={(event) => onclick(event, id)}
      >
        {name}
        <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true"><path d="M3 8l4 4 6-8" /></svg>
        <span class="inks"><b></b><b></b><b></b><b></b><b></b><b></b></span>
      </button>
    </li>
  {/each}
</ul>
<p class="fine">t: the next one. Enter keeps it. Esc brings the old one back.</p>
<p class="finger">Only on this device.</p>
