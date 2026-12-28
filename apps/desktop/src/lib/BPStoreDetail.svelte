<script lang="ts">
  import { onMount } from "svelte";
  import { discover, librarySummary, releaseLabel, show, storeName } from "./discover-state.svelte";
  import { trapScope } from "./nav";
  import { openExternal } from "./api";
  import type { DiscoverItem } from "./types";
  import { sizeLabel } from "./format";
  import RImg from "./RImg.svelte";
  import Poster from "./Poster.svelte";
  import BPStoreTile from "./BPStoreTile.svelte";
  import Lightbox from "./Lightbox.svelte";

  let { itemKey, hint, onclose, onlibrary, onopen }: {
    itemKey: string; hint?: DiscoverItem | null; onclose: () => void;
    onlibrary: (id: string) => void; onopen: (it: DiscoverItem) => void;
  } = $props();

  const d = $derived(discover.detail?.item.key === itemKey ? discover.detail : null);
  const item = $derived<DiscoverItem | null>(show(d?.item ?? hint ?? discover.find(itemKey)));
  const wid = $derived(item ? discover.wishlistId(item) : null);
  const shots = $derived(d?.screenshots ?? []);
  let lb = $state<number | null>(null);
  let simRow: HTMLDivElement | undefined = $state();

  onMount(() => { void discover.loadItem(itemKey); });
  $effect(() => { void itemKey; void discover.loadItem(itemKey); });

  function onKey(a: string): boolean {
    // A game you have is not wished for (removing an old wishlist entry still works).
    if (a === "x" && item && (!item.owned_game_id || wid != null)) { void discover.toggleWishlist(item); return true; }
    return false;
  }
  function revealSim(e: FocusEvent) {
    const el = e.target as HTMLElement;
    simRow?.scrollTo({ left: Math.max(0, el.offsetLeft - 200), behavior: "smooth" });
  }
</script>

