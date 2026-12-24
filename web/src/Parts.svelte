<script lang="ts">
  let { text }: { text: string } = $props();
</script>

<!-- A line breaks between its parts first. -->
{#each text.split(/(?<=,) /).filter(Boolean) as part}<span>{part}</span>{' '}{/each}
