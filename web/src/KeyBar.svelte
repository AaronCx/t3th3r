<script lang="ts">
  import { clock } from './age.ts';
  import type { Chart } from './lines.ts';
  import Sign from './Sign.svelte';
  import { CHIPS, SIGNS } from './words.ts';

  /** `chart` is null while there is no graph. */
  let { word, now, chart, onchart }: {
    word: keyof typeof CHIPS; now: number; chart: Chart | null; onchart: () => void;
  } = $props();
</script>

<!-- Only keys that change something right now. -->
<footer class="keys">
  {#if chart}
    <button
      aria-label="Chart: show {chart === 'power' ? 'CPU and GPU' : 'power'}" aria-keyshortcuts="c" onclick={onchart}
    ><b>c</b> Chart</button>
  {/if}
  <span class={word}><Sign name={SIGNS[word]} />{CHIPS[word]}{word === 'live' ? ` ${clock(now, now)}` : ''}</span>
</footer>
