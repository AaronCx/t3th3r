<script lang="ts">
  import { clock } from './age.ts';
  import Sign from './Sign.svelte';
  import { CHIPS, SIGNS } from './words.ts';

  let { word, now }: { word: keyof typeof CHIPS; now: number } = $props();
</script>

<!-- The keys come with the things that they change. -->
<footer class={['keys', word]}>
  <Sign name={SIGNS[word]} />{CHIPS[word]}{word === 'live' ? ` ${clock(now, now)}` : ''}
</footer>
