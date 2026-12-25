<script lang="ts">
  import { tick } from 'svelte';
  import { limited } from './ask.ts';
  import { dashed, EMPTY, isCode, typed, wrongIn } from './code.ts';
  import Logo from './Logo.svelte';
  import Sign from './Sign.svelte';
  import { ANSWERLESS, answered, noSuchLetter, QUESTION, type Said } from './words.ts';

  /** `onpaired` also comes after a wrong code, if this browser was paired already. */
  let { onpaired }: { onpaired: () => void } = $props();

  /** With `QUESTION` the page asks before it uses the code of a link. */
  let said: Said = $state.raw(QUESTION);
  /** What stands in the field. */
  let text = $state('');
  let isSending = $state(false);
  let field: HTMLInputElement | undefined = $state();
  let heading: HTMLElement | undefined = $state();
  // Goes up when another link is opened in this tab. A late answer for the last one is then old.
  let starts = 0;

  /** Its letters, without the dash. */
  const code = $derived(typed(text));
  const wrong = $derived(wrongIn(code));
  const action = $derived(isSending ? 'Asking the hub…' : 'Pair this browser');

  // The link from "hub pair --viewer" has the code behind the #, so that it is in no log.
  async function send(code: string) {
    // Leave the mode as it is. With "same-origin" Firefox and WebKit send "Origin: null", because of the
    // referrer policy of this page, and the hub refuses that.
    const { status } = await limited((signal) => fetch('/t3th3r/v1/pair/viewer', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ code }),
      signal,
    }));
    // The code works only once, so nobody needs it in the address any more.
    if (location.hash.slice(1) === code) {
      history.replaceState(null, '', '/');
    }
    return status;
  }

  async function pair(code: string) {
    // The buttons are off meanwhile. A second time would be a wrong guess.
    isSending = true;
    const own = starts;
    let next: Said | null;
    try {
      const paired = await send(code);
      // Also after a wrong code, because this browser can be paired already.
      const { status } = await limited((signal) => fetch('/t3th3r/v1/devices', { signal }));
      next = status === 200 ? null : answered(paired, status);
    } catch {
      next = ANSWERLESS;
    }
    if (own !== starts) return;
    if (!next) {
      onpaired();
      return;
    }
    show(next);
    await tick();
    // The button can be gone, and the focus with it. A screen reader says what gets the focus.
    (field ?? heading)?.focus();
  }

  function show(next: Said) {
    said = next;
    text = '';
    isSending = false;
  }

  // Every website can open this page with a wrong code, again and again, and five of them cancel all
  // codes. So the page uses a code only after a click.
  function start() {
    starts += 1;
    show(location.hash.length > 1 ? QUESTION : answered(null, 401));
  }

  /** Puts the dash into the code, and the cursor back behind its letter. */
  function write(field: HTMLInputElement) {
    const { value, selectionStart } = field;
    const cursor = dashed(typed(value.slice(0, selectionStart ?? value.length))).length;
    text = dashed(typed(value));
    field.value = text;
    field.setSelectionRange(cursor, cursor);
  }

  /** After a click or Enter. While the button is off, Enter does nothing. */
  function onsubmit(event: SubmitEvent) {
    event.preventDefault();
    pair(code);
  }

  start();
</script>

<svelte:window onhashchange={start} />

<div class="pairing">
  <header class="brand"><Logo size={26} />T3TH3R</header>
  <main class="box">
    <h1 bind:this={heading} tabindex="-1">{said.title}</h1>
    {#if said.warning}<p class="warn" role="alert"><Sign name="look" />{said.warning}</p>{/if}
    {#each said.texts as one (one)}<p>{one}</p>{/each}
    {#if said === QUESTION}
      <!-- Without an ID, because a link of any website could put the focus on it. The space bar is then a click. -->
      <button class="go" disabled={isSending} onclick={() => pair(location.hash.slice(1))}>{action}</button>
    {:else if said.field}
      <form {onsubmit}>
        <label>
          {said.field}
          <span class="code">
            <span aria-hidden="true"><i>{text}</i><span class="rest">{EMPTY.slice(dashed(code).length)}</span></span>
            <!-- Many keyboards of phones keep a word open until it ends, and would add it once more if the page wrote
                 into the field. -->
            <input
              bind:this={field} value={text} readonly={isSending} aria-invalid={!!wrong} aria-describedby="hint"
              autocomplete="off" autocorrect="off" autocapitalize="off" spellcheck="false" enterkeyhint="go"
              oninput={(event) => {
                if ('isComposing' in event && event.isComposing) text = event.currentTarget.value;
                else write(event.currentTarget);
              }}
              oncompositionend={({ currentTarget }) => write(currentTarget)}
            />
          </span>
        </label>
        <div class="hint" id="hint" aria-live="polite">
          {#if wrong}<p class="quiet warn">{noSuchLetter(wrong)}</p>{/if}
          <p class="quiet">{said.hint}</p>
        </div>
        <button class="go" disabled={isSending || !isCode(code)}>{action}</button>
      </form>
    {/if}
    {#if said.how}<p class="quiet">{said.how}</p>{/if}
    {#if said.command}<code class="cmd">{said.command}</code>{/if}
  </main>
</div>
