<script lang="ts">
  import { onMount } from "svelte";
  import { api, errMsg } from "./api";
  import { store } from "./store.svelte";
  import { launchSourceLabel, hostPlatform } from "./format";
  import { platformLabel } from "./icons";
  import { trapScope } from "./nav";
  import Glyph from "./Glyph.svelte";
  import type { LaunchCandidate, Platform } from "./types";

  const game = $derived(store.games.find((g) => g.info.id === store.launchFor));
  let cands = $state<LaunchCandidate[] | null>(null);
  let error = $state<string | null>(null);
  let busy = $state<string | null>(null);

  const max = $derived(Math.max(1, ...(cands ?? []).map((c) => c.score)));
  const groups = $derived.by(() => {
    const host = hostPlatform();
    const by = new Map<Platform, LaunchCandidate[]>();
    for (const c of cands ?? []) by.set(c.platform, [...(by.get(c.platform) ?? []), c]);
    return [...by.entries()]
      .sort(([a], [b]) => (a === host ? -1 : b === host ? 1 : a.localeCompare(b)))
      .map(([platform, list]) => ({ platform, list: list.sort((x, y) => y.score - x.score) }));
  });
  const current = (p: Platform) => game?.info.meta.launch?.[p]?.exe ?? null;
  const pinned = (p: Platform) => game?.info.launch_sources?.[p] === "pinned";

  async function load() {
    error = null;
    cands = null;
    if (!store.launchFor) return;
    try { cands = await api.launchCandidates(store.launchFor); } catch (e) { error = errMsg(e); cands = []; }
  }
  onMount(load);

  const close = () => (store.launchFor = null);
  async function pick(c: LaunchCandidate) {
    if (!game || current(c.platform) === c.exe && pinned(c.platform)) return;
    busy = c.platform + c.exe;
    const ok = await store.pinLaunch(game.info.id, { platform: c.platform, exe: c.exe, args: c.args, working_dir: c.working_dir });
    busy = null;
    if (ok) close();
  }
  async function reset(p: Platform) {
    if (!game) return;
    busy = "reset" + p;
    const ok = await store.unpinLaunch(game.info.id, p);
    busy = null;
    if (ok) close();
  }
</script>