<div class="detail" role="dialog" aria-modal="true" aria-label={item?.title ?? "Store page"} use:trapScope={{ onBack: onclose, onAction: onKey }}>
  <div class="bg">
    {#if item}<div class="img"><RImg src={item.hero_url} fallback={[item.header_url, item.cover_url]} alt="" pos="60% 20%" eager /></div>{/if}
    <div class="shade"></div>
  </div>
  {#if item}
    <div class="content">
      <div class="poster"><Poster cover={item.cover_url} header={item.header_url} eager /></div>
      <div class="main">
        <h1>{item.title}</h1>
        <div class="chips">
          {#if item.owned_game_id}<span class="chip info">✓ In your library</span>{/if}
          {#if wid != null}<span class="chip warn">♥ On wishlist</span>{/if}
          {#if item.rating != null}<span class="chip info">★ {Math.round(item.rating)}</span>{/if}
          {#if item.coming_soon}<span class="chip info">Coming soon</span>{/if}
        </div>
        <p class="line">
          {#if releaseLabel(item)}<span>{releaseLabel(item)}</span>{/if}
          {#if d?.developers?.length}<span>{d.developers.join(", ")}</span>{/if}
          {#if item.genres?.length}<span>{item.genres.slice(0, 3).join(" · ")}</span>{/if}
          {#if item.size}<span>{sizeLabel(item.size)}</span>{/if}
          {#if item.platforms?.length}<span>{item.platforms.join(" · ")}</span>{/if}
        </p>
        {#if item.stores?.length}
          <p class="refs">Store pages:
            {#each item.stores as s (s.url)}<button class="ref" onclick={() => openExternal(s.url)}>{storeName(s.store)} ↗</button>{/each}
          </p>
        {/if}
        {#if librarySummary(item) ?? d?.description}<p class="summary">{(librarySummary(item) ?? d?.description ?? "").split(/\n{2,}/)[0]}</p>
        {:else if discover.detailLoading}<div class="sk l1"></div><div class="sk l2"></div>
        {:else if discover.detailError}<p class="err">{discover.detailError} <button class="btn" onclick={() => discover.loadItem(itemKey, true)}>Retry</button></p>{/if}
        <div class="actions">
          {#if item.owned_game_id}
            <button class="btn primary big" data-autofocus onclick={() => onlibrary(item.owned_game_id!)}>View in library</button>
          {/if}
          {#if !item.owned_game_id || wid != null}
            <button class="btn big" class:primary={!item.owned_game_id} data-autofocus={item.owned_game_id ? undefined : true} onclick={() => discover.toggleWishlist(item)}>
              {wid != null ? "✓ On wishlist" : "♥ Add to wishlist"}
            </button>
          {/if}
        </div>
      </div>
    </div>
    {#if shots.length}
      <div class="shots">
        {#each shots.slice(0, 6) as s, i}
          <button class="shot" onclick={() => (lb = i)} aria-label="Screenshot {i + 1}"><RImg src={s} alt="" /></button>
        {/each}
      </div>
    {/if}
    {#if d?.similar?.length}
      <h3>More like this</h3>
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div class="sim" bind:this={simRow} onfocusin={revealSim}>
        {#each d.similar as s (s.key)}<BPStoreTile item={s} {onopen} />{/each}
      </div>
    {/if}
  {/if}
</div>
{#if lb != null && shots.length}<Lightbox items={shots.map((src) => ({ kind: "image" as const, src }))} bind:index={lb} onclose={() => (lb = null)} />{/if}

<style>
  .detail { position: absolute; inset: 0 0 64px 0; z-index: 34; background: var(--bg-deep); display: flex; flex-direction: column; padding: 44px 64px 20px; animation: in .22s ease-out; overflow: hidden; gap: 14px; }
  @keyframes in { from { opacity: 0; transform: scale(1.02); } }
  .bg { position: absolute; inset: 0; }
  .bg .img { position: absolute; inset: -20px; filter: blur(3px) brightness(.5) saturate(1.1); }
  .shade { position: absolute; inset: 0; background: linear-gradient(90deg, rgb(var(--deep-rgb) / .94901961) 0%, rgb(var(--deep-rgb) / .8) 38%, rgb(var(--deep-rgb) / .33333333) 100%), linear-gradient(to top, var(--bg-deep) 0%, transparent 45%); }
  .content { position: relative; display: flex; gap: 40px; align-items: flex-start; flex: none; }
  .poster { width: 220px; aspect-ratio: 342 / 482; flex: none; border-radius: calc(16px * var(--rs)); overflow: hidden; box-shadow: 0 24px 60px #000d, 0 0 0 2px rgb(var(--accent-rgb) / .33333333); }
  .main { display: grid; gap: 12px; align-content: start; min-width: 0; flex: 1; }
  h1 { font-size: 46px; line-height: 1.05; text-shadow: 0 4px 20px #000; letter-spacing: -.01em; }
  .chips { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
  .chips .chip { font-size: 14px; padding: 4px 12px; }
  .line { margin: 0; display: flex; flex-wrap: wrap; gap: 6px 18px; color: var(--text-mid); font-size: 17px; }
  .line span + span::before { content: "·"; margin-right: 18px; color: var(--muted); }
  .summary { margin: 0; font-size: 18px; line-height: 1.5; color: var(--text-bright); max-width: 800px; display: -webkit-box; -webkit-line-clamp: 3; line-clamp: 3; -webkit-box-orient: vertical; overflow: hidden; }
  .err { color: var(--danger); font-size: 17px; }
  .refs { margin: 0; font-size: 14px; color: var(--muted); display: flex; gap: 12px; align-items: center; }
  .ref { background: none; border: 0; padding: 2px 4px; color: var(--muted); font: inherit; cursor: pointer; border-radius: calc(6px * var(--rs)); }
  .ref:focus { outline: none; color: var(--accent); box-shadow: 0 0 0 2px rgb(var(--accent-rgb) / .4); }
  .actions { display: flex; gap: 14px; margin-top: 4px; flex-wrap: wrap; }
  .btn.big { padding: 14px 30px; font-size: 21px; border-radius: calc(14px * var(--rs)); transition: transform .14s, box-shadow .14s; }
  .btn:focus { outline: none; border-color: var(--accent); box-shadow: 0 0 0 4px rgb(var(--accent-rgb) / .4), 0 0 30px rgb(var(--accent-rgb) / .54117647); transform: scale(1.06); }
  .shots { position: relative; display: flex; gap: 12px; flex: none; padding: 8px 8px 4px; }
  .shot { all: unset; box-sizing: border-box; cursor: pointer; height: 100px; aspect-ratio: 16 / 9; border-radius: calc(10px * var(--rs)); overflow: hidden; border: 2px solid rgb(var(--accent-rgb) / .2); transition: transform .14s, border-color .14s, box-shadow .14s; }
  .shot:focus { border-color: var(--accent); transform: scale(1.1); box-shadow: 0 0 0 4px rgb(var(--accent-rgb) / .4), 0 0 26px rgb(var(--accent-rgb) / .46666667); z-index: 2; position: relative; }
  h3 { position: relative; font-size: 15px; letter-spacing: .1em; text-transform: uppercase; color: var(--text-mid); margin: 2px 0 -4px; }
  .sim { position: relative; display: flex; gap: 22px; overflow: hidden; padding: 14px 12px 24px; flex: none; }
  .sim :global(.tile) { width: 150px; }
  .sk { height: 18px; border-radius: calc(8px * var(--rs)); max-width: 700px; background: linear-gradient(100deg, var(--art-base) 30%, var(--art-hi) 50%, var(--art-base) 70%); background-size: 200% 100%; animation: shim 1.4s infinite linear; } .l2 { width: 60%; }
  @keyframes shim { from { background-position: 150% 0; } to { background-position: -50% 0; } }
</style>
