<script lang="ts">
  /** Theme choice, as two miniature windows. Used in Settings and, with `console`, in Big Picture. */
  import { theme, THEMES } from "./theme.svelte";
  let { console: big = false }: { console?: boolean } = $props();
</script>

<div class="themes" class:big role="group" aria-label="Theme">
  {#each THEMES as t (t.id)}
    <button type="button" class="opt" class:on={theme.id === t.id} aria-pressed={theme.id === t.id} onclick={() => theme.set(t.id)}>
      <span class="mini {t.id}" aria-hidden="true"><i class="chrome"></i><i class="a"></i><i class="b"></i><i class="c"></i><i class="go"></i></span>
      <span class="name">{t.name}{#if theme.id === t.id}<span class="tick">✓</span>{/if}</span>
      <span class="blurb">{t.blurb}</span>
    </button>
  {/each}
</div>

<style>
  .themes { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 12px; }
  .opt { display: grid; gap: 6px; align-content: start; text-align: left; padding: 10px; cursor: pointer; background: var(--panel); border: 2px solid var(--line); border-radius: calc(10px * var(--rs)); transition: border-color .12s, box-shadow .12s, transform .12s; }
  .opt:hover { border-color: var(--accent-dim); }
  .opt.on { border-color: var(--accent); }
  .name { display: flex; justify-content: space-between; font-weight: 600; }
  .tick { color: var(--accent); }
  .blurb { color: var(--muted); font-size: 12px; line-height: 1.35; }

  /* The miniatures use literal colours on purpose: each shows its own theme whichever is active. */
  .mini { position: relative; display: block; height: 76px; overflow: hidden; }
  .mini i { position: absolute; display: block; }
  .mini.classic { background: #0b1320; border-radius: 8px; }
  .classic .chrome { inset: 0 auto 0 0; width: 22%; background: #060a12; border-right: 1px solid #1e3354; }
  .classic .a, .classic .b, .classic .c { top: 12px; width: 18%; height: 42px; background: #162540; border-radius: 6px; }
  .classic .a { left: 28%; } .classic .b { left: 50%; } .classic .c { left: 72%; }
  .classic .go { left: 28%; bottom: 8px; width: 24%; height: 9px; border-radius: 5px; background: #0284c7; }
  .mini.graphite { background: #15181d; border-radius: 2px; }
  .graphite .chrome { inset: 0 0 auto 0; height: 11px; background: #232830; border-bottom: 1px solid #343b46; }
  .graphite .a { left: 0; top: 11px; bottom: 0; width: 20%; background: #101216; }
  .graphite .b { left: 25%; right: 5%; top: 17px; height: 28px; background: linear-gradient(120deg, #3a4556, #222831); }
  .graphite .c { left: 25%; right: 5%; top: 49px; bottom: 7px; background: repeating-linear-gradient(90deg, #2b313a 0 12%, transparent 12% 15%); }
  .graphite .go { left: 29%; top: 34px; width: 17%; height: 7px; background: #66ade0; }

  /* Big Picture: one full-width row each, so up and down on a controller land on them
     like any other menu item. */
  .big.themes { grid-template-columns: minmax(0, 1fr); gap: 10px; }
  .big .opt { grid-template-columns: 190px minmax(0, 1fr); grid-template-rows: 1fr 1fr; column-gap: 20px; row-gap: 4px; padding: 14px 16px; border-color: transparent; border-radius: calc(14px * var(--rs)); }
  .big .opt.on { border-color: var(--accent-dim); }
  .big .opt:focus { outline: none; border-color: var(--accent); transform: scale(1.025); box-shadow: 0 0 26px rgb(var(--accent-rgb) / .33333333); }
  .big .mini { grid-row: 1 / span 2; height: 96px; }
  .big .name { align-self: end; justify-content: flex-start; gap: 12px; font-size: 22px; }
  .big .blurb { font-size: 15px; }
</style>
