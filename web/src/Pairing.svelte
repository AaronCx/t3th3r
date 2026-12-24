<script lang="ts">
  import Logo from './Logo.svelte';
  import { ANSWERLESS, answered, QUESTION, type Said } from './words.ts';

  /** `onpaired` also comes after a wrong code, if this browser was paired already. */
  let { onpaired }: { onpaired: () => void } = $props();

  let said: Said = $state.raw(QUESTION);
  // Whether the page asks before it uses the code of a link.
  let asks = $state(false);
  // Goes up when another link is opened in this tab. A late answer for the last one is then old.
  let starts = 0;

  // The link from "hub pair --viewer" has the code behind the #, so that it is in no log.
  async function send(code: string) {
    // Leave the mode as it is. With "same-origin" Firefox and WebKit send "Origin: null", because of the
    // referrer policy of this page, and the hub refuses that.
    const answer = await fetch('/t3th3r/v1/pair/viewer', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ code }),
    });
    // The code works only once, so nobody needs it in the address any more.
    if (location.hash.slice(1) === code) {
      history.replaceState(null, '', '/');
    }
    return answer.status;
  }

  async function look(code: string) {
    const own = starts;
    // A second click would be a wrong guess.
    asks = false;
    let next: Said | null;
    try {
      const paired = await send(code);
      // Also after a wrong code, because this browser can be paired already.
      const { status } = await fetch('/t3th3r/v1/devices');
      next = status === 200 ? null : answered(paired, status);
    } catch {
      next = ANSWERLESS;
    }
    if (own !== starts) return;
    if (next) said = next;
    else onpaired();
  }

  // Every website can open this page with a wrong code, again and again, and five of them cancel all
  // codes. So the page uses a code only after a click.
  function start() {
    starts += 1;
    asks = location.hash.length > 1;
    said = asks ? QUESTION : answered(null, 401);
  }

  start();
</script>

<svelte:window onhashchange={start} />

<div class="pairing">
  <header class="brand"><Logo size={26} />T3TH3R</header>
  <main class="box">
    <h1>{said.title}</h1>
    {#if said.text}<p>{said.text}</p>{/if}
    <!-- Without an ID, because a link of any website could put the focus on it. The space bar is then a click. -->
    {#if asks}<button class="go" onclick={() => look(location.hash.slice(1))}>Pair this browser</button>{/if}
    {#if said.command}<code class="cmd">{said.command}</code>{/if}
  </main>
</div>
