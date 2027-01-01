<script lang="ts">
  import { api } from "./api";
  import { store } from "./store.svelte";
  import type { GameView, SaveReach, SaveRevision, SavePathReport } from "./types";
  import { ago, bytes, duration, hasArt, isReady, launchSourceLabel, launchTargetFor, saveStatus, short, sizeLabel, sizeTitle, statusLabel, statusMessage, unpackLabel, unpackProgress, updateChip, when } from "./format";
  import { platformLabel } from "./icons";
  import Art from "./Art.svelte";
  import { theme } from "./theme.svelte";
  import Achievements from "./Achievements.svelte";
  import { prefs } from "./prefs.svelte";
  import { backLayer } from "./back";
  import RemoteInstall from "./RemoteInstall.svelte";
  import UnpackBar from "./UnpackBar.svelte";
  import Progress from "./Progress.svelte";
  import CompatChips from "./CompatChips.svelte";

  let { game, onclose }: { game: GameView; onclose: () => void } = $props();
  const info = $derived(game.info);
  const act = $derived(store.activity[info.id]);
  const ready = $derived(isReady(game));
  /** Deleted from the server but still installed here: only Uninstall works. */
  const gone = $derived(!!game.removed_from_server);
  /** Installed outside Plume (on Steam, say): only its saves are Plume's. */
  const saveOnly = $derived(!!info.save_only && !game.install);
  /** This device's save sync state: of the install, or of a save-only game. */
  const synced = $derived(game.install ?? game.save_sync ?? null);
  const st = $derived(info.source?.status ?? "ready");
  const unpacking = $derived(unpackProgress(info));
  const target = $derived(launchTargetFor(info));
  const busy = $derived(!!act || (!game.install && !ready));
  const md = $derived(info.metadata ?? null);
  const developer = $derived(info.meta.developer ?? md?.developers?.join(", ") ?? null);
  const publisher = $derived(info.meta.publisher ?? md?.publishers?.join(", ") ?? null);
  const year = $derived(info.meta.release_year ?? md?.release_year ?? null);
  const genres = $derived(info.meta.genres?.length ? info.meta.genres : (md?.genres ?? []));
  const summary = $derived(info.meta.description ?? md?.summary ?? null);
  const backdrop = $derived(hasArt(info, "hero") ? "hero" : hasArt(info, "header") ? "header" : hasArt(info, "cover") ? "cover" : null);
  const shots = $derived(info.art?.screenshots ?? []);
  const pt = $derived(info.playtime);
  const totalSecs = $derived(Math.max(pt?.total_secs ?? 0, game.install?.playtime_secs ?? 0));
  // Android hands games to other apps: it notes when, but cannot measure for how long.
  const lastPlayed = $derived(
    store.android
      ? Math.max(pt?.last_played_at ?? 0, game.install?.last_played_at ?? 0) || null
      : (pt?.last_played_at ?? game.install?.last_played_at ?? null),
  );
  /** A save-only game's wishlist item: its files asked for. */
  const wish = $derived(saveOnly ? store.wishFor(info) : null);
  $effect(() => { if (saveOnly) void store.loadWishlist(); });
  let menuOpen = $state(false);
  let savePaths = $state<SavePathReport | null>(null);
  const pct = $derived(
    act?.kind === "installing" && act.progress && act.progress.bytes_total
      ? Math.min(100, (act.progress.bytes_done / act.progress.bytes_total) * 100)
      : 0,
  );

  let history = $state<SaveRevision[]>([]);
  /** The earlier save being restored (asked to confirm first), and while it runs. */
  let restoreRev = $state<SaveRevision | null>(null);
  let restoring = $state(false);
  async function restore() {
    if (!restoreRev) return;
    restoring = true;
    await store.restoreSave(info.id, restoreRev.revision_id, !!game.install || saveOnly);
    restoring = false;
    restoreRev = null;
  }
  let historyErr = $state<string | null>(null);
  let confirmUninstall = $state(false);
  let confirmRemove = $state(false);
  let removePrefix = $state(false);
  /** Android: whether this device can read the game's saves at all. */
  let reach = $state<SaveReach | null>(null);
  /** Android, and installing elsewhere is what the app is mainly for. */
  const remoteFirst = $derived(store.android && prefs.primary === "manage" && !game.install && !saveOnly);
  $effect(() => { if (menuOpen) return backLayer(() => (menuOpen = false), 2); });
  $effect(() => { if (confirmUninstall) return backLayer(() => (confirmUninstall = false), 2); });
  $effect(() => { if (confirmRemove) return backLayer(() => (confirmRemove = false), 2); });
  $effect(() => { if (restoreRev) return backLayer(() => (restoreRev = null), 2); });

  $effect(() => {
    const id = info.id;
    // refetch when the head changes too
    void info.latest_save?.revision_id;
    confirmUninstall = false;
    confirmRemove = false;
    restoreRev = null;
    menuOpen = false;
    savePaths = null;
    reach = null;
    history = [];
    historyErr = null;
    if (game.removed_from_server) return;
    if (store.android) api.saveReach(id).then((r) => { if (id === info.id) reach = r; }).catch(() => {});
    api.savePaths(id).then((r) => { if (id === info.id) savePaths = r; }).catch(() => {});
    api.saveHistory(id).then((h) => { if (id === info.id) history = h; }).catch((e) => { historyErr = String(e); });
  });

  const playLabel = $derived.by(() => {
    if (!act && !game.install && !ready) return statusLabel(st);
    if (!act && gone) return "Uninstall…";
    if (!act && saveOnly) return "Sync saves";
    if (!act) return game.install ? "Play" : store.android ? "Install on this device" : "Install";
    if (act.kind === "installing") return act.progress?.phase === "finalizing" ? "Finalizing…" : act.verify ? "Verifying…" : "Installing…";
    if (act.kind === "syncing") return act.message || "Syncing…";
    return "Running";
  });

  function primary() {
    if (gone) confirmUninstall = true;
    else if (saveOnly) store.syncOnly(info.id);
    else if (game.install) store.play(info.id);
    else store.install(info.id);
  }
  async function doUninstall() {
    confirmUninstall = false;
    await store.uninstall(info.id, removePrefix);
  }
