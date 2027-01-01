<script lang="ts">
  import Bar from './Bar.svelte';
  import type { Bar as Gauge, Details } from './details.ts';
  import Graph from './Graph.svelte';
  import Kind from './Kind.svelte';
  import { lastGap, type Lines } from './lines.ts';
  import Name from './Name.svelte';
  import { DASH } from './numbers.ts';
  import Parts from './Parts.svelte';
  import type { OneProgram } from './programs.ts';
  import Sign from './Sign.svelte';

  /** `details` are those of the machine, also if this is about a program on it. `time` is the one of the graph.
   * `isBeside`: this stands beside the table of the programs and not in a dialog. `onback` leads to a program. */
  let { details, program, lines, time, isOld, isBeside = false, onback }: {
    details: Details; program: OneProgram | null; lines: Lines; time: number; isOld: boolean; isBeside?: boolean;
    onback?: () => void;
  } = $props();
  const { name, state: { sign, word }, seen, heard, silence, problems, hardware } = $derived(details);
  const { groups, servers, power, parts, readings, count } = $derived(details);
  const gap = $derived(lastGap(lines, time));
  let isOpen = $state(false);
</script>

{#snippet gauge({ kind, label, value, unit, percent, rest = 0, isEstimated, isHigh, why }: Gauge)}
  <div class={['gauge', 'm', kind, value === DASH && 'missing', isHigh && 'high']}>
    <span>{label}</span>
    {#if percent === null}<span></span>{:else}<Bar {percent} {rest} />{/if}
    <span class="value">
      <b>{value}</b>{unit && ` ${unit}`}{isEstimated ? ' est.' : ''}{#if why}{' '}<i>{why}</i>{/if}
    </span>
  </div>
{/snippet}

<div class={['details', (isOld || details.isDimmed) && 'old', sign === 'unknown' && 'unknown']}>
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <fieldset class="panel" id={isBeside ? 'details' : null} tabindex={isBeside ? -1 : null}>
    <legend id={isBeside ? null : 'panel'}>
      <h2 class="name">{#if program}<bdi>{program.label}</bdi>{:else}<Name {name} />{/if}</h2>
    </legend>
    {#if program}
      <h3 class="name"><Name {name} /></h3>
      {#if sign !== 'online'}<p><span class={['on', sign]}><Sign name={sign} />{word}</span></p>{/if}
      {#if silence}<p>{silence}</p>{/if}
      <div class="gauges">{#each program.bars as bar (bar.kind)}{@render gauge(bar)}{/each}</div>
      {#each program.texts as text}<p>{text}</p>{/each}
    {:else}
      {#if onback}
        <button class="all back" onclick={onback}>
          <svg width="12" height="12" viewBox="0 0 16 16" aria-hidden="true"><path d="M10 3 5 8l5 5" /></svg>
          Back to the programs
        </button>
      {/if}
      <p class="now"><span class={['on', sign]}><Sign name={sign} />{word}</span>{seen}</p>
      {#if silence}<p>{silence}</p>{/if}
      {#each problems as problem}<p class="problem">{problem}</p>{/each}
      <h3>Hardware</h3>
      <ul>
        {#each hardware as { label, value, source }, index (index)}
          <li class="fact"><span>{label}</span><b>{value}</b>{#if source}<i>{source}</i>{/if}</li>
        {/each}
      </ul>
      <div class="gauges">
        <!-- The key of a GPU can be empty. -->
        {#each groups as { title, bars }, index (index)}
          {#if index < 2}<hr />{/if}
          <h3>{title}</h3>
          {#each bars as bar (bar.kind)}{@render gauge(bar)}{/each}
        {/each}
      </div>
      {#if servers}
        <hr />
        <h3>Model servers</h3>
        {#if servers.text}<p>{servers.text}</p>{/if}
        {#each servers.all as { kind, name, about, text, isBright, isOld, more, models }, index (index)}
          <h4><bdi>{name}</bdi><i>{about}</i></h4>
          {#if text}<p class={{ problem: isBright }}>{text}</p>{/if}
          {#if more}<p>{more}</p>{/if}
          {#each models as { name, context, memory, percent }, index (index)}
            <p class={['model', isOld && 'pale']}><Kind name={kind} /><bdi>{name}</bdi></p>
            <div class="gauges room">
              {#if context}
                {@render gauge({ kind: 'context', label: 'Context', value: context, unit: '', percent: null })}
              {/if}
              {#if memory}{@render gauge({ kind: 'vram', label: 'Memory', ...memory, percent })}{/if}
            </div>
          {/each}
        {/each}
      {/if}
    {/if}
    <hr />
    <h3>{#if program}<bdi>{name.text}{name.number}</bdi>, power{:else}Power{/if} {power}</h3>
    <ul class={['lines', program && 'short']}>
      {#each parts as { kind, label, value, how }, index (index)}
        {const [first, ...rest] = $derived(how.split(/(?=, )/))}
        <li class={['line', kind]}>
          <span>{label}</span><b>{value}</b>
          <i>{#if program}{first}<span class="wide">{rest.join('')}</span>{:else}<Parts text={how} />{/if}</i>
        </li>
      {/each}
    </ul>
    <Graph {lines} chart="power" seen={heard} hasGpu={true} now={time} />
    {#if gap}<p>{gap}</p>{/if}
    {#if count > 0 && !program}
      <button class="all" aria-expanded={isOpen} onclick={() => { isOpen = !isOpen; }}>
        All {count} readings with source and age
        <svg width="12" height="12" viewBox="0 0 16 16" aria-hidden="true"><path d="M6 3l5 5-5 5" /></svg>
      </button>
      {#if isOpen}
        {#each readings as { title, all }, index (index)}
          <h3>{title}</h3>
          <ul>
            {#each all as { id, label, value, how, age } (id)}
              <li class="reading">
                <span>{label}</span><b>{value}</b><i><Parts text={how} /></i><i class="age">{age}</i>
              </li>
            {/each}
          </ul>
        {/each}
      {/if}
    {/if}
  </fieldset>
</div>
