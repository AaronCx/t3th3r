<script lang="ts">
  import Bar from './Bar.svelte';
  import { spoken, type Card, type Part } from './card.ts';
  import Field from './Field.svelte';
  import Graph from './Graph.svelte';
  import Icon from './Icon.svelte';
  import Kind from './Kind.svelte';
  import type { Chart, Lines } from './lines.ts';
  import { DASH, joined } from './numbers.ts';
  import Opener from './Opener.svelte';
  import Picture from './Picture.svelte';
  import { fit, type Served } from './servers.ts';
  import Sign from './Sign.svelte';
  import { list } from './words.ts';

  /** `isOld`: the hub has been silent for some seconds. `time` is the one of the graph. */
  let { card, served, isOld, lines, chart, time }: {
    card: Card; served: Served; isOld: boolean; lines: Lines; chart: Chart; time: number;
  } = $props();
  const { id, name, picture, hardware, state, isAlert, isDimmed } = $derived(card);
  const { isSilent, fields, foot, more, problem } = $derived(card);
  const { parts, text: none } = $derived(served);
  const [names, further] = $derived(fit(served.names, 5));
  const [rows, others] = $derived(fit(served.rows, 2));
  /** What a screen reader says for the models and their servers. */
  const said = $derived(list([
    ...names.map(({ name }) => name.join('')), further ? `${further} more` : '',
    ...rows.map(({ name, text }) => `${name} ${text}`.trim()), others ? `${others} more servers` : '', none,
  ]));
  // On their own, so that the graph is drawn only once for each event and not with each new card.
  const { seen, hasGpu } = $derived(card);
</script>

<article
  id="machine-{id}" aria-label={name.text + name.number}
  class={[
    'card', isAlert && 'alert', (isDimmed || isOld) && 'dim', isOld && 'old', state.sign === 'unknown' && 'unknown',
  ]}
>
  <header>
    <Picture name={picture} />
    <!-- The whole head is this button. -->
    <h2 title={name.text + name.number}>
      <Opener kind="machine" device={id} name="head"><bdi>{name.text}</bdi><i>{name.number}</i></Opener>
    </h2>
    <Opener kind="state" device={id} name={['on', state.sign]} tabindex={-1} label="State: {state.word}">
      <Sign name={state.sign} />{state.word}
    </Opener>
    <p><span>{hardware[0]}</span> <span>{hardware[1]}</span></p>
  </header>
  <div class="ms">{#each fields as field (field.kind)}<Field {field} device={id} />{/each}</div>
  {#snippet text(part: Part)}{part.label}{#if part.value}{' '}<b>{part.value}</b>{/if}{/snippet}
  {#if isSilent}
    <!-- Both parts are about the state. -->
    <Opener
      kind="state" device={id} name="foot" tabindex={-1}
      label={list(foot.map((part) => (part ? `${part.label} ${part.value}`.trim() : '')))}
    >
      {#each foot as part}<span class={{ high: part?.isHigh }}>{#if part}{@render text(part)}{/if}</span>{/each}
    </Opener>
  {:else}
    <div class="foot">
      {#each foot as part, index}
        {#if part}
          <Opener
            kind={index === 0 ? 'fan' : 'up'} device={id} name="part" tabindex={-1}
            label={spoken(part.label, { value: part.value, unit: '' })}
          >
            {@render text(part)}
          </Opener>
        {:else}
          <!-- So that the uptime stays on the right. -->
          <span></span>
        {/if}
      {/each}
    </div>
  {/if}
  <Graph {lines} {chart} {seen} {hasGpu} now={time} />
  {#if more}
    <Opener
      kind="more" device={id} name={['more', more.value === DASH && 'missing', more.isHigh && 'high']} tabindex={-1}
      label={spoken(more.label, { value: more.value, unit: '' }, ...more.rest.map(joined))}
    >
      <Icon name="gpu" /><span>{more.label}</span><b>{more.value}</b>
      {#if more.bar !== null}<Bar percent={more.bar} />{/if}
      <i>{#each more.rest as { value, unit }, index}{index > 0 ? ', ' : ''}<b>{value}</b>{` ${unit}`}{/each}</i>
    </Opener>
  {/if}
  <div class={['ai', served.names.some(({ isOld }) => isOld) && 'pale']}>
    {#each parts as { kind, label, value, below } (kind)}
      <Opener {kind} device={id} name={['say', kind]} tabindex={-1} label={spoken(label, { value, unit: '' }, below)}>
        <span class="l">{label}</span><span class="n2">{value}</span><span class="s">{below}</span>
      </Opener>
    {/each}
  </div>
  <Opener
    kind="models" device={id} name="served" tabindex={-1}
    label={`${problem} Model servers: ${said || 'not known now'}`.trim()}
  >
    {#if names.length > 0}
      <span class="chips">
        {#each names as { kind, name: [start, end], isOld }, index (index)}
          <span class={['chip', isOld && 'pale']}><Kind name={kind} /><bdi>{start}</bdi>{#if end}<bdi>{end}</bdi>{/if}</span>
        {/each}
        {#if further > 0}<span class="chip">{further} more</span>{/if}
      </span>
    {/if}
    {#if problem}<span class="problem">{problem}</span>{/if}
    {#each rows as { kind, name, text, isBright }, index (index)}
      <span class="server"><Kind name={kind} /><bdi>{name}</bdi><i class={{ problem: isBright }}>{text}</i></span>
    {/each}
    {#if others > 0}<span>{others} more servers</span>{/if}
    {#if none && !problem}<span>{none}</span>{/if}
  </Opener>
</article>
