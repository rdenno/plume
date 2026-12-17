<script lang="ts">
  import { onMount, tick } from "svelte";
  import { api } from "./api";
  import { store } from "./store.svelte";
  import { ago, duration, hasArt } from "./format";
  import { focusables, pushLayer } from "./nav";
  import { focusTile, onTileFocus } from "./bp";
  import type { ArtKind, GameView } from "./types";
  import Art from "./Art.svelte";
  import BPTile from "./BPTile.svelte";
  import BPDetail from "./BPDetail.svelte";
  import BPOptions from "./BPOptions.svelte";
  import BPSearch from "./BPSearch.svelte";
  import BPMenu from "./BPMenu.svelte";
  import Glyph from "./Glyph.svelte";
  import logo from "./logo.svg";

  type Tab = "library" | "wishlist" | "menu";
  const tabs: { id: Tab; label: string }[] = [
    { id: "library", label: "Library" },
    { id: "wishlist", label: "Wishlist" },
    { id: "menu", label: "Menu" },
  ];
  let tab = $state<Tab>("library");
  let detailId = $state<string | null>(null);
  let optionsId = $state<string | null>(null);
  let searchOpen = $state(false);
  let lastTile: string | null = null;
  let now = $state(new Date());
  const overlay = $derived(!!detailId || searchOpen || !!optionsId);

  const installed = $derived(store.games.filter((g) => g.install));
  const recent = $derived(
    installed
      .filter((g) => g.install?.last_played_at)
      .sort((a, b) => (b.install!.last_played_at ?? 0) - (a.install!.last_played_at ?? 0))
      .slice(0, 12),
  );
  const shelves = $derived<{ title: string; games: GameView[] }[]>(
    [
      { title: "Recently played", games: recent },
      { title: "Installed", games: installed },
      { title: "All games", games: store.games },
    ].filter((s) => s.games.length),
  );

  const focused = $derived(store.games.find((g) => g.info.id === store.focusedId) ?? store.games[0] ?? null);
  const fInfo = $derived(focused?.info ?? null);
  const fBackdrop = $derived<ArtKind | null>(
    !fInfo ? null : hasArt(fInfo, "hero") ? "hero" : hasArt(fInfo, "header") ? "header" : hasArt(fInfo, "cover") ? "cover" : null,
  );
  const fSummary = $derived(fInfo?.meta.description ?? fInfo?.metadata?.summary ?? null);

  // Crossfade backdrop: keep the previous game's layer underneath the new one.
  let layers = $state<string[]>([]);
  $effect(() => {
    const id = fInfo?.id;
    if (id && layers[layers.length - 1] !== id) layers = [...layers.slice(-1), id];
  });

  function openDetail(id: string) {
    lastTile = id;
    detailId = id;
  }
  async function closeDetail() {
    detailId = null;
    await tick();
    focusTile(lastTile);
  }
  function openOptions(id: string) {
    optionsId = id;
  }
  async function closeOptions() {
    optionsId = null;
    await tick();
    if (!detailId) focusTile(lastTile);
    else document.querySelector<HTMLElement>("[data-autofocus]")?.focus();
  }
  async function closeSearch() {
    searchOpen = false;
    await tick();
    focusTile(store.focusedId);
  }
  async function setTab(t: Tab) {
    tab = t;
    if (t === "wishlist") void store.loadWishlist();
    await tick();
    focusFirst();
  }
  function focusFirst() {
    const root = document.querySelector<HTMLElement>("[data-content]");
    if (tab === "library") focusTile(store.focusedId);
    else (root && focusables(root)[0])?.focus({ preventScroll: true });
  }
  function cycle(d: number) {
    const i = tabs.findIndex((t) => t.id === tab);
    void setTab(tabs[(i + d + tabs.length) % tabs.length].id);
  }

  async function rescan() {
    try {
      const r = await api.scanLibrary();
      store.toast("success", `Scan: ${r.added.length} added, ${r.updated.length} updated, ${r.removed.length} removed`);
      await store.refresh();
    } catch (e) {
      store.fail(e);
    }
  }

  onMount(() => {
    void store.loadWishlist();
    const clock = setInterval(() => (now = new Date()), 20000);
    const off = pushLayer((a) => {
      if (a === "lb") { cycle(-1); return true; }
      if (a === "rb") { cycle(1); return true; }
      if (a === "y") { searchOpen = true; return true; }
      if (a === "start") { void setTab(tab === "menu" ? "library" : "menu"); return true; }
      if (a === "back") { if (tab !== "library") { void setTab("library"); return true; } return false; }
      if (a === "x") {
        const el = document.activeElement as HTMLElement | null;
        const id = el?.closest<HTMLElement>("[data-tile]")?.dataset;
        if (id?.kind === "game" && id.tile) { lastTile = id.tile; openOptions(id.tile); return true; }
      }
      return false;
    });
    const t = setTimeout(focusFirst, 50);
    return () => { off(); clearInterval(clock); clearTimeout(t); };
  });

  const hints = $derived.by(() => {
    if (searchOpen) return [["A", "Open"], ["B", "Close"]];
    if (detailId) return [["A", "Select"], ["B", "Back"], ["X", "Options"]];
    if (tab === "menu") return [["A", "Select"], ["B", "Back"], ["LB", "Tabs"], ["Select", "Desktop mode"]];
    if (tab === "wishlist") return [["Y", "Search"], ["B", "Back"], ["LB", "Tabs"], ["Select", "Desktop mode"], ["Start", "Menu"]];
    return [["A", "Open"], ["X", "Options"], ["Y", "Search"], ["LB", "Tabs"], ["Select", "Desktop mode"], ["Start", "Menu"]];
  });
