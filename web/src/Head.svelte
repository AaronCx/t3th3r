<script lang="ts">
  import { clock } from './age.ts';
  import Logo from './Logo.svelte';
  import { DASH } from './numbers.ts';
  import Opener from './Opener.svelte';
  import Sign from './Sign.svelte';
  import { CHIPS, SIGNS } from './words.ts';

  /** `spend` is what today costs. It is null without a price, and a dash if nobody knows it. */
  let { word, now, spend, isOld, hasNews }: {
    word: keyof typeof CHIPS; now: number; spend: string | null; isOld: boolean; hasNews: boolean;
  } = $props();
  const hasAmount = $derived(spend !== null && spend !== DASH);
</script>

<!-- On a phone, the amount stands only beside "Live". -->
<header class={['top', word === 'live' && hasAmount && 'priced']}>
  <span class="logo"><Logo size={20} /></span>
  <!-- The dots are the other views. -->
  <Opener kind="views" name="mode" label="Fleet Monitor, choose another view">
    <b>Fleet Monitor</b><i></i><i></i><i></i><i></i>
  </Opener>
  <strong>T3TH3R</strong>
  <Opener kind="hub" name={['state', word]}>
    <Sign name={SIGNS[word]} />
    <span>{CHIPS[word]}{#if word === 'live'}<span class="at">{` ${clock(now, now)}`}</span>{/if}</span>
  </Opener>
  <Opener kind="energy" name={['spend', isOld && 'old']} disabled={!hasNews}>
    <b>{spend ?? DASH}</b>{hasAmount ? ' est.' : ''}<span class="wide">{' today'}</span>
  </Opener>
</header>
