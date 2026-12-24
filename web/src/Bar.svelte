<script lang="ts">
  let { percent }: { percent: number } = $props();
</script>

<div class="bar"><b style:width="{percent}%"></b></div>
