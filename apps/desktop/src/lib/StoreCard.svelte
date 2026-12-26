<script lang="ts">
  import { discover, show } from "./discover-state.svelte";
  import type { DiscoverItem } from "./types";
  import Poster from "./Poster.svelte";
  import FeedbackMenu from "./FeedbackMenu.svelte";

  let { item: raw, width = 168 }: { item: DiscoverItem; width?: number } = $props();
  const item = $derived(show(raw));
  const wid = $derived(discover.wishlistId(item));
  const owned = $derived(item.owned_game_id ?? null);
  const hidden = $derived(discover.feedbackOf(item) === "not_interested");
</script>

<div class="card" class:hidden style:width="{width}px" style:--cw="{width}px" data-store-item={item.key}>
  {#if hidden}
    <div class="gone">
      <span class="gt" title={item.title}>{item.title}</span>
      <span class="muted">Won't be suggested again</span>
      <button class="btn ghost" onclick={() => discover.clearFeedback(item)}>Undo</button>
    </div>
  {:else}
  <button class="main" onclick={() => discover.openItem(item)} aria-label={item.title}>
    <span class="cover">
      <Poster cover={item.cover_url} header={item.header_url} />
      {#if item.coming_soon}<span class="tag soon">Soon</span>{/if}
    </span>
    <span class="title" title={item.title}>{item.title}</span>
    {#if item.reason}<span class="reason" title={item.reason}>{item.reason}</span>{/if}
  </button>
  <FeedbackMenu {item} />
  {#if owned}
    <button class="own" title="In your library — open" onclick={() => discover.openOwned(owned)}>✓ In library</button>
  {/if}
  {#if !owned || wid != null}
  <button class="heart" class:on={wid != null} title={wid != null ? "On your wishlist — remove" : "Add to wishlist"} aria-label={wid != null ? "Remove from wishlist" : "Add to wishlist"} aria-pressed={wid != null}
    onclick={() => discover.toggleWishlist(item)}>
    <svg viewBox="0 0 24 24" width="15" height="15" fill={wid != null ? "currentColor" : "none"} stroke="currentColor" stroke-width="2.2" stroke-linejoin="round"><path d="M12 21s-7-4.6-9.3-9A5.4 5.4 0 0 1 12 6a5.4 5.4 0 0 1 9.3 6c-2.3 4.4-9.3 9-9.3 9z" /></svg>
  </button>
  {/if}
  {/if}
</div>

<style>
  .card { position: relative; flex: none; }
  .main { all: unset; box-sizing: border-box; display: grid; gap: 7px; cursor: pointer; width: 100%; border-radius: calc(10px * var(--rs)); }
  .main:focus-visible { outline: 2px solid var(--accent); outline-offset: 3px; }
  .cover { position: relative; aspect-ratio: 342 / 482; border-radius: calc(10px * var(--rs)); overflow: hidden; border: 1px solid var(--line); background: var(--art-base); box-shadow: 0 6px 16px #0007; transition: transform .14s, border-color .14s, box-shadow .14s; }
  .main:hover .cover, .main:focus-visible .cover { transform: translateY(-3px); border-color: var(--accent-dim); box-shadow: 0 12px 26px #000a, 0 0 0 1px rgb(var(--accent-rgb) / .33333333); }
  .tag { position: absolute; left: 6px; top: 6px; font-size: 10px; font-weight: 800; letter-spacing: .03em; padding: 2px 7px; border-radius: var(--r-pill); backdrop-filter: blur(4px); }
  .soon { background: rgb(var(--info-rgb) / .85098039); color: var(--accent); border: 1px solid var(--info-line); top: auto; bottom: 6px; }
  .title { font-weight: 600; font-size: 13px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; padding: 0 2px; }
  .reason { font-size: 11.5px; color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; padding: 0 2px; margin-top: -4px; }
  .gone { box-sizing: border-box; aspect-ratio: 342 / 482; border-radius: calc(10px * var(--rs)); border: 1px dashed var(--line); display: grid; align-content: center; justify-items: center; gap: 8px; padding: 12px; text-align: center; font-size: 12px; }
  .gt { font-weight: 600; max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .own { position: absolute; left: 6px; top: calc(var(--cw) * 1.4094 - 30px); background: var(--accent); color: var(--on-accent); border: 0; border-radius: var(--r-pill); font-size: 11px; font-weight: 800; padding: 3px 9px; cursor: pointer; box-shadow: 0 2px 8px #0008; }
  .own:hover { background: var(--accent-lit); }
  .heart { position: absolute; top: 6px; right: 6px; width: 28px; height: 28px; border-radius: 50%; border: 1px solid #ffffff22; background: rgb(var(--deep-rgb) / .70196078); backdrop-filter: blur(4px); color: var(--text-soft); display: grid; place-items: center; cursor: pointer; opacity: 0; transition: opacity .12s, color .12s; }
  .card:hover .heart, .heart:focus-visible, .heart.on { opacity: 1; }
  .heart.on { color: var(--heart); border-color: rgb(var(--heart-rgb) / .4); }
  .heart:hover { color: var(--heart); }
</style>
