<script lang="ts">
  import { type About, alertsTitle } from './about.ts';
  import Name from './Name.svelte';
  import Note from './Note.svelte';
  import type { Open } from './note.svelte.ts';
  import { DASH } from './numbers.ts';
  import Parts from './Parts.svelte';
  import Sign from './Sign.svelte';
  import type { AlertLine } from './totals.ts';
  import { NOT_YET, SILENT } from './words.ts';

  /** `about` is for a total, and `alerts` is null if nobody knows them. */
  let { open, chip, connection, about, alerts, isOld, onshow }: {
    open: Open; chip: string; connection: string; about: About | null; alerts: AlertLine[] | null; isOld: boolean;
    onshow: (device: string) => void;
  } = $props();

  const VIEWS = ['Fleet Monitor', 'Models', 'Benchmark', 'Race'];
  const title = $derived(about?.title
    ?? { hub: chip, views: 'Views', alerts: alertsTitle(alerts?.length ?? 0, alerts !== null) }[open.kind as 'hub']);
</script>

{#key open.from}
  <Note {title} news={alerts} {isOld}>
    {#snippet children(close)}
      {#if about}
        {const { sum: { value, unit, isEstimated, below }, rows, texts, command } = $derived(about)}
        <p class="big">
          <span>{value}{#if unit}<small>{` ${unit}`}</small>{/if}</span>{#if isEstimated}{' '}<small>est.</small>{/if}
        </p>
        {#if below}<p class="ok">{below}</p>{/if}
        <ul class={open.kind}>
          {#each rows as { id, name, value, about } (id)}
            <li class="row">
              <span class="name"><Name {name} /></span>
              <b class={{ none: value === DASH }}>{value}</b>
              <i><Parts text={about} /></i>
            </li>
          {/each}
        </ul>
        {#each texts as text}<p>{text}</p>{/each}
        {#if command}<code class="cmd">{command}</code>{/if}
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
      {:else}
        <p class="ok">{connection}</p>
      {/if}
    {/snippet}
  </Note>
{/key}
