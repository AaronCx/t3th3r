<script lang="ts">
  import Bar from './Bar.svelte';
  import { spoken, type Field } from './card.ts';
  import Icon from './Icon.svelte';
  import Opener from './Opener.svelte';

  /** `device` is the `id` of the machine. */
  let { field, device }: { field: Field; device: string } = $props();
  const { kind, label, value, unit, isEstimated, bar, cost, below, tone } = $derived(field);
  const text = $derived(spoken(label, field, isEstimated ? 'estimated' : '', cost, below));
</script>

<Opener {kind} {device} name={['m', kind, tone]} tabindex={-1} label={text}>
  <span class="l"><Icon name={kind} />{label}</span>
  <!-- "est." goes into the next line if there is no room behind the unit. "99.9 of 128 GB" has to be narrower, and
       "88.0 W est." too. -->
  <span class={{
    n: true, word: /^[a-z]/.test(value), long: (value + unit).length > 12, tight: isEstimated && value.length > 3,
  }}>
    <span>{value}{#if unit}<small>{` ${unit}`}</small>{/if}</span>{#if isEstimated}<small>est.</small>{/if}
  </span>
  {#if bar !== null}<Bar percent={bar} />{/if}
  {#if cost}<span class="s cost">{cost}</span>{/if}
  {#if below}<span class="s">{below}</span>{/if}
</Opener>
