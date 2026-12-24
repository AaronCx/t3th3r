<script lang="ts">
  import { graph, HEIGHT, WIDTH, type Chart, type Lines } from './lines.ts';

  let { lines, chart, seen, hasGpu, now }: {
    lines: Lines; chart: Chart; seen: number | null; hasGpu: boolean; now: number;
  } = $props();
  const { parts, caption, sentence } = $derived(graph(lines, chart, { seen, hasGpu }, now));
</script>

<svg class="chart" viewBox="0 0 {WIDTH} {HEIGHT}" preserveAspectRatio="none" role="img" aria-label={sentence}>
  <path d="M0 2H{WIDTH}M0 39H{WIDTH}" />
  {#each parts as { kind, shapes } (kind)}
    <g class={kind}>
      {#each shapes as { line, area }}
        <!-- Two areas on each other would make a third color. -->
        {#if kind !== 'gpu'}<polygon points={area} />{/if}
        <polyline points={line} />
      {/each}
    </g>
  {/each}
  <path class="base" d="M0 76.5H{WIDTH}" />
</svg>
<div class="cap">
  {#each parts as { kind, label } (kind)}<span class={kind}><b></b>{label}</span>{/each}
  <i>{caption}</i>
</div>
