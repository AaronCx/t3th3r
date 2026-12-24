<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { ClassValue } from 'svelte/elements';
  import { note, type Kind } from './note.svelte.ts';

  let { kind, name, label, disabled = false, children }: {
    kind: Kind; name: ClassValue; label?: string; disabled?: boolean; children: Snippet;
  } = $props();
</script>

<!-- A click opens the note, and so does a mouse that waits. -->
<button
  class={name} {disabled} aria-label={label} aria-haspopup="dialog" aria-expanded={note.open?.kind === kind}
  onclick={({ currentTarget }) => note.hold(kind, currentTarget)}
  onpointerenter={({ currentTarget, pointerType }) => {
    if (pointerType === 'mouse' && !disabled) note.wait(kind, currentTarget);
  }}
  onpointerleave={note.leave}
>
  {@render children()}
</button>
