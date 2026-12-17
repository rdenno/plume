<script lang="ts">
  import { api } from "./api";
  import { store } from "./store.svelte";
  import type { GameView, SaveRevision } from "./types";
  import { ago, bytes, duration, short, when } from "./format";
  import { platformLabel } from "./icons";

  let { game, onclose }: { game: GameView; onclose: () => void } = $props();
  const info = $derived(game.info);
  const act = $derived(store.activity[info.id]);
  const busy = $derived(!!act);
  const cover = $derived(store.covers[info.id]);
  const pct = $derived(
    act?.kind === "installing" && act.progress && act.progress.bytes_total
      ? Math.min(100, (act.progress.bytes_done / act.progress.bytes_total) * 100)
      : 0,
  );

  let history = $state<SaveRevision[]>([]);
  let historyErr = $state<string | null>(null);
  let confirmUninstall = $state(false);
  let removePrefix = $state(false);

  $effect(() => {
    const id = info.id;
    // refetch when the head changes too
    void info.latest_save?.revision_id;
    confirmUninstall = false;
    history = [];
    historyErr = null;
    api.saveHistory(id).then((h) => { if (id === info.id) history = h; }).catch((e) => { historyErr = String(e); });
  });

  const playLabel = $derived.by(() => {
    if (!act) return game.install ? "Play" : "Install";
    if (act.kind === "installing") return act.progress?.phase === "finalizing" ? "Finalizing…" : act.verify ? "Verifying…" : "Installing…";
    if (act.kind === "syncing") return act.message || "Syncing…";
    return "Running";
  });

  function primary() {
    if (game.install) store.play(info.id);
    else store.install(info.id);
  }
  async function doUninstall() {
    confirmUninstall = false;
    await store.uninstall(info.id, removePrefix);
  }
</script>

