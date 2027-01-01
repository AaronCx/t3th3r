<script lang="ts">
  import { tick } from 'svelte';
  import { type About, alertsTitle } from './about.ts';
  import DetailsOf from './Details.svelte';
  import type { Details } from './details.ts';
  import Explain from './Explain.svelte';
  import type { Action } from './KeyBar.svelte';
  import { type OneProgram, SIZES } from './programs.ts';
  import type { Lines } from './lines.ts';
  import Name from './Name.svelte';
  import Note from './Note.svelte';
  import { isLarge, note, type Open } from './note.svelte.ts';
  import { DASH } from './numbers.ts';
  import Parts from './Parts.svelte';
  import { schemeName } from './schemes.ts';
  import Sign from './Sign.svelte';
  import Themes from './Themes.svelte';
  import type { AlertLine } from './totals.ts';
  import { NOT_YET, SILENT } from './words.ts';

  /** `about` is for a number, and `alerts` is null if nobody knows them. `time` is the one of the graphs.
   * `isForced`: the system has its own colors. */
  let { open, chip, connection, about, details, program, alerts, isOld, lines, time, actions, onshow, isForced, scheme,
    onscheme }: {
    open: Open; chip: string; connection: string; about: About | null; details: Details | null;
    program: OneProgram | null; alerts: AlertLine[] | null; isOld: boolean; lines: Lines; time: number;
    actions: Action[]; onshow: (device: string) => void; isForced: boolean; scheme: string;
    onscheme: (scheme: string) => void;
  } = $props();

  const VIEWS = ['Fleet Monitor', 'Models', 'Benchmark', 'Race'];
  const title = $derived(about?.title ?? {
    hub: chip, views: isForced ? 'Views' : 'Views and colors', theme: 'Color theme', machine: 'Details',
    program: 'Details', size: 'Memory of a program', keys: 'Keys, signs and words',
    alerts: alertsTitle(alerts?.length ?? 0, alerts !== null),
  }[open.kind as 'hub']);

  /** The theme from before the list of them opened. The list says which one. */
  let before = $state.raw('');
  /** The button goes away then, and the focus must not go with it. */
  async function onback() {
    onscheme(before);
    await tick();
    document.querySelector<HTMLElement>('.theme[aria-pressed="true"]')?.focus(note.how);
  }
</script>

{#key open.from}{#key open.kind}
  <Note
    {title} name={about?.name} news={[alerts, about, details]} isLarge={isLarge(open.kind)}
    isOld={isOld || !!(about ?? details)?.isDimmed}
  >
    {#snippet more()}
      {#if open.kind === 'theme' && scheme !== before}
        <button class="undo" onclick={onback}>Back to {schemeName(before)}</button>
      {/if}
    {/snippet}
    {#snippet children(close)}
      {#if details}
        <DetailsOf {details} {program} {lines} {time} {isOld} />
      {:else if about}
        {const { sum: { value, unit, isEstimated, below }, isHigh, rows, texts, command, code } = $derived(about)}
        <p class={['big', isHigh && 'high', rows.some(({ isOld }) => isOld) && 'pale']}>
          <span>{value}{#if unit}<small>{` ${unit}`}</small>{/if}</span>{#if isEstimated}{' '}<small>est.</small>{/if}
        </p>
        {#if below}<p class="ok">{below}</p>{/if}
        {#if rows.length > 0}
          <!-- A class of a card would bring its whole style. -->
          <ul class={open.kind === 'more' ? 'gpu' : open.kind}>
            <!-- Two GPUs can have the same name. -->
            {#each rows as { name, value, about, kind, isHigh, isOld }, index (index)}
              <li class={['row', kind, isHigh && 'high', isOld && 'pale']}>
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
            {#if index === 0 && !isForced}
              <li>
                <button class="row to" onclick={() => note.hold('theme', null, open.from)}>
                  <span class="dot hues"></span>
                  <span><span class="name">Color theme</span><i>{schemeName(scheme)}</i></span>
                  <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true"><path d="M6 3l5 5-5 5" /></svg>
                </button>
              </li>
            {/if}
          {/each}
        </ul>
      {:else if open.kind === 'theme'}
        <Themes {scheme} bind:before {onscheme} {close} />
      {:else if open.kind === 'keys'}
        <Explain {actions} />
      {:else if open.kind === 'size'}
        {#each SIZES as text}<p>{text}</p>{/each}
      {:else}
        <p class="ok">{connection}</p>
      {/if}
    {/snippet}
  </Note>
{/key}{/key}
