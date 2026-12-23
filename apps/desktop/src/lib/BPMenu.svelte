<script lang="ts">
  import { onMount } from "svelte";
  import { api } from "./api";
  import { store } from "./store.svelte";
  import ThemePicker from "./ThemePicker.svelte";

  let { onrescan }: { onrescan: () => Promise<void> } = $props();
  const installed = $derived(store.games.filter((g) => g.install));
  const addable = $derived(installed.filter((g) => !g.removed_from_server));
  let scanning = $state(false);

  onMount(() => { void store.loadSteam(); });

  async function rescan() {
    scanning = true;
    await onrescan();
    scanning = false;
  }
</script>

<div class="menu">
  <h2>Menu</h2>
  <button class="item" data-autofocus onclick={() => store.setBigPicture(false)}>
    <span class="t">Switch to desktop mode</span><span class="s">Leave fullscreen and show the regular launcher (F11 / Select)</span>
  </button>
  <button class="item" disabled={scanning} onclick={rescan}>
    <span class="t">{scanning ? "Scanning…" : "Rescan server library"}</span><span class="s">Ask the server to look for new or changed games</span>
  </button>
  <button class="item" disabled={store.loading} onclick={() => store.refresh()}>
    <span class="t">Refresh</span><span class="s">Reload games from {store.config?.server_url ?? "the server"}</span>
  </button>

  <div class="group appearance">
    <h3>Theme</h3>
    <ThemePicker console />
  </div>

  <div class="group">
    <h3>Steam</h3>
    <p class="steam">
      {#if !store.steam}<span class="muted">Checking…</span>
      {:else if store.steam.steam_root}
        <span class="chip ok">Steam found</span>
        <span class="muted">{store.steam.users.length} user{store.steam.users.length === 1 ? "" : "s"}</span>
        {#if store.steam.running}<span class="chip warn">Steam is running — restart it after adding shortcuts</span>{/if}
      {:else}<span class="chip warn">Steam not found</span>{/if}
    </p>
    <button class="item" disabled={!store.steam?.steam_root || !addable.length} onclick={() => store.addToSteam(addable.map((g) => g.info.id))}>
      <span class="t">Add all installed games to Steam</span><span class="s">{addable.length} installed game{addable.length === 1 ? "" : "s"} · launches through Plume so saves sync</span>
    </button>
    <button class="item" disabled={!store.steam?.steam_root || !installed.length} onclick={() => store.removeFromSteam(installed.map((g) => g.info.id))}>
      <span class="t">Remove Plume shortcuts from Steam</span><span class="s">Only removes shortcuts created by Plume</span>
    </button>
  </div>

  <div class="group">
    <h3>Device</h3>
    <p class="muted info">{store.config?.device_name} · {store.server ? `${store.server.name} v${store.server.version}` : "offline"}</p>
    <button class="item danger" onclick={() => api.exitApp()}>
      <span class="t">Quit Plume</span><span class="s">Close the launcher</span>
    </button>
  </div>
</div>

<style>
  .menu { width: min(780px, 100%); margin: 0 auto; display: grid; gap: 10px; padding: 8px 12px 40px; align-content: start; }
  h2 { font-size: 34px; margin-bottom: 6px; }
  h3 { font-size: 15px; letter-spacing: .12em; text-transform: uppercase; color: var(--accent); }
  .group { display: grid; gap: 10px; margin-top: 14px; }
  .item { display: grid; gap: 2px; text-align: left; background: var(--panel); border: 2px solid transparent; border-radius: calc(14px * var(--rs)); padding: 14px 22px; cursor: pointer; transition: transform .12s, border-color .12s, box-shadow .12s; }
  .item:focus { outline: none; border-color: var(--accent); background: var(--panel-2); transform: scale(1.025); box-shadow: 0 0 26px rgb(var(--accent-rgb) / .33333333); }
  .item:disabled { opacity: .45; }
  .t { font-size: 22px; font-weight: 600; }
  .s { color: var(--muted); font-size: 15px; }
  .danger .t { color: var(--danger); }
  .steam { display: flex; gap: 10px; align-items: center; margin: 0; flex-wrap: wrap; }
  .steam .chip { font-size: 14px; padding: 4px 12px; }
  .info { margin: 0; }
</style>
