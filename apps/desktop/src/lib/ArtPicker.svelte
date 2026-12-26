<script lang="ts">
  import { api, errMsg } from "./api";
  import { store } from "./store.svelte";
  import { trapScope } from "./nav";
  import type { ArtKind, ArtOption } from "./types";

  /** What each kind is called here, and the shape its images are shown in. */
  const KINDS: { kind: ArtKind; label: string; hint: string; ratio: string }[] = [
    { kind: "cover", label: "Cover", hint: "Portrait poster in the library grid", ratio: "342 / 482" },
    { kind: "hero", label: "Background", hint: "Wide image behind the game page", ratio: "1920 / 620" },
    { kind: "logo", label: "Logo", hint: "Title logo over the background", ratio: "16 / 9" },
    { kind: "header", label: "Banner", hint: "Wide capsule in rows and lists", ratio: "460 / 215" },
  ];

  const game = $derived(store.games.find((g) => g.info.id === store.artFor));
  let kind = $state<ArtKind>("cover");
  const spec = $derived(KINDS.find((k) => k.kind === kind)!);
  /** Offered images per kind, fetched once while the picker is open. */
  let options = $state<Partial<Record<ArtKind, ArtOption[]>>>({});
  let loading = $state(false);
  let error = $state<string | null>(null);
  let busy = $state<string | null>(null);
  let url = $state("");
  let file: HTMLInputElement | undefined = $state();

  const current = $derived(game ? store.artUrl(game.info.id, kind) : null);
  $effect(() => {
    if (game) void store.ensureArt(game.info.id, kind);
  });
  $effect(() => {
    const k = kind;
    if (game && !(k in options)) void load(game.info.id, k);
  });

  async function load(id: string, k: ArtKind) {
    loading = true;
    error = null;
    try {
      options[k] = await api.artOptions(id, k);
    } catch (e) {
      error = errMsg(e);
      options[k] = [];
    } finally {
      loading = false;
    }
  }

  /** After a pick, the offered list marks the new one. */
  function marked(picked: string | null) {
    const list = options[kind];
    if (list) options[kind] = list.map((o) => ({ ...o, chosen: o.url === picked }));
  }

  async function pick(u: string) {
    if (!game || busy) return;
    busy = u;
    if (await store.chooseArt(game.info.id, kind, u)) marked(u);
    busy = null;
  }
  async function useUrl() {
    const u = url.trim();
    if (!u) return;
    await pick(u);
    url = "";
  }
  async function upload(e: Event) {
    const f = (e.currentTarget as HTMLInputElement).files?.[0];
    if (!game || !f) return;
    busy = "upload";
    if (await store.uploadArt(game.info.id, kind, f)) marked(null);
    busy = null;
    if (file) file.value = "";
  }
  async function reset() {
    if (!game || busy) return;
    busy = "reset";
    if (await store.resetArt(game.info.id, kind)) marked(null);
    busy = null;
  }
  function close() {
    store.artFor = null;
  }
</script>

