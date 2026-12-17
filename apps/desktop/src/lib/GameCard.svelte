<script lang="ts">
  import { store } from "./store.svelte";
  import type { GameView } from "./types";
  import { platformGlyph, platformLabel } from "./icons";

  let { game, selected, onselect }: { game: GameView; selected: boolean; onselect: () => void } = $props();
  const info = $derived(game.info);
  const act = $derived(store.activity[info.id]);
  const cover = $derived(store.covers[info.id]);

  $effect(() => {
    if (info.has_cover) store.ensureCover(info.id);
  });

  function hue(s: string) {
    let h = 0;
    for (const c of s) h = (h * 31 + c.charCodeAt(0)) % 360;
    return 190 + (h % 50);
  }
</script>

<button class="card" class:selected data-game={info.id} onclick={onselect} aria-pressed={selected}>
  <div class="art" style:--h={hue(info.id)}>
    {#if cover}
      <img src={cover} alt="" loading="lazy" />
    {:else}
      <span class="fallback">{info.title}</span>
    {/if}
    <div class="badges">
      {#if game.install}<span class="chip ok">Installed</span>{/if}
      {#if game.update_available}<span class="chip warn">Update</span>{/if}
      {#if game.pending_upload}<span class="chip info" title="Local saves not yet uploaded">↑ Pending</span>{/if}
    </div>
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
  .card { background: none; border: 0; padding: 0; text-align: left; cursor: pointer; border-radius: 10px; display: grid; gap: 8px; transition: transform .12s; }
  .card:hover { transform: translateY(-2px); }
  .art { position: relative; aspect-ratio: 3 / 4; border-radius: 10px; overflow: hidden; border: 2px solid var(--line);
    background: linear-gradient(160deg, hsl(var(--h) 70% 22%), #0b1320 80%); display: grid; place-items: center; transition: border-color .12s, box-shadow .12s; }
  .card:hover .art { border-color: var(--accent-dim); }
  .card:focus-visible { outline: none; }
  .card:focus-visible .art, .card.selected .art { border-color: var(--accent); box-shadow: 0 0 0 3px #38bdf844, 0 8px 24px #0008; }
  img { width: 100%; height: 100%; object-fit: cover; }
  .fallback { padding: 14px; font-weight: 700; font-size: 18px; text-align: center; line-height: 1.2; text-shadow: 0 2px 8px #000a; }
  .badges { position: absolute; top: 6px; left: 6px; display: flex; flex-direction: column; gap: 4px; align-items: flex-start; }
  .bar { position: absolute; left: 0; right: 0; bottom: 0; height: 5px; background: #0008; }
  .bar div { height: 100%; background: var(--accent); transition: width .2s; }
  .running { position: absolute; bottom: 8px; right: 8px; background: var(--ok); color: #052e16; font-weight: 700; font-size: 11px; padding: 2px 8px; border-radius: 99px; }
  .meta { display: flex; justify-content: space-between; gap: 8px; align-items: baseline; padding: 0 2px; }
  .title { font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .plats { display: flex; gap: 4px; color: var(--muted); font-size: 12px; flex: none; }
</style>
