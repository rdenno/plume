<script lang="ts">
  import { onMount, tick } from "svelte";
  import { api } from "./api";
  import { store } from "./store.svelte";
  import { ago, duration, hasArt, isReady, statusMessage, unpackLabel } from "./format";
  import { focusables, pushLayer } from "./nav";
  import { focusTile, onTileFocus } from "./bp";
  import type { ArtKind, BrowseQuery, DiscoverItem, GameView, WishlistItem } from "./types";
  import Art from "./Art.svelte";
  import BPTile from "./BPTile.svelte";
  import BPDetail from "./BPDetail.svelte";
  import BPOptions from "./BPOptions.svelte";
  import BPSearch from "./BPSearch.svelte";
  import BPMenu from "./BPMenu.svelte";
  import BPDiscover from "./BPDiscover.svelte";
  import BPStoreDetail from "./BPStoreDetail.svelte";
  import BPStoreBrowse from "./BPStoreBrowse.svelte";
  import RImg from "./RImg.svelte";
  import { discover, show } from "./discover-state.svelte";
  import Glyph from "./Glyph.svelte";
  import logo from "./logo.svg";

  type Tab = "library" | "discover" | "wishlist" | "menu";
  const tabs: { id: Tab; label: string }[] = [
    { id: "library", label: "Library" },
    { id: "discover", label: "Discover" },
    { id: "wishlist", label: "Wishlist" },
    { id: "menu", label: "Menu" },
  ];
  let tab = $state<Tab>("library");
  let detailId = $state<string | null>(null);
  let optionsId = $state<string | null>(null);
  let searchOpen = $state(false);
  let storeKey = $state<{ key: string; hint: DiscoverItem | null } | null>(null);
  let storeBrowse = $state<{ query: BrowseQuery; search: boolean } | null>(null);
  let lastTile: string | null = null;
  let now = $state(new Date());
  const overlay = $derived(!!detailId || searchOpen || !!optionsId || !!storeKey || !!storeBrowse);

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
  function openStore(it: DiscoverItem) {
    storeKey = { key: it.key, hint: it };
  }
  function openStoreByWish(w: WishlistItem) {
    const key = w.gog_id ? `gog:${w.gog_id}` : w.steam_appid ? `steam:${w.steam_appid}` : w.igdb_id ? `igdb:${w.igdb_id}` : null;
    if (key) storeKey = { key, hint: null };
  }
  async function closeStore() {
    storeKey = null;
    await tick();
  }
  async function closeStoreBrowse() {
    storeBrowse = null;
    await tick();
  }
  function storeToLibrary(id: string) {
    storeKey = null;
    storeBrowse = null;
    void setTab("library").then(() => openDetail(id));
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
      if (a === "y") {
        if (tab === "discover") storeBrowse = { query: { sort: "trending" }, search: true };
        else searchOpen = true;
        return true;
      }
      if (a === "start") { void setTab(tab === "menu" ? "library" : "menu"); return true; }
      if (a === "back") { if (tab !== "library") { void setTab("library"); return true; } return false; }
      if (a === "x") {
        const el = document.activeElement as HTMLElement | null;
        const id = el?.closest<HTMLElement>("[data-tile]")?.dataset;
        if (id?.kind === "game" && id.tile) { lastTile = id.tile; openOptions(id.tile); return true; }
        if (id?.kind === "store" && id.tile) {
          const it = discover.find(id.tile);
          if (it) { void discover.toggleWishlist(it); return true; }
        }
      }
      return false;
    });
    const t = setTimeout(focusFirst, 50);
    return () => { off(); clearInterval(clock); clearTimeout(t); };
  });

  const hints = $derived.by(() => {
    if (searchOpen || storeBrowse) return [["A", "Open"], ["B", "Close"]];
    if (storeKey) return [["A", "Select"], ["X", "Wishlist"], ["B", "Back"]];
    if (tab === "discover") return [["A", "Open"], ["X", "Wishlist"], ["Y", "Search"], ["LB", "Tabs"], ["Select", "Desktop mode"], ["Start", "Menu"]];
    if (detailId) return [["A", "Select"], ["B", "Back"], ["X", "Options"]];
    if (tab === "menu") return [["A", "Select"], ["B", "Back"], ["LB", "Tabs"], ["Select", "Desktop mode"]];
    if (tab === "wishlist") return [["Y", "Search"], ["B", "Back"], ["LB", "Tabs"], ["Select", "Desktop mode"], ["Start", "Menu"]];
    return [["A", "Open"], ["X", "Options"], ["Y", "Search"], ["LB", "Tabs"], ["Select", "Desktop mode"], ["Start", "Menu"]];
  });
</script>

