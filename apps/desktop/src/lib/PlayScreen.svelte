<script lang="ts">
  import { onMount } from "svelte";
  import { api, errMsg } from "./api";
  import { store } from "./store.svelte";
  import { hasArt } from "./format";
  import { pushLayer } from "./nav";
  import Art from "./Art.svelte";
  import Glyph from "./Glyph.svelte";
  import type { GameInfo, PlayReport, SyncOutcome } from "./types";

  const id = store.playId!;
  let info = $state<GameInfo | null>(null);
  let status = $state("Starting…");
  let phase = $state<"working" | "running" | "done" | "error">("working");
  let result = $state<string | null>(null);
  let detail = $state<string | null>(null);

  function outcomeText(o: SyncOutcome | null): string | null {
    switch (o?.outcome) {
      case "pushed": case "kept_local": return "Saves uploaded";
      case "pending_upload": case "offline": return "Saved locally — will upload next time";
      case "pulled": case "used_cloud": return "Cloud saves restored";
      case "up_to_date": return "Saves are in sync";
      default: return null;
    }
  }
  function summarize(r: PlayReport): { text: string; detail: string | null } {
    if (r.pre_sync.outcome === "cancelled") return { text: "Launch cancelled", detail: null };
    const mins = Math.round(r.played_secs / 60);
    const played = r.played_secs ? `Played ${mins < 1 ? "less than a minute" : `${mins} min`}` : null;
    return { text: outcomeText(r.post_sync) ?? "Session ended", detail: played };
  }

  async function quit() {
    try { await api.exitApp(); } catch { window.close(); }
  }

  onMount(() => {
    const off = pushLayer((a) => {
      if (phase === "error" && (a === "accept" || a === "back")) { void quit(); return true; }
      return false;
    });
    const un = (async () => {
      const { listen } = await import("@tauri-apps/api/event");
      return listen<{ game_id: string; message: string }>("sync-status", (e) => {
        if (e.payload.game_id !== id) return;
        status = e.payload.message === "Running" ? `Playing ${info?.title ?? ""}` : e.payload.message;
        if (e.payload.message === "Running") phase = "running";
      });
    })();
    void (async () => {
      try {
        if (store.needsSetup()) throw new Error("Plume isn't set up yet. Open the launcher and connect to your server first.");
        try { info = (await api.game(id)).info; } catch { /* offline: still try to play */ }
        status = "Checking cloud saves…";
        const r = await api.play(id);
        const s = summarize(r);
        result = s.text;
        detail = s.detail;
        phase = "done";
        setTimeout(quit, 2600);
      } catch (e) {
        status = errMsg(e);
        phase = "error";
      }
    })();
    return () => { off(); void un.then((f) => f()); };
  });
</script>

<div class="play">
  <div class="bg" aria-hidden="true">
    {#if info}
      {#if hasArt(info, "hero")}<Art {info} kind="hero" />
      {:else if hasArt(info, "header")}<Art {info} kind="header" />
      {:else if hasArt(info, "cover")}<div class="portrait"><Art {info} kind="cover" /></div>{/if}
    {/if}
    <div class="shade"></div>
  </div>
  <div class="center">
    <div class="logo">
      {#if info}<Art {info} kind="logo" alt={info.title}><h1>{info.title}</h1></Art>{/if}
    </div>
    <div class="state" class:err={phase === "error"}>
      {#if phase === "working"}
        <div class="spinner" role="progressbar" aria-label="Working"></div>
        <p class="status">{status}</p>
      {:else if phase === "running"}
        <div class="spinner slow" role="progressbar" aria-label="Playing"></div>
        <p class="status">{status}</p>
        <p class="sub">Saves will sync when you quit the game</p>
      {:else if phase === "done"}
        <div class="check"><svg viewBox="0 0 24 24" width="34" height="34" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12.5l4.5 4.5L19 7.5" /></svg></div>
        <p class="status">{result}</p>
        {#if detail}<p class="sub">{detail}</p>{/if}
      {:else}
        <div class="check bad">!</div>
        <p class="status">Couldn't launch{info ? ` ${info.title}` : ""}</p>
        <p class="sub">{status}</p>
        <button class="btn primary big" data-autofocus onclick={quit}>Close</button>
        <div class="hint"><Glyph btn="A" size={24} /> Close</div>
      {/if}
    </div>
  </div>
  <div class="foot">PLUME</div>
</div>

<style>
  .play { position: fixed; inset: 0; background: var(--bg-deep); overflow: hidden; display: grid; place-items: center; }
  .bg { position: absolute; inset: 0; }
  .bg :global(img) { filter: brightness(.85) saturate(1.15) blur(1px); transform: scale(1.04); animation: zoom 24s ease-out forwards; }
  .portrait { width: 100%; height: 100%; filter: blur(40px) brightness(.7) saturate(1.4); transform: scale(1.3); }
  @keyframes zoom { to { transform: scale(1.12); } }
  .shade { position: absolute; inset: 0; background: radial-gradient(ellipse at center, rgb(var(--deep-rgb) / .4) 0%, rgb(var(--deep-rgb) / .90196078) 85%), linear-gradient(to top, var(--bg-deep) 0%, transparent 50%); }
  .center { position: relative; display: grid; gap: 42px; justify-items: center; text-align: center; padding: 0 40px; max-width: 900px; }
  .logo { height: 150px; width: 560px; max-width: 90vw; display: flex; align-items: flex-end; justify-content: center; }
  .logo :global(img) { object-position: center bottom; filter: drop-shadow(0 6px 24px #000e); }
  h1 { font-size: 58px; line-height: 1.05; text-shadow: 0 6px 30px #000; letter-spacing: -.01em; }
  .state { display: grid; gap: 14px; justify-items: center; min-height: 170px; align-content: start; }
  .spinner { width: 54px; height: 54px; border-radius: 50%; border: 5px solid rgb(var(--accent-rgb) / .2); border-top-color: var(--accent); animation: spin .9s linear infinite; }
  .spinner.slow { animation-duration: 2.4s; border-top-color: var(--ok); }
  @keyframes spin { to { transform: rotate(360deg); } }
  .status { margin: 4px 0 0; font-size: 26px; font-weight: 600; color: var(--text); text-shadow: 0 2px 14px #000; }
  .sub { margin: 0; font-size: 17px; color: var(--text-dim); max-width: 640px; line-height: 1.45; }
  .check { width: 56px; height: 56px; border-radius: 50%; background: var(--ok-line); color: var(--ok); display: grid; place-items: center; border: 2px solid var(--ok); box-shadow: 0 0 30px #4ade8055; animation: pop .3s cubic-bezier(.2, 1.6, .4, 1); }
  .check.bad { background: var(--danger-hover); color: var(--danger); border-color: var(--danger); box-shadow: 0 0 30px #f8717155; font-size: 32px; font-weight: 800; }
  @keyframes pop { from { transform: scale(.4); opacity: 0; } }
  .btn.big { margin-top: 10px; padding: 14px 44px; font-size: 20px; border-radius: calc(14px * var(--rs)); }
  .btn:focus { outline: none; box-shadow: 0 0 0 4px rgb(var(--accent-rgb) / .4), 0 0 30px rgb(var(--accent-rgb) / .54117647); }
  .hint { display: flex; align-items: center; gap: 8px; color: var(--muted); font-size: 15px; }
  .foot { position: absolute; bottom: 22px; letter-spacing: .5em; font-weight: 800; font-size: 13px; color: rgb(var(--accent-rgb) / .46666667); }
</style>
