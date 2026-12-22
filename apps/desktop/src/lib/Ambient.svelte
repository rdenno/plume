<script lang="ts">
  import { ambient } from "./ambient-state.svelte";

  // Crossfade: keep the previous image underneath while the new one fades in.
  let layers = $state<string[]>([]);
  $effect(() => {
    const src = ambient.src;
    if (src && layers[layers.length - 1] !== src) layers = [...layers.filter((l) => l !== src).slice(-1), src];
  });
</script>

<div class="ambient" aria-hidden="true">
  {#each layers as src (src)}<img {src} alt="" draggable="false" />{/each}
  <div class="ambient-shade"></div>
</div>
