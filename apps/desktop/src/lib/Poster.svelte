<script lang="ts">
  /** Portrait (≈0.71) cover slot: real vertical covers fill it; a landscape header is letterboxed over a blurred copy, never cropped. */
  import RImg from "./RImg.svelte";
  let { cover, header, eager = false }: { cover?: string | null; header?: string | null; eager?: boolean } = $props();
</script>

{#if cover}
  <RImg src={cover} alt="" {eager} />
{:else if header}
  <span class="lb">
    <span class="blur"><RImg src={header} alt="" /></span>
    <span class="fg"><RImg src={header} alt="" fit="contain" {eager} /></span>
  </span>
{:else}
  <RImg src={null} alt="" />
{/if}

<style>
  .lb { display: block; position: relative; width: 100%; height: 100%; overflow: hidden; }
  .blur { position: absolute; inset: -12px; filter: blur(14px) brightness(.5); }
  .fg { position: absolute; inset: 0; }
</style>