</script>

<svelte:window onclick={() => (menuOpen = false)} />
<aside class="detail">
  <div class="hero">
    {#if backdrop}
      <div class="backdrop"><Art {info} kind={backdrop} /></div>
    {/if}
    <div class="shade"></div>
    <button class="close btn ghost" onclick={onclose} aria-label="Close details">✕</button>
    <div class="heroRow">
      <div class="thumb"><Art {info} kind="cover"><span>{info.title.slice(0, 1)}</span></Art></div>
      <div class="titles">
        <div class="logo">
          <Art {info} kind="logo" alt={info.title}><h2>{info.title}</h2></Art>
        </div>
        <div class="chips">
          {#if game.install}<span class="chip ok">Installed</span>{/if}
          {#if saveOnly}<span class="chip info" title="Installed outside Plume: Plume keeps its saves">No game files</span>{/if}
          {#if gone}<span class="chip warn">Removed from server</span>{/if}
          {#if game.update_available}{@const u = updateChip(info)}<span class="chip warn" title={u.title}>{u.label}</span>{#if info.file_update?.trial}<span class="chip" title={u.title}>Testing</span>{/if}{/if}
          {#if game.pending_upload}<span class="chip info">Pending upload</span>{/if}
          {#each info.platforms as p}<span class="chip">{platformLabel[p] ?? p}</span>{/each}
          {#if md?.rating != null}<span class="chip info" title="Aggregated rating">★ {Math.round(md.rating)}</span>{/if}
          {#if info.linux_compat && store.showCompat}<CompatChips c={info.linux_compat} />{/if}
        </div>
      </div>
    </div>
  </div>

  <div class="body">
    {#if remoteFirst}<RemoteInstall {game} primary />{/if}
    <div class="playrow">
      <button class="btn big play" class:primary={!remoteFirst} class:go={!act && !gone && !!game.install} onclick={primary} disabled={busy}>
        {playLabel}
      </button>
      {#if game.install && game.update_available && !busy}
        <button class="btn" onclick={() => store.install(info.id)}>Update</button>
      {/if}
      {#if saveOnly}
        <button class="btn" onclick={() => store.toggleWishFor(info)} title={wish ? "Remove the request for its files" : "Ask your server to fetch its files; its saves stay with it"}>{wish ? "✓ On wishlist" : "♥ Add to wishlist"}</button>
      {/if}
      <div class="menuwrap">
        <button class="btn" onclick={(e) => { e.stopPropagation(); menuOpen = !menuOpen; }} aria-haspopup="menu" aria-expanded={menuOpen}>⋯ Options</button>
        {#if menuOpen}
          <div class="menu" role="menu">
            {#if game.install}
              {#if !gone}
                <button role="menuitem" disabled={busy} onclick={() => { menuOpen = false; store.install(info.id, true); }}>Verify files</button>
                <button role="menuitem" disabled={busy} onclick={() => { menuOpen = false; store.syncOnly(info.id); }}>Sync saves</button>
              {/if}
              {#if !store.android}
                {#if !gone}
                  <button role="menuitem" onclick={() => { menuOpen = false; store.addToSteam([info.id]); }}>Add to Steam</button>
                {/if}
                <button role="menuitem" onclick={() => { menuOpen = false; store.removeFromSteam([info.id]); }}>Remove from Steam</button>
              {/if}
              <hr />
            {/if}
            {#if !gone}
              {#if !saveOnly}<button role="menuitem" disabled={!ready} onclick={() => { menuOpen = false; store.launchFor = info.id; }} title={target ? `${target.exe} · ${launchSourceLabel(target.source)}` : undefined}>Choose executable…{#if target}<span class="cur">{target.exe.split("/").pop()}</span>{/if}</button>{/if}
              <button role="menuitem" onclick={() => { menuOpen = false; store.refreshMetadata(info.id); }}>Refresh metadata</button>
              <button role="menuitem" onclick={() => { menuOpen = false; store.matchFor = info.id; }}>Fix metadata match…</button>
              <button role="menuitem" onclick={() => { menuOpen = false; store.artFor = info.id; }}>Change art…</button>
            {/if}
            {#if game.install}
              {#if !gone}<hr />{/if}
              <button role="menuitem" class="danger" disabled={busy} onclick={() => { menuOpen = false; confirmUninstall = true; }}>Uninstall…</button>
            {/if}
            {#if saveOnly}
              <hr />
              <button role="menuitem" class="danger" disabled={busy} onclick={() => { menuOpen = false; confirmRemove = true; }}>Remove from Plume…</button>
            {/if}
          </div>
        {/if}
      </div>
      {#if theme.graphite}
        <dl class="g-stats">
          {#if saveOnly}
            <div><dt>Installed</dt><dd>Outside Plume</dd></div>
            <div><dt>Cloud saves</dt><dd>{game.pending_upload ? "Upload pending" : synced?.last_synced_rev ? `Synced ${ago(synced.last_synced_at)}` : "Not synced yet"}</dd></div>
          {:else if game.install}
            <div><dt>Last played</dt><dd>{ago(lastPlayed)}</dd></div>
            {#if !store.android || totalSecs}<div><dt>Play time</dt><dd>{duration(totalSecs)}</dd></div>{/if}
            <div><dt>Cloud saves</dt><dd>{game.pending_upload ? "Upload pending" : game.install.last_synced_rev ? `Synced ${ago(game.install.last_synced_at)}` : "Not synced yet"}</dd></div>
          {:else}
            <div><dt>Download</dt><dd>{bytes(info.total_size)}</dd></div>
            <div><dt>Status</dt><dd>{ready ? "Ready to install" : statusLabel(st)}</dd></div>
          {/if}
        </dl>
      {/if}
    </div>

    {#if store.android && !remoteFirst && !gone && !saveOnly}<RemoteInstall {game} primary={false} />{/if}

    {#if saveOnly}
      <div class="notice" role="status">
        <span class="ico" aria-hidden="true">i</span>
        <div>
          <strong>No game files</strong>
          {#if store.config?.auto_sync_saves !== false && !store.android}
            <p>This game is installed outside Plume, on Steam for example. Plume keeps its saves, syncing them in the background while it runs (also from the tray). Sync saves does it now.</p>
          {:else}
            <p>This game is installed outside Plume, on Steam for example. Plume keeps its saves: press Sync saves after playing, and on your other devices before playing.</p>
          {/if}
        </div>
      </div>
      {#if confirmRemove}
        <div class="confirm">
          <p>Remove <strong>{info.title}</strong> from Plume? Its cloud saves stay on your server, and the game and its save files on this device are not touched.</p>
          <div class="actions">
            <button class="btn danger" onclick={() => { confirmRemove = false; store.removeSaveOnly(info.id); }}>Remove</button>
            <button class="btn ghost" onclick={() => (confirmRemove = false)}>Keep</button>
          </div>
        </div>
      {/if}
    {/if}

    {#if store.android && info.platforms.length && !info.platforms.includes("windows")}
      <p class="muted nowin">No Windows build: this runs on Android only if its files include an Android app (.apk).</p>
    {/if}

    {#if gone}
      <div class="notice unsupported" role="status">
        <span class="ico" aria-hidden="true">!</span>
        <div>
          <strong>Removed from your Plume server</strong>
          <p>It stays on this device until you uninstall it. It can't be updated, verified or synced any more.</p>
        </div>
      </div>
    {/if}

    {#if !ready}
      <div class="notice {st}" role="status">
        {#if st === "unpacking" || st === "pending"}<span class="spin" aria-hidden="true"></span>{:else}<span class="ico" aria-hidden="true">{st === "failed" ? "✕" : "!"}</span>{/if}
        <div>
          <strong>{unpackLabel(info)}</strong>
          <p>{statusMessage(game)}</p>
          {#if unpacking}<UnpackBar p={unpacking} />{/if}
          {#if info.source?.files?.length}<p class="muted files">{info.source.kind === "installer" ? "Installer" : "Archive"}: {info.source.files.join(", ")}</p>{/if}
        </div>
      </div>
    {/if}

    {#if info.acquisition}
      <div class="acqline"><Progress p={info.acquisition} update /></div>
    {/if}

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
      {#if confirmUninstall}
        <div class="confirm">
          {#if gone}
            <p>Remove <strong>{info.title}</strong> from this device? It is no longer on your server, so its saves can't be uploaded: saves kept inside its folder are deleted with it. Local save backups are kept.</p>
          {:else}
            <p>Remove <strong>{info.title}</strong> from this device? Saves that are not in the cloud yet are uploaded first; cloud saves are not affected.</p>
          {/if}
          {#if !store.android}
            <label class="check"><input type="checkbox" bind:checked={removePrefix} /> Also delete the Wine/Proton prefix</label>
          {/if}
          <div class="actions">
            <button class="btn danger" onclick={doUninstall}>Uninstall</button>
            <button class="btn ghost" onclick={() => (confirmUninstall = false)}>Keep</button>
          </div>
        </div>
      {/if}
    {/if}

    <div class="col-main">
    {#if summary}<p class="desc">{summary}</p>{/if}

    {#if shots.length}
      <div class="shots" aria-label="Screenshots">
        {#each shots as src}<img {src} alt="Screenshot" loading="lazy" draggable="false" />{/each}
      </div>
    {/if}
    </div>

    <div class="col-side">
    <dl class="facts">
      {#if developer}<dt>Developer</dt><dd>{developer}</dd>{/if}
      {#if publisher}<dt>Publisher</dt><dd>{publisher}</dd>{/if}
      {#if year}<dt>Released</dt><dd>{year}</dd>{/if}
      {#if genres.length}<dt>Genres</dt><dd>{genres.join(", ")}</dd>{/if}
      {#if md?.rating != null}<dt>Rating</dt><dd>{Math.round(md.rating)} / 100 <span class="muted">· {md.source === "igdb" ? "IGDB" : md.source === "steam" ? "Steam" : "manual"}</span></dd>{/if}
      {#if saveOnly && info.expected_size}
        <dt>Size</dt><dd title={sizeTitle(info.expected_size)}>{sizeLabel(info.expected_size)}{#if info.expected_size.dlc_bytes}<br /><span class="muted">DLC: {bytes(info.expected_size.dlc_bytes)} more</span>{/if}</dd>
      {/if}
      {#if !saveOnly}
        <dt>Version</dt><dd>{info.version ?? "—"}{#if game.install && game.install.version !== info.version} <span class="muted">(installed {game.install.version ?? "—"})</span>{/if}</dd>
        <dt>Download size</dt><dd>{bytes(info.total_size)} · {info.file_count} files</dd>
      {/if}
      {#if game.install}
        <dt>Installed at</dt><dd class="path" title={game.install.install_dir}>{game.install.install_dir}</dd>
      {/if}
      {#if totalSecs || lastPlayed}
        {#if !store.android || totalSecs}
          <dt>Play time</dt>
          <dd>{duration(totalSecs)}{#if pt?.last_two_weeks_secs}<span class="muted">{` · ${duration(pt.last_two_weeks_secs)} past two weeks`}</span>{/if}</dd>
        {/if}
        <dt>Last played</dt><dd>{ago(lastPlayed)}</dd>
      {/if}
      {#each pt?.now_playing ?? [] as np (np.session_id)}
        <dt>Playing now</dt><dd><span class="chip ok">on {np.device_name ?? "another device"}</span></dd>
      {/each}
    </dl>

    {#if store.android && game.install}
      {@const runner = store.config?.android_compat_app}
      {@const builtin = info.platforms.includes("windows") && (!runner || runner === "builtin")}
      <p class="muted untracked">
        {builtin
          ? "Achievements are not recorded for games run on this device."
          : "Play time and achievements are not recorded for games run on this device."}
      </p>
    {/if}

    <Achievements {info} />

    <section>
      <h3>Cloud saves</h3>
      {#if reach === "sandboxed"}
        <p class="reach">Cloud saves don't work for this game on this phone. It saves inside the private storage of the app that runs Windows games here, which Android doesn't let Plume read. They still sync on your other devices.</p>
      {:else if reach === "reachable"}
        <p class="reach">On this device, new saves upload when you next press Play or Sync saves.</p>
      {/if}
      <p class="savestatus" class:auto={info.save_paths?.source && info.save_paths.source !== "none"}>
        <span class="dot"></span>{saveStatus(info.save_paths?.source)}
      </p>
      {#if savePaths?.templates.length}
        <details class="paths">
          <summary>{savePaths.templates.length} save location{savePaths.templates.length === 1 ? "" : "s"}</summary>
          <ul>{#each savePaths.templates as t}<li class="mono">{t}</li>{/each}</ul>
        </details>
      {/if}
      <dl class="facts">
        <dt>This device</dt>
        <dd>
          {#if synced?.last_synced_rev}
            <span class="mono">{short(synced.last_synced_rev)}</span> · {ago(synced.last_synced_at)}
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
          {#each history as r (r.revision_id)}
            {@const current = r.revision_id === info.latest_save?.revision_id}
            <li class:head={current}>
              <div class="hrev">
                <span class="hwho">{r.device_name ?? "unknown device"}</span>
                <span class="muted">{when(r.created_at)}</span>
                <span class="muted hsize"><span class="mono">{short(r.revision_id)}</span> · {bytes(r.content_size)} · {r.file_count} files</span>
              </div>
              {#if current}<span class="chip info">current</span>
              {:else}<button class="btn small" disabled={restoring} onclick={() => (restoreRev = r)} title="Make this the current save">Restore</button>{/if}
            </li>
          {/each}
        </ul>
        {#if restoreRev}
          <div class="restore" role="alertdialog" aria-label="Restore this save">
            <p>Make the save from <strong>{restoreRev.device_name ?? "unknown device"}</strong> ({when(restoreRev.created_at)}) the current one? The current save stays in this list, so you can switch back.{" "}{#if game.install || saveOnly}This device gets it now; close the game first.{:else}Your devices get it the next time they sync.{/if}</p>
            <div class="ra">
              <button class="btn" disabled={restoring} onclick={() => (restoreRev = null)}>Cancel</button>
              <button class="btn primary" disabled={restoring} onclick={restore}>{restoring ? "Restoring…" : "Restore"}</button>
            </div>
          </div>
        {/if}
      {/if}
    </section>
    </div>
  </div>
</aside>

<style>
  .untracked { margin: 0; font-size: 12px; }
  .history .btn.small { padding: 2px 10px; font-size: 12px; }
  .restore { margin-top: 10px; padding: 12px; border: 1px solid var(--accent-dim); border-radius: calc(10px * var(--rs)); background: var(--panel); display: grid; gap: 10px; }
  .restore p { margin: 0; font-size: 13px; }
  .restore .ra { display: flex; gap: 8px; justify-content: flex-end; }
  .detail { border-left: 1px solid var(--line); background: var(--bg); display: flex; flex-direction: column; min-height: 0; overflow: auto; }
  .hero { position: relative; min-height: 210px; background: linear-gradient(160deg, var(--art-deep), var(--bg)); display: flex; flex-direction: column; justify-content: flex-end; padding: 18px; flex: none; overflow: hidden; }
  .backdrop { position: absolute; inset: -16px; filter: blur(7px) brightness(.62) saturate(1.1); }
  .shade { position: absolute; inset: 0; background: linear-gradient(to top, var(--bg) 2%, rgb(var(--bg-rgb) / .6) 55%, rgb(var(--bg-rgb) / .26666667)); }
  .hero > :not(.shade):not(.backdrop) { position: relative; }
  .heroRow { display: flex; gap: 16px; align-items: flex-end; }
  .thumb { width: 98px; aspect-ratio: 342 / 482; flex: none; border-radius: calc(8px * var(--rs)); overflow: hidden; border: 1px solid rgb(var(--accent-rgb) / .33333333); box-shadow: 0 8px 24px #000a; background: linear-gradient(160deg, var(--art-deep), var(--bg)); display: grid; grid-template: 100% / 100%; place-items: center; font-size: 34px; font-weight: 700; }
  .titles { min-width: 0; display: grid; gap: 10px; }
  .logo { width: 250px; height: 78px; display: flex; align-items: flex-end; }
  .logo :global(img) { filter: drop-shadow(0 2px 8px #000c); }
  .close { position: absolute !important; top: 8px; right: 8px; padding: 4px 10px; z-index: 2; }
  h2 { font-size: 24px; text-shadow: 0 2px 10px #000; line-height: 1.15; }
  .chips { display: flex; gap: 6px; flex-wrap: wrap; }
  .body { padding: 18px; display: grid; gap: 16px; align-content: start; }
  /* Buttons in the row share one height, whatever their own padding. */
  .playrow { display: flex; gap: 10px; align-items: stretch; }
  .playrow > :not(.btn):not(.menuwrap) { align-self: center; }
  .menuwrap { position: relative; display: flex; }
  .menu { position: absolute; right: 0; top: calc(100% + 6px); z-index: 20; min-width: 200px; background: var(--panel); border: 1px solid var(--line); border-radius: calc(10px * var(--rs)); padding: 6px; box-shadow: 0 16px 40px #000c; display: grid; }
  .menu button { background: none; border: 0; text-align: left; padding: 8px 10px; border-radius: calc(6px * var(--rs)); cursor: pointer; display: flex; justify-content: space-between; align-items: baseline; gap: 12px; }
  .menu button:hover:not(:disabled), .menu button:focus-visible { background: var(--panel-2); }
  .menu button:disabled { opacity: .4; cursor: not-allowed; }
  .menu button.danger { color: var(--danger); }
  .menu hr { border: 0; border-top: 1px solid var(--line); margin: 4px 0; width: 100%; }
  .shots { display: flex; gap: 8px; overflow-x: auto; overflow-y: hidden; padding-bottom: 6px; margin: 0 -2px; }
  .shots img { height: 96px; aspect-ratio: 16 / 9; object-fit: cover; border-radius: calc(6px * var(--rs)); border: 1px solid var(--line); flex: none; }
  .savestatus { margin: 0 0 10px; display: flex; align-items: center; gap: 8px; color: var(--muted); }
  .savestatus .dot { width: 8px; height: 8px; border-radius: 50%; background: var(--warn); flex: none; }
  .savestatus.auto { color: var(--text); }
  .savestatus.auto .dot { background: var(--ok); box-shadow: 0 0 6px var(--ok); }
  .paths { margin: -4px 0 12px; font-size: 12px; color: var(--muted); }
  .paths summary { cursor: pointer; }
  .paths ul { margin: 6px 0 0; padding-left: 18px; display: grid; gap: 2px; word-break: break-all; }
  .play { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .notice { display: flex; gap: 12px; align-items: flex-start; border-radius: calc(10px * var(--rs)); padding: 12px 14px; border: 1px solid var(--info-line); background: var(--info-bg); }
  .notice p { margin: 2px 0 0; font-size: 13px; color: var(--text-soft); }
  .notice .files { font-size: 12px; word-break: break-all; }
  .notice.failed { border-color: var(--danger-line); background: var(--danger-bg); } .notice.failed strong, .notice.failed .ico { color: var(--danger); }
  .notice.unsupported { border-color: var(--warn-line); background: var(--warn-bg); } .notice.unsupported strong, .notice.unsupported .ico { color: var(--warn); }
  .notice.unpacking strong, .notice.pending strong { color: var(--accent); }
  .ico { width: 22px; height: 22px; flex: none; border-radius: 50%; border: 2px solid currentColor; display: grid; place-items: center; font-size: 12px; margin-top: 1px; }
  .spin { width: 22px; height: 22px; flex: none; border-radius: 50%; border: 3px solid rgb(var(--accent-rgb) / .2); border-top-color: var(--accent); animation: spin .9s linear infinite; }
  @keyframes spin { to { transform: rotate(360deg); } }
  .acqline { max-width: 420px; }
  /* The file "Choose executable…" would change, shown in the menu. */
  .cur { color: var(--muted); font-size: 12px; max-width: 140px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .link { background: none; border: 0; color: var(--accent); cursor: pointer; padding: 0 2px; font-size: 12.5px; margin-left: auto; }
  .link:hover { text-decoration: underline; }
  .actions { display: flex; gap: 8px; flex-wrap: wrap; }
  /* minmax(0, 1fr): a long file name must not widen the column past the page (phones). */
  .progress { display: grid; grid-template-columns: minmax(0, 1fr); gap: 6px; }
  .track { height: 8px; background: var(--bg-deep); border-radius: var(--r-pill); overflow: hidden; border: 1px solid var(--line); }
  .fill { height: 100%; background: linear-gradient(90deg, var(--accent-dim), var(--accent)); transition: width .2s; }
  .pinfo { display: flex; justify-content: space-between; gap: 10px; font-size: 12px; }
  .pinfo span:first-child { flex: 1 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .pinfo span:last-child { flex: none; white-space: nowrap; }
  .confirm { background: var(--danger-bg); border: 1px solid var(--danger-line); border-radius: calc(10px * var(--rs)); padding: 12px; display: grid; gap: 10px; }
  .confirm p { margin: 0; }
  .check { display: flex; align-items: center; gap: 8px; }
  .check input { width: auto; }
  .desc { margin: 0; line-height: 1.55; color: var(--text-body); }
  .nowin, .reach { margin: 0 0 8px; font-size: 12.5px; }
  .reach { color: var(--warn); }
  h3 { font-size: 13px; text-transform: uppercase; letter-spacing: .08em; color: var(--accent); margin-bottom: 8px; }
  .facts { display: grid; grid-template-columns: max-content 1fr; gap: 6px 16px; margin: 0; }
  .facts dt { color: var(--muted); }
  .facts dd { margin: 0; min-width: 0; }
  .path { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; direction: rtl; text-align: left; }
  .mono { font-family: ui-monospace, monospace; color: var(--accent); }
  .history { list-style: none; margin: 12px 0 0; padding: 0; display: grid; gap: 4px; max-height: 320px; overflow-x: hidden; overflow-y: auto; scrollbar-width: thin; }
  .history li { display: flex; align-items: center; gap: 10px; padding: 7px 10px; border-radius: calc(8px * var(--rs)); background: var(--panel); font-size: 12px; min-width: 0; }
  .hrev { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 1px; overflow-wrap: anywhere; }
  .hwho { font-weight: 600; }
  .hsize { font-size: 11px; }
  .history li > :not(.hrev) { flex-shrink: 0; }
  .history li.head { border: 1px solid var(--info-line); }
</style>