<aside class="detail">
  <div class="hero" style:background-image={cover ? `url(${cover})` : undefined}>
    <div class="shade"></div>
    <button class="close btn ghost" onclick={onclose} aria-label="Close details">✕</button>
    <h2>{info.title}</h2>
    <div class="chips">
      {#if game.install}<span class="chip ok">Installed</span>{/if}
      {#if game.update_available}<span class="chip warn">Update available</span>{/if}
      {#if game.pending_upload}<span class="chip info">Pending upload</span>{/if}
      {#each info.platforms as p}<span class="chip">{platformLabel[p] ?? p}</span>{/each}
    </div>
  </div>

  <div class="body">
    <div class="playrow">
      <button class="btn primary big play" onclick={primary} disabled={busy}>
        {playLabel}
      </button>
      {#if game.install && game.update_available && !busy}
        <button class="btn" onclick={() => store.install(info.id)}>Update</button>
      {/if}
    </div>

    {#if act?.kind === "installing"}
      <div class="progress" role="progressbar" aria-valuenow={Math.round(pct)} aria-valuemin="0" aria-valuemax="100">
        <div class="track"><div class="fill" style:width="{pct}%"></div></div>
        <div class="pinfo muted">
          {#if act.progress}
            <span>{act.progress.phase}{act.progress.current_file ? ` · ${act.progress.current_file}` : ""}</span>
            <span>{bytes(act.progress.bytes_done)} / {bytes(act.progress.bytes_total)} · {act.progress.files_done}/{act.progress.files_total} files</span>
          {:else}<span>Planning…</span>{/if}
        </div>
      </div>
    {/if}

    {#if game.install}
      <div class="actions">
        <button class="btn" disabled={busy} onclick={() => store.install(info.id, true)}>Verify files</button>
        <button class="btn" disabled={busy} onclick={() => store.syncOnly(info.id)}>Sync saves</button>
        <button class="btn danger" disabled={busy} onclick={() => (confirmUninstall = true)}>Uninstall</button>
      </div>
      {#if confirmUninstall}
        <div class="confirm">
          <p>Remove <strong>{info.title}</strong> from this device? Cloud saves are not affected.</p>
          <label class="check"><input type="checkbox" bind:checked={removePrefix} /> Also delete the Wine/Proton prefix</label>
          <div class="actions">
            <button class="btn danger" onclick={doUninstall}>Uninstall</button>
            <button class="btn ghost" onclick={() => (confirmUninstall = false)}>Keep</button>
          </div>
        </div>
      {/if}
    {/if}

    {#if info.meta.description}<p class="desc">{info.meta.description}</p>{/if}

    <dl class="facts">
      {#if info.meta.developer}<dt>Developer</dt><dd>{info.meta.developer}</dd>{/if}
      {#if info.meta.publisher}<dt>Publisher</dt><dd>{info.meta.publisher}</dd>{/if}
      {#if info.meta.release_year}<dt>Released</dt><dd>{info.meta.release_year}</dd>{/if}
      {#if info.meta.genres?.length}<dt>Genres</dt><dd>{info.meta.genres.join(", ")}</dd>{/if}
      <dt>Version</dt><dd>{info.version ?? "—"}{#if game.install && game.install.version !== info.version} <span class="muted">(installed {game.install.version ?? "—"})</span>{/if}</dd>
      <dt>Download size</dt><dd>{bytes(info.total_size)} · {info.file_count} files</dd>
      {#if game.install}
        <dt>Installed at</dt><dd class="path" title={game.install.install_dir}>{game.install.install_dir}</dd>
        <dt>Last played</dt><dd>{ago(game.install.last_played_at)}</dd>
        <dt>Play time</dt><dd>{duration(game.install.playtime_secs)}</dd>
      {/if}
    </dl>

    <section>
      <h3>Cloud saves</h3>
      <dl class="facts">
        <dt>This device</dt>
        <dd>
          {#if game.install?.last_synced_rev}
            <span class="mono">{short(game.install.last_synced_rev)}</span> · {ago(game.install.last_synced_at)}
          {:else}<span class="muted">Not synced yet</span>{/if}
          {#if game.pending_upload}<span class="chip info">pending upload</span>{/if}
        </dd>
        <dt>Latest in cloud</dt>
        <dd>
          {#if info.latest_save}
            <span class="mono">{short(info.latest_save.revision_id)}</span>
            · {info.latest_save.device_name ?? "unknown device"} · {when(info.latest_save.created_at)}
          {:else}<span class="muted">No cloud saves</span>{/if}
        </dd>
      </dl>
      {#if historyErr}
        <p class="muted">{historyErr}</p>
      {:else if history.length}
        <ul class="history">
          {#each history as r, i (r.revision_id)}
            <li class:head={i === 0}>
              <span class="mono">{short(r.revision_id)}</span>
              <span class="grow">{r.device_name ?? "unknown"}<span class="muted"> · {when(r.created_at)}</span></span>
              <span class="muted">{bytes(r.content_size)} · {r.file_count} files</span>
              {#if i === 0}<span class="chip info">latest</span>{/if}
            </li>
          {/each}
        </ul>
      {/if}
    </section>
  </div>
</aside>

<style>
  .detail { border-left: 1px solid var(--line); background: var(--bg); display: flex; flex-direction: column; min-height: 0; overflow: auto; }
  .hero { position: relative; min-height: 190px; background: linear-gradient(160deg, #0c4a6e, #0b1320) center / cover; display: flex; flex-direction: column; justify-content: flex-end; padding: 18px; gap: 8px; flex: none; }
  .shade { position: absolute; inset: 0; background: linear-gradient(to top, var(--bg) 4%, #0b132088 60%, #0b132055); }
  .hero > :not(.shade) { position: relative; }
  .close { position: absolute !important; top: 8px; right: 8px; padding: 4px 10px; }
  h2 { font-size: 24px; text-shadow: 0 2px 10px #000; }
  .chips { display: flex; gap: 6px; flex-wrap: wrap; }
  .body { padding: 18px; display: grid; gap: 16px; align-content: start; }
  .playrow { display: flex; gap: 10px; align-items: center; }
  .play { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .actions { display: flex; gap: 8px; flex-wrap: wrap; }
  .progress { display: grid; gap: 6px; }
  .track { height: 8px; background: var(--bg-deep); border-radius: 99px; overflow: hidden; border: 1px solid var(--line); }
  .fill { height: 100%; background: linear-gradient(90deg, var(--accent-dim), var(--accent)); transition: width .2s; }
  .pinfo { display: flex; justify-content: space-between; gap: 10px; font-size: 12px; }
  .pinfo span:first-child { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .confirm { background: #2a1116; border: 1px solid #7f1d1d; border-radius: 10px; padding: 12px; display: grid; gap: 10px; }
  .confirm p { margin: 0; }
  .check { display: flex; align-items: center; gap: 8px; }
  .check input { width: auto; }
  .desc { margin: 0; line-height: 1.55; color: #bcd3ea; }
  h3 { font-size: 13px; text-transform: uppercase; letter-spacing: .08em; color: var(--accent); margin-bottom: 8px; }
  .facts { display: grid; grid-template-columns: max-content 1fr; gap: 6px 16px; margin: 0; }
  .facts dt { color: var(--muted); }
  .facts dd { margin: 0; min-width: 0; }
  .path { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; direction: rtl; text-align: left; }
  .mono { font-family: ui-monospace, monospace; color: var(--accent); }
  .history { list-style: none; margin: 12px 0 0; padding: 0; display: grid; gap: 4px; max-height: 260px; overflow: auto; }
  .history li { display: flex; align-items: center; gap: 10px; padding: 7px 10px; border-radius: 8px; background: var(--panel); font-size: 12px; }
  .history li.head { border: 1px solid #075985; }
  .grow { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
</style>
