<script lang="ts">
  import { store } from "./store.svelte";
  import { api } from "./api";
  import GameCard from "./GameCard.svelte";
  import GameDetail from "./GameDetail.svelte";

  let query = $state("");
  let filter = $state<"all" | "installed" | "updates">("all");
  let gridEl: HTMLDivElement | undefined = $state();
  let scanning = $state(false);

  const shown = $derived(
    store.games.filter((g) => {
      if (filter === "installed" && !g.install) return false;
      if (filter === "updates" && !g.update_available && !g.pending_upload) return false;
      const q = query.trim().toLowerCase();
      return !q || g.info.title.toLowerCase().includes(q) || g.info.id.includes(q);
    }),
  );
  const installedCount = $derived(store.games.filter((g) => g.install).length);

  function nav(e: KeyboardEvent) {
    const keys = ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"];
    if (!keys.includes(e.key) || !gridEl) return;
    const cards = [...gridEl.querySelectorAll<HTMLButtonElement>("button.card")];
    const i = cards.indexOf(document.activeElement as HTMLButtonElement);
    if (i < 0) return;
    const colsCount = getComputedStyle(gridEl).gridTemplateColumns.split(" ").length;
    const d = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -colsCount, ArrowDown: colsCount }[e.key]!;
    const next = cards[i + d];
    if (next) { e.preventDefault(); next.focus(); next.scrollIntoView({ block: "nearest" }); }
  }

  async function scan() {
    scanning = true;
    try {
      const r = await api.scanLibrary();
      store.toast("success", `Scan: ${r.added.length} added, ${r.updated.length} updated, ${r.removed.length} removed`);
      r.errors.forEach((e) => store.toast("error", e));
      await store.refresh();
    } catch (e) {
      store.fail(e);
    } finally {
      scanning = false;
    }
  }

  function onsearchkey(e: KeyboardEvent) {
    if (e.key === "ArrowDown") { e.preventDefault(); gridEl?.querySelector<HTMLButtonElement>("button.card")?.focus(); }
  }
</script>

<div class="lib" class:withdetail={store.selected}>
  <section class="main">
    <header>
      <input class="search" type="search" placeholder="Search library…" bind:value={query} onkeydown={onsearchkey} aria-label="Search library" />
      <div class="seg" role="group" aria-label="Filter">
        <button class:on={filter === "all"} onclick={() => (filter = "all")}>All ({store.games.length})</button>
        <button class:on={filter === "installed"} onclick={() => (filter = "installed")}>Installed ({installedCount})</button>
        <button class:on={filter === "updates"} onclick={() => (filter = "updates")}>Needs attention</button>
      </div>
      <button class="btn" onclick={scan} disabled={scanning} title="Ask the server to rescan its library">{scanning ? "Scanning…" : "Rescan"}</button>
      <button class="btn" onclick={() => store.refresh()} disabled={store.loading}>{store.loading ? "…" : "Refresh"}</button>
    </header>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="grid" bind:this={gridEl} onkeydown={nav}>
      {#each shown as g (g.info.id)}
        <GameCard game={g} selected={store.selectedId === g.info.id} onselect={() => (store.selectedId = g.info.id)} />
      {/each}
    </div>
    {#if !shown.length}
      <div class="empty">
        {#if store.loading}Loading…
        {:else if store.online === false}Can't reach the server. Check Settings.
        {:else if !store.games.length}No games on the server yet. Drop game folders into the server library and rescan.
        {:else}No games match.{/if}
      </div>
    {/if}
  </section>
  {#if store.selected}
    <GameDetail game={store.selected} onclose={() => (store.selectedId = null)} />
  {/if}
</div>

<style>
  .lib { display: grid; grid-template-columns: 1fr; height: 100%; min-height: 0; }
  .lib.withdetail { grid-template-columns: 1fr 460px; }
  .main { display: flex; flex-direction: column; min-width: 0; min-height: 0; }
  header { display: flex; gap: 10px; padding: 16px 20px; align-items: center; border-bottom: 1px solid var(--line); }
  .search { max-width: 320px; }
  .seg { display: flex; border: 1px solid var(--line); border-radius: 8px; overflow: hidden; margin-right: auto; }
  .seg button { background: var(--bg-deep); border: 0; padding: 8px 12px; color: var(--muted); cursor: pointer; }
  .seg button.on { background: var(--panel-2); color: var(--accent); }
  .grid { flex: 1; overflow: auto; padding: 20px; display: grid; gap: 20px; grid-template-columns: repeat(auto-fill, minmax(160px, 1fr)); align-content: start; }
  .empty { padding: 60px; text-align: center; color: var(--muted); }
</style>
