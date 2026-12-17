<script lang="ts">
  import { discover } from "./discover.svelte";
  import type { DiscoverItem } from "./types";
  import RImg from "./RImg.svelte";
  import PriceTag from "./PriceTag.svelte";

  let { item, width = 168 }: { item: DiscoverItem; width?: number } = $props();
  const wid = $derived(discover.wishlistId(item));
  const owned = $derived(item.owned_game_id ?? null);
</script>

<div class="card" style:width="{width}px" style:--cw="{width}px" data-store-item={item.key}>
  <button class="main" onclick={() => discover.openItem(item)} aria-label={item.title}>
    <span class="cover">
      <RImg src={item.cover_url ?? item.header_url} alt="" />
      {#if item.drm_free}<span class="tag drm" title="DRM-free">DRM-free</span>{/if}
      {#if item.coming_soon}<span class="tag soon">Soon</span>{/if}
    </span>
    <span class="title" title={item.title}>{item.title}</span>
    <span class="foot">
      <PriceTag price={item.price} size="sm" comingSoon={item.coming_soon} />
    </span>
  </button>
  {#if owned}
    <button class="own" title="In your library — open" onclick={() => discover.openOwned(owned)}>✓ In library</button>
  {/if}
  <button class="heart" class:on={wid != null} title={wid != null ? "On your wishlist — remove" : "Add to wishlist"} aria-label={wid != null ? "Remove from wishlist" : "Add to wishlist"} aria-pressed={wid != null}
    onclick={() => discover.toggleWishlist(item)}>
    <svg viewBox="0 0 24 24" width="15" height="15" fill={wid != null ? "currentColor" : "none"} stroke="currentColor" stroke-width="2.2" stroke-linejoin="round"><path d="M12 21s-7-4.6-9.3-9A5.4 5.4 0 0 1 12 6a5.4 5.4 0 0 1 9.3 6c-2.3 4.4-9.3 9-9.3 9z" /></svg>
  </button>
</div>

<style>
  .card { position: relative; flex: none; }
  .main { all: unset; box-sizing: border-box; display: grid; gap: 7px; cursor: pointer; width: 100%; border-radius: 10px; }
  .main:focus-visible { outline: 2px solid var(--accent); outline-offset: 3px; }
  .cover { position: relative; aspect-ratio: 3 / 4; border-radius: 10px; overflow: hidden; border: 1px solid var(--line); background: #0f1d33; box-shadow: 0 6px 16px #0007; transition: transform .14s, border-color .14s, box-shadow .14s; }
  .main:hover .cover, .main:focus-visible .cover { transform: translateY(-3px); border-color: var(--accent-dim); box-shadow: 0 12px 26px #000a, 0 0 0 1px #38bdf855; }
  .tag { position: absolute; left: 6px; top: 6px; font-size: 10px; font-weight: 800; letter-spacing: .03em; padding: 2px 7px; border-radius: 99px; backdrop-filter: blur(4px); }
  .drm { background: #052e16d9; color: #86efac; border: 1px solid #14532d; }
  .soon { background: #0a2236d9; color: var(--accent); border: 1px solid #075985; top: auto; bottom: 6px; }
  .title { font-weight: 600; font-size: 13px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; padding: 0 2px; }
  .foot { min-height: 22px; padding: 0 2px; display: flex; align-items: center; }
  .own { position: absolute; left: 6px; top: calc(var(--cw) * 1.3333 - 30px); background: var(--accent); color: #04263a; border: 0; border-radius: 99px; font-size: 11px; font-weight: 800; padding: 3px 9px; cursor: pointer; box-shadow: 0 2px 8px #0008; }
  .own:hover { background: #7dd3fc; }
  .heart { position: absolute; top: 6px; right: 6px; width: 28px; height: 28px; border-radius: 50%; border: 1px solid #ffffff22; background: #060a12b3; backdrop-filter: blur(4px); color: #cfe3f5; display: grid; place-items: center; cursor: pointer; opacity: 0; transition: opacity .12s, color .12s; }
  .card:hover .heart, .heart:focus-visible, .heart.on { opacity: 1; }
  .heart.on { color: #fb7185; border-color: #fb718566; }
  .heart:hover { color: #fb7185; }
</style>
