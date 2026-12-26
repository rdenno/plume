<script lang="ts">
  import { discover, show } from "./discover-state.svelte";
  import type { DiscoverItem } from "./types";
  import Poster from "./Poster.svelte";

  let { item: raw, onopen }: { item: DiscoverItem; onopen: (it: DiscoverItem) => void } = $props();
  const item = $derived(show(raw));
  const wid = $derived(discover.wishlistId(item));
</script>

<button class="tile" data-tile={item.key} data-kind="store" onclick={() => onopen(item)} onmouseenter={(e) => e.currentTarget.focus({ preventScroll: true })}>
  <div class="cover">
    <Poster cover={item.cover_url} header={item.header_url} />
    <div class="badges">
      {#if item.owned_game_id}<span class="b own">✓ Owned</span>{/if}
      {#if wid != null}<span class="b wish">♥</span>{/if}
    </div>
  </div>
  <span class="title">{item.title}</span>
</button>

<style>
  .tile { background: none; border: 0; padding: 0; color: inherit; width: 188px; flex: none; text-align: left; cursor: pointer; display: grid; gap: 8px; transition: transform .16s cubic-bezier(.2, .8, .3, 1); transform-origin: 50% 40%; }
  .tile:focus { outline: none; transform: scale(1.12); z-index: 2; position: relative; }
  .cover { position: relative; aspect-ratio: 342 / 482; border-radius: calc(14px * var(--rs)); overflow: hidden; border: 2px solid rgb(var(--line-rgb) / .6); box-shadow: 0 6px 18px #0009; transition: border-color .16s, box-shadow .16s; background: var(--art-base); }
  .tile:focus .cover { border-color: var(--accent); box-shadow: 0 0 0 4px rgb(var(--accent-rgb) / .4), 0 0 34px rgb(var(--accent-rgb) / .46666667), 0 16px 36px #000c; }
  .badges { position: absolute; top: 8px; left: 8px; display: flex; gap: 4px; }
  .b { font-size: 12px; font-weight: 800; padding: 3px 9px; border-radius: var(--r-pill); }
  .own { background: var(--accent); color: var(--on-accent); }
  .wish { background: var(--heart); color: var(--heart-ink); }
  .title { font-size: 15px; font-weight: 600; color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; padding: 0 4px; transition: color .16s; }
  .tile:focus .title { color: var(--text); }
</style>
