<script lang="ts">
  import { discover } from "./discover.svelte";
  import type { DiscoverItem } from "./types";
  import RImg from "./RImg.svelte";
  import PriceTag from "./PriceTag.svelte";

  let { item, onopen }: { item: DiscoverItem; onopen: (it: DiscoverItem) => void } = $props();
  const wid = $derived(discover.wishlistId(item));
</script>

<button class="tile" data-tile={item.key} data-kind="store" onclick={() => onopen(item)} onmouseenter={(e) => e.currentTarget.focus({ preventScroll: true })}>
  <div class="cover">
    <RImg src={item.cover_url ?? item.header_url} alt="" />
    <div class="badges">
      {#if item.owned_game_id}<span class="b own">✓ Owned</span>{/if}
      {#if wid != null}<span class="b wish">♥</span>{/if}
    </div>
    {#if item.drm_free}<span class="drm">DRM-free</span>{/if}
  </div>
  <span class="title">{item.title}</span>
  <span class="foot"><PriceTag price={item.price} size="md" comingSoon={item.coming_soon} /></span>
</button>

<style>
  .tile { background: none; border: 0; padding: 0; color: inherit; width: 188px; flex: none; text-align: left; cursor: pointer; display: grid; gap: 8px; transition: transform .16s cubic-bezier(.2, .8, .3, 1); transform-origin: 50% 40%; }
  .tile:focus { outline: none; transform: scale(1.12); z-index: 2; position: relative; }
  .cover { position: relative; aspect-ratio: 3 / 4; border-radius: 14px; overflow: hidden; border: 2px solid #1e335499; box-shadow: 0 6px 18px #0009; transition: border-color .16s, box-shadow .16s; background: #0f1d33; }
  .tile:focus .cover { border-color: var(--accent); box-shadow: 0 0 0 4px #38bdf866, 0 0 34px #38bdf877, 0 16px 36px #000c; }
  .badges { position: absolute; top: 8px; left: 8px; display: flex; gap: 4px; }
  .b { font-size: 12px; font-weight: 800; padding: 3px 9px; border-radius: 99px; }
  .own { background: var(--accent); color: #04263a; }
  .wish { background: #fb7185; color: #4c0519; }
  .drm { position: absolute; left: 8px; bottom: 8px; font-size: 11px; font-weight: 800; padding: 2px 8px; border-radius: 99px; background: #052e16d9; color: #86efac; border: 1px solid #14532d; }
  .title { font-size: 15px; font-weight: 600; color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; padding: 0 4px; transition: color .16s; }
  .tile:focus .title { color: var(--text); }
  .foot { padding: 0 4px; min-height: 24px; display: flex; align-items: center; }
</style>
