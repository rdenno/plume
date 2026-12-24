<script lang="ts">
  import type { UnpackProgress } from "./types";
  import { unpackAmount } from "./format";

  let { p }: { p: UnpackProgress } = $props();
</script>

<div class="unpack">
  {#if p.percent != null}
    <div class="track" role="progressbar" aria-label="Unpacking on the server" aria-valuemin="0" aria-valuemax="100" aria-valuenow={p.percent}><div class="fill" style:width="{p.percent}%"></div></div>
  {/if}
  <span class="muted" title={p.estimated ? "The installer doesn't say how big the game is: this goes by the size its store gives." : undefined}>{unpackAmount(p)}</span>
</div>

<style>
  .unpack { display: grid; gap: 5px; margin-top: 8px; font-size: 12px; }
  .track { height: 8px; background: var(--bg-deep); border-radius: var(--r-pill); overflow: hidden; border: 1px solid var(--line); }
  .fill { height: 100%; background: linear-gradient(90deg, var(--accent-dim), var(--accent)); transition: width .6s ease; }
  @media (prefers-reduced-motion: reduce) { .fill { transition: none; } }
</style>
