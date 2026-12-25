<script lang="ts">
  import { clock } from './age.ts';
  import Logo from './Logo.svelte';
  import { DASH } from './numbers.ts';
  import Opener from './Opener.svelte';
  import Sign from './Sign.svelte';
  import { CHIPS, SIGNS } from './words.ts';

  /** `spend` is what today costs. It is null without a price, and a dash if nobody knows it. `most` is how many
   * columns there can be. */
  let { word, now, spend, isOld, hasNews, columns, most, oncolumns }: {
    word: keyof typeof CHIPS; now: number; spend: string | null; isOld: boolean; hasNews: boolean;
    columns: number; most: number; oncolumns: (columns: number) => void;
  } = $props();
  const COLUMNS = [['One column', ''], ['Two columns', 'M8 2.5v11'], ['Three columns', 'M5.8 2.5v11M10.2 2.5v11']];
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
  <Opener kind="hub" name={['state', word]} label="Connection to the hub: {CHIPS[word]}">
    <Sign name={SIGNS[word]} />
    <span>{CHIPS[word]}{#if word === 'live'}<span class="at">{` ${clock(now, now)}`}</span>{/if}</span>
  </Opener>
  <Opener kind="energy" name={['spend', isOld && 'old']} disabled={!hasNews}>
    <b>{spend ?? DASH}</b>{hasAmount ? ' est.' : ''}<span class="wide">{' today'}</span>
  </Opener>
  {#if most > 1}
    <div class="lay" role="group" aria-label="Columns">
      {#each COLUMNS.slice(0, most) as [name, line], index}
        <button
          aria-label={name} title={name} aria-pressed={index + 1 === columns} aria-keyshortcuts={`${index + 1}`}
          onclick={() => oncolumns(index + 1)}
        >
          <svg width="19" height="19" viewBox="0 0 16 16" aria-hidden="true">
            <rect x="1.5" y="2.5" width="13" height="11" rx="1.5" />
            <path d={line} />
          </svg>
        </button>
      {/each}
    </div>
  {/if}
</header>
