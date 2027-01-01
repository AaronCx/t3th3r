<script lang="ts">
  import { tick, untrack } from 'svelte';
  import { about, connection } from './about.ts';
  import { clock, freshness, hubNow } from './age.ts';
  import Card from './Card.svelte';
  import { card } from './card.ts';
  import { chosen } from './chosen.svelte.ts';
  import { mostColumns, roomNow } from './columns.ts';
  import { details } from './details.ts';
  import Details from './Details.svelte';
  import Head from './Head.svelte';
  import { keepPlace, keepSight } from './keep.ts';
  import KeyBar, { type Action } from './KeyBar.svelte';
  import { keyOf } from './keys.ts';
  import { begin } from './lines.ts';
  import { chip, untilNext } from './link.ts';
  import { fullName } from './names.ts';
  import { news } from './news.ts';
  import { note, type Open } from './note.svelte.ts';
  import Notes from './Notes.svelte';
  import Pairing from './Pairing.svelte';
  import { nextSort, nextTab, programOf, table, type Sort, type Table } from './programs.ts';
  import Programs from './Programs.svelte';
  import { keepPage, load, save, type Settings } from './settings.ts';
  import { served } from './servers.ts';
  import { gone, source, type Place } from './source.ts';
  import { hub } from './state.svelte.ts';
  import Told from './Told.svelte';
  import { alertLines, totals, type Behind } from './totals.ts';
  import Totals from './Totals.svelte';
  import { CHIPS, CLOSED, unanswered, UNREADABLE, WAITING } from './words.ts';

  // Whether a link with a code is open. Every website can open one, so the page asks the hub for nothing then.
  let hasLink = $state(false);
  /** An event comes each second, and this one is late. */
  const LATE_MS = 1_500;
  /** Until there is an event that the page can read. */
  const NO_LINES = begin(null, 0);

  const isPairing = $derived(hasLink || hub.link.paired === false);
  const word = $derived(chip(hub.link, hub.time));
  const age = $derived(freshness(hub.link.times, hub.time));
  const now = $derived(hub.link.times ? hubNow(hub.link.times, hub.time) : (hub.all?.now_ms ?? 0));
  type Devices = NonNullable<typeof hub.all>;

  /** What the open note says. Null if it is about something else than a number. */
  function noteOf({ kind, device }: Open, all: Devices, now: number, isKnown: boolean) {
    if (['alerts', 'views', 'hub', 'size', 'keys', 'theme'].includes(kind)) return null;
    if (device === null) return about(kind as Behind, all, now, isKnown);
    const one = all.devices.find(({ id }) => id === device);
    if (!one) return gone('The hub does not have this machine any more.');
    if (kind === 'machine' || kind === 'program') return null;
    const own = source(kind as Place, one, all, now, isKnown, age === 'old', settings.hide);
    return own ?? gone('The card does not show this any more.');
  }

  /** Null before the first answer, and if the hub is newer than this page and sends something else. The old
   * cards would look live then. */
  const shown = $derived.by(() => {
    const { all } = hub;
    const isKnown = age !== 'gone';
    try {
      if (!all) return null;
      const cards = all.devices.map((one) => card(one, all, now, isKnown));
      return {
        cards,
        served: all.devices.map((one, index) =>
          served(one, now, now - all.now_ms, cards[index]!.isSilent, settings.hide)),
        totals: totals(all, now, isKnown),
        alerts: isKnown ? alertLines(all, now) : null,
        note: note.open && noteOf(note.open, all, now, isKnown),
      };
    } catch {
      return null;
    }
  });
  const sums = $derived(shown?.totals ?? totals(null, now, false));

  /** The table from before. Its rows stay for a while, and so does the choice. */
  let before: Table | null = null;
  /** The programs and the details beside them. Null without a machine. */
  const low = $derived.by(() => {
    const { all, lines } = hub;
    if (!all || !shown?.cards.length) return null;
    const { cards } = shown;
    const isKnown = age !== 'gone';
    try {
      before = table(before, all, cards, now, isKnown, {
        sort: settings.sort, tab: chosen.tab, isAll: chosen.isAll, isHidden: settings.hide, picked: chosen.picked,
        isHeld: chosen.isHeld(hub.time),
      });
      const { program, machine } = before;
      const index = all.devices.findIndex(({ id }) => id === (machine ?? program!.device));
      const device = all.devices[index]!;
      const own = lines.get(device.id) ?? NO_LINES;
      return {
        table: before,
        lines: own,
        details: details(device, all, now, isKnown, age === 'old', settings.hide),
        program: machine === null
          ? programOf(
            program!, device, cards[index]!, own, all, now, isKnown, settings.hide || before.secret.has(device.id),
          ) : null,
      };
    } catch {
      return null;
    }
  });
  /** The clock for the graphs. Between two events it stands still, because each one draws all of them again. */
  const time = $derived.by(() => {
    const { times } = hub.link;
    return times ? hubNow(times, hub.time - times.arrived < LATE_MS ? times.arrived : hub.time) : now;
  });
  /** The dialog has the same details as the place beside the table, which stands far below it. */
  const inDialog = $derived(
    low && !shown?.note && ['machine', 'program'].includes(note.open?.kind ?? '')
      ? { details: low.details, program: low.program, lines: low.lines }
      : { details: null, program: null, lines: NO_LINES },
  );

  const heard = $derived(hub.all && clock(hub.all.now_ms, now));
  /** The connection in words. Without the seconds, or a screen reader would never be quiet. */
  const link = $derived.by(() => {
    if (word === 'closed') return CLOSED;
    if (word !== 'unreachable') return CHIPS[word];
    return `${CHIPS[word]}. ${unanswered(heard, hub.link.error)} The page tries again by itself.`;
  });
  /** What a screen reader says by itself: the last change of the connection, a state or an alert. */
  let spoken = $state('');
  let last: { link: string; all: typeof hub.all } = { link: '', all: null };
  $effect.pre(() => {
    // What happens behind an open sheet comes in the first second after it.
    void hub.time;
    if (untrack(() => note.open?.isModal)) return;
    // Before the hub is live again, or if the page cannot read it, nothing is known.
    const all = word === 'live' && shown ? hub.all : last.all;
    const parts = [link === last.link ? '' : link, all && last.all ? news(last.all, all) : ''].filter(Boolean);
    last = { link, all };
    if (parts.length > 0) spoken = parts.join('. ');
  });

  const store = () => localStorage;
  let settings = $state.raw(load(store));
  /** Somebody can have chosen own colors for all pages. A theme would change nothing then. */
  const system = matchMedia('(forced-colors: active)');
  let isForced = $state(system.matches);
  system.onchange = () => { isForced = system.matches; };
  $effect.pre(() => { document.documentElement.className = isForced ? '' : settings.scheme; });
  const hasGraphs = $derived(!isPairing && !!shown?.cards.length);

  /** Another page of this browser can have changed them. */
  function read() {
    const { columns } = settings;
    settings = load(store, settings);
    if (settings.columns !== columns) note.closeSmall();
  }

  function change(some: Partial<Settings>) {
    read();
    settings = { ...settings, ...some };
    save(store, settings);
  }

  let room = $state(roomNow());
  const machines = $derived(shown?.cards.length ?? 0);
  const most = $derived(mostColumns(machines, room));
  /** With enough room. In a smaller window the style of the page makes them fewer. */
  const wanted = $derived(Math.min(settings.columns, mostColumns(machines, 3)));
  const columns = $derived(Math.min(wanted, most));

  /** What the keys do now. One that would change nothing is not there. */
  const actions = $derived.by(() => {
    const all: Action[] = [];
    if (!hasGraphs) return all;
    const { chart, hide } = settings;
    if (low && low.table.rows.length > 1) {
      const sort = nextSort(low.table.sort, hide);
      const next = `by ${{ cpu: 'CPU', memory: 'memory', name: 'name' }[sort]}`;
      const about = 'Sort programs by CPU, memory, name';
      all.push({ key: 's', text: 'Sort', next, about, run: () => change({ sort }) });
    }
    if (low && low.table.tabs.length > 0) {
      const tab = nextTab(low.table);
      const name = hub.all!.devices.find(({ id }) => id === tab)?.name;
      const next = `show the programs of ${name === undefined ? 'all' : fullName(name)}`;
      const about = 'Programs of all machines, or of one';
      all.push({ key: 'm', text: 'Machine', next, about, run: () => { chosen.tab = tab; } });
    }
    all.push({
      key: 'c', text: 'Chart', next: `show ${chart === 'power' ? 'CPU and GPU' : 'power'}`,
      about: 'Graphs of CPU and GPU, or of watts', run: () => change({ chart: chart === 'power' ? 'usage' : 'power' }),
    });
    const hasModels = shown!.served.some(({ names }) => names.length > 0);
    if (hasModels || (low && (low.table.rows.length > 0 || low.table.program))) {
      const done = hide ? 'are hidden now' : 'become “hidden”';
      const next = `in this browser, the names of all programs and models ${done}`;
      const about = 'Hide or show the names of programs and models';
      all.push({ key: 'h', text: hide ? 'Show names' : 'Hide names', next, about, run: () => change({ hide: !hide }) });
    }
    if (most > 1) {
      const next = (columns % most) + 1;
      const key = [1, 2, 3].slice(0, most).join(' ');
      const about = 'How many columns the cards have';
      all.push({ key, text: 'Columns', next: `show ${next}`, about, run: () => change({ columns: next }) });
    }
    if (!isForced) {
      const about = 'Other colors for this page';
      const run = (from: HTMLElement) => note.hold('theme', null, from);
      all.push({ key: 't', text: 'Theme', next: 'choose other colors', about, run });
    }
    all.push({
      key: '?', text: 'Explain', next: 'keys, signs and words', about: 'This explanation',
      run: (from) => note.hold('keys', null, from),
    });
    return all;
  });

  function onkeydown(event: KeyboardEvent) {
    const key = keyOf(event);
    // Nobody can use what is behind an open sheet, so no key changes it.
    const sheet = document.querySelector('dialog:modal');
    if (sheet) {
      if (key === '?' && note.open?.kind === 'keys') sheet.querySelector<HTMLElement>('.cross')!.click();
      return;
    }
    const number = Number(key);
    if (hasGraphs && number > 0 && most > 1 && number <= most) {
      // First, so that the card with its value stays in sight.
      note.closeSmall();
      change({ columns: number });
    }
    // The focus goes back to where it was, and never to a note that is not there any more.
    const { activeElement: active, body } = document;
    const own = `.keys [aria-keyshortcuts="${key}"]`;
    const from = note.open?.from ?? (active === body ? document.querySelector(own) : active);
    actions.find((one) => one.key === key)?.run(from as HTMLElement);
  }

  /** From the details of a machine to the programs. */
  async function onback() {
    chosen.picked = null;
    await tick();
    document.querySelector<HTMLElement>('#programs [tabindex="0"]')?.focus({ preventScroll: true });
  }

  const start = () => hub.send({ kind: 'start' });

  /** The page went away or came back. While it was away, nobody told it what other pages do. */
  function look() {
    read();
    if (hasLink || document.hidden) hub.send({ kind: 'hidden' });
    else start();
  }

  /** The page has loaded, or somebody has opened a link in it. Only then: the pairing page takes the code out of
   * the address and still has something to say. */
  function open() {
    hasLink = location.hash.length > 1;
    look();
  }

  function onpaired() {
    hasLink = false;
    hub.send({ kind: 'paired' });
    look();
  }

  /** Closes the note and leads to the card of a machine. */
  async function onshow(device: string) {
    const from = note.open?.from;
    note.close();
    await tick();
    const place = document.getElementById(`machine-${device}`);
    if (!place) {
      from?.focus();
      return;
    }
    // Only for now. Otherwise each click on a card would give it a frame.
    place.tabIndex = -1;
    place.addEventListener('blur', () => place.removeAttribute('tabindex'), { once: true });
    place.focus({ preventScroll: true });
    place.scrollIntoView({ block: 'nearest' });
  }

  open();
  // A note goes away with the numbers that it explains, and the list of the themes when they change nothing any more.
  $effect(() => { if (isPairing || !shown || (isForced && note.open?.kind === 'theme')) note.close(); });
  // "Try now" and "Go on here" go away with their state, and the focus must not go with them.
  $effect.pre(() => {
    const button = word && document.querySelector('.told :focus');
    if (button) tick().then(() => { if (!button.isConnected) document.querySelector<HTMLElement>('.state')?.focus(); });
  });
  // The hub has another page now. If the last one is less than a minute old, this waits for its end. A note that
  // somebody reads stays, and a half typed code is safe, because there is no stream on the pairing page.
  $effect(() => {
    if (hub.newer === null || note.open?.isHeld || !keepPage(() => sessionStorage, hub.newer, hub.time)) return;
    history.replaceState({ top: scrollY }, '');
    location.reload();
  });
  // WebKit looks for the place on the page before there is a card, and stays at the top. The place is read only here,
  // because the old page still draws for a moment after `reload` and would use it up.
  let top = history.state?.top;
  history.replaceState(null, '');
  $effect(() => {
    if (!shown || !top) return;
    scrollTo(0, top);
    top = 0;
  });
  /** What makes a card higher or lower. Somebody can read below it, and only Chromium holds that place by itself. */
  const heights = $derived(shown?.served.map(({ names, rows }, index) =>
    [shown.cards[index]!.problem, names.map(({ name }) => name), rows.length]).join());
  $effect.pre(() => {
    void [wanted, heights];
    tick().then(keepSight());
  });
  $effect(() => {
    const seconds = setInterval(() => hub.send({ kind: 'tick' }), 1_000);
    return () => clearInterval(seconds);
  });
