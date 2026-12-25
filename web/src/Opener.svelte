<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { ClassValue } from 'svelte/elements';
  import { chosen } from './chosen.svelte.ts';
  import { note, type Kind } from './note.svelte.ts';

  let { kind, device = null, name, label, tabindex, disabled = false, children }: {
    kind: Kind; device?: string | null; name: ClassValue; label?: string; tabindex?: number; disabled?: boolean;
    children: Snippet;
  } = $props();
  let button: HTMLElement | undefined = $state();
  const isMachine = $derived(kind === 'machine');
  /** On a large page the details of a machine have a place of their own. */
  const hasDialog = $derived(!isMachine || chosen.hasDialog);
</script>

<!-- A click opens the note, and so does a mouse that waits. The details of a machine are too large for that. -->
<button
  bind:this={button}
  class={name} {disabled} {tabindex} aria-label={label} aria-haspopup={hasDialog ? 'dialog' : undefined}
  aria-expanded={hasDialog ? !!button && note.open?.from === button : undefined}
  onclick={({ currentTarget }) => {
    if (isMachine) chosen.pick({ device: device!, name: null, seen: 0 }, currentTarget);
    else note.hold(kind, device, currentTarget);
  }}
  onpointerenter={({ currentTarget, pointerType }) => {
    if (pointerType === 'mouse' && !disabled && !isMachine) note.wait(kind, device, currentTarget);
  }}
  onpointerleave={note.leave}
>
  {@render children()}
</button>
