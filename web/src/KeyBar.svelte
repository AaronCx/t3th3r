<script module lang="ts">
  /** `key` can be several. `text` is what somebody sees, `next` what a press does now, and `about` what the key does
   * at all. */
  export interface Action {
    key: string;
    text: string;
    next: string;
    about: string;
    run: (from: HTMLElement) => void;
  }
</script>

<script lang="ts">
  import { clock } from './age.ts';
  import Sign from './Sign.svelte';
  import { CHIPS, SIGNS } from './words.ts';

  let { word, now, actions }: { word: keyof typeof CHIPS; now: number; actions: Action[] } = $props();
</script>

<!-- Only keys that change something right now. -->
<footer class="keys">
  {#each actions as { key, text, next, run } (key[0])}
    <!-- On a phone and in a narrow window the first word is enough. -->
    {const [first, second] = $derived(text.split(' '))}
    <button
      class={{ wide: key.length > 1 }} aria-label="{text}: {next}" title="{text}: {next}" aria-keyshortcuts={key}
      aria-haspopup={key === 't' || key === '?' ? 'dialog' : undefined}
      onclick={({ currentTarget }) => run(currentTarget)}
    ><b>{key}</b><span class={{ wide: key === '?' }}>{` ${first}`}</span
    >{#if second}<span class="wide second">{` ${second}`}</span>{/if}</button>
  {/each}
  <span class={word}><Sign name={SIGNS[word]} />{CHIPS[word]}{word === 'live' ? ` ${clock(now, now)}` : ''}</span>
</footer>
