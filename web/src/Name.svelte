<script lang="ts">
  import type { Name } from './names.ts';

  let { name }: { name: Name } = $props();
</script>

<!-- Only the name is cut, and never the number behind it. -->
<bdi>{name.text}</bdi>{#if name.number}<i>{name.number}</i>{/if}
