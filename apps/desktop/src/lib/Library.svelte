<script lang="ts">
  import { store } from "./store.svelte";
  import { api } from "./api";
  import GameCard from "./GameCard.svelte";
  import GameDetail from "./GameDetail.svelte";
  import GameList from "./GameList.svelte";
  import RImg from "./RImg.svelte";
  import { theme } from "./theme.svelte";
  import { ambient } from "./ambient-state.svelte";
  import { ago, duration, hasArt, isReady } from "./format";
  import type { GameInfo, ArtKind } from "./types";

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

  // ---- Graphite: recent row and ambient artwork -------------------------------------------
  const recent = $derived(
    store.games
      .filter((g) => g.install?.last_played_at)
      .sort((a, b) => b.install!.last_played_at! - a.install!.last_played_at!)
      .slice(0, 5),
  );
  const showRecent = $derived(theme.graphite && filter === "all" && !query.trim() && recent.length > 0);
  const wide = (i: GameInfo): ArtKind => (hasArt(i, "header") ? "header" : hasArt(i, "hero") ? "hero" : "cover");
  let hovered = $state<string | null>(null);
  $effect(() => {
    if (theme.graphite) for (const g of recent) void store.ensureArt(g.info.id, wide(g.info));
  });
  const lead = $derived(store.selected ?? store.games.find((g) => g.info.id === hovered) ?? recent[0] ?? store.games[0] ?? null);
  $effect(() => {
    if (!theme.graphite || !lead) return;
    const info = lead.info;
    const kind: ArtKind = hasArt(info, "hero") ? "hero" : wide(info);
    if (!hasArt(info, kind)) return;
    void store.ensureArt(info.id, kind);
    const url = store.artUrl(info.id, kind);
    if (!url) return;
    const t = setTimeout(() => (ambient.src = url), 140);
    return () => clearTimeout(t);
  });
  function onhover(e: Event) {
    const id = (e.target as HTMLElement).closest<HTMLElement>("[data-game], [data-recent]");
    if (id) hovered = id.dataset.game ?? id.dataset.recent ?? null;
  }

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
  {#if theme.graphite}<GameList games={shown} />{/if}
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
    <div class="grid" bind:this={gridEl} onkeydown={nav} onpointerover={onhover} onfocusin={onhover} inert={theme.graphite && !!store.selected}>
      {#if showRecent}
        <h2 class="g-head">Recently played</h2>
        <div class="g-recent">
          {#each recent as g (g.info.id)}
            <div class="g-capsule" data-recent={g.info.id}>
              <button class="open" onclick={() => (store.selectedId = g.info.id)}>
                <RImg src={store.artUrl(g.info.id, wide(g.info))} alt="" eager />
                <span class="cap"><b>{g.info.title}</b><small>{ago(g.install!.last_played_at)}{#if !store.android || g.install!.playtime_secs}{` · ${duration(g.install!.playtime_secs)} played`}{/if}</small></span>
              </button>
              <button class="btn primary go play" aria-label="Play {g.info.title}" disabled={!!store.activity[g.info.id] || !isReady(g)} onclick={() => store.play(g.info.id)}>Play</button>
            </div>
          {/each}
        </div>
      {/if}
      {#if theme.graphite && shown.length}<h2 class="g-head">{filter === "installed" ? "Installed" : filter === "updates" ? "Needs attention" : "All games"} <span>{shown.length}</span></h2>{/if}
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
  header { display: flex; flex-wrap: wrap; gap: 10px; padding: 16px 20px; align-items: center; border-bottom: 1px solid var(--line); }
  /* The search box gives up width first; the filters and buttons keep theirs, so nothing is cut off. */
  .search { flex: 1 1 160px; min-width: 100px; max-width: 320px; }
  header > .btn { flex: none; white-space: nowrap; }
  .seg { flex: none; display: flex; border: 1px solid var(--line); border-radius: calc(8px * var(--rs)); overflow: hidden; margin-right: auto; }
  .seg button { white-space: nowrap; background: var(--bg-deep); border: 0; padding: 8px 12px; color: var(--muted); cursor: pointer; }
  .seg button.on { background: var(--panel-2); color: var(--accent); }
  .grid { flex: 1; overflow: auto; padding: 20px; display: grid; gap: 20px; grid-template-columns: repeat(auto-fill, minmax(160px, 1fr)); align-content: start; }
  .empty { padding: 60px; text-align: center; color: var(--muted); }
</style>
