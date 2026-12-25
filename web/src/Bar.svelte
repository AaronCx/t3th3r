<script lang="ts">
  /** `rest` stands behind `percent` in a darker color. */
  let { percent, rest = 0 }: { percent: number; rest?: number } = $props();
</script>

<span class="bar"><b style:width="{percent}%"></b>{#if rest > 0}<b style:width="{rest}%"></b>{/if}</span>
