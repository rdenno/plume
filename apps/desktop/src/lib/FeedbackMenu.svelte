<script lang="ts">
  /** "…" menu for a Discover item: "More like this" / "Not interested" (and undo). */
  import { discover } from "./discover-state.svelte";
  import type { DiscoverItem } from "./types";

  let { item, variant = "overlay" }: { item: DiscoverItem; variant?: "overlay" | "button" } = $props();
  let open = $state(false);
  let root: HTMLDivElement | undefined = $state();
  const fb = $derived(discover.feedbackOf(item));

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

<svelte:document onpointerdown={onDoc} onkeydown={onKey} />

<div class="fm {variant}" class:open bind:this={root}>
  <button class="dots" class:set={fb != null} aria-label="More options for {item.title}" aria-haspopup="menu" aria-expanded={open}
    onclick={(e) => { e.stopPropagation(); open = !open; }}>
    <svg viewBox="0 0 24 24" width="16" height="16" fill="currentColor"><circle cx="5" cy="12" r="2" /><circle cx="12" cy="12" r="2" /><circle cx="19" cy="12" r="2" /></svg>
    {#if variant === "button"}<span>{fb === "not_interested" ? "Not interested" : fb === "more_like_this" ? "More like this" : "More"}</span>{/if}
  </button>
  {#if open}
    <div class="menu" role="menu">
      <button role="menuitemcheckbox" aria-checked={fb === "more_like_this"} onclick={() => choose("more_like_this")}>
        <span class="ck">{fb === "more_like_this" ? "✓" : ""}</span> More like this
      </button>
      <button role="menuitemcheckbox" aria-checked={fb === "not_interested"} onclick={() => choose("not_interested")}>
        <span class="ck">{fb === "not_interested" ? "✓" : ""}</span> Not interested
      </button>
      {#if fb != null}
        <button role="menuitem" class="undo" onclick={() => choose(null)}><span class="ck"></span> Undo</button>
      {/if}
    </div>
  {/if}
</div>

<style>
  .fm { position: relative; }
  .fm.overlay { position: absolute; top: 6px; left: 6px; z-index: 3; }
  .dots { display: inline-flex; align-items: center; gap: 6px; cursor: pointer; color: var(--text-soft); }
  .overlay .dots { width: 28px; height: 28px; justify-content: center; border-radius: 50%; border: 1px solid #ffffff22; background: rgb(var(--deep-rgb) / .70196078); backdrop-filter: blur(4px); opacity: 0; transition: opacity .12s, color .12s; }
  :global(.card:hover) .overlay .dots, .overlay .dots:focus-visible, .overlay.open .dots, .overlay .dots.set { opacity: 1; }
  .overlay .dots:hover { color: var(--text); }
  .button .dots { padding: 8px 14px; border-radius: var(--r-pill, 999px); border: 1px solid var(--line); background: var(--bg-raised, transparent); font: inherit; font-weight: 600; }
  .button .dots:hover { border-color: var(--accent-dim); color: var(--text); }
  .menu { position: absolute; top: calc(100% + 6px); left: 0; min-width: 176px; padding: 5px; border-radius: 10px; background: var(--bg-raised, #1d1f25); border: 1px solid var(--line); box-shadow: 0 12px 32px #000a; display: grid; z-index: 20; }
  .menu button { all: unset; box-sizing: border-box; display: flex; align-items: center; gap: 6px; padding: 7px 10px; border-radius: 7px; font-size: 13px; cursor: pointer; color: var(--text); white-space: nowrap; }
  .menu button:hover, .menu button:focus-visible { background: rgb(var(--accent-rgb) / .16); }
  .menu .undo { color: var(--text-soft); }
  .ck { width: 14px; color: var(--accent); font-weight: 800; }
</style>
