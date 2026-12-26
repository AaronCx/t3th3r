<script lang="ts">
  import type { Card } from './card.ts';

  let { name }: { name: Card['picture'] } = $props();
</script>

<svg class="picture" width="64" height="56" viewBox="0 0 64 56" aria-hidden="true">
  {#if name === 'laptop'}
    <rect x="11" y="10" width="42" height="29" rx="2.5" fill="#4A4F59" />
    <rect x="13" y="12" width="38" height="25" rx="1" fill="#2A3342" />
    <path d="M4 40h56l-3 4H7Z" fill="#8C8983" />
  {:else if name === 'mini'}
    <rect x="6" y="20" width="52" height="21" rx="6" fill="#D6D4D0" />
    <rect x="6" y="20" width="52" height="7" rx="3.5" fill="#F1EFEC" />
    <circle cx="15" cy="34" r="1.5" fill="#55534F" />
    <rect x="21" y="32.7" width="6" height="2.6" rx="1.3" fill="#55534F" />
    <rect x="30" y="32.7" width="6" height="2.6" rx="1.3" fill="#55534F" />
    <circle cx="51" cy="34" r="1.2" fill="#FFF" />
    <rect x="14" y="41" width="36" height="2.5" rx="1" fill="#8C8983" />
  {:else if name === 'tower'}
    <rect x="17" y="3" width="30" height="50" rx="4" fill="#3A404C" />
    <rect x="20" y="6" width="24" height="44" rx="2.5" fill="#20252F" />
    <circle cx="32" cy="17" r="7.5" fill="none" stroke="var(--gpu)" stroke-width="2" />
    <circle cx="32" cy="17" r="2" fill="var(--gpu)" />
    <circle cx="32" cy="36" r="7.5" fill="none" stroke="var(--memory)" stroke-width="2" />
    <circle cx="32" cy="36" r="2" fill="var(--memory)" />
    <rect x="21" y="53" width="6" height="2" fill="#2A2F39" />
    <rect x="37" y="53" width="6" height="2" fill="#2A2F39" />
  {:else}
    <rect x="10" y="13" width="44" height="32" rx="4" fill="#3A404C" />
    <rect x="13" y="16" width="38" height="26" rx="2.5" fill="#20252F" />
    <rect x="18" y="34" width="14" height="2.6" rx="1.3" fill="#8C8983" />
    <circle cx="45" cy="35.3" r="1.6" fill="#8C8983" />
  {/if}
</svg>
