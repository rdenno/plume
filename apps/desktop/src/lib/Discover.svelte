<script lang="ts">
  import { onMount } from "svelte";
  import { discover } from "./discover-state.svelte";
  import { ago } from "./format";
  import DiscoverHome from "./DiscoverHome.svelte";
  import DiscoverBrowse from "./DiscoverBrowse.svelte";
  import StorePage from "./StorePage.svelte";

  let search = $state("");
  let timer: ReturnType<typeof setTimeout> | undefined;
  let scroller: HTMLDivElement | undefined = $state();
  const route = $derived(discover.route);

  onMount(() => {
    void discover.loadHome();
    void discover.ensureCategories();
    return () => clearTimeout(timer);
  });

  // Keep the box in sync when navigating back/forward.
  $effect(() => {
    const r = discover.route;
    if (r.page === "browse") search = r.query.q ?? "";
    else if (r.page === "home") search = "";
  });
  // Scroll to the top on page change.
  $effect(() => {
    const key = discover.route.page === "item" ? "item:" + discover.route.key : discover.route.page;
    void key;
    scroller?.scrollTo({ top: 0 });
  });

  function onInput() {
    clearTimeout(timer);
    timer = setTimeout(commit, 350);
  }
  function commit() {
    clearTimeout(timer);
    const q = search.trim();
    if (discover.route.page === "browse") {
      if ((discover.route.query.q ?? "") !== q) discover.updateBrowse({ q: q || null });
    } else if (q) {
      discover.openBrowse({ q, sort: "trending" });
    }
  }
</script>

<div class="disc">
  <header class="bar">
    {#if discover.canGoBack}
      <button class="btn ghost back" onclick={() => discover.back()} aria-label="Back">‹ Back</button>
    {/if}
    <div class="searchbox">
      <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"><circle cx="11" cy="11" r="7" /><path d="M20 20l-4-4" /></svg>
      <input type="search" placeholder="Search the store…" bind:value={search} oninput={onInput}
        onkeydown={(e) => { if (e.key === "Enter") commit(); }} aria-label="Search the store" />
    </div>
    <span class="grow"></span>
    {#if route.page === "home" && discover.home}
      <span class="muted updated">Updated {ago(discover.home.generated_at)}{#if discover.home.providers.length}{" · "}{discover.home.providers.join(", ")}{/if}</span>
    {/if}
    {#if route.page === "home"}
      <button class="btn" onclick={() => discover.loadHome(true)} disabled={discover.homeLoading}>{discover.homeLoading ? "Refreshing…" : "Refresh"}</button>
    {/if}
  </header>
  <div class="scroll" bind:this={scroller}>
    {#if route.page === "home"}
      <DiscoverHome />
    {:else if route.page === "browse"}
      <DiscoverBrowse {scroller} />
    {:else}
      <StorePage />
    {/if}
  </div>
</div>

<style>
  .disc { height: 100%; display: flex; flex-direction: column; min-height: 0; }
  .bar { display: flex; gap: 10px; align-items: center; padding: 14px 28px; border-bottom: 1px solid var(--line); background: rgb(var(--bg-rgb) / .8); backdrop-filter: blur(6px); z-index: 5; }
  .searchbox { position: relative; width: 340px; color: var(--muted); }
  .searchbox svg { position: absolute; left: 11px; top: 50%; transform: translateY(-50%); pointer-events: none; }
  .searchbox input { padding-left: 34px; border-radius: var(--r-pill); background: var(--bg-deep); }
  .grow { flex: 1; }
  .updated { font-size: 12px; }
  .back { padding: 6px 12px; }
  .scroll { flex: 1; min-height: 0; overflow-y: auto; overflow-x: hidden; padding-bottom: 40px; }
</style>