</script>

<div class="bp">
  <div class="bgwrap" aria-hidden="true">
    {#each layers as lid (lid)}
      {@const g = store.games.find((x) => x.info.id === lid)}
      {#if g}
        <div class="bglayer">
          {#if hasArt(g.info, "hero")}<Art info={g.info} kind="hero" />
          {:else if hasArt(g.info, "header")}<Art info={g.info} kind="header" />
          {:else if hasArt(g.info, "cover")}<div class="portrait"><Art info={g.info} kind="cover" /></div>{/if}
        </div>
      {/if}
    {/each}
    <div class="vignette"></div>
  </div>

  <header class="top" inert={overlay}>
    <div class="brand"><img src={logo} alt="" width="38" height="38" /><span>PLUME</span></div>
    <div class="tabs" role="tablist">
      {#each tabs as t}
        <button role="tab" class:on={tab === t.id} aria-selected={tab === t.id} data-nav-tab onclick={() => setTab(t.id)}>{t.label}</button>
      {/each}
    </div>
    <div class="sys">
      <span class="dot" class:on={store.online === true} class:off={store.online === false}></span>
      <span>{store.online === false ? "Offline" : store.config?.device_name ?? ""}</span>
      <span class="clock">{now.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}</span>
    </div>
  </header>

  <main data-content inert={overlay}>
    {#if tab === "library"}
      {#if fInfo}
        <section class="stage">
          {#key fInfo.id}
            <div class="logo">
              <Art info={fInfo} kind="logo" alt={fInfo.title}><h1>{fInfo.title}</h1></Art>
            </div>
            <div class="chips">
              {#if focused?.install}<span class="chip ok">Installed</span>{:else}<span class="chip">Not installed</span>{/if}
              {#if focused?.update_available}<span class="chip warn">Update available</span>{/if}
              {#if focused?.pending_upload}<span class="chip info">Pending upload</span>{/if}
              {#if fInfo.metadata?.rating != null}<span class="chip info">★ {Math.round(fInfo.metadata.rating)}</span>{/if}
              {#if focused?.install}<span class="meta">{duration(focused.install.playtime_secs)} played · {ago(focused.install.last_played_at)}</span>{/if}
            </div>
            {#if fSummary}<p class="summary">{fSummary}</p>{/if}
          {/key}
        </section>
      {/if}
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div class="shelves" data-shelves onfocusin={onTileFocus}>
        {#each shelves as sh}
          <section class="shelf" data-shelf>
            <h3>{sh.title}<span>{sh.games.length}</span></h3>
            <div class="row" data-row>
              {#each sh.games as g (g.info.id)}<BPTile game={g} onopen={openDetail} />{/each}
            </div>
          </section>
        {/each}
        {#if store.wishlist.length}
          <section class="shelf" data-shelf>
            <h3>Wishlist<span>{store.wishlist.length}</span></h3>
            <div class="row" data-row>
              {#each store.wishlist as w (w.id)}
                <button class="wish" data-tile={"w" + w.id} data-kind="wish">
                  <span class="wt">{w.title}</span>
                  <span class="chip" class:ok={w.status === "available"} class:info={w.status === "downloading"}>{w.status}</span>
                </button>
              {/each}
            </div>
          </section>
        {/if}
        {#if !store.games.length}
          <div class="empty">
            {#if store.loading}Loading your library…
            {:else if store.online === false}Can't reach the server. Press <Glyph btn="Select" size={22} /> for desktop mode to check settings.
            {:else}No games on the server yet.{/if}
          </div>
        {/if}
      </div>
    {:else if tab === "wishlist"}
      <div class="wishpage" data-shelves>
        <h2>Wishlist</h2>
        {#if store.wishlist.length}
          <div class="wgrid">
            {#each store.wishlist as w (w.id)}
              <button class="wish big" data-tile={"w" + w.id} data-kind="wish">
                <span class="wt">{w.title}</span>
                <span class="chip" class:ok={w.status === "available"} class:info={w.status === "downloading"}>{w.status}</span>
                {#if w.notes}<span class="muted note">{w.notes}</span>{/if}
              </button>
            {/each}
          </div>
        {:else}
          <p class="empty">Nothing on your wishlist yet. Add games from desktop mode.</p>
        {/if}
      </div>
    {:else}
      <div class="menuwrap"><BPMenu onrescan={rescan} /></div>
    {/if}
  </main>

  <footer class="hintbar">
    {#each hints as [b, label]}
      <span class="hint"><Glyph btn={b as "A"} size={28} />{label}</span>
    {/each}
  </footer>

  {#if detailId}<BPDetail id={detailId} onclose={closeDetail} onoptions={openOptions} />{/if}
  {#if searchOpen}<BPSearch onclose={closeSearch} onopen={openDetail} />{/if}
  {#if optionsId}<BPOptions id={optionsId} onclose={closeOptions} />{/if}
</div>

<style>
  .bp { position: fixed; inset: 0; display: grid; grid-template-columns: minmax(0, 1fr); grid-template-rows: 68px minmax(0, 1fr) 64px; background: var(--bg-deep); overflow: hidden; user-select: none; }
  .bgwrap { position: absolute; inset: 0; z-index: 0; }
  .bglayer { position: absolute; inset: -10px; animation: bgin .7s ease-out; filter: brightness(.62) saturate(1.1) blur(1px); }
  .bglayer :global(img) { object-position: 50% 20%; }
  .portrait { width: 100%; height: 100%; filter: blur(38px) brightness(.7) saturate(1.4); transform: scale(1.3); }
  @keyframes bgin { from { opacity: 0; } }
  .vignette { position: absolute; inset: 0; background: linear-gradient(90deg, #060a12f0 0%, #060a12aa 34%, #060a1244 70%), linear-gradient(to top, #060a12 6%, #060a12cc 36%, transparent 62%), linear-gradient(to bottom, #060a12cc 0%, transparent 18%); }
  .top, main, .hintbar { position: relative; z-index: 1; }

  .top { display: flex; align-items: center; padding: 0 48px; gap: 36px; }
  .brand { display: flex; align-items: center; gap: 12px; font-weight: 800; letter-spacing: .16em; font-size: 18px; }
  .brand img { border-radius: 9px; }
  .tabs { display: flex; gap: 6px; margin: 0 auto; transform: translateX(-60px); }
  .tabs button { background: none; border: 0; color: var(--muted); font-size: 21px; font-weight: 600; padding: 9px 24px; border-radius: 99px; cursor: pointer; transition: background .14s, color .14s, box-shadow .14s; }
  .tabs button.on { color: var(--text); background: #38bdf822; }
  .tabs button:focus { outline: none; background: var(--accent); color: #04263a; box-shadow: 0 0 24px #38bdf888; }
  .sys { display: flex; align-items: center; gap: 12px; color: #b6cde6; font-size: 16px; }
  .clock { font-weight: 700; color: var(--text); font-variant-numeric: tabular-nums; margin-left: 8px; }
  .dot { width: 10px; height: 10px; border-radius: 50%; background: var(--muted); }
  .dot.on { background: var(--ok); box-shadow: 0 0 8px var(--ok); }
  .dot.off { background: var(--danger); }

  main { display: flex; flex-direction: column; min-height: 0; min-width: 0; }
  .stage { height: 224px; padding: 8px 56px 16px; display: grid; gap: 12px; align-content: end; max-width: 860px; flex: none; }
  .logo { height: 84px; width: 440px; display: flex; align-items: flex-end; }
  .logo :global(img) { filter: drop-shadow(0 4px 16px #000d); }
  h1 { font-size: 46px; line-height: 1.05; text-shadow: 0 4px 24px #000; letter-spacing: -.01em; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 800px; }
  .chips { display: flex; gap: 8px; align-items: center; }
  .chips .chip { font-size: 13px; padding: 3px 11px; }
  .meta { color: #b6cde6; font-size: 15px; margin-left: 6px; }
  .summary { margin: 0; color: #cfe3f5; font-size: 16px; line-height: 1.45; max-width: 700px; display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; text-shadow: 0 2px 8px #000; }

  .shelves { -webkit-mask-image: linear-gradient(to bottom, transparent 0, #000 26px); mask-image: linear-gradient(to bottom, transparent 0, #000 26px); flex: 1; min-height: 0; overflow-y: hidden; overflow-x: hidden; position: relative; padding-bottom: 60px; }
  .shelf h3 { font-size: 17px; letter-spacing: .1em; text-transform: uppercase; color: #b6cde6; padding: 0 56px; display: flex; gap: 10px; align-items: baseline; margin-top: 4px; }
  .shelf h3 span { color: var(--muted); font-size: 13px; letter-spacing: 0; }
  .row { position: relative; display: flex; gap: 24px; overflow-x: hidden; padding: 20px 56px 18px; }
  .wish { flex: none; width: 188px; height: 251px; margin-bottom: 40px; background: linear-gradient(160deg, #0e2a4a, #0b1320 90%); border: 2px dashed #38bdf855; border-radius: 14px; padding: 18px; display: flex; flex-direction: column; justify-content: space-between; align-items: flex-start; text-align: left; cursor: pointer; transition: transform .16s, border-color .16s, box-shadow .16s; }
  .wish:focus { outline: none; transform: scale(1.1); border: 2px solid var(--accent); box-shadow: 0 0 0 4px #38bdf866, 0 0 34px #38bdf877; }
  .wt { font-size: 21px; font-weight: 700; line-height: 1.15; }
  .empty { padding: 60px 56px; font-size: 22px; color: var(--muted); display: flex; gap: 10px; align-items: center; }

  .wishpage { padding: 0 56px; overflow: auto; flex: 1; }
  .wishpage h2 { font-size: 34px; margin: 18px 0 10px; }
  .wgrid { display: flex; flex-wrap: wrap; gap: 24px; padding: 16px 8px 40px; }
  .wish.big { margin-bottom: 0; }
  .note { font-size: 13px; }
  .menuwrap { flex: 1; overflow: auto; padding: 10px 56px; }

  .hintbar { display: flex; align-items: center; justify-content: flex-end; gap: 30px; padding: 0 48px; background: linear-gradient(to top, #060a12, #060a12cc); border-top: 1px solid #1e335577; font-size: 17px; color: #cfe3f5; }
  .hint { display: inline-flex; align-items: center; gap: 10px; }
</style>
