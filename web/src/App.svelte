<script lang="ts">
  import { tick } from 'svelte';
  import { about, connection } from './about.ts';
  import { clock, freshness, hubNow } from './age.ts';
  import Card from './Card.svelte';
  import { card } from './card.ts';
  import { details } from './details.ts';
  import Head from './Head.svelte';
  import KeyBar from './KeyBar.svelte';
  import { keyOf } from './keys.ts';
  import { begin } from './lines.ts';
  import { chip, untilNext } from './link.ts';
  import { note, type Open } from './note.svelte.ts';
  import Notes from './Notes.svelte';
  import Pairing from './Pairing.svelte';
  import { keepPage, load, save } from './settings.ts';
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

  /** What the open note says. */
  function noteOf({ kind, device }: Open, all: Devices, now: number, isKnown: boolean) {
    const none = { about: null, details: null };
    if (kind === 'alerts' || kind === 'views' || kind === 'hub') return none;
    if (device === null) return { ...none, about: about(kind as Behind, all, now, isKnown) };
    const one = all.devices.find(({ id }) => id === device);
    if (!one) return { ...none, about: gone('The hub does not have this machine any more.') };
    if (kind === 'machine') return { ...none, details: details(one, all, now, isKnown) };
    const own = source(kind as Place, one, all, now, isKnown, age === 'old');
    return { ...none, about: own ?? gone('The card does not show this any more.') };
  }

  /** Null before the first answer, and if the hub is newer than this page and sends something else. The old
   * cards would look live then. */
  const shown = $derived.by(() => {
    const { all } = hub;
    const isKnown = age !== 'gone';
    try {
      return all && {
        cards: all.devices.map((one) => card(one, all, now, isKnown)),
        totals: totals(all, now, isKnown),
        alerts: isKnown ? alertLines(all, now) : null,
        note: note.open && noteOf(note.open, all, now, isKnown),
      };
    } catch {
      return null;
    }
  });
  const sums = $derived(shown?.totals ?? totals(null, now, false));
  /** The clock for the graphs. Between two events it stands still, because each one draws all of them again. */
  const time = $derived.by(() => {
    const { times } = hub.link;
    return times ? hubNow(times, hub.time - times.arrived < LATE_MS ? times.arrived : hub.time) : now;
  });
  // Four machines look better in two rows of two.
  const columns = $derived(shown?.cards.length === 4 ? 2 : Math.min(shown?.cards.length ?? 1, 3));

  const heard = $derived(hub.all && clock(hub.all.now_ms, now));
  /** What a screen reader says after each change. Without the seconds, or it would never be quiet. */
  const spoken = $derived.by(() => {
    if (word === 'closed') return CLOSED;
    if (word !== 'unreachable') return CHIPS[word];
    return `${CHIPS[word]}. ${unanswered(heard, hub.link.error)} The page tries again by itself.`;
  });

  const store = () => localStorage;
  let settings = $state.raw(load(store));
  const hasGraphs = $derived(!isPairing && !!shown?.cards.length);

  function onchart() {
    settings = { ...settings, chart: settings.chart === 'power' ? 'usage' : 'power' };
    save(store, settings);
  }

  function onkeydown(event: KeyboardEvent) {
    // Nobody can use what is behind an open sheet, so no key changes it.
    if (hasGraphs && !document.querySelector('dialog:modal') && keyOf(event) === 'c') onchart();
  }

  const start = () => hub.send({ kind: 'start' });

  /** The page went away or came back. */
  function look() {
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
  // A note goes away with the numbers that it explains.
  $effect(() => { if (isPairing || !shown) note.close(); });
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
  $effect(() => {
    const seconds = setInterval(() => hub.send({ kind: 'tick' }), 1_000);
    return () => clearInterval(seconds);
  });
</script>

<svelte:document onvisibilitychange={look} />
<svelte:window onhashchange={open} onpageshow={({ persisted }) => { if (persisted) look(); }} {onkeydown} />

{#if isPairing}
  <Pairing {onpaired} />
{:else}
  <Head {word} {now} spend={sums.spend} isOld={age === 'old'} hasNews={shown !== null} />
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
    <main class={['cards', `c${columns}`]}>
      {#each shown.cards as one (one.id)}
        <Card
          card={one} isOld={age === 'old'} lines={hub.lines.get(one.id) ?? NO_LINES} chart={settings.chart} {time}
        />
      {/each}
    </main>
  {/if}
  <KeyBar {word} {now} chart={hasGraphs ? settings.chart : null} {onchart} />
  {#if note.open}
    <Notes
      open={note.open} chip={CHIPS[word]} connection={connection(word, hub.all?.now_ms ?? null, now)}
      about={shown?.note?.about ?? null} details={shown?.note?.details ?? null} alerts={shown?.alerts ?? null}
      isOld={age === 'old'} lines={hub.lines.get(note.open.device ?? '') ?? NO_LINES} {time} {onshow}
    />
  {/if}
{/if}
