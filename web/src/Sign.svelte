<script lang="ts">
  import type { Card } from './card.ts';

  // A shape for each state, because not everybody sees the colors.
  let { name }: { name: Card['state']['sign'] } = $props();
</script>

<svg class={['sign', name]} width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" aria-hidden="true">
  {#if name === 'online'}
    <circle cx="6" cy="6" r="4.5" fill="currentColor" stroke="none" />
  {:else if name === 'stale'}
    <circle cx="6" cy="6" r="3.7" stroke-width="1.6" />
    <path d="M6 1.5a4.5 4.5 0 0 0 0 9Z" fill="currentColor" stroke="none" />
  {:else if name === 'offline'}
    <circle cx="6" cy="6" r="3.7" stroke-width="1.6" />
  {:else if name === 'paused'}
    <path d="M2 1.5h3v9H2ZM7 1.5h3v9H7Z" fill="currentColor" stroke="none" />
  {:else if name === 'look'}
    <path d="M6 .9 11.5 10.8H.5Z" stroke-width="1.3" stroke-linejoin="round" />
    <path d="M6 4.3v3" stroke-width="1.4" />
    <circle cx="6" cy="9" r=".8" fill="currentColor" stroke="none" />
  {:else}
    <path d="M1.5 6h9" stroke-width="1.8" stroke-dasharray="2.2 1.5" />
  {/if}
</svg>
