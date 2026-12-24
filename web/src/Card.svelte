<script lang="ts">
  import Bar from './Bar.svelte';
  import type { Card } from './card.ts';
  import Field from './Field.svelte';
  import Graph from './Graph.svelte';
  import Icon from './Icon.svelte';
  import type { Chart, Lines } from './lines.ts';
  import { DASH } from './numbers.ts';
  import Picture from './Picture.svelte';
  import Sign from './Sign.svelte';

  /** `isOld`: the hub has been silent for some seconds. `time` is the one of the graph. */
  let { card, isOld, lines, chart, time }: {
    card: Card; isOld: boolean; lines: Lines; chart: Chart; time: number;
  } = $props();
  const { name, picture, hardware, state, isAlert, isDimmed, fields, foot, more, bottom } = $derived(card);
  // On their own, so that the graph is drawn only once for each event and not with each new card.
  const { seen, hasGpu } = $derived(card);
</script>

<article
  id="machine-{card.id}"
  class={[
    'card', isAlert && 'alert', (isDimmed || isOld) && 'dim', isOld && 'old', state.sign === 'unknown' && 'unknown',
  ]}
>
  <header>
    <Picture name={picture} />
    <h2 title={name.text + name.number}><bdi>{name.text}</bdi><i>{name.number}</i></h2>
    <span class={['on', state.sign]}><Sign name={state.sign} />{state.word}</span>
    <p><span>{hardware[0]}</span> <span>{hardware[1]}</span></p>
  </header>
  <div class="ms">{#each fields as field (field.kind)}<Field {field} />{/each}</div>
  <div class="foot">
    {#each foot as part}
      <!-- Also an empty one, so that the uptime stays on the right. -->
      <span class={{ high: part?.isHigh }}>{part?.label}{#if part?.value}{' '}<b>{part.value}</b>{/if}</span>
    {/each}
  </div>
  <Graph {lines} {chart} {seen} {hasGpu} now={time} />
  {#if more}
    <div class={['more', more.value === DASH && 'missing', more.isHigh && 'high']}>
      <Icon name="gpu" /><span>{more.label}</span><b>{more.value}</b>
      {#if more.bar !== null}<Bar percent={more.bar} />{/if}
      <i>{#each more.rest as { value, unit }, index}{index > 0 ? ', ' : ''}<b>{value}</b>{` ${unit}`}{/each}</i>
    </div>
  {/if}
  <!-- They need the model servers, which nobody can add yet. -->
  <div class="ai">
    {#each ['Active streams', 'Decode', 'Models loaded'] as label}
      <div><div class="l">{label}</div><div class="n2">{DASH}</div></div>
    {/each}
  </div>
  <p class={['bottom', bottom.isProblem && 'problem']}>{bottom.text}</p>
</article>