</script>

<svelte:document onvisibilitychange={look} />
<svelte:window
  onhashchange={open} onpageshow={({ persisted }) => { if (persisted) look(); }} {onkeydown} onstorage={read}
  onpointermove={note.moved}
  onkeydowncapture={() => { note.hasKey = true; }} onpointerdowncapture={() => { note.hasKey = false; }}
  onresize={() => { room = roomNow(); }}
/>

{#if isPairing}
  <Pairing {onpaired} />
{:else}
  <Head
    {word} {now} spend={sums.spend} isOld={age === 'old'} hasNews={shown !== null}
    {columns} {most} oncolumns={(columns: number) => change({ columns })}
  />
  <div class="sub">
    <h1>Fleet</h1>
    {#if word === 'closed' || word === 'unreachable'}
      <Told {word} {heard} error={hub.link.error} next={untilNext(hub.link)} onclick={start} />
    {/if}
  </div>
  <p class="unseen" role="status">{spoken}</p>
  <Totals totals={sums} isOld={age === 'old'} hasNews={shown !== null} />
  {#if !shown}
    <main class="box"><p>{hub.all ? UNREADABLE : WAITING}</p></main>
  {:else if shown.cards.length === 0}
    <main class="box">
      <h2>No machine yet</h2>
      <p>1. On the computer with the hub, run this command. It prints a code.</p>
      <code class="cmd">t3th3r hub pair</code>
      <p>2. On the machine that you want to see here, run the line that it prints, for example:</p>
      <code class="cmd">t3th3r agent pair http://100.64.0.1:7433 WDJB-MJHT</code>
      <p class="quiet">The machine then appears here by itself.</p>
    </main>
  {:else}
    <main class={['cards', `c${wanted}`]}>
      {#each shown.cards as one, index (one.id)}
        <Card
          card={one} served={shown.served[index]!} isOld={age === 'old'} lines={hub.lines.get(one.id) ?? NO_LINES}
          chart={settings.chart} {time}
        />
      {/each}
    </main>
  {/if}
  {#if low}
    <section class={['low', !low.program && 'whole']} aria-label="Programs and details" {@attach keepPlace}>
      <Programs
        table={low.table} isHidden={settings.hide} isOld={age === 'old'} onsort={(sort: Sort) => change({ sort })}
      />
      <Details
        details={low.details} program={low.program} lines={low.lines} {time} isOld={age === 'old'} isBeside
        onback={low.table.program ? onback : undefined}
      />
    </section>
  {/if}
  <KeyBar {word} {now} {actions} />
  {#if note.open}
    <Notes
      open={note.open} chip={CHIPS[word]} connection={connection(word, hub.all?.now_ms ?? null, now)}
      {isForced} about={shown?.note ?? null} alerts={shown?.alerts ?? null} {...inDialog} {actions}
      isOld={age === 'old'} {time} {onshow}
      scheme={settings.scheme} onscheme={(scheme: string) => change({ scheme })}
    />
  {/if}
{/if}
