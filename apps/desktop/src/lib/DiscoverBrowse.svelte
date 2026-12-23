<script lang="ts">
  import { onMount } from "svelte";
  import { discover, SORTS, sortLabel } from "./discover-state.svelte";
  import StoreCard from "./StoreCard.svelte";
  import Select from "./Select.svelte";

  let { scroller }: { scroller?: HTMLElement } = $props();
  const q = $derived(discover.browseQuery);
  const cats = $derived(discover.categories);
  const genres = $derived(cats.filter((c) => c.kind === "genre"));
  const others = $derived(cats.filter((c) => c.kind !== "genre"));
  const activeCat = $derived(cats.find((c) => c.id === q.category));
  let sentinel: HTMLDivElement | undefined = $state();

  // Infinite scroll: load the next page when the sentinel nears the viewport.
  $effect(() => {
    if (!sentinel || !scroller) return;
    const io = new IntersectionObserver((es) => { if (es.some((e) => e.isIntersecting)) discover.loadMore(); }, { root: scroller, rootMargin: "0px 0px 500px 0px" });
    io.observe(sentinel);
    return () => io.disconnect();
  });
  onMount(() => { void discover.ensureCategories(); });

  const title = $derived(
    q.q?.trim() ? `Results for “${q.q.trim()}”` : activeCat ? activeCat.name : q.sort === "new" ? "New releases" : q.sort === "upcoming" ? "Coming soon" : "All games",
  );
</script>

<div class="browse">
  <aside aria-label="Filters">
    <label class="field"><span>Sort by</span>
      <Select
        value={q.sort ?? "trending"}
        onchange={(v) => discover.updateBrowse({ sort: v })}
        options={SORTS.map((s) => ({ value: s.id, label: s.label }))}
      />
    </label>
    <div class="toggles">
      <label class="tog"><input type="checkbox" checked={!!q.drm_free_only} onchange={(e) => discover.updateBrowse({ drm_free_only: e.currentTarget.checked || null })} /> DRM-free only</label>
    </div>
    <h3>Genres</h3>
    <div class="list">
      <button class:on={!q.category} onclick={() => discover.updateBrowse({ category: null })}>All</button>
      {#each genres as c (c.id)}<button class:on={q.category === c.id} onclick={() => discover.updateBrowse({ category: c.id })}>{c.name}</button>{/each}
    </div>
    {#if others.length}
      <h3>Tags</h3>
      <div class="list">
        {#each others as c (c.id)}<button class:on={q.category === c.id} onclick={() => discover.updateBrowse({ category: c.id })}>{c.name}</button>{/each}
      </div>
    {/if}
  </aside>

  <section class="results">
    <header>
      <h1>{title}</h1>
      <span class="muted">
        {#if discover.totalResults != null}{discover.totalResults.toLocaleString()} games{" · "}{/if}{sortLabel(q.sort)}
      </span>
    </header>

    {#if discover.browseError && !discover.items.length}
      <div class="state">
        <h2>Couldn't load results</h2>
        <p class="muted">{discover.browseError}</p>
        <button class="btn primary" onclick={() => discover.browse(q)}>Try again</button>
      </div>
    {:else if !discover.items.length && discover.browseLoading}
      <div class="grid" aria-busy="true">{#each Array(15) as _}<div class="sk"></div>{/each}</div>
    {:else if !discover.items.length}
      <div class="state">
        <h2>No games found</h2>
        <p class="muted">Try a different search, or relax the filters.</p>
        {#if q.q || q.category || q.drm_free_only}
          <button class="btn" onclick={() => discover.updateBrowse({ q: null, category: null, drm_free_only: null })}>Clear filters</button>
        {/if}
      </div>
    {:else}
      <div class="grid">
        {#each discover.items as it (it.key)}<StoreCard item={it} width={170} />{/each}
      </div>
      <div bind:this={sentinel} class="sentinel"></div>
      <div class="more">
        {#if discover.browseError}
          <span class="err">{discover.browseError}</span><button class="btn" onclick={() => discover.loadMore()}>Retry</button>
        {:else if discover.browseLoading}
          <span class="muted">Loading more…</span>
        {:else if discover.hasMore}
          <button class="btn" onclick={() => discover.loadMore()}>Load more</button>
        {:else}
          <span class="muted">That's everything.</span>
        {/if}
      </div>
    {/if}
  </section>
</div>

<style>
  .browse { display: grid; grid-template-columns: 220px minmax(0, 1fr); gap: 0; align-items: start; }
  aside { position: sticky; top: 0; max-height: calc(100vh - 64px); overflow-y: auto; padding: 20px 14px 20px 28px; display: grid; gap: 12px; align-content: start; border-right: 1px solid var(--line); }
  h3 { font-size: 11px; letter-spacing: .1em; text-transform: uppercase; color: var(--accent); margin-top: 8px; }
  .toggles { display: grid; gap: 8px; }
  .tog { display: flex; gap: 8px; align-items: center; cursor: pointer; }
  .tog input { width: auto; accent-color: var(--accent); }
  .list { display: grid; gap: 1px; }
  .list button { background: none; border: 0; text-align: left; padding: 6px 10px; border-radius: calc(6px * var(--rs)); color: var(--muted); cursor: pointer; font-size: 13px; }
  .list button:hover { background: var(--panel); color: var(--text); }
  .list button.on { background: var(--panel-2); color: var(--accent); box-shadow: inset 2px 0 0 var(--accent); }
  .results { padding: 20px 28px; min-width: 0; }
  header { display: flex; align-items: baseline; gap: 14px; margin-bottom: 16px; }
  h1 { font-size: 22px; }
  .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(170px, 1fr)); gap: 20px 16px; justify-items: start; }
  .sk { width: 170px; height: 262px; border-radius: calc(12px * var(--rs)); background: linear-gradient(100deg, var(--art-base) 30%, var(--art-hi) 50%, var(--art-base) 70%); background-size: 200% 100%; animation: shim 1.4s infinite linear; }
  @keyframes shim { from { background-position: 150% 0; } to { background-position: -50% 0; } }
  .sentinel { height: 1px; }
  .more { display: flex; gap: 12px; justify-content: center; align-items: center; padding: 28px; }
  .err { color: var(--danger); }
  .state { text-align: center; padding: 80px 20px; display: grid; gap: 12px; justify-items: center; }
  .state h2 { font-size: 20px; }
  .state p { margin: 0; max-width: 440px; }
</style>
