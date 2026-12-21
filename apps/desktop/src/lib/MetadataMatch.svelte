<script lang="ts">
  import { onMount } from "svelte";
  import { api, errMsg } from "./api";
  import { store } from "./store.svelte";
  import { sourceLabel } from "./format";
  import { trapScope } from "./nav";
  import type { MetadataCandidate } from "./types";

  const game = $derived(store.games.find((g) => g.info.id === store.matchFor));
  let q = $state("");
  let results = $state<MetadataCandidate[] | null>(null);
  let busy = $state(false);
  let applying = $state<number | null>(null);
  let error = $state<string | null>(null);
  let input: HTMLInputElement | undefined = $state();

  onMount(() => {
    q = game?.info.metadata?.title ?? game?.info.title ?? "";
    if (q) void search();
  });

  async function search() {
    const term = q.trim();
    if (!term) return;
    busy = true;
    error = null;
    try {
      results = await api.metadataSearch(term);
    } catch (e) {
      error = errMsg(e);
      results = [];
    } finally {
      busy = false;
    }
  }

  async function apply(c: MetadataCandidate, i: number) {
    if (!game) return;
    applying = i;
    const ok = await store.matchMetadata(game.info.id, { igdb_id: c.igdb_id, steam_appid: c.steam_appid, search: null });
    applying = null;
    if (ok) close();
  }
  function close() {
    store.matchFor = null;
  }
</script>

<div class="backdrop" class:console={store.consoleUi}>
  <div class="modal" role="dialog" aria-modal="true" aria-labelledby="mt" use:trapScope={{ onBack: close }}>
    <h2 id="mt">Fix metadata match</h2>
    <p class="lead muted">Pick the right entry for <strong>{game?.info.title}</strong>. Art, summary and details are fetched again.</p>
    <form class="searchrow" onsubmit={(e) => { e.preventDefault(); search(); }}>
      <input bind:this={input} bind:value={q} placeholder="Search IGDB / Steam…" aria-label="Search title" />
      <button class="btn primary" type="submit" disabled={busy}>{busy ? "Searching…" : "Search"}</button>
    </form>
    <div class="results">
      {#if error}<p class="err">{error}</p>{/if}
      {#if results && !results.length && !error}<p class="muted pad">No results. Try a shorter title.</p>{/if}
      {#each results ?? [] as c, i}
        <div class="cand">
          <div class="cover">
            {#if c.cover_url}<img src={c.cover_url} alt="" loading="lazy" />{:else}<span>?</span>{/if}
          </div>
          <div class="cinfo">
            <span class="t">{c.title}</span>
            <span class="muted">{c.release_year ?? "Year unknown"}</span>
          </div>
          <span class="chip" class:info={c.source === "igdb"}>{sourceLabel(c.source)}</span>
          <button class="btn primary" disabled={applying !== null} onclick={() => apply(c, i)}>{applying === i ? "Applying…" : "Apply"}</button>
        </div>
      {/each}
    </div>
    <div class="actions">
      <button class="btn ghost" onclick={close}>Cancel</button>
    </div>
  </div>
</div>

<style>
  .backdrop { position: fixed; inset: 0; background: rgb(var(--scrim-rgb) / .8); backdrop-filter: blur(4px); display: grid; place-items: center; z-index: 60; }
  .modal { width: min(620px, 94vw); max-height: 88vh; display: flex; flex-direction: column; gap: 12px; background: var(--bg); border: 1px solid var(--line); border-radius: calc(14px * var(--rs)); padding: 22px; box-shadow: 0 20px 60px #000a; }
  h2 { font-size: 18px; }
  .lead { margin: 0; }
  .searchrow { display: flex; gap: 8px; }
  .results { overflow: auto; display: grid; gap: 6px; min-height: 120px; align-content: start; }
  .cand { display: flex; align-items: center; gap: 12px; padding: 8px 10px; border-radius: calc(10px * var(--rs)); background: var(--panel); border: 1px solid transparent; }
  .cand:focus-within { border-color: var(--accent); }
  .cover { width: 42px; aspect-ratio: 342 / 482; border-radius: calc(5px * var(--rs)); overflow: hidden; background: var(--panel-2); display: grid; place-items: center; flex: none; color: var(--muted); }
  .cover img { width: 100%; height: 100%; object-fit: cover; }
  .cinfo { flex: 1; min-width: 0; display: grid; gap: 2px; }
  .t { font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .err { color: var(--danger); margin: 0; }
  .pad { padding: 24px; text-align: center; margin: 0; }
  .actions { display: flex; justify-content: flex-end; }
  .console .modal { width: min(820px, 94vw); padding: 32px; border-radius: calc(22px * var(--rs)); font-size: 20px; }
  .console h2 { font-size: 30px; }
  .console .cover { width: 60px; }
  .console .btn { padding: 12px 26px; font-size: 18px; border-radius: calc(12px * var(--rs)); }
  .console input { font-size: 20px; padding: 12px 14px; }
</style>
