<script lang="ts">
  /** Remote image with a shimmer placeholder. If it fails, the `fallback` images are tried in
   *  turn; when all fail it hides itself. */
  let { src, fallback = [], alt = "", fit = "cover", pos = "50% 50%", eager = false }: { src?: string | null; fallback?: (string | null | undefined)[]; alt?: string; fit?: "cover" | "contain"; pos?: string; eager?: boolean } = $props();
  const list = $derived([src, ...fallback].filter((u, i, a): u is string => !!u && a.indexOf(u) === i));
  let loaded = $state(false);
  let tried = $state(0);
  const cur = $derived(list[tried] ?? null);
  let prev: string | undefined;
  // Reset only on a real change; resetting on first run raced with onload for cached/eager images.
  $effect(() => { const key = list.join("|"); if (prev !== undefined && prev !== key) { loaded = false; tried = 0; } prev = key; });
</script>

<span class="ri" class:ph={!loaded}>
  {#if cur}
    {#key cur}
      <img src={cur} {alt} loading={eager ? "eager" : "lazy"} decoding="async" draggable="false" style:object-fit={fit} style:object-position={pos}
        class:in={loaded} onload={() => (loaded = true)} onerror={() => { loaded = false; tried += 1; }} />
    {/key}
  {/if}
</span>

<style>
  .ri { display: block; width: 100%; height: 100%; position: relative; background: var(--art-base); }
  .ri.ph::before { content: ""; position: absolute; inset: 0; background: linear-gradient(100deg, transparent 20%, rgb(var(--shine-rgb) / .46666667) 50%, transparent 80%); background-size: 200% 100%; animation: shim 1.4s infinite linear; }
  img { width: 100%; height: 100%; display: block; opacity: 0; transition: opacity .25s; }
  img.in { opacity: 1; }
  @keyframes shim { from { background-position: 150% 0; } to { background-position: -50% 0; } }
</style>
