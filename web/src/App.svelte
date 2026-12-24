<script lang="ts">
  import { freshness, hubNow } from './age.ts';
  import Card from './Card.svelte';
  import { card } from './card.ts';
  import Head from './Head.svelte';
  import { chip } from './link.ts';
  import Pairing from './Pairing.svelte';
  import { hub } from './state.svelte.ts';
  import { CLOSED, UNREADABLE, WAITING } from './words.ts';

  // Whether a link with a code is open. Every website can open one, so the page asks the hub for nothing then.
  let hasLink = $state(false);

  const word = $derived(chip(hub.link, hub.time));
  const age = $derived(freshness(hub.link.times, hub.time));
  const now = $derived(hub.link.times ? hubNow(hub.link.times, hub.time) : (hub.all?.now_ms ?? 0));
  /** Null if the hub is newer than this page and sends something else. The old cards would look live then. */
  const cards = $derived.by(() => {
    try {
      return hub.all?.devices.map((one) => card(one, hub.all!.alerts, now, age !== 'gone'));
    } catch {
      return null;
    }
  });
  // Four machines look better in two rows of two.
  const columns = $derived(cards?.length === 4 ? 2 : Math.min(cards?.length ?? 1, 3));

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

  open();
  $effect(() => {
    const seconds = setInterval(() => hub.send({ kind: 'tick' }), 1_000);
    return () => clearInterval(seconds);
  });
</script>

<svelte:document onvisibilitychange={look} />
<svelte:window onhashchange={open} onpageshow={({ persisted }) => { if (persisted) look(); }} />

{#if hasLink || hub.link.paired === false}
  <Pairing {onpaired} />
{:else}
  <Head {word} {now} />
  <div class="sub">
    <h1>Fleet</h1>
    {#if word === 'closed'}
      <div class="told"><p>{CLOSED}</p><button onclick={start}>Go on here</button></div>
    {/if}
  </div>
  {#if !cards}
    <main class="box"><p>{cards === null ? UNREADABLE : WAITING}</p></main>
  {:else if cards.length === 0}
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
      {#each cards as one (one.id)}<Card card={one} isOld={age === 'old'} />{/each}
    </main>
  {/if}
{/if}
