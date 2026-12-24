<script lang="ts">
  import { ANSWERLESS, answered, QUESTION, type Said, STARTED } from './words.ts';

  let said: Said = $state.raw(STARTED);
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
    let next: Said;
    try {
      const paired = code ? await send(code) : null;
      // Also after a wrong code, because this browser can be paired already.
      const { status } = await fetch('/t3th3r/v1/devices');
      next = answered(paired, status);
    } catch {
      next = ANSWERLESS;
    }
    if (own === starts) {
      said = next;
    }
  }

  // Every website can open this page with a wrong code, again and again, and five of them cancel all
  // codes. So the page uses a code only after a click.
  function start() {
    starts += 1;
    if (location.hash.length > 1) {
      said = QUESTION;
      asks = true;
    } else {
      look('');
    }
  }

  start();
</script>

<svelte:window onhashchange={start} />

<header class="brand">
  <svg width="26" height="26" viewBox="0 0 20 20" fill="none" stroke="#3B82F6" stroke-width="1.6" aria-hidden="true">
    <circle cx="10" cy="4.5" r="2.5" />
    <circle cx="4" cy="15" r="2.5" />
    <circle cx="16" cy="15" r="2.5" />
    <path d="M8.7 6.7 5.2 12.8M11.3 6.7l3.5 6.1M6.5 15h7" />
  </svg>
  T3TH3R
</header>
<main class="box">
  <h1>{said.title}</h1>
  {#if said.text}<p>{said.text}</p>{/if}
  <!-- Without an ID, because a link of any website could put the focus on it. The space bar is then a click. -->
  {#if asks}<button class="go" onclick={() => look(location.hash.slice(1))}>Pair this browser</button>{/if}
  {#if said.command}<code class="cmd">{said.command}</code>{/if}
</main>
