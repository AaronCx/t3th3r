<script lang="ts">
  import { untrack } from 'svelte';
  import Bar from './Bar.svelte';
  import { chosen } from './chosen.svelte.ts';
  import { step } from './keys.ts';
  import Name from './Name.svelte';
  import { note } from './note.svelte.ts';
  import type { Sort, Table } from './programs.ts';

  /** `isOld`: the hub has been silent for some seconds. */
  let { table, isHidden, isOld, onsort }: {
    table: Table; isHidden: boolean; isOld: boolean; onsort: (sort: Sort) => void;
  } = $props();
  const { tab, tabs, notes, further } = $derived(table);
  const rows = $derived(table.rows.slice(0, table.length));

  let grid: HTMLElement;
  let list: HTMLElement | undefined = $state();
  let isOver = false;
  /** Whether the focus came with a key. After a click it stays in the table, and nobody would know why no row moves. */
  let hasKeys = false;
  /** The row with the focus. */
  let focused: number | null = $state(null);
  const marked = $derived(rows.findIndex(({ isChosen }) => isChosen));
  /** The only one that Tab reaches. */
  const stop = $derived(Math.min(focused ?? Math.max(marked, 0), rows.length - 1));

  function hold(change: { isOver?: boolean; hasKeys?: boolean }) {
    ({ isOver, hasKeys } = { isOver, hasKeys, ...change });
    chosen.hold(isOver || hasKeys);
  }
  $effect(() => () => chosen.hold(false));

  function pick(index: number, from: HTMLElement) {
    const { device, name, seen } = rows[index]!;
    chosen.pick({ device, name, seen }, from);
  }

  function onkey(event: KeyboardEvent) {
    hold({});
    const all = [...grid.querySelectorAll<HTMLElement>('[aria-selected]')];
    const index = all.indexOf(event.target as HTMLElement);
    if (index < 0) return;
    const to = step(event, ['ArrowUp', 'ArrowDown'], hasKeys || marked < 0 ? index : marked, all.length);
    if (to !== null) all[to]!.focus();
    else if (event.key === 'Enter' || event.key === ' ') pick(index, all[index]!);
    else return;
    event.preventDefault();
  }

  function onsteptab(event: KeyboardEvent) {
    const to = step(event, ['ArrowLeft', 'ArrowRight'], tabs.findIndex(({ id }) => id === tab), tabs.length);
    if (to === null) return;
    event.preventDefault();
    chosen.tab = tabs[to]!.id;
    list!.querySelectorAll('button')[to]!.focus();
  }
  // On a phone the tabs stand in one row, which can be wider than the screen.
  $effect(() => {
    void tab;
    const now = list?.querySelector('[aria-selected="true"]');
    if (now) list!.scrollLeft += now.getBoundingClientRect().left - list!.getBoundingClientRect().left - 60;
  });

  // The table never gets lower while somebody looks at the same tab.
  let box: HTMLElement;
  let [width, height] = $state([0, 0]);
  let least = $state(0);
  let last = '';
  $effect(() => {
    void height;
    const now = `${tab} ${chosen.isAll} ${width}`;
    least = Math.max(now === last ? untrack(() => least) : 0, box.offsetHeight);
    last = now;
  });

  function onhead(sort: Sort, from: HTMLElement) {
    // There is nothing to change, and a finger has no other way to the note.
    if (sort === 'memory' && table.sort === sort) {
      note.hold('size', null, from);
      return;
    }
    // The mouse is still there, and its note would cover the numbers that somebody wants to see now.
    if (!note.open?.isHeld) note.close();
    onsort(sort);
  }
</script>

