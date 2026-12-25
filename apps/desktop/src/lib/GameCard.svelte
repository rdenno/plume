<script lang="ts">
  import { store } from "./store.svelte";
  import type { GameView } from "./types";
  import { platformGlyph, platformLabel } from "./icons";
  import { isReady, statusMessage, unpackLabel, unpackProgress } from "./format";
  import Art from "./Art.svelte";

  let { game, selected, onselect }: { game: GameView; selected: boolean; onselect: () => void } = $props();
  const info = $derived(game.info);
  const act = $derived(store.activity[info.id]);
  const st = $derived(info.source?.status ?? "ready");
  const unpacking = $derived(unpackProgress(info));

  function hue(s: string) {
    let h = 0;
    for (const c of s) h = (h * 31 + c.charCodeAt(0)) % 360;
    return 190 + (h % 50);
  }
</script>

<button class="card" class:selected class:notready={!isReady(game)} data-game={info.id} onclick={onselect} aria-pressed={selected}>
  <div class="art" style:--h={hue(info.id)}>
    <Art {info} kind="cover"><span class="fallback">{info.title}</span></Art>
    <div class="badges">
      {#if game.install}<span class="chip ok">Installed</span>
      {:else if info.save_only}<span class="chip info" title="Installed outside Plume: Plume keeps its saves">No game files</span>{/if}
      {#if game.removed_from_server}<span class="chip warn" title="Deleted from the Plume server; uninstall it from here">Removed</span>{/if}
      {#if game.update_available}<span class="chip warn">Update</span>
      {:else if info.acquisition && ["queued", "downloading", "paused", "importing"].includes(info.acquisition.stage)}<span class="chip info" title={info.acquisition.detail ?? ""}>Updating{info.acquisition.percent != null ? ` ${Math.floor(info.acquisition.percent)}%` : "…"}</span>{/if}
      {#if game.pending_upload}<span class="chip info" title="Local saves not yet uploaded">↑ Pending</span>{/if}
    </div>
    {#if !isReady(game)}
      <div class="status {st}" title={statusMessage(game)}>
        {#if st === "unpacking" || st === "pending"}<span class="spin" aria-hidden="true"></span>{:else}<span class="ico" aria-hidden="true">{st === "failed" ? "✕" : "!"}</span>{/if}
        <span class="sl">{unpackLabel(info)}</span>
        {#if st === "failed" || st === "unsupported"}<span class="sm">{statusMessage(game)}</span>{/if}
      </div>
    {/if}
    {#if unpacking?.percent != null}<div class="bar"><div style:width="{unpacking.percent}%"></div></div>{/if}
    {#if act?.kind === "installing"}
      <div class="bar"><div style:width="{act.progress && act.progress.bytes_total ? (act.progress.bytes_done / act.progress.bytes_total) * 100 : 0}%"></div></div>
    {/if}
    {#if act?.kind === "running"}<span class="running">Running</span>{/if}
  </div>
  <div class="meta">
    <span class="title" title={info.title}>{info.title}</span>
    <span class="plats">
      {#each info.platforms as p}<span title={platformLabel[p] ?? p}>{platformGlyph[p] ?? p}</span>{/each}
    </span>
  </div>
</button>

<style>
  .card { background: none; border: 0; padding: 0; text-align: left; cursor: pointer; border-radius: calc(10px * var(--rs)); display: grid; grid-template-columns: minmax(0, 1fr); min-width: 0; gap: 8px; transition: transform .12s; }
  .card:hover { transform: translateY(-2px); }
  .art { position: relative; aspect-ratio: 342 / 482; border-radius: calc(10px * var(--rs)); overflow: hidden; border: 2px solid var(--line);
    background: linear-gradient(160deg, hsl(var(--h) var(--ph-sat) 22%), var(--bg) 80%); display: grid; grid-template: 100% / 100%; place-items: center; transition: border-color .12s, box-shadow .12s; }
  .card:hover .art { border-color: var(--accent-dim); }
  .card:focus-visible { outline: none; }
  .card:focus-visible .art, .card.selected .art { border-color: var(--accent); box-shadow: 0 0 0 3px rgb(var(--accent-rgb) / .26666667), 0 8px 24px #0008; }
  .fallback { padding: 14px; font-weight: 700; font-size: 18px; text-align: center; line-height: 1.2; text-shadow: 0 2px 8px #000a; }
  .badges { position: absolute; top: 6px; left: 6px; display: flex; flex-direction: column; gap: 4px; align-items: flex-start; }
  .bar { position: absolute; left: 0; right: 0; bottom: 0; height: 5px; background: #0008; }
  .bar div { height: 100%; background: var(--accent); transition: width .2s; }
  .running { position: absolute; bottom: 8px; right: 8px; background: var(--ok); color: var(--ok-ink); font-weight: 700; font-size: 11px; padding: 2px 8px; border-radius: var(--r-pill); }
  .notready .art :global(img) { filter: saturate(.4) brightness(.5); }
  .status { position: absolute; inset: auto 0 0 0; padding: 26px 10px 10px; display: grid; justify-items: center; gap: 4px; text-align: center; background: linear-gradient(to top, rgb(var(--deep-rgb) / .94901961) 40%, transparent); font-size: 12px; font-weight: 700; }
  .status.failed { color: var(--danger); } .status.unsupported { color: var(--warn); } .status.unpacking, .status.pending { color: var(--accent); }
  .sm { font-weight: 400; color: var(--text-soft); font-size: 10.5px; line-height: 1.3; display: -webkit-box; -webkit-line-clamp: 3; line-clamp: 3; -webkit-box-orient: vertical; overflow: hidden; }
  .ico { width: 22px; height: 22px; border-radius: 50%; border: 2px solid currentColor; display: grid; place-items: center; font-size: 12px; }
  .spin { width: 22px; height: 22px; border-radius: 50%; border: 3px solid rgb(var(--accent-rgb) / .2); border-top-color: var(--accent); animation: spin .9s linear infinite; }
  @keyframes spin { to { transform: rotate(360deg); } }
  .meta { display: flex; justify-content: space-between; gap: 8px; align-items: baseline; padding: 0 2px; }
  .title { font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .plats { display: flex; gap: 4px; color: var(--muted); font-size: 12px; flex: none; }
</style>
