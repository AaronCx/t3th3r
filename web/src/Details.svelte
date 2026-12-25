<script lang="ts">
  import Bar from './Bar.svelte';
  import type { Details } from './details.ts';
  import Graph from './Graph.svelte';
  import { lastGap, type Lines } from './lines.ts';
  import Name from './Name.svelte';
  import { DASH } from './numbers.ts';
  import Parts from './Parts.svelte';
  import Sign from './Sign.svelte';

  /** `time` is the one of the graph. */
  let { details, lines, time }: { details: Details; lines: Lines; time: number } = $props();
  const { name, state: { sign, word }, seen, heard, problems, hardware } = $derived(details);
  const { groups, power, parts, readings, count } = $derived(details);
  const gap = $derived(lastGap(lines, time));
  let isOpen = $state(false);
</script>

<div class="details">
  <fieldset class="panel">
    <legend id="panel"><span class="name"><Name {name} /></span></legend>
    <p><span class={['on', sign]}><Sign name={sign} />{word}</span>{seen}</p>
    {#each problems as problem}<p class="problem">{problem}</p>{/each}
    <h4>Hardware</h4>
    <ul>
      {#each hardware as { label, value, source }, index (index)}
        <li class="fact"><span>{label}</span><b>{value}</b>{#if source}<i>{source}</i>{/if}</li>
      {/each}
    </ul>
    <div class="gauges">
      <!-- The key of a GPU can be empty. -->
      {#each groups as { title, bars }, index (index)}
        {#if index < 2}<hr />{/if}
        <h4>{title}</h4>
        {#each bars as { kind, label, value, unit, isEstimated, percent, isHigh, why } (kind)}
          <div class={['gauge', 'm', kind, value === DASH && 'missing', isHigh && 'high']}>
            <span>{label}</span>
            <Bar {percent} />
            <span class="value">
              <b>{value}</b>{unit && ` ${unit}`}{isEstimated ? ' est.' : ''}{#if why}{' '}<i>{why}</i>{/if}
            </span>
          </div>
        {/each}
      {/each}
    </div>
    <hr />
    <h4>Power {power}</h4>
    <ul class="lines">
      {#each parts as { kind, label, value, how }, index (index)}
        <li class={['line', kind]}><span>{label}</span><b>{value}</b><i><Parts text={how} /></i></li>
      {/each}
    </ul>
    <Graph {lines} chart="power" seen={heard} hasGpu={true} now={time} />
    {#if gap}<p>{gap}</p>{/if}
    {#if count > 0}
      <button class="all" aria-expanded={isOpen} onclick={() => { isOpen = !isOpen; }}>
        All {count} readings with source and age
        <svg width="12" height="12" viewBox="0 0 16 16" aria-hidden="true"><path d="M6 3l5 5-5 5" /></svg>
      </button>
    {/if}
    {#if isOpen}
      {#each readings as { title, all }, index (index)}
        <h4>{title}</h4>
        <ul>
          {#each all as { id, label, value, how, age } (id)}
            <li class="reading">
              <span>{label}</span><b>{value}</b><i><Parts text={how} /></i><i class="age">{age}</i>
            </li>
          {/each}
        </ul>
      {/each}
    {/if}
  </fieldset>
</div>