{#snippet wishTile(w: WishlistItem)}
  {@const owned = w.cover_url ? null : store.gameForWish(w)}
  <button class="wish" class:cov={!!w.cover_url || !!owned} data-tile={"w" + w.id} data-kind="wish"
    onclick={() => (w.status === "available" && w.game_id ? openDetail(w.game_id) : openStoreByWish(w))}>
    {#if w.cover_url}<span class="wcover"><RImg src={w.cover_url} alt="" /></span>
    {:else if owned}<span class="wcover"><Art info={owned} kind="cover" /></span>{/if}
    <span class="wt">{w.title}</span>
    <span class="chip" class:ok={w.status === "available"} class:info={w.status === "downloading"}>{w.status}</span>
  </button>
{/snippet}

<div class="bp">
  <div class="bgwrap" aria-hidden="true">
    {#if tab === "discover" && discover.focusedItem}
      {#key discover.focusedItem.key}
        {@const fi = show(discover.focusedItem)}
        <div class="bglayer store"><RImg src={fi.hero_url} fallback={[fi.header_url, fi.cover_url]} alt="" pos="50% 20%" eager /></div>
      {/key}
    {/if}
    {#each tab === "library" ? layers : [] as lid (lid)}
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
              {#if focused && !isReady(focused)}<span class="chip" class:warn={fInfo.source?.status !== "unpacking" && fInfo.source?.status !== "pending"} class:info={fInfo.source?.status === "unpacking" || fInfo.source?.status === "pending"}>{unpackLabel(fInfo)}</span>
              {:else if focused?.install}<span class="chip ok">Installed</span>{:else}<span class="chip">Not installed</span>{/if}
              {#if focused?.update_available}<span class="chip warn">Update available</span>{/if}
              {#if focused?.pending_upload}<span class="chip info">Pending upload</span>{/if}
              {#if fInfo.metadata?.rating != null}<span class="chip info">★ {Math.round(fInfo.metadata.rating)}</span>{/if}
              {#if focused?.install}<span class="meta">{duration(focused.install.playtime_secs)} played · {ago(focused.install.last_played_at)}</span>{/if}
            </div>
            {#if focused && !isReady(focused)}<p class="summary">{statusMessage(focused)}</p>
            {:else if fSummary}<p class="summary">{fSummary}</p>{/if}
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
              {#each store.wishlist as w (w.id)}{@render wishTile(w)}{/each}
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
    {:else if tab === "discover"}
      <BPDiscover onopen={openStore} onbrowse={(q) => (storeBrowse = { query: q, search: false })} />
    {:else if tab === "wishlist"}
      <div class="wishpage" data-shelves>
        <h2>Wishlist</h2>
        {#if store.wishlist.length}
          <div class="wgrid">
            {#each store.wishlist as w (w.id)}{@render wishTile(w)}{/each}
            <button class="wish more" data-tile="wish-discover" data-kind="wish" onclick={() => setTab("discover")}><span class="plus">✦</span><span class="wt">Discover more</span></button>
          </div>
        {:else}
          <p class="empty">Nothing on your wishlist yet. <button class="btn big" onclick={() => setTab("discover")}>Find games in Discover</button></p>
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
  {#if storeBrowse}<BPStoreBrowse initial={storeBrowse.query} search={storeBrowse.search} onclose={closeStoreBrowse} onopen={openStore} />{/if}
  {#if storeKey}<BPStoreDetail itemKey={storeKey.key} hint={storeKey.hint} onclose={closeStore} onlibrary={storeToLibrary} onopen={openStore} />{/if}
  {#if optionsId}<BPOptions id={optionsId} onclose={closeOptions} />{/if}
</div>

<style>
  .bp { position: fixed; inset: 0; display: grid; grid-template-columns: minmax(0, 1fr); grid-template-rows: 68px minmax(0, 1fr) 64px; background: var(--bg-deep); overflow: hidden; user-select: none; }
  .bgwrap { position: absolute; inset: 0; z-index: 0; }
  .bglayer.store { filter: brightness(.55) saturate(1.1); }
  .bglayer { position: absolute; inset: -10px; animation: bgin .7s ease-out; filter: brightness(.62) saturate(1.1) blur(1px); }
  .bglayer :global(img) { object-position: 50% 20%; }
  .portrait { width: 100%; height: 100%; filter: blur(38px) brightness(.7) saturate(1.4); transform: scale(1.3); }
  @keyframes bgin { from { opacity: 0; } }
  .vignette { position: absolute; inset: 0; background: linear-gradient(90deg, rgb(var(--deep-rgb) / .94117647) 0%, rgb(var(--deep-rgb) / .66666667) 34%, rgb(var(--deep-rgb) / .26666667) 70%), linear-gradient(to top, var(--bg-deep) 6%, rgb(var(--deep-rgb) / .8) 36%, transparent 62%), linear-gradient(to bottom, rgb(var(--deep-rgb) / .8) 0%, transparent 18%); }
  .top, main, .hintbar { position: relative; z-index: 1; }

  .top { display: flex; align-items: center; padding: 0 48px; gap: 36px; }
  .brand { display: flex; align-items: center; gap: 12px; font-weight: 800; letter-spacing: .16em; font-size: 18px; }
  .brand img { border-radius: calc(9px * var(--rs)); }
  .tabs { display: flex; gap: 6px; margin: 0 auto; transform: translateX(-60px); }
  .tabs button { background: none; border: 0; color: var(--muted); font-size: 21px; font-weight: 600; padding: 9px 24px; border-radius: var(--r-pill); cursor: pointer; transition: background .14s, color .14s, box-shadow .14s; }
  .tabs button.on { color: var(--text); background: rgb(var(--accent-rgb) / .13333333); }
  .tabs button:focus { outline: none; background: var(--accent); color: var(--on-accent); box-shadow: 0 0 24px rgb(var(--accent-rgb) / .53333333); }
  .sys { display: flex; align-items: center; gap: 12px; color: var(--text-mid); font-size: 16px; }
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
  .meta { color: var(--text-mid); font-size: 15px; margin-left: 6px; }
  .summary { margin: 0; color: var(--text-soft); font-size: 16px; line-height: 1.45; max-width: 700px; display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; text-shadow: 0 2px 8px #000; }

  /* The top padding is the faded band: bp.ts `reveal` puts the focused heading just below it. */
  .shelves { -webkit-mask-image: linear-gradient(to bottom, transparent 0, #000 26px); mask-image: linear-gradient(to bottom, transparent 0, #000 26px); flex: 1; min-height: 0; overflow-y: hidden; overflow-x: hidden; position: relative; padding: 26px 0 60px; }
  .shelf h3 { font-size: 17px; letter-spacing: .1em; text-transform: uppercase; color: var(--text-mid); padding: 0 56px; display: flex; gap: 10px; align-items: baseline; margin-top: 4px; }
  .shelf h3 span { color: var(--muted); font-size: 13px; letter-spacing: 0; }
  /* Both axes hidden: `overflow-x: hidden` alone makes the row scroll vertically (CSS turns the
     other axis into auto), so a diagonal touchpad swipe moved its tiles up and down. */
  .row { position: relative; display: flex; gap: 24px; overflow-x: hidden; overflow-y: hidden; padding: 20px 56px 18px; }
  .wish { flex: none; width: 188px; height: 251px; margin-bottom: 40px; background: linear-gradient(160deg, var(--wish-top), var(--bg) 90%); border: 2px dashed rgb(var(--accent-rgb) / .33333333); border-radius: calc(14px * var(--rs)); padding: 18px; display: flex; flex-direction: column; justify-content: space-between; align-items: flex-start; text-align: left; cursor: pointer; transition: transform .16s, border-color .16s, box-shadow .16s; }
  .wish:focus { outline: none; transform: scale(1.1); border: 2px solid var(--accent); box-shadow: 0 0 0 4px rgb(var(--accent-rgb) / .4), 0 0 34px rgb(var(--accent-rgb) / .46666667); }
  .wish { position: relative; overflow: hidden; }
  .wish.cov { border-style: solid; padding: 0; justify-content: flex-end; gap: 6px; }
  .wcover { position: absolute; inset: 0; }
  .wish.cov::after { content: ""; position: absolute; inset: 0; background: linear-gradient(to top, rgb(var(--deep-rgb) / .94117647) 8%, rgb(var(--deep-rgb) / 0) 55%); }
  .wish.cov .wt, .wish.cov .chip { position: relative; z-index: 1; margin: 0 14px; font-size: 17px; }
  .wish.cov .chip { margin-bottom: 14px; }
  .wish.more { justify-content: center; align-items: center; gap: 8px; color: var(--accent); }
  .plus { font-size: 46px; }
  .wt { font-size: 21px; font-weight: 700; line-height: 1.15; }
  .empty { padding: 60px 56px; font-size: 22px; color: var(--muted); display: flex; gap: 10px; align-items: center; }

  .wishpage { padding: 0 56px; overflow: auto; flex: 1; }
  .wishpage h2 { font-size: 34px; margin: 18px 0 10px; }
  .wgrid { display: flex; flex-wrap: wrap; gap: 24px; padding: 16px 8px 40px; }
  .menuwrap { flex: 1; overflow: auto; padding: 10px 56px; }

  .hintbar { display: flex; align-items: center; justify-content: flex-end; gap: 30px; padding: 0 48px; background: linear-gradient(to top, var(--bg-deep), rgb(var(--deep-rgb) / .8)); border-top: 1px solid rgb(var(--shine-rgb) / .46666667); font-size: 17px; color: var(--text-soft); }
  .hint { display: inline-flex; align-items: center; gap: 10px; }
</style>