{#snippet head(sort: Sort, text: string)}
  {const isBy = $derived(table.sort === sort)}
  <span role="columnheader" class={{ num: sort !== 'name' }} aria-sort={isBy ? (sort === 'name' ? 'ascending' : 'descending') : undefined}>
    <button
      class={{ by: isBy }} tabindex="-1" disabled={sort === 'name' && isHidden}
      onclick={({ currentTarget }) => onhead(sort, currentTarget)}
      onpointerenter={({ currentTarget, pointerType }) => {
        if (sort === 'memory' && pointerType === 'mouse') note.wait('size', null, currentTarget);
      }}
      onpointerleave={note.leave}
    >{#if isBy}<span aria-hidden="true">{sort === 'name' ? '▲ ' : '▼ '}</span>{/if}{text}</button>
  </span>
{/snippet}

<fieldset class="panel programs">
  <legend>Programs</legend>
  <div style:min-height="{least}px">
    <div bind:this={box} bind:offsetWidth={width} bind:offsetHeight={height}>
      <div class="tabs">
        {#if tabs.length > 0}
          <!-- svelte-ignore a11y_interactive_supports_focus -->
          <div role="tablist" aria-label="Machines" bind:this={list} onkeydown={onsteptab}>
            {#each tabs as { id, name, count } (id)}
              <button
                role="tab" aria-selected={id === tab} aria-controls="programs" tabindex={id === tab ? 0 : -1}
                class="name" onclick={() => { chosen.tab = id; }}
              >{#if name}<Name {name} />{:else}All{/if}{#if count !== null}{` ${count}`}{/if}</button>
            {/each}
          </div>
        {/if}
        {#if rows.length > 0}<span>the largest, not all</span>{/if}
      </div>
      <!-- No row has a key, so a new order changes only what stands in the rows and never takes the focus away. -->
      <!-- svelte-ignore a11y_interactive_supports_focus -->
      <div
        role="grid" id="programs" aria-label="Programs" bind:this={grid} onkeydown={onkey}
        onpointerenter={() => hold({ isOver: true })} onpointermove={() => hold({ isOver: true })}
        onpointerdown={() => hold({ isOver: true })} onpointerleave={() => hold({ isOver: false })}
        onfocusin={({ target }) => hold({ hasKeys: (target as Element).matches(':focus-visible') })}
        onfocusout={() => { focused = null; hold({ hasKeys: false }); }}
      >
        <div class="tr th" role="row">
          {@render head('name', 'Program')}
          <span role="columnheader" class="where">Machine</span>
          {@render head('cpu', 'CPU')}
          {@render head('memory', 'Memory')}
        </div>
        {#each rows as { label, title, machine, cpu, size, cpuBar, sizeBar, isChosen, ...own }, index}
          <!-- svelte-ignore a11y_click_events_have_key_events -->
          <div
            class={['tr', isChosen && 'sel', (isOld || own.isOld) && 'old']} role="row" aria-selected={isChosen}
            tabindex={index === stop ? 0 : -1}
            onfocus={() => { focused = index; }} onclick={({ currentTarget }) => pick(index, currentTarget)}
          >
            <span role="gridcell" class="what" title={title || undefined}>
              {#if isChosen}<span aria-hidden="true">{'▶ '}</span>{/if}<bdi class={{ hid: isHidden }}>{label}</bdi>
            </span>
            <span role="gridcell" class="where name"><Name name={machine} /></span>
            <span role="gridcell" class="m cpu"><Bar percent={cpuBar} /><span>{cpu}</span></span>
            <span role="gridcell" class="m"><Bar percent={sizeBar} /><span>{size.value} <i>{size.unit}</i></span></span>
          </div>
        {/each}
      </div>
      {#if further > 0}
        <button class="further" aria-controls="programs" onclick={() => { chosen.isAll = !chosen.isAll; }}>
          {chosen.isAll ? 'Show only the first ones' : `${further} more program${further > 1 ? 's' : ''}, show all`}
        </button>
      {/if}
      {#each notes as { before, names, after }}
        <p>
          {before}{#each names as name, index}{index === 0 ? '' : index < names.length - 1 ? ', ' : ' and '}<bdi
          >{name.text}{name.number}</bdi>{/each}{after}
        </p>
      {/each}
    </div>
  </div>
</fieldset>