<div class="backdrop" class:console={store.consoleUi}>
  <div class="modal" role="dialog" aria-modal="true" aria-labelledby="at" use:trapScope={{ onBack: close }}>
    <h2 id="at">Change art</h2>
    <p class="lead muted">For <strong>{game?.info.title}</strong>, on all your devices.</p>
    <div class="tabs" role="tablist">
      {#each KINDS as k (k.kind)}
        <button role="tab" class="tab" class:on={kind === k.kind} aria-selected={kind === k.kind} onclick={() => (kind = k.kind)}>{k.label}</button>
      {/each}
    </div>
    <p class="hint muted">{spec.hint}</p>
    <div class="grid" class:logo={kind === "logo"} style:--ratio={spec.ratio} style:--w={kind === "cover" ? "130px" : "220px"}>
      <div class="opt cur" title="Used now">
        <span class="img">{#if current}<img src={current} alt="" />{:else}<span class="none">None</span>{/if}</span>
        <span class="tag">Current</span>
      </div>
      {#each options[kind] ?? [] as o (o.url)}
        <button class="opt" class:chosen={o.chosen} disabled={!!busy} onclick={() => pick(o.url)} aria-label="Use this image">
          <span class="img"><img src={o.url} alt="" loading="lazy" /></span>
          {#if busy === o.url}<span class="tag">Saving…</span>{:else if o.chosen}<span class="tag ok">Picked</span>{/if}
        </button>
      {/each}
      {#if loading}<p class="muted note">Finding images…</p>
      {:else if error}<p class="err note">{error}</p>
      {:else if options[kind] && !options[kind]?.length}<p class="muted note">No other images found for this one. Use a link or a file below.</p>{/if}
    </div>
    <form class="custom" onsubmit={(e) => { e.preventDefault(); void useUrl(); }}>
      <input bind:value={url} placeholder="Image link (https://…)" aria-label="Image link" />
      <button class="btn" type="submit" disabled={!!busy || !url.trim()}>Use link</button>
      <button class="btn" type="button" disabled={!!busy} onclick={() => file?.click()}>{busy === "upload" ? "Uploading…" : "Upload file…"}</button>
      <input bind:this={file} type="file" accept="image/png,image/jpeg,image/webp" hidden onchange={upload} />
    </form>
    <div class="actions">
      <button class="btn ghost" disabled={!!busy} onclick={reset}>{busy === "reset" ? "Resetting…" : "Reset to default"}</button>
      <button class="btn primary" onclick={close}>Done</button>
    </div>
  </div>
</div>

<style>
  .backdrop { position: fixed; inset: 0; background: rgb(var(--scrim-rgb) / .8); backdrop-filter: blur(4px); display: grid; place-items: center; z-index: 60; }
  .modal { width: min(860px, 94vw); height: min(680px, 90vh); display: flex; flex-direction: column; gap: 10px; background: var(--bg); border: 1px solid var(--line); border-radius: calc(14px * var(--rs)); padding: 22px; box-shadow: 0 20px 60px #000a; }
  h2 { font-size: 18px; }
  .lead, .hint { margin: 0; }
  .hint { font-size: 12px; }
  .tabs { display: flex; gap: 4px; border-bottom: 1px solid var(--line); }
  .tab { all: unset; cursor: pointer; padding: 8px 14px; border-bottom: 2px solid transparent; color: var(--muted); font-weight: 600; }
  .tab.on { color: var(--text); border-bottom-color: var(--accent); }
  .tab:focus-visible { outline: 2px solid var(--accent); }
  .grid { flex: 1; min-height: 160px; overflow-x: hidden; overflow-y: auto; display: grid; grid-template-columns: repeat(auto-fill, minmax(var(--w), 1fr)); gap: 12px; align-content: start; padding: 4px; }
  .opt { all: unset; box-sizing: border-box; position: relative; display: grid; cursor: pointer; border-radius: calc(8px * var(--rs)); border: 2px solid transparent; overflow: hidden; background: var(--panel); }
  .opt:hover:not(:disabled), .opt:focus-visible { border-color: var(--accent-dim); }
  .opt.chosen { border-color: var(--accent); }
  .opt:disabled { cursor: progress; opacity: .7; }
  .opt.cur { cursor: default; border-color: var(--line); }
  .img { aspect-ratio: var(--ratio); display: grid; place-items: center; overflow: hidden; }
  .img img { width: 100%; height: 100%; object-fit: cover; display: block; }
  .logo .img { background: repeating-conic-gradient(#ffffff12 0 25%, transparent 0 50%) 0 0 / 16px 16px, #0006; }
  .logo .img img { object-fit: contain; padding: 10px; box-sizing: border-box; }
  .none { color: var(--muted); font-size: 12px; }
  .tag { position: absolute; left: 6px; top: 6px; font-size: 11px; font-weight: 700; padding: 2px 7px; border-radius: 99px; background: rgb(0 0 0 / .7); color: #fff; }
  .tag.ok { background: var(--accent); color: var(--bg); }
  .note { grid-column: 1 / -1; margin: 8px 0; }
  .err { color: var(--danger); }
  .custom { display: flex; gap: 8px; }
  .custom input { flex: 1; min-width: 0; }
  .actions { display: flex; justify-content: space-between; }
  .console .modal { padding: 32px; border-radius: calc(22px * var(--rs)); font-size: 18px; }
  .console h2 { font-size: 28px; }
  .console .btn { padding: 12px 24px; font-size: 17px; }
</style>
