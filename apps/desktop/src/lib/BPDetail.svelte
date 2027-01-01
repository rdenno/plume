<script lang="ts">
  import { onMount, tick } from "svelte";
  import { store } from "./store.svelte";
  import { ago, bytes, duration, hasArt, isReady, launchSourceLabel, launchTargetFor, saveStatus, sizeLabel, statusLabel, statusMessage, unpackLabel, unpackProgress, updateChip } from "./format";
  import UnpackBar from "./UnpackBar.svelte";
  import { pushLayer } from "./nav";
  import Art from "./Art.svelte";
  import type { ArtKind } from "./types";
  import CompatChips from "./CompatChips.svelte";

  let { id, onclose, onoptions }: { id: string; onclose: () => void; onoptions: (id: string) => void } = $props();
  const game = $derived(store.games.find((g) => g.info.id === id));
  const info = $derived(game?.info);
  const act = $derived(store.activity[id]);
  const ready = $derived(game ? isReady(game) : true);
  const gone = $derived(!!game?.removed_from_server);
  /** Installed outside Plume (on Steam, say): only its saves are Plume's. */
  const saveOnly = $derived(!!info?.save_only && !game?.install);
  /** A save-only game's wishlist item: its files asked for. */
  const wish = $derived(saveOnly && info ? store.wishFor(info) : null);
  $effect(() => { if (saveOnly) void store.loadWishlist(); });
  const st = $derived(info?.source?.status ?? "ready");
  const unpacking = $derived(info ? unpackProgress(info) : null);
  const target = $derived(info ? launchTargetFor(info) : null);
  const busy = $derived(!!act || (!!game && !game.install && !ready));
  const md = $derived(info?.metadata ?? null);
  const developer = $derived(info?.meta.developer ?? md?.developers?.join(", ") ?? null);
  const year = $derived(info?.meta.release_year ?? md?.release_year ?? null);
  const genres = $derived(info?.meta.genres?.length ? info.meta.genres : (md?.genres ?? []));
  const summary = $derived(info?.meta.description ?? md?.summary ?? null);
  const shots = $derived((info?.art?.screenshots ?? []).slice(0, 5));
  const played = $derived(Math.max(info?.playtime?.total_secs ?? 0, game?.install?.playtime_secs ?? 0));
  const backdrop = $derived<ArtKind | null>(
    !info ? null : hasArt(info, "hero") ? "hero" : hasArt(info, "header") ? "header" : hasArt(info, "cover") ? "cover" : null,
  );
  const pct = $derived(
    act?.kind === "installing" && act.progress && act.progress.bytes_total
      ? Math.min(100, (act.progress.bytes_done / act.progress.bytes_total) * 100)
      : 0,
  );
  const label = $derived.by(() => {
    if (!game) return "";
    if (!act && !game.install && !ready) return statusLabel(st);
    if (!act && gone) return "Uninstall…";
    if (!act && saveOnly) return "Sync saves";
    if (!act) return game.install ? "Play" : "Install";
    if (act.kind === "installing") return act.progress?.phase === "finalizing" ? "Finalizing…" : act.verify ? "Verifying…" : "Installing…";
    if (act.kind === "syncing") return act.message || "Syncing…";
    return "Running";
  });

  function primary() {
    if (!game) return;
    if (gone) onoptions(id);
    else if (saveOnly) void store.syncOnly(id);
    else if (game.install) void store.play(id);
    else void store.install(id);
  }

  let playBtn: HTMLButtonElement | undefined = $state();
  onMount(() => {
    void tick().then(() => playBtn?.focus({ preventScroll: true }));
    return pushLayer((a) => {
      if (a === "back") { onclose(); return true; }
      if (a === "x") { onoptions(id); return true; }
      return a === "lb" || a === "rb" || a === "start";
    });
  });
</script>

