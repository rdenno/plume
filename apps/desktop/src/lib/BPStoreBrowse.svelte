<script lang="ts">
  import { onMount } from "svelte";
  import { discover, SORTS } from "./discover-state.svelte";
  import { trapScope } from "./nav";
  import type { BrowseQuery, DiscoverItem } from "./types";
  import BPStoreTile from "./BPStoreTile.svelte";

  let { initial, search = false, onclose, onopen }: { initial: BrowseQuery; search?: boolean; onclose: () => void; onopen: (it: DiscoverItem) => void } = $props();
  let q = $state("");
  let timer: ReturnType<typeof setTimeout> | undefined;
  let grid: HTMLDivElement | undefined = $state();
  const query = $derived(discover.browseQuery);
  const genres = $derived(discover.categories.filter((c) => c.kind === "genre"));

  onMount(() => {
    q = initial.q ?? "";
    void discover.ensureCategories();
    void discover.browse({ sort: "trending", ...initial });
    return () => clearTimeout(timer);
  });

  function change(patch: BrowseQuery) {
    void discover.browse({ ...discover.browseQuery, ...patch, page: null });
  }
  function onInput() {
    clearTimeout(timer);
    timer = setTimeout(() => change({ q: q.trim() || null }), 400);
  }
  function cycleSort() {
    const i = SORTS.findIndex((s) => s.id === (query.sort ?? "trending"));
    change({ sort: SORTS[(i + 1) % SORTS.length].id });
  }
  const sortName = $derived(SORTS.find((s) => s.id === (query.sort ?? "trending"))?.label ?? "Trending");

  // Load the next page when focus gets near the end (nav.ts already scrolls the focused tile into view).
  function onFocus(e: FocusEvent) {
    const el = (e.target as HTMLElement | null)?.closest<HTMLElement>("[data-tile]");
    if (!el || !grid) return;
    const tiles = [...grid.querySelectorAll("[data-tile]")];
    if (tiles.length - tiles.indexOf(el) <= 14) discover.loadMore();
  }
</script>

<div class="browse" role="dialog" aria-modal="true" aria-label="Browse the store" use:trapScope={{ onBack: onclose }}>
  <div class="bar">
    <svg viewBox="0 0 24 24" width="30" height="30" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"><circle cx="11" cy="11" r="7" /><path d="M20 20l-4-4" /></svg>
    <input data-autofocus={search || undefined} type="search" placeholder="Search the store…" bind:value={q} oninput={onInput} aria-label="Search the store" />
  </div>
  <div class="filters">
    <button class="f" onclick={cycleSort}>Sort: <b>{sortName}</b> ↻</button>
    <button class="f" class:on={!!query.drm_free_only} onclick={() => change({ drm_free_only: !query.drm_free_only || null })}>DRM-free only</button>
    <span class="sep"></span>
    <button class="f" class:on={!query.category} onclick={() => change({ category: null })}>All genres</button>
    {#each genres as c (c.id)}<button class="f" class:on={query.category === c.id} onclick={() => change({ category: c.id })}>{c.name}</button>{/each}
  </div>
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="grid" bind:this={grid} onfocusin={onFocus}>
    {#each discover.items as it (it.key)}<BPStoreTile item={it} {onopen} />{/each}
    {#if discover.browseError}
      <p class="msg err">{discover.browseError} <button class="btn big" onclick={() => discover.browse(query)}>Retry</button></p>
    {:else if discover.browseLoading}
      {#if !discover.items.length}{#each Array(12) as _}<div class="sk"></div>{/each}{:else}<p class="msg muted">Loading more…</p>{/if}
    {:else if !discover.items.length}
      <p class="msg muted">No games found.</p>
    {/if}
  </div>
</div>

<style>
  .browse { position: absolute; inset: 0 0 64px 0; z-index: 30; background: rgb(var(--deep-rgb) / .94901961); backdrop-filter: blur(12px); padding: 32px 64px 0; display: flex; flex-direction: column; gap: 16px; animation: fade .15s; }
  @keyframes fade { from { opacity: 0; } }
  .bar { display: flex; gap: 16px; align-items: center; color: var(--accent); }
  input { font-size: 26px; padding: 12px 20px; border-radius: calc(14px * var(--rs)); border: 2px solid var(--line); background: var(--bg); }
  input:focus { border-color: var(--accent); box-shadow: 0 0 0 4px rgb(var(--accent-rgb) / .26666667); }
  .filters { display: flex; gap: 10px; overflow-x: auto; overflow-y: hidden; padding: 8px 6px 10px; scrollbar-width: none; flex: none; }
  .filters::-webkit-scrollbar { display: none; }
  .f { flex: none; background: var(--panel); border: 2px solid transparent; color: var(--text-soft); font-size: 17px; border-radius: var(--r-pill); padding: 8px 20px; cursor: pointer; transition: transform .12s, border-color .12s, box-shadow .12s; }
  .f b { color: var(--accent); }
  .f.on { background: var(--art-deep); border-color: var(--accent-dim); color: white; }
  .f:focus { outline: none; border-color: var(--accent); transform: scale(1.06); box-shadow: 0 0 20px rgb(var(--accent-rgb) / .4); }
  .sep { width: 2px; background: var(--line); flex: none; margin: 4px 6px; }
  .grid { flex: 1; overflow-y: auto; display: flex; flex-wrap: wrap; min-height: 0; gap: 24px 24px; align-content: flex-start; padding: 22px 14px 80px; position: relative; }
  .msg { width: 100%; text-align: center; font-size: 22px; padding: 30px; }
  .err { color: var(--danger); }
  .sk { width: 188px; height: 251px; border-radius: calc(14px * var(--rs)); background: linear-gradient(100deg, var(--art-base) 30%, var(--art-hi) 50%, var(--art-base) 70%); background-size: 200% 100%; animation: shim 1.4s infinite linear; }
  @keyframes shim { from { background-position: 150% 0; } to { background-position: -50% 0; } }
</style>