<div class="backdrop" class:console={store.consoleUi}>
  <div class="modal" role="dialog" aria-modal="true" aria-labelledby="lp" use:trapScope={{ onBack: close }}>
    <h2 id="lp">Choose executable</h2>
    <p class="lead muted">Pick what <strong>{game?.info.title}</strong> launches. Plume normally detects this itself; your choice is remembered on the server for every device.</p>
    <div class="body">
      {#if error}<p class="err">{error}</p>{/if}
      {#if cands === null}
        <div class="skel">{#each [0, 1, 2] as _}<div class="sk"></div>{/each}</div>
      {:else if !cands.length && !error}
        <p class="muted pad">No executables were found in this game's files.</p>
      {/if}
      {#each groups as g (g.platform)}
        <section>
          <h3>
            <span>{platformLabel[g.platform] ?? g.platform}</span>
            <span class="src muted">{launchSourceLabel(game?.info.launch_sources?.[g.platform])}</span>
            {#if pinned(g.platform)}
              <button class="btn reset" disabled={!!busy} onclick={() => reset(g.platform)}>↺ Reset to automatic</button>
            {/if}
          </h3>
          {#each g.list as c (c.exe)}
            {@const isCur = current(c.platform) === c.exe}
            <button class="cand" class:cur={isCur} disabled={!!busy} onclick={() => pick(c)} data-autofocus={isCur || undefined}>
              <span class="top">
                <span class="exe" title={c.exe}>{c.exe}</span>
                {#if isCur}<span class="chip info">Current</span>{/if}
                <span class="chip" class:ok={c.source === "gog" || c.source === "manifest" || c.source === "pinned"}>{c.source === "gog" ? "GOG" : c.source === "ludusavi" ? "Ludusavi" : c.source === "manifest" ? "plume.toml" : c.source === "pinned" ? "Pinned" : "Heuristic"}</span>
              </span>
              <span class="why muted">{c.reason}{#if c.args.length} · args: {c.args.join(" ")}{/if}</span>
              <span class="bar" role="meter" aria-valuenow={c.score} aria-valuemin="0" aria-valuemax={max} aria-label="Match score"><i style:width="{Math.max(4, (c.score / max) * 100)}%"></i></span>
            </button>
          {/each}
        </section>
      {/each}
    </div>
    <div class="actions">
      <button class="btn ghost" onclick={close}>Close</button>
    </div>
    {#if store.consoleUi}
      <div class="hints">
        <span><Glyph btn="DPad" size={22} /> Move</span>
        <span><Glyph btn="A" size={22} /> Choose</span>
        <span><Glyph btn="B" size={22} /> Close</span>
      </div>
    {/if}
  </div>
</div>

<style>
  .backdrop { position: fixed; inset: 0; background: rgb(var(--scrim-rgb) / .85098039); backdrop-filter: blur(6px); display: grid; place-items: center; z-index: 50; }
  .modal { width: min(700px, 94vw); max-height: 88vh; display: flex; flex-direction: column; background: var(--bg); border: 1px solid var(--accent-dim); border-radius: calc(14px * var(--rs)); padding: 22px 24px; box-shadow: 0 20px 60px #000a; }
  h2 { font-size: 20px; }
  .lead { margin: 6px 0 14px; font-size: 13px; }
  .lead strong { color: var(--text); }
  .body { overflow: auto; display: grid; gap: 14px; align-content: start; padding: 2px 4px 6px 2px; min-height: 120px; }
  h3 { display: flex; align-items: center; gap: 10px; font-size: 13px; text-transform: uppercase; letter-spacing: .08em; color: var(--accent); margin-bottom: 8px; }
  h3 .src { text-transform: none; letter-spacing: 0; font-size: 12px; font-weight: 400; }
  .reset { margin-left: auto; padding: 4px 10px; font-size: 12px; text-transform: none; letter-spacing: 0; }
  section { display: grid; gap: 6px; }
  .cand { display: grid; gap: 5px; text-align: left; background: var(--panel); border: 2px solid transparent; border-radius: calc(10px * var(--rs)); padding: 10px 14px; cursor: pointer; transition: border-color .12s, background .12s, transform .12s; }
  .cand:hover:not(:disabled), .cand:focus-visible { border-color: var(--accent); background: var(--panel-2); outline: none; }
  .cand.cur { border-color: var(--info-line); background: var(--panel-current); }
  .cand:disabled { opacity: .6; cursor: progress; }
  .top { display: flex; gap: 8px; align-items: center; }
  .exe { font-family: ui-monospace, monospace; font-size: 13px; flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; direction: rtl; text-align: left; }
  .why { font-size: 12px; }
  .bar { height: 4px; background: var(--bg-deep); border-radius: var(--r-pill); overflow: hidden; }
  .bar i { display: block; height: 100%; background: linear-gradient(90deg, var(--accent-dim), var(--accent)); border-radius: var(--r-pill); }
  .actions { display: flex; justify-content: flex-end; margin-top: 14px; }
  .err { color: var(--danger); } .pad { padding: 30px; text-align: center; }
  .skel { display: grid; gap: 8px; } .sk { height: 62px; border-radius: calc(10px * var(--rs)); background: linear-gradient(100deg, var(--art-base) 30%, var(--art-hi) 50%, var(--art-base) 70%); background-size: 200% 100%; animation: shim 1.4s infinite linear; }
  @keyframes shim { from { background-position: 150% 0; } to { background-position: -50% 0; } }
  .hints { display: flex; gap: 22px; justify-content: center; margin-top: 14px; color: var(--muted); font-size: 14px; }
  .hints span { display: inline-flex; align-items: center; gap: 8px; }

  .console .modal { width: min(980px, 94vw); padding: 32px 38px; border-radius: calc(24px * var(--rs)); border-width: 2px; }
  .console h2 { font-size: 32px; } .console .lead { font-size: 18px; }
  .console h3 { font-size: 17px; } .console .reset { font-size: 16px; padding: 8px 16px; }
  .console .cand { padding: 14px 20px; border-radius: calc(14px * var(--rs)); } .console .exe { font-size: 18px; } .console .why { font-size: 15px; }
  .console .bar { height: 6px; } .console .chip { font-size: 13px; padding: 3px 10px; }
  .console .cand:focus, .console .btn:focus { border-color: var(--accent); box-shadow: 0 0 0 4px rgb(var(--accent-rgb) / .4), 0 0 28px rgb(var(--accent-rgb) / .53333333); outline: none; }
  .console .btn { padding: 12px 28px; font-size: 18px; border-radius: calc(12px * var(--rs)); }
  .console .hints { font-size: 17px; }
</style>
