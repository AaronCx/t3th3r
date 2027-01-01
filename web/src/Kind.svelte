<script lang="ts">
  /** A shape for each kind of model server. One that the page does not know has none. */
  let { name }: { name: string } = $props();
</script>

{#if name === 'ollama'}
  <svg
    class="kind" width="12" height="12" viewBox="0 0 12 12" stroke="currentColor" stroke-width="1.4" aria-hidden="true"
  >
    <path d="M6 .8 11.2 6 6 11.2.8 6Z" />
  </svg>
{/if}
