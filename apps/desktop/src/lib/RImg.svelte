<script lang="ts">
  /** Remote image with a shimmer placeholder; hides itself if the image fails. */
  let { src, alt = "", fit = "cover", pos = "50% 50%", eager = false }: { src?: string | null; alt?: string; fit?: "cover" | "contain"; pos?: string; eager?: boolean } = $props();
  let loaded = $state(false);
  let failed = $state(false);
  let prev: string | null | undefined;
  // Reset only on a real src change; resetting on first run raced with onload for cached/eager images.
  $effect(() => { if (prev !== undefined && prev !== src) { loaded = false; failed = false; } prev = src; });
</script>

<span class="ri" class:ph={!loaded}>
  {#if src && !failed}
    <img {src} {alt} loading={eager ? "eager" : "lazy"} decoding="async" draggable="false" style:object-fit={fit} style:object-position={pos}
      class:in={loaded} onload={() => (loaded = true)} onerror={() => (failed = true)} />
  {/if}
</span>

<style>
  .ri { display: block; width: 100%; height: 100%; position: relative; background: var(--art-base); }
  .ri.ph::before { content: ""; position: absolute; inset: 0; background: linear-gradient(100deg, transparent 20%, rgb(var(--shine-rgb) / .46666667) 50%, transparent 80%); background-size: 200% 100%; animation: shim 1.4s infinite linear; }
  img { width: 100%; height: 100%; display: block; opacity: 0; transition: opacity .25s; }
  img.in { opacity: 1; }
  @keyframes shim { from { background-position: 150% 0; } to { background-position: -50% 0; } }
</style>
