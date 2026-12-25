<script lang="ts">
  let { percent }: { percent: number } = $props();
</script>

<span class="bar"><b style:width="{percent}%"></b></span>
