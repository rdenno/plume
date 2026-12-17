<script lang="ts">
  import { store } from "./store.svelte";
  import Art from "./Art.svelte";
  import type { GameView } from "./types";
  import { isReady, statusLabel } from "./format";

  let { game, onopen }: { game: GameView; onopen: (id: string) => void } = $props();
  const info = $derived(game.info);
  const act = $derived(store.activity[info.id]);
  const st = $derived(info.source?.status ?? "ready");

  function hue(s: string) {
    let h = 0;
    for (const c of s) h = (h * 31 + c.charCodeAt(0)) % 360;
    return 190 + (h % 50);
  }
  const pct = $derived(
    act?.kind === "installing" && act.progress && act.progress.bytes_total
      ? (act.progress.bytes_done / act.progress.bytes_total) * 100
      : 0,
  );
</script>

<button
  class="tile"
  data-tile={info.id}
  data-kind="game"
  onclick={() => onopen(info.id)}
  onmouseenter={(e) => e.currentTarget.focus({ preventScroll: true })}
>
  <div class="cover" style:--h={hue(info.id)} class:dim={!game.install || !isReady(game)}>
    <Art {info} kind="cover"><span class="fallback">{info.title}</span></Art>
    <div class="badges">
      {#if game.update_available}<span class="b warn">Update</span>{/if}
      {#if game.pending_upload}<span class="b info">↑</span>{/if}
    </div>
    {#if !isReady(game)}
      <div class="status {st}">
        {#if st === "unpacking" || st === "pending"}<span class="spin" aria-hidden="true"></span>{:else}<span class="ico" aria-hidden="true">{st === "failed" ? "✕" : "!"}</span>{/if}
        <span>{statusLabel(st)}</span>
      </div>
    {:else if !game.install}
      <span class="dl" title="Not installed" aria-label="Not installed">
        <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M12 4v11M7 11l5 5 5-5M5 20h14" /></svg>
      </span>
    {/if}
    {#if act?.kind === "installing"}<div class="bar"><div style:width="{pct}%"></div></div>{/if}
    {#if act?.kind === "running"}<span class="running">Running</span>{/if}
  </div>
  <span class="title">{info.title}</span>
</button>

<style>
  .tile { background: none; border: 0; padding: 0; color: inherit; width: 188px; flex: none; text-align: left; cursor: pointer; display: grid; gap: 10px; transition: transform .16s cubic-bezier(.2, .8, .3, 1); transform-origin: 50% 40%; }
  .tile:focus { outline: none; transform: scale(1.12); z-index: 2; position: relative; }
  .cover { position: relative; aspect-ratio: 342 / 482; border-radius: 14px; overflow: hidden; background: linear-gradient(160deg, hsl(var(--h) 70% 24%), #0b1320 85%); display: grid; place-items: center; border: 2px solid #1e335499; box-shadow: 0 6px 18px #0009; transition: border-color .16s, box-shadow .16s; }
  .tile:focus .cover { border-color: var(--accent); box-shadow: 0 0 0 4px #38bdf866, 0 0 34px #38bdf877, 0 16px 36px #000c; }
  .cover.dim :global(img) { filter: saturate(.55) brightness(.8); }
  .fallback { padding: 16px; font-weight: 800; font-size: 21px; text-align: center; line-height: 1.15; text-shadow: 0 2px 10px #000a; }
  .badges { position: absolute; top: 8px; left: 8px; display: flex; gap: 4px; }
  .b { font-size: 12px; font-weight: 800; padding: 3px 9px; border-radius: 99px; }
  .b.warn { background: var(--warn); color: #3a2400; }
  .b.info { background: var(--accent); color: #04263a; }
  .dl { position: absolute; top: 8px; right: 8px; width: 30px; height: 30px; border-radius: 50%; background: #060a12cc; display: grid; place-items: center; color: var(--accent); border: 1px solid #38bdf866; }
  .status { position: absolute; inset: auto 0 0 0; padding: 36px 10px 12px; display: grid; justify-items: center; gap: 6px; background: linear-gradient(to top, #060a12f5 45%, transparent); font-size: 15px; font-weight: 800; }
  .status.failed { color: var(--danger); } .status.unsupported { color: var(--warn); } .status.unpacking, .status.pending { color: var(--accent); }
  .ico { width: 28px; height: 28px; border-radius: 50%; border: 3px solid currentColor; display: grid; place-items: center; font-size: 15px; }
  .spin { width: 28px; height: 28px; border-radius: 50%; border: 4px solid #38bdf833; border-top-color: var(--accent); animation: spin .9s linear infinite; }
  @keyframes spin { to { transform: rotate(360deg); } }
  .bar { position: absolute; left: 0; right: 0; bottom: 0; height: 7px; background: #0009; }
  .bar div { height: 100%; background: var(--accent); }
  .running { position: absolute; bottom: 10px; right: 10px; background: var(--ok); color: #052e16; font-weight: 800; font-size: 12px; padding: 3px 10px; border-radius: 99px; }
  .title { font-size: 15px; font-weight: 600; color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; padding: 0 4px; transition: color .16s; }
  .tile:focus .title { color: var(--text); }
</style>
