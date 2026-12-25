<script lang="ts">
  import { clock } from './age.ts';
  import type { Key } from './keys.ts';
  import Sign from './Sign.svelte';
  import { CHIPS, SIGNS } from './words.ts';

  /** `text` is what somebody sees, and `next` what a press does now. */
  let { word, now, actions }: {
    word: keyof typeof CHIPS; now: number; actions: { key: Key; text: string; next: string; run: () => void }[];
  } = $props();
</script>

<!-- Only keys that change something right now. -->
<footer class="keys">
  {#each actions as { key, text, next, run } (key)}
    <button aria-label="{text}: {next}" title="{text}: {next}" aria-keyshortcuts={key} onclick={run}
    ><b>{key}</b> {text}</button>
  {/each}
  <span class={word}><Sign name={SIGNS[word]} />{CHIPS[word]}{word === 'live' ? ` ${clock(now, now)}` : ''}</span>
</footer>
