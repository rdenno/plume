<script lang="ts">
  /** "⋯" menu for a Discover item: "More like this" / "Not interested" (and undo). Styled like
   *  the library's "⋯ Options" menu; on a card the button sits next to the wishlist heart. */
  import { discover } from "./discover-state.svelte";
  import type { DiscoverItem } from "./types";

  let { item, variant = "overlay" }: { item: DiscoverItem; variant?: "overlay" | "button" } = $props();
  let open = $state(false);
  let root: HTMLDivElement | undefined = $state();
  let btn: HTMLButtonElement | undefined = $state();
  /** Fixed position: shelves and the store header clip overflow, so the menu escapes them. */
  let pos = $state({ top: 0, left: 0 });
  const WIDTH = 200;
  const fb = $derived(discover.feedbackOf(item));

  function toggle(e: MouseEvent) {
    e.stopPropagation();
    if (!open && btn) {
      const r = btn.getBoundingClientRect();
      // Under the button, its right edge on the button's; to the right when there is no room.
      const want = variant === "button" || r.right - WIDTH < 8 ? r.left : r.right - WIDTH;
      pos = { top: r.bottom + 6, left: Math.max(8, Math.min(want, window.innerWidth - WIDTH - 8)) };
    }
    open = !open;
  }

  function onDoc(e: PointerEvent) {
    if (open && root && !root.contains(e.target as Node)) open = false;
  }
  function onKey(e: KeyboardEvent) {
    if (open && e.key === "Escape") {
      open = false;
      e.stopPropagation();
    }
  }
  async function choose(kind: "more_like_this" | "not_interested" | null) {
    open = false;
    if (kind === null || kind === fb) await discover.clearFeedback(item);
    else await discover.setFeedback(item, kind);
  }
</script>

<svelte:document onpointerdown={onDoc} onkeydown={onKey} onscrollcapture={() => (open = false)} />

<div class="fm {variant}" class:open bind:this={root}>
  {#if variant === "button"}
    <button class="btn" bind:this={btn} onclick={toggle} aria-haspopup="menu" aria-expanded={open}>⋯ More</button>
  {:else}
    <button class="dots" bind:this={btn} class:set={fb != null} title="More options" aria-label="More options for {item.title}" aria-haspopup="menu" aria-expanded={open}
      onclick={toggle}>
      <svg viewBox="0 0 24 24" width="15" height="15" fill="currentColor"><circle cx="5" cy="12" r="1.8" /><circle cx="12" cy="12" r="1.8" /><circle cx="19" cy="12" r="1.8" /></svg>
    </button>
  {/if}
  {#if open}
    <div class="menu" role="menu" style:top="{pos.top}px" style:left="{pos.left}px" style:width="{WIDTH}px">
      <button role="menuitemcheckbox" aria-checked={fb === "more_like_this"} class:on={fb === "more_like_this"} onclick={() => choose("more_like_this")}>More like this</button>
      <button role="menuitemcheckbox" aria-checked={fb === "not_interested"} class:on={fb === "not_interested"} onclick={() => choose("not_interested")}>Not interested</button>
      {#if fb != null}
        <hr />
        <button role="menuitem" onclick={() => choose(null)}>Undo</button>
      {/if}
    </div>
  {/if}
</div>

<style>
  .fm { position: relative; }
  /* Same chip as the wishlist heart (StoreCard), placed left of it. */
  .fm.overlay { position: absolute; top: 6px; right: 40px; z-index: 3; }
  .dots { width: 28px; height: 28px; border-radius: 50%; border: 1px solid #ffffff22; background: rgb(var(--deep-rgb) / .70196078); backdrop-filter: blur(4px); color: var(--text-soft); display: grid; place-items: center; cursor: pointer; opacity: 0; transition: opacity .12s, color .12s; padding: 0; }
  :global(.card:hover) .dots, .dots:focus-visible, .open .dots, .dots.set { opacity: 1; }
  .dots:hover, .open .dots { color: var(--text); }
  .dots.set { color: var(--accent); }

  /* Same panel as the library's "⋯ Options" menu (GameDetail). */
  .menu { position: fixed; z-index: 50; box-sizing: border-box; background: var(--panel); border: 1px solid var(--line); border-radius: calc(10px * var(--rs)); padding: 6px; box-shadow: 0 16px 40px #000c; display: grid; }
  .menu button { background: none; border: 0; text-align: left; padding: 8px 10px; border-radius: calc(6px * var(--rs)); cursor: pointer; color: inherit; font: inherit; display: flex; justify-content: space-between; gap: 12px; white-space: nowrap; }
  .menu button:hover, .menu button:focus-visible { background: var(--panel-2); }
  .menu button.on::after { content: "✓"; color: var(--accent); font-weight: 700; }
  .menu hr { border: 0; border-top: 1px solid var(--line); margin: 4px 0; width: 100%; }
</style>
