<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { ClassValue } from 'svelte/elements';
  import { note, type Kind } from './note.svelte.ts';

  let { kind, device = null, name, label, tabindex, disabled = false, children }: {
    kind: Kind; device?: string | null; name: ClassValue; label?: string; tabindex?: number; disabled?: boolean;
    children: Snippet;
  } = $props();
  let button: HTMLElement | undefined = $state();
</script>

<!-- A click opens the note, and so does a mouse that waits. The details of a machine are too large for that. -->
<button
  bind:this={button}
  class={name} {disabled} {tabindex} aria-label={label} aria-haspopup="dialog"
  aria-expanded={!!button && note.open?.from === button}
  onclick={({ currentTarget }) => note.hold(kind, device, currentTarget)}
  onpointerenter={({ currentTarget, pointerType }) => {
    if (pointerType === 'mouse' && !disabled && kind !== 'machine') note.wait(kind, device, currentTarget);
  }}
  onpointerleave={note.leave}
>
  {@render children()}
</button>
