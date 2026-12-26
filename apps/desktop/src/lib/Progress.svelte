<script lang="ts">
  import type { AcquisitionProgress, UnpackProgress } from "./types";
  import { progressLabel, progressTone } from "./format";

  /** `install`: Plume's own unpack/install job for the game, once the acquisition tool handed
   *  it over (its stage then stays "importing"): shown instead, with its percentage. */
  let { p, update = false, install = null }: { p: AcquisitionProgress; update?: boolean; install?: UnpackProgress | null } = $props();
  const pct = $derived(
    install
      ? install.percent
      : p.percent != null && (p.stage === "downloading" || p.stage === "paused") ? Math.max(0, Math.min(100, p.percent)) : null,
  );
  const busy = $derived(!!install || p.stage === "searching" || p.stage === "importing" || p.stage === "queued");
  const label = $derived(
    install
      ? `${install.phase === "installing" ? "Installing" : "Unpacking"}${install.percent != null ? ` ${install.percent}%` : "…"}`
      : progressLabel(p, update),
  );
</script>

<div class="acq" title={p.detail ?? ""}>
  <div class="row">
    <span class="chip {install ? "info" : progressTone(p)}">{label}</span>
    {#if p.detail}<span class="detail muted">{p.detail}</span>{/if}
  </div>
  {#if pct != null}
    <div class="bar" class:paused={p.stage === "paused"} role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow={Math.floor(pct)}>
      <i style="width: {pct}%"></i>
    </div>
  {:else if busy}
    <div class="bar indeterminate" aria-hidden="true"><i></i></div>
  {/if}
</div>

<style>
  .acq { display: grid; gap: 5px; min-width: 0; }
  .row { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .detail { font-size: 12px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; }
  .bar { height: 4px; border-radius: 2px; background: rgb(var(--well-rgb) / .8); overflow: hidden; position: relative; }
  .bar i { display: block; height: 100%; background: var(--accent); border-radius: inherit; transition: width .6s ease; }
  .bar.paused i { background: var(--muted); }
  .bar.indeterminate i { width: 30%; position: absolute; animation: slide 1.6s ease-in-out infinite; }
  @keyframes slide { from { left: -30%; } to { left: 100%; } }
  @media (prefers-reduced-motion: reduce) { .bar.indeterminate i { animation: none; left: 0; width: 100%; opacity: .35; } }
</style>
