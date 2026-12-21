<script lang="ts">
  import { store } from "./store.svelte";
  import { trapScope } from "./nav";
  import { onTileFocus } from "./bp";
  import BPTile from "./BPTile.svelte";

  let { onclose, onopen }: { onclose: () => void; onopen: (id: string) => void } = $props();
  let q = $state("");
  const results = $derived.by(() => {
    const t = q.trim().toLowerCase();
    if (!t) return store.games.slice(0, 12);
    return store.games.filter((g) =>
      [g.info.title, g.info.id, ...(g.info.meta.genres ?? []), g.info.meta.developer ?? ""].some((s) => s.toLowerCase().includes(t)),
    );
  });
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="search" role="dialog" aria-modal="true" aria-label="Search" use:trapScope={{ onBack: onclose }} onfocusin={onTileFocus}>
  <div class="bar">
    <svg viewBox="0 0 24 24" width="30" height="30" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"><circle cx="11" cy="11" r="7" /><path d="M20 20l-4-4" /></svg>
    <input data-autofocus type="search" placeholder="Search your library…" bind:value={q} aria-label="Search library" />
  </div>
  <div class="results">
    {#each results as g (g.info.id)}
      <BPTile game={g} onopen={(id) => { onclose(); onopen(id); }} />
    {/each}
    {#if !results.length}<p class="empty">No games match “{q}”.</p>{/if}
  </div>
</div>

<style>
  .search { position: absolute; inset: 0 0 64px 0; z-index: 30; background: rgb(var(--deep-rgb) / .94117647); backdrop-filter: blur(12px); padding: 40px 64px 20px; display: flex; flex-direction: column; gap: 28px; animation: fade .15s; }
  @keyframes fade { from { opacity: 0; } }
  .bar { display: flex; gap: 16px; align-items: center; color: var(--accent); }
  input { font-size: 28px; padding: 14px 20px; border-radius: calc(14px * var(--rs)); border: 2px solid var(--line); background: var(--bg); }
  input:focus { border-color: var(--accent); box-shadow: 0 0 0 4px rgb(var(--accent-rgb) / .26666667); }
  .results { flex: 1; overflow: auto; display: flex; flex-wrap: wrap; gap: 22px 24px; align-content: flex-start; padding: 22px 12px; }
  .empty { color: var(--muted); font-size: 22px; margin: 40px auto; }
</style>
