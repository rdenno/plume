<script lang="ts">
  import { discover } from "./discover.svelte";
  import type { DiscoverItem } from "./types";
  import RImg from "./RImg.svelte";
  import PriceTag from "./PriceTag.svelte";
  import { releaseLabel } from "./discover.svelte";

  let { item, width = 292 }: { item: DiscoverItem; width?: number } = $props();
  const wid = $derived(discover.wishlistId(item));
</script>

<div class="cap" style:width="{width}px" data-store-item={item.key}>
  <button class="main" onclick={() => discover.openItem(item)} aria-label={item.title}>
    <span class="img">
      <RImg src={item.header_url ?? item.hero_url ?? item.cover_url} alt="" />
      {#if item.drm_free}<span class="tag">DRM-free</span>{/if}
    </span>
    <span class="row">
      <span class="t">
        <span class="title" title={item.title}>{item.title}</span>
        <span class="sub">{item.coming_soon ? (releaseLabel(item) ?? "Coming soon") : (item.genres?.slice(0, 2).join(" · ") ?? "")}</span>
      </span>
      <PriceTag price={item.price} size="md" comingSoon={item.coming_soon} />
    </span>
  </button>
  <button class="heart" class:on={wid != null} aria-label={wid != null ? "Remove from wishlist" : "Add to wishlist"} aria-pressed={wid != null} title={wid != null ? "On your wishlist — remove" : "Add to wishlist"}
    onclick={() => discover.toggleWishlist(item)}>
    <svg viewBox="0 0 24 24" width="14" height="14" fill={wid != null ? "currentColor" : "none"} stroke="currentColor" stroke-width="2.2" stroke-linejoin="round"><path d="M12 21s-7-4.6-9.3-9A5.4 5.4 0 0 1 12 6a5.4 5.4 0 0 1 9.3 6c-2.3 4.4-9.3 9-9.3 9z" /></svg>
  </button>
</div>

<style>
  .cap { position: relative; flex: none; }
  .main { all: unset; box-sizing: border-box; display: block; width: 100%; cursor: pointer; background: var(--panel); border: 1px solid var(--line); border-radius: 12px; overflow: hidden; transition: transform .14s, border-color .14s, box-shadow .14s; }
  .main:hover, .main:focus-visible { transform: translateY(-3px); border-color: var(--accent-dim); box-shadow: 0 12px 26px #000a; }
  .main:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  .img { display: block; position: relative; aspect-ratio: 460 / 215; }
  .tag { position: absolute; left: 8px; top: 8px; font-size: 10px; font-weight: 800; padding: 2px 7px; border-radius: 99px; background: #052e16d9; color: #86efac; border: 1px solid #14532d; }
  .row { display: flex; align-items: center; justify-content: space-between; gap: 10px; padding: 10px 12px; }
  .t { display: grid; min-width: 0; gap: 2px; }
  .title { font-weight: 650; font-size: 14px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .sub { color: var(--muted); font-size: 11.5px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .heart { position: absolute; top: 8px; right: 8px; width: 28px; height: 28px; border-radius: 50%; border: 1px solid #ffffff22; background: #060a12b3; color: #cfe3f5; display: grid; place-items: center; cursor: pointer; opacity: 0; transition: opacity .12s; }
  .cap:hover .heart, .heart:focus-visible, .heart.on { opacity: 1; }
  .heart.on { color: #fb7185; }
  .heart:hover { color: #fb7185; }
</style>
