<script lang="ts">
  import Sign from './Sign.svelte';
  import { CLOSED, nextTry, unanswered } from './words.ts';

  /** `heard` is the time of the last answer, and `error` its status if it was one. `next` is in seconds, and null
   * while the page tries. */
  let { word, heard, error, next, onclick }: {
    word: 'closed' | 'unreachable'; heard: string | null; error: number | null; next: number | null;
    onclick: () => void;
  } = $props();
</script>

<!-- In the Fleet bar, and on a phone in a box above everything. -->
<div class={['told', word]}>
  {#if word === 'closed'}
    <p>{CLOSED}</p>
  {:else}
    <Sign name="look" />
    <p>
      {unanswered(heard, error)}
      {#if error === null}<span class="narrow">Is Tailscale on?</span>{/if}
      <span class="next">{nextTry(next)}</span>
    </p>
  {/if}
  <!-- Another click during a try would only begin it again. -->
  <button onclick={() => { if (word === 'closed' || next !== null) onclick(); }}>
    {word === 'closed' ? 'Go on here' : 'Try now'}
  </button>
</div>
