<script lang="ts">
  import Name from './Name.svelte';
  import Opener from './Opener.svelte';
  import Parts from './Parts.svelte';
  import type { Totals } from './totals.ts';

  /** `isOld`: the hub has been silent for some seconds. `hasNews`: there is something to say in a note. */
  let { totals, isOld, hasNews }: { totals: Totals; isOld: boolean; hasNews: boolean } = $props();

  // The first word is only on a wide page.
  const LABELS = [
    ['machines', 'Machines ', 'online'], ['cores', '', 'CPU cores'], ['gpu', '', 'GPU'], ['memory', '', 'Memory'],
    ['power', '', 'Power'], ['cost', '', 'Cost'], ['energy', '', 'Energy today'], ['streams', 'Active ', 'streams'],
    ['alerts', '', 'Alerts'],
  ] as const;
  const { first } = $derived(totals.alerts);
</script>

<section class={['stats', isOld && 'old']} aria-label="All machines together">
  {#each LABELS as [kind, wide, label] (kind)}
    {const { value, unit, isEstimated, below, phone } = $derived(totals[kind])}
    {#snippet text()}
      <span class="l"><span>{#if wide}<span class="wide">{wide}</span>{/if}{label}</span></span>
      <span class={['big', isEstimated && value.length > 3 && 'tight']}>
        <span>{value}{#if unit}<small>{` ${unit}`}</small>{/if}</span>{#if isEstimated}{' '}<small>est.</small>{/if}
      </span>
      <span class="s">
        {#if kind === 'alerts' && first}
          <span class={{ end: below && !first.after }}>
            {first.before}<Name name={first.name} />{first.after}{below && ','}</span>
        {/if}
        <Parts text={below} />
      </span>
      <span class="p">{phone}</span>
    {/snippet}
    {#if kind === 'streams'}
      <!-- Nothing stands behind them yet. -->
      <div class="st streams">{@render text()}</div>
    {:else}
      <Opener {kind} name={['st', kind, kind === 'alerts' && first && 'some']} disabled={!hasNews} children={text} />
    {/if}
  {/each}
</section>
