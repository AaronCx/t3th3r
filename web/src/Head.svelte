<script lang="ts">
  import { clock } from './age.ts';
  import Logo from './Logo.svelte';
  import Sign from './Sign.svelte';
  import { CHIPS } from './words.ts';

  let { word, now }: { word: keyof typeof CHIPS; now: number } = $props();

  const SIGNS = {
    connecting: 'unknown', live: 'online', reconnecting: 'stale', unreachable: 'look', closed: 'paused',
  } as const;
</script>

<header class="top">
  <span class="logo"><Logo size={20} /></span>
  <!-- The dots are the other views. -->
  <span class="mode"><b>Fleet Monitor</b><i></i><i></i><i></i><i></i></span>
  <strong>T3TH3R</strong>
  <span class={['state', word]}>
    <Sign name={SIGNS[word]} /><span>{CHIPS[word]}{#if word === 'live'}<span class="at">{` ${clock(now, now)}`}</span>{/if}</span>
  </span>
  <span class="spend"><b>—</b> today</span>
</header>
