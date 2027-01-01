<script lang="ts">
  /** A shape for each kind of model server. One that the page does not know has none. */
  let { name }: { name: string } = $props();
  const SHAPES = new Map([
    ['ollama', 'M6 .8 11.2 6 6 11.2.8 6Z'],
    ['lm_studio', 'M.8 1.7h7.6v3.2H.8ZM3.6 7.1h7.6v3.2H3.6Z'],
  ]);
  const shape = $derived(SHAPES.get(name));
</script>

{#if shape}
  <svg
    class="kind" width="12" height="12" viewBox="0 0 12 12" stroke="currentColor" stroke-width="1.4" aria-hidden="true"
  >
    <path d={shape} />
  </svg>
{/if}
