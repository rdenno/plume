<script lang="ts">
  import { store } from "./store.svelte";
  import { trapScope } from "./nav";
  import Glyph from "./Glyph.svelte";
  import { isReady } from "./format";

  let { id, onclose }: { id: string; onclose: () => void } = $props();
  const game = $derived(store.games.find((g) => g.info.id === id));
  const ready = $derived(game ? isReady(game) : true);
  const busy = $derived(!!store.activity[id]);
  const gone = $derived(!!game?.removed_from_server);
  const saveOnly = $derived(!!game?.info.save_only && !game?.install);
  let confirming = $state(false);

  // Closing clears the parent's id, which this component reads live, so take it first.
  function run(fn: (gameId: string) => void) {
    const gameId = id;
    onclose();
    fn(gameId);
  }
  function back() {
    if (confirming) confirming = false;
    else onclose();
  }
</script>

{#if game}
  <div class="backdrop">
    <div class="modal" role="dialog" aria-modal="true" aria-label="Game options" use:trapScope={{ onBack: back }}>
      <h2>{game.info.title}</h2>
      {#if confirming}
        {#if gone}
          <p>Remove this game from this device? It is no longer on your server, so saves kept inside its folder are deleted with it.</p>
        {:else}
          <p>Remove this game from this device? Saves not in the cloud yet are uploaded first; cloud saves are not affected.</p>
        {/if}
        <button class="item danger" data-autofocus onclick={() => run((g) => store.uninstall(g, false))}>Uninstall</button>
        <button class="item danger" onclick={() => run((g) => store.uninstall(g, true))}>Uninstall and delete Wine prefix</button>
        <button class="item" onclick={() => (confirming = false)}>Keep</button>
      {:else if gone}
        <p>Removed from your Plume server. It stays on this device until you uninstall it.</p>
        <button class="item danger" data-autofocus disabled={busy} onclick={() => (confirming = true)}>Uninstall…</button>
        <button class="item" onclick={() => run((g) => store.removeFromSteam([g]))}>Remove from Steam</button>
      {:else}
        {#if game.install}
          <button class="item" data-autofocus disabled={busy} onclick={() => run((g) => store.play(g))}>Play</button>
          <button class="item" disabled={busy} onclick={() => run((g) => store.syncOnly(g))}>Sync saves</button>
          <button class="item" disabled={busy} onclick={() => run((g) => store.install(g, true))}>Verify files</button>
          <button class="item" onclick={() => run((g) => store.addToSteam([g]))}>Add to Steam</button>
          <button class="item" onclick={() => run((g) => store.removeFromSteam([g]))}>Remove from Steam</button>
        {:else if saveOnly}
          <button class="item" data-autofocus disabled={busy} onclick={() => run((g) => store.syncOnly(g))}>Sync saves</button>
        {:else}
          <button class="item" data-autofocus disabled={busy || !ready} onclick={() => run((g) => store.install(g))}>{ready ? "Install" : "Install (not ready)"}</button>
        {/if}
        {#if !saveOnly}<button class="item" disabled={!ready} onclick={() => run((g) => (store.launchFor = g))}>Choose executable…</button>{/if}
        <button class="item" onclick={() => run((g) => store.refreshMetadata(g))}>Refresh metadata</button>
        <button class="item" onclick={() => run((g) => (store.matchFor = g))}>Fix metadata match…</button>
        <button class="item" onclick={() => run((g) => (store.artFor = g))}>Change art…</button>
        {#if game.install}
          <button class="item danger" disabled={busy} onclick={() => (confirming = true)}>Uninstall…</button>
        {/if}
      {/if}
      <div class="hints">
        <span><Glyph btn="A" size={22} /> Select</span>
        <span><Glyph btn="B" size={22} /> Back</span>
      </div>
    </div>
  </div>
{/if}

<style>
  .backdrop { position: absolute; inset: 0; background: rgb(var(--scrim-rgb) / .85098039); backdrop-filter: blur(6px); display: grid; place-items: center; z-index: 40; animation: fade .15s; }
  @keyframes fade { from { opacity: 0; } }
  .modal { width: 560px; max-height: 92%; overflow: auto; display: grid; gap: 8px; background: var(--bg); border: 2px solid var(--accent-dim); border-radius: calc(22px * var(--rs)); padding: 28px 32px; box-shadow: 0 30px 80px #000c; }
  h2 { font-size: 26px; margin-bottom: 8px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  p { margin: 0 0 8px; color: var(--muted); font-size: 18px; }
  .item { background: var(--panel); border: 2px solid transparent; border-radius: calc(12px * var(--rs)); text-align: left; padding: 13px 20px; font-size: 20px; cursor: pointer; transition: transform .12s, border-color .12s, box-shadow .12s; }
  .item:focus { outline: none; border-color: var(--accent); background: var(--panel-2); transform: scale(1.03); box-shadow: 0 0 22px rgb(var(--accent-rgb) / .4); }
  .item:disabled { opacity: .4; }
  .item.danger { color: var(--danger); }
  .hints { display: flex; gap: 22px; justify-content: center; margin-top: 10px; color: var(--muted); font-size: 15px; }
  .hints span { display: inline-flex; gap: 8px; align-items: center; }
</style>
