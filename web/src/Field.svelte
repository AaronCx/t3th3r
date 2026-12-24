<script lang="ts">
  import Bar from './Bar.svelte';
  import type { Field } from './card.ts';
  import Icon from './Icon.svelte';

  let { field }: { field: Field } = $props();
  const { kind, label, value, unit, isEstimated, bar, cost, below, tone } = $derived(field);
</script>

<div class={['m', kind, tone]}>
  <div class="l"><Icon name={kind} />{label}</div>
  <!-- "est." goes into the next line if there is no room behind the unit. "99.9 of 128 GB" has to be narrower, and
       "88.0 W est." too. -->
  <div class={{
    n: true, word: /^[a-z]/.test(value), long: (value + unit).length > 12, tight: isEstimated && value.length > 3,
  }}>
    <span>{value}{#if unit}<small>{` ${unit}`}</small>{/if}</span>{#if isEstimated}<small>est.</small>{/if}
  </div>
  {#if bar !== null}<Bar percent={bar} />{/if}
  {#if cost}<div class="s cost">{cost}</div>{/if}
  {#if below}<div class="s">{below}</div>{/if}
</div>
