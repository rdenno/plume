<script lang="ts">
  import type { Snippet } from "svelte";
  let { title, count, onall, children }: { title: string; count?: number; onall?: () => void; children: Snippet } = $props();
  let row: HTMLDivElement | undefined = $state();
  let atStart = $state(true);
  let atEnd = $state(false);
  function upd() {
    if (!row) return;
    atStart = row.scrollLeft < 4;
    atEnd = row.scrollLeft + row.clientWidth >= row.scrollWidth - 4;
  }
  function scrollBy(d: number) {
    row?.scrollBy({ left: d * Math.max(240, row.clientWidth * 0.85), behavior: "smooth" });
  }
  $effect(() => { void row; queueMicrotask(upd); });
</script>

<section class="shelf">
  <header>
    <h2>{title}{#if count}<span class="n">{count}</span>{/if}</h2>
    {#if onall}<button class="all" onclick={onall}>See all <span aria-hidden="true">›</span></button>{/if}
  </header>
  <div class="wrap">
    <button class="arrow l" class:hide={atStart} onclick={() => scrollBy(-1)} aria-label="Scroll left" tabindex="-1">‹</button>
    <div class="row" bind:this={row} onscroll={upd}>{@render children()}</div>
    <button class="arrow r" class:hide={atEnd} onclick={() => scrollBy(1)} aria-label="Scroll right" tabindex="-1">›</button>
  </div>
</section>

<style>
  .shelf { margin: 0 0 8px; }
  header { display: flex; align-items: baseline; justify-content: space-between; padding: 0 28px; }
  h2 { font-size: 17px; font-weight: 700; letter-spacing: .01em; }
  .n { color: var(--muted); font-size: 12px; margin-left: 8px; font-weight: 500; }
  .all { background: none; border: 0; color: var(--accent); cursor: pointer; font-size: 13px; padding: 4px 6px; border-radius: calc(6px * var(--rs)); }
  .all:hover { background: rgb(var(--accent-rgb) / .10196078); }
  .wrap { position: relative; }
  /* overflow-y: hidden, or a diagonal touchpad swipe scrolls the row up and down by the height a hovered card adds. */
  .row { display: flex; gap: 16px; overflow-x: auto; overflow-y: hidden; padding: 12px 28px 16px; scroll-snap-type: x proximity; scroll-padding-left: 28px; scrollbar-width: none; }
  .row::-webkit-scrollbar { display: none; }
  .row > :global(*) { scroll-snap-align: start; }
  .arrow { position: absolute; top: 40%; transform: translateY(-50%); z-index: 3; width: 36px; height: 64px; border: 1px solid var(--line); background: rgb(var(--deep-rgb) / .90196078); color: var(--text); font-size: 26px; cursor: pointer; opacity: 0; transition: opacity .15s; }
  .wrap:hover .arrow:not(.hide) { opacity: 1; }
  .arrow.l { left: 0; border-radius: 0 calc(10px * var(--rs)) calc(10px * var(--rs)) 0; border-left: 0; }
  .arrow.r { right: 0; border-radius: calc(10px * var(--rs)) 0 0 calc(10px * var(--rs)); border-right: 0; }
  .arrow.hide { display: none; }
</style>
