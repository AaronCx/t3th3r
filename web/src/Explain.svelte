<script lang="ts">
  import Bar from './Bar.svelte';
  import type { Action } from './KeyBar.svelte';
  import Sign from './Sign.svelte';

  /** What the keys do now. */
  let { actions }: { actions: Action[] } = $props();

  // Only for somebody with a keyboard. There is something to go through if there is something to sort or to choose.
  const hasList = $derived(actions.some(({ key }) => key === 's' || key === 'm'));
  const others = $derived([
    ['Tab', 'Go on to the next button. In Safari: Option+Tab'], ['Enter', 'Open what has the frame'],
    ...hasList ? [['Arrows', 'Go through the programs and the tabs']] : [], ['Esc', 'Close a note'],
  ]);
  const STATES = [
    ['online', 'online', 'Sends readings'], ['stale', 'waiting', 'No reading since the hub started'],
    ['stale', 'stale', 'Silent for over 5 s'], ['offline', 'offline', 'Silent for over a minute'],
    ['paused', 'paused', 'Its agent is paused'],
    ['unknown', 'not known', 'The hub does not answer'],
  ] as const;
  const WORDS = [
    ['CPU, GPU', 'The processor, and the chip for graphics and AI: how busy they are.'],
    ['RAM, VRAM', 'The memory of the computer, and the separate memory of a graphics card.'],
    ['Swap, page file', 'What a Mac or Windows has moved from the RAM to the disk.'],
    ['Thermal state', 'How hot a Mac is, as macOS says it: normal, warm, hot or very hot.'],
    ['Memory pressure', 'How short of memory a Mac is, as macOS says it: normal, raised or high.'],
    ['W, kWh', 'Watts are what is used now, and kWh add up: 100 W for 10 hours are 1 kWh.'],
    ['Model server', 'A program that runs AI models, such as Ollama or LM Studio. With LM Link, LM Studio also lists models of linked computers.'],
    ['Loaded, on disk', 'A loaded model is in the memory and can answer at once. On disk are all that are stored, also the loaded ones.'],
    ['Stream', 'One answer that a model writes right now.'],
    ['Decode', 'How fast the models write, in tokens a second (tok/s). A token is a piece of a word.'],
    ['Context', 'The most text that a model can take into account at once, in tokens. 32.8K are about 32,800.'],
    ['Alert', 'A desktop is silent, a Mac is hot or short of memory, or a model server that you added does not answer. It ends when that is over.'],
  ];
</script>

<div class="explain">
  <p>
    Click or tap a number to see what is in it, where it comes from and how old it is. The head of a card opens
    everything about its machine.
  </p>
  <fieldset class="panel">
    <legend><h3><span class="fine">Keys</span><span class="finger">At the bottom</span></h3></legend>
    <dl>
      {#each actions as { key, about } (key)}<dt><b>{key}</b></dt><dd>{about}</dd>{/each}
      {#each others as [key, about]}<dt class="fine"><b>{key}</b></dt><dd class="fine">{about}</dd>{/each}
    </dl>
  </fieldset>
  <fieldset class="panel">
    <legend><h3>Signs and colors</h3></legend>
    <dl>
      {#each STATES as [sign, word, about]}<dt><i><Sign name={sign} /></i>{word}</dt><dd>{about}</dd>{/each}
      <dt class="high"><i><Sign name="look" /></i>alert</dt>
      <dd>Something to look at. A frame in this color: an alert</dd>
      <dt class="hid"><i>23%</i>pale</dt><dd>An old value: its machine, its server or the hub is silent</dd>
      <dt><i>—</i>dash</dt><dd>No value, and never a 0</dd>
      <dt><i>3+</i>plus</dt><dd>At least so many. The rest is not known</dd>
      <dt><i>est.</i>estimate</dt><dd>The real one can differ</dd>
      <dt class="m cpu"><i><Bar percent={60} /></i>bar</dt><dd>Full part: this value. Dots: the rest</dd>
      <dt class="m cpu">
        <i><svg width="32" height="14" aria-hidden="true"><path d="M0 9l4-4 4 3 4-5M20 8l4-5 4 6 4-4" /></svg></i>gap
      </dt>
      <dd>No reading for over 5 s</dd>
    </dl>
  </fieldset>
  <fieldset class="panel words">
    <legend><h3>Words</h3></legend>
    <dl>{#each WORDS as [word, about]}<dt>{word}</dt><dd>{about}</dd>{/each}</dl>
  </fieldset>
</div>
