<script lang="ts">
  import { onMount } from "svelte";
  import { api, openExternal } from "./api";
  import { store } from "./store.svelte";
  import Select from "./Select.svelte";
  import { ago, sizeLabel, sizeTitle, unpackProgress } from "./format";
  import type { WishlistItem } from "./types";
  import RImg from "./RImg.svelte";
  import Art from "./Art.svelte";
  import Progress from "./Progress.svelte";
  import { theme } from "./theme.svelte";
  import { ambient } from "./ambient-state.svelte";

  let title = $state("");
  let igdb = $state("");
  let steam = $state("");
  let platform = $state("");
  let adding = $state(false);

  onMount(() => {
    store.loadWishlist();
    // Progress comes from the acquisition tool: refresh while anything is still on its way.
    const t = setInterval(() => {
      if (document.visibilityState === "visible" && store.wishlist.some((w) => w.status !== "available"))
        api.wishlist().then((w) => (store.wishlist = w)).catch(() => {});
    }, 10_000);
    return () => clearInterval(t);
  });
  $effect(() => {
    const cover = store.wishlist.find((w) => w.cover_url)?.cover_url;
    if (theme.graphite && cover) ambient.src = cover;
  });

  const toNum = (s: string) => (s.trim() && Number.isFinite(+s) ? Math.trunc(+s) : null);

  async function add() {
    if (!title.trim()) return;
    adding = true;
    try {
      await api.wishlistAdd({ title: title.trim(), igdb_id: toNum(igdb), steam_appid: toNum(steam), platform: platform || null });
      title = igdb = steam = platform = "";
      store.toast("success", "Added to wishlist");
      await store.loadWishlist();
    } catch (e) {
      store.fail(e);
    } finally {
      adding = false;
    }
  }

  async function remove(it: WishlistItem) {
    try {
      await api.wishlistRemove(it.id);
      store.wishlist = store.wishlist.filter((w) => w.id !== it.id);
    } catch (e) {
      store.fail(e);
    }
  }

  function open(it: WishlistItem) {
    if (!it.game_id) return;
    store.selectedId = it.game_id;
    store.view = "library";
  }
</script>

<div class="page">
  <header>
    <h1>Wishlist</h1>
    <button class="btn primary" onclick={() => (store.view = "discover")}>✦ Discover more</button>
  </header>
  <details class="manual">
    <summary>Add a game manually</summary>
  <form class="add" onsubmit={(e) => { e.preventDefault(); add(); }}>
    <label class="field grow"><span>Title</span><input bind:value={title} placeholder="Game title" required /></label>
    <label class="field"><span>IGDB id</span><input bind:value={igdb} inputmode="numeric" pattern="[0-9]*" /></label>
    <label class="field"><span>Steam appid</span><input bind:value={steam} inputmode="numeric" pattern="[0-9]*" /></label>
    <label class="field"><span>Platform</span>
      <Select
        bind:value={platform}
        options={[
          { value: "", label: "Any" },
          { value: "windows", label: "Windows" },
          { value: "linux", label: "Linux" },
          { value: "macos", label: "macOS" },
        ]}
      />
    </label>
    <button class="btn primary" type="submit" disabled={adding || !title.trim()}>Add</button>
  </form>
  </details>

  <ul>
    {#each store.wishlist as it (it.id)}
      {@const game = store.gameForWish(it)}
      {@const owned = it.cover_url ? null : game}
      {@const install = game ? unpackProgress(game) : null}
      <li>
        <div class="thumb">
          {#if it.cover_url}<RImg src={it.cover_url} alt="" />
          {:else if owned}<Art info={owned} kind="cover"><span class="ph">{it.title.slice(0, 1)}</span></Art>
          {:else}<span class="ph">{it.title.slice(0, 1)}</span>{/if}
        </div>
        <div class="winfo">
          <span class="t">{it.title}</span>
          <span class="muted sub">
            {#if it.platform}{it.platform}{" · "}{/if}{#if it.igdb_id}IGDB {it.igdb_id}{" · "}{/if}{#if it.steam_appid}Steam {it.steam_appid}{" · "}{/if}{#if it.size}<span title={sizeTitle(it.size)}>{sizeLabel(it.size)}</span>{" · "}{/if}added {ago(it.created_at)}
          </span>
          {#if it.progress}<Progress p={it.progress} {install} />{/if}
          {#if it.store_url}
            <a class="store" href={it.store_url} onclick={(e) => { e.preventDefault(); void openExternal(it.store_url!); }}>Store page ↗</a>
          {/if}
        </div>
        {#if !it.progress}<span class="chip" class:warn={it.status === "wanted"} class:info={it.status === "downloading"} class:ok={it.status === "available"}>{it.status}</span>{/if}
        {#if it.status === "available" && it.game_id}<button class="btn" onclick={() => open(it)}>View in library</button>{/if}
        <button class="btn danger" onclick={() => remove(it)} aria-label="Remove {it.title}">Remove</button>
      </li>
    {:else}
      <li class="empty muted">Nothing on your wishlist yet. <button class="btn" onclick={() => (store.view = "discover")}>Browse the store</button></li>
    {/each}
  </ul>
</div>

<style>
  .page { height: 100%; overflow: auto; padding: 28px 40px; max-width: 900px; margin: 0 auto; }
  header { display: flex; justify-content: space-between; align-items: center; margin-bottom: 18px; }
  h1 { font-size: 26px; }
  .manual { margin-bottom: 18px; }
  .manual summary { cursor: pointer; color: var(--muted); padding: 4px 0 10px; }
  .thumb { width: 54px; aspect-ratio: 342 / 482; flex: none; border-radius: calc(6px * var(--rs)); overflow: hidden; background: linear-gradient(160deg, var(--art-deep), var(--bg)); border: 1px solid var(--line); display: grid; place-items: center; }
  .ph { font-weight: 700; font-size: 20px; color: var(--accent); }
  .store { font-size: 12px; color: var(--accent); text-decoration: none; justify-self: start; }
  .store:hover { text-decoration: underline; }
  .add { display: flex; gap: 10px; align-items: end; margin-bottom: 22px; padding: 14px; background: rgb(var(--well-rgb) / .66666667); border: 1px solid var(--line); border-radius: calc(12px * var(--rs)); }
  .add .field { width: 120px; }
  .add .grow { flex: 1; width: auto; }
  ul { list-style: none; padding: 0; margin: 0; display: grid; gap: 8px; }
  li { display: flex; align-items: center; gap: 12px; padding: 12px 14px; background: var(--panel); border: 1px solid var(--line); border-radius: calc(10px * var(--rs)); }
  li.empty { justify-content: center; padding: 40px; flex-direction: column; }
  .winfo { flex: 1; display: grid; gap: 2px; min-width: 0; }
  .t { font-weight: 600; }
  .sub { font-size: 12px; }
</style>