{#if game && info}
  <div class="detail">
    <div class="bg">
      {#if backdrop}<div class="img" class:portrait={backdrop === "cover"}><Art {info} kind={backdrop} /></div>{/if}
      <div class="shade"></div>
    </div>
    <div class="content">
      <div class="poster"><Art {info} kind="cover"><span class="ph">{info.title}</span></Art></div>
      <div class="main">
        <div class="logo"><Art {info} kind="logo" alt={info.title}><h1>{info.title}</h1></Art></div>
        <div class="chips">
          {#if game.install}<span class="chip ok">Installed</span>{:else if saveOnly}<span class="chip info">No game files</span>{:else}<span class="chip">Not installed</span>{/if}
          {#if gone}<span class="chip warn">Removed from server</span>{/if}
          {#if game.update_available}{@const u = updateChip(info)}<span class="chip warn" title={u.title}>{u.label}</span>{#if info.file_update?.trial}<span class="chip" title={u.title}>Testing</span>{/if}{/if}
          {#if game.pending_upload}<span class="chip info">Pending upload</span>{/if}
          {#if md?.rating != null}<span class="chip info">★ {Math.round(md.rating)}</span>{/if}
          {#if info.linux_compat && store.showCompat}<CompatChips c={info.linux_compat} link={false} />{/if}
        </div>
        <p class="line">
          {#if year}<span>{year}</span>{/if}
          {#if developer}<span>{developer}</span>{/if}
          {#if genres.length}<span>{genres.slice(0, 3).join(" · ")}</span>{/if}
          {#if !saveOnly}<span>{bytes(info.total_size)}</span>{:else if info.expected_size}<span>{sizeLabel(info.expected_size)}</span>{/if}
          {#if played}<span>{duration(played)} played · {ago(info.playtime?.last_played_at ?? game.install?.last_played_at)}</span>{/if}
          {#if info.achievements?.total}<span>🏆 {info.achievements.unlocked}/{info.achievements.total}</span>{/if}
        </p>
        {#if summary}<p class="summary">{summary}</p>{/if}
        {#if !ready}<p class="notice {st}"><b>{unpackLabel(info)}</b> {statusMessage(game)}</p>{/if}
        {#if saveOnly}<p class="notice"><b>No game files</b> Installed outside Plume, on Steam for example: Plume keeps its saves. Sync saves after playing, and on your other devices before playing.</p>{/if}
        {#if unpacking}<div class="unpacking"><UnpackBar p={unpacking} /></div>{/if}
        {#if target}<p class="launch">Launches <b>{target.exe.split("/").pop()}</b> · {launchSourceLabel(target.source)}</p>{/if}
        <p class="saves" class:auto={info.save_paths?.source && info.save_paths.source !== "none"}><span class="dot"></span>{saveStatus(info.save_paths?.source)}</p>

        <div class="actions">
          <button class="btn primary big play" class:go={!act && !gone && !!game?.install} bind:this={playBtn} disabled={busy} onclick={primary}>{label}</button>
          {#if game.install && game.update_available && !busy}
            <button class="btn big" onclick={() => store.install(id)}>Update</button>
          {/if}
          {#if game.install && !gone}
            <button class="btn big" disabled={busy} onclick={() => store.syncOnly(id)}>Sync saves</button>
          {/if}
          {#if saveOnly}
            <button class="btn big" onclick={() => store.toggleWishFor(info)}>{wish ? "✓ On wishlist" : "♥ Add to wishlist"}</button>
          {/if}
          <button class="btn big" onclick={() => onoptions(id)}>Options</button>
        </div>
        {#if act?.kind === "installing"}
          <div class="track"><div class="fill" style:width="{pct}%"></div></div>
        {/if}
      </div>
    </div>
    {#if shots.length}
      <div class="shots">
        {#each shots as src}<img {src} alt="" loading="lazy" draggable="false" />{/each}
      </div>
    {/if}
  </div>
{/if}

<style>
  .detail { position: absolute; inset: 0 0 64px 0; z-index: 20; background: var(--bg-deep); display: flex; flex-direction: column; padding: 56px 64px 28px; animation: in .22s ease-out; overflow: hidden; }
  @keyframes in { from { opacity: 0; transform: scale(1.02); } }
  .bg { position: absolute; inset: 0; }
  .bg .img { position: absolute; inset: -20px; filter: blur(3px) brightness(.55) saturate(1.1); }
  .bg .img.portrait { filter: blur(34px) brightness(.45) saturate(1.3); }
  .shade { position: absolute; inset: 0; background: linear-gradient(90deg, rgb(var(--deep-rgb) / .94901961) 0%, rgb(var(--deep-rgb) / .8) 38%, rgb(var(--deep-rgb) / .33333333) 100%), linear-gradient(to top, var(--bg-deep) 0%, transparent 45%); }
  .content { position: relative; display: flex; gap: 44px; flex: 1; min-height: 0; align-items: flex-start; }
  .poster { width: 268px; aspect-ratio: 342 / 482; flex: none; border-radius: calc(16px * var(--rs)); overflow: hidden; box-shadow: 0 24px 60px #000d, 0 0 0 2px rgb(var(--accent-rgb) / .33333333); background: linear-gradient(160deg, var(--art-deep), var(--bg)); display: grid; grid-template: 100% / 100%; place-items: center; }
  .ph { font-size: 26px; font-weight: 800; padding: 20px; text-align: center; }
  .main { display: grid; gap: 14px; align-content: start; min-width: 0; flex: 1; }
  .logo { height: 96px; width: 460px; display: flex; align-items: flex-end; }
  .logo :global(img) { filter: drop-shadow(0 4px 14px #000d); }
  h1 { font-size: 50px; line-height: 1.05; text-shadow: 0 4px 20px #000; letter-spacing: -.01em; }
  .chips { display: flex; gap: 8px; }
  .chips .chip { font-size: 14px; padding: 4px 12px; }
  .line { margin: 0; display: flex; flex-wrap: wrap; gap: 6px 18px; color: var(--text-mid); font-size: 17px; }
  .line span + span::before { content: "·"; margin-right: 18px; color: var(--muted); }
  .summary { margin: 0; font-size: 18px; line-height: 1.5; color: var(--text-bright); max-width: 760px; display: -webkit-box; -webkit-line-clamp: 4; line-clamp: 4; -webkit-box-orient: vertical; overflow: hidden; }
  .saves { margin: 0; display: flex; gap: 10px; align-items: center; color: var(--muted); font-size: 16px; }
  .saves .dot { width: 10px; height: 10px; border-radius: 50%; background: var(--warn); }
  .saves.auto { color: var(--text-lit); }
  .saves.auto .dot { background: var(--ok); box-shadow: 0 0 8px var(--ok); }
  .notice { margin: 0; font-size: 17px; padding: 10px 16px; border-radius: calc(12px * var(--rs)); background: var(--info-bg); border: 1px solid var(--info-line); color: var(--text-soft); max-width: 760px; }
  .notice b { color: var(--accent); margin-right: 6px; }
  .notice.failed { background: var(--danger-bg); border-color: var(--danger-line); } .notice.failed b { color: var(--danger); }
  .notice.unsupported { background: var(--warn-bg); border-color: var(--warn-line); } .notice.unsupported b { color: var(--warn); }
  .launch { margin: 0; color: var(--muted); font-size: 15px; } .launch b { color: var(--text-soft); font-weight: 600; }
  .actions { display: flex; gap: 14px; margin-top: 6px; }
  .btn.big { padding: 16px 34px; font-size: 22px; border-radius: calc(14px * var(--rs)); transition: transform .14s, box-shadow .14s; }
  .play { min-width: 230px; }
  .btn:focus { outline: none; border-color: var(--accent); box-shadow: 0 0 0 4px rgb(var(--accent-rgb) / .4), 0 0 30px rgb(var(--accent-rgb) / .54117647); transform: scale(1.06); }
  .unpacking { max-width: 560px; }
  .track { height: 10px; background: var(--bg); border-radius: var(--r-pill); overflow: hidden; border: 1px solid var(--line); max-width: 560px; }
  .fill { height: 100%; background: linear-gradient(90deg, var(--accent-dim), var(--accent)); }
  .shots { position: relative; display: flex; gap: 12px; flex: none; }
  .shots img { height: 110px; aspect-ratio: 16 / 9; object-fit: cover; border-radius: calc(10px * var(--rs)); border: 1px solid rgb(var(--accent-rgb) / .2); box-shadow: 0 8px 20px #0009; }
</style>
