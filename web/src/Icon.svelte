<script lang="ts">
  import type { Field } from './card.ts';

  let { name }: { name: Field['kind'] } = $props();
</script>

<svg class="icon" width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" stroke-linecap="round" aria-hidden="true">
  {#if name === 'cpu'}
    <rect x="4" y="4" width="8" height="8" rx="1.5" />
    <rect x="6.5" y="6.5" width="3" height="3" />
    <path d="M6 1.5V4M10 1.5V4M6 12v2.5M10 12v2.5M1.5 6H4M1.5 10H4M12 6h2.5M12 10h2.5" />
  {:else if name === 'gpu' || name === 'vram'}
    <rect x="1.5" y="4" width="13" height="7.5" rx="1.5" />
    <circle cx="5.3" cy="7.75" r="1.7" />
    <circle cx="10.7" cy="7.75" r="1.7" />
    <path d="M4 11.5v2M7 11.5v2" />
  {:else if name === 'heat'}
    <path d="M6.3 9.2V3.2a1.7 1.7 0 0 1 3.4 0v6a3.1 3.1 0 1 1-3.4 0Z" />
    <path d="M8 6v5.5" />
  {:else if name === 'power'}
    <path d="M9 1.5 3.5 9H8l-1 5.5L12.5 7H8Z" />
  {:else}
    <rect x="1.5" y="4.5" width="13" height="6" rx="1" />
    <path d="M4.5 6.5v2M8 6.5v2M11.5 6.5v2M3.5 10.5v2M6.5 10.5v2M9.5 10.5v2M12.5 10.5v2" />
  {/if}
</svg>
