<script lang="ts">
  import { discover } from "./discover-state.svelte";
  import Spotlight from "./Spotlight.svelte";
  import Shelf from "./Shelf.svelte";
  import StoreCard from "./StoreCard.svelte";
  import StoreCapsule from "./StoreCapsule.svelte";

  const home = $derived(discover.home);
  const genres = $derived(discover.categories.filter((c) => c.kind === "genre"));
  const tags = $derived.by(() => {
    const have = new Set(genres.map((g) => g.name.toLowerCase()));
    return discover.categories.filter((c) => c.kind !== "genre" && !have.has(c.name.toLowerCase())).slice(0, 4);
  });
</script>

{#if discover.homeError && !home}
  <div class="state">
    <h2>Couldn't load Discover</h2>
    <p class="muted">{discover.homeError}</p>
    <button class="btn primary" onclick={() => discover.loadHome(true)}>Try again</button>
  </div>
{:else if !home}
  <div class="skeleton" aria-busy="true" aria-label="Loading">
    <div class="sk hero"></div>
    {#each [0, 1] as _}
      <div class="sk title"></div>
      <div class="skrow">{#each Array(8) as __}<div class="sk card"></div>{/each}</div>
    {/each}
  </div>
{:else if !home.sections.some((s) => s.items.length)}
  <div class="state">
    <h2>Nothing to show yet</h2>
    <p class="muted">The server returned an empty store front. Check that Discover is enabled in the server config.</p>
    <button class="btn primary" onclick={() => discover.loadHome(true)}>Refresh</button>
  </div>
{:else}
  {#if discover.homeError}<p class="stale">Showing cached results — refresh failed: {discover.homeError}</p>{/if}
  {#if genres.length}
    <nav class="cats" aria-label="Browse by category">
      <button class="cat all" onclick={() => discover.openBrowse({ sort: "trending" })}>Browse all</button>
      {#each genres as c (c.id)}<button class="cat" onclick={() => discover.openBrowse({ category: c.id })}>{c.name}</button>{/each}
      {#each tags as c (c.id)}<button class="cat tag" onclick={() => discover.openBrowse({ category: c.id })}>{c.name}</button>{/each}
    </nav>
  {/if}
  {#each home.sections as sec (sec.id)}
    {#if sec.items.length}
      {#if sec.layout === "hero"}
        <Spotlight items={sec.items} />
      {:else}
        <Shelf title={sec.title} onall={sec.browse ? () => discover.openBrowse(sec.browse!) : undefined}>
          {#each sec.items as it (it.key)}
            {#if sec.layout === "capsules"}<StoreCapsule item={it} />{:else}<StoreCard item={it} />{/if}
          {/each}
        </Shelf>
      {/if}
    {/if}
  {/each}
{/if}

<style>
  .cats { display: flex; gap: 8px; padding: 16px 28px 4px; overflow-x: auto; overflow-y: hidden; scrollbar-width: none; }
  .cats::-webkit-scrollbar { display: none; }
  .cat { flex: none; white-space: nowrap; background: var(--panel); border: 1px solid var(--line); color: var(--text-soft); border-radius: var(--r-pill); padding: 6px 14px; cursor: pointer; font-size: 13px; transition: background .12s, border-color .12s, color .12s; }
  .cat:hover { background: var(--panel-2); border-color: var(--accent-dim); color: var(--accent); }
  .cat.all { background: linear-gradient(135deg, var(--accent-dim), var(--accent-strong)); border-color: var(--accent); color: white; font-weight: 600; }
  .cat.tag { background: transparent; color: var(--muted); }
  .stale { margin: 12px 28px 0; padding: 8px 12px; background: var(--warn-bg); border: 1px solid var(--warn-line); border-radius: calc(8px * var(--rs)); color: var(--warn); font-size: 12px; }
  .state { text-align: center; padding: 100px 20px; display: grid; gap: 12px; justify-items: center; }
  .state h2 { font-size: 22px; }
  .state p { max-width: 460px; margin: 0; }
  .skeleton { padding: 20px 28px; display: grid; gap: 14px; }
  .sk { background: linear-gradient(100deg, var(--art-base) 30%, var(--art-hi) 50%, var(--art-base) 70%); background-size: 200% 100%; animation: shim 1.4s infinite linear; border-radius: calc(12px * var(--rs)); }
  .hero { height: 380px; border-radius: calc(18px * var(--rs)); }
  .title { width: 180px; height: 20px; margin-top: 10px; }
  .skrow { display: flex; gap: 16px; overflow: hidden; }
  .card { flex: none; width: 168px; height: 224px; }
  @keyframes shim { from { background-position: 150% 0; } to { background-position: -50% 0; } }
</style>
