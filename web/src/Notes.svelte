<script lang="ts">
  import { type About, alertsTitle } from './about.ts';
  import DetailsOf from './Details.svelte';
  import type { Details } from './details.ts';
  import { type OneProgram, SIZES } from './programs.ts';
  import type { Lines } from './lines.ts';
  import Name from './Name.svelte';
  import Note from './Note.svelte';
  import type { Open } from './note.svelte.ts';
  import { DASH } from './numbers.ts';
  import Parts from './Parts.svelte';
  import Sign from './Sign.svelte';
  import type { AlertLine } from './totals.ts';
  import { NOT_YET, SILENT } from './words.ts';

  /** `about` is for a number, and `alerts` is null if nobody knows them. `time` is the one of the graphs. */
  let { open, chip, connection, about, details, program, alerts, isOld, lines, time, onshow }: {
    open: Open; chip: string; connection: string; about: About | null; details: Details | null;
    program: OneProgram | null; alerts: AlertLine[] | null; isOld: boolean; lines: Lines; time: number;
    onshow: (device: string) => void;
  } = $props();

  const VIEWS = ['Fleet Monitor', 'Models', 'Benchmark', 'Race'];
  const title = $derived(about?.title ?? {
    hub: chip, views: 'Views', machine: 'Details', program: 'Details', size: 'Memory of a program',
    alerts: alertsTitle(alerts?.length ?? 0, alerts !== null),
  }[open.kind as 'hub']);
</script>

{#key open.from}
  <Note
    {title} name={about?.name} news={[alerts, about, details]} isLarge={['machine', 'program'].includes(open.kind)}
    isOld={isOld || !!(about ?? details)?.isDimmed}
  >
    {#snippet children(close)}
      {#if details}
        <DetailsOf {details} {program} {lines} {time} {isOld} />
      {:else if about}
        {const { sum: { value, unit, isEstimated, below }, isHigh, rows, texts, command, code } = $derived(about)}
        <p class={['big', isHigh && 'high']}>
          <span>{value}{#if unit}<small>{` ${unit}`}</small>{/if}</span>{#if isEstimated}{' '}<small>est.</small>{/if}
        </p>
        {#if below}<p class="ok">{below}</p>{/if}
        {#if rows.length > 0}
          <!-- A class of a card would bring its whole style. -->
          <ul class={open.kind === 'more' ? 'gpu' : open.kind}>
            <!-- Two GPUs can have the same name. -->
            {#each rows as { name, value, about, kind, isHigh }, index (index)}
              <li class={['row', kind, isHigh && 'high']}>
                <span class="name"><Name {name} /></span>
                <b class={{ none: value === DASH }}>{value}</b>
                <i><Parts text={about} /></i>
              </li>
            {/each}
          </ul>
        {/if}
        {#each texts as text}<p>{text}</p>{/each}
        {#if command}<code class="cmd">{command}</code>{/if}
        {#if code}<code class="raw">{code}</code>{/if}
      {:else if open.kind === 'alerts'}
        <ul>
          {#each alerts ?? [] as { device, kind, before, name, after, since } (device + kind)}
            <li>
              <button class="row to" onclick={() => onshow(device)}>
                <Sign name="look" />
                <span><span class="name">{before}<Name {name} />{after}</span><i>{since}</i></span>
                <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true"><path d="M6 3l5 5-5 5" /></svg>
              </button>
            </li>
          {/each}
        </ul>
        <p>{alerts?.length ? 'Choose one to see its machine. ' : ''}{alerts ? SILENT : connection}</p>
      {:else if open.kind === 'views'}
        <ul>
          {#each VIEWS as name, index}
            <li>
              <button
                class="row to" disabled={index > 0} aria-current={index === 0 ? 'page' : undefined} onclick={close}
              >
                <span class="dot"></span>
                <span><span class="name">{name}</span><i>{index > 0 ? NOT_YET : 'All machines, now'}</i></span>
              </button>
            </li>
          {/each}
        </ul>
      {:else if open.kind === 'size'}
        {#each SIZES as text}<p>{text}</p>{/each}
      {:else}
        <p class="ok">{connection}</p>
      {/if}
    {/snippet}
  </Note>
{/key}
