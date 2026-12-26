<script lang="ts">
  let { size }: { size: number } = $props();
</script>

<svg width={size} height={size} viewBox="0 0 20 20" fill="none" stroke="var(--sign)" stroke-width="1.6" aria-hidden="true">
  <circle cx="10" cy="4.5" r="2.5" />
  <circle cx="4" cy="15" r="2.5" />
  <circle cx="16" cy="15" r="2.5" />
  <path d="M8.7 6.7 5.2 12.8M11.3 6.7l3.5 6.1M6.5 15h7" />
</svg>
