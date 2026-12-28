<script lang="ts">
  import { onMount } from "svelte";
  import { store } from "./lib/store.svelte";
  import Sidebar from "./lib/Sidebar.svelte";
  import Library from "./lib/Library.svelte";
  import Wishlist from "./lib/Wishlist.svelte";
  import Devices from "./lib/Devices.svelte";
  import Discover from "./lib/Discover.svelte";
  import LaunchPicker from "./lib/LaunchPicker.svelte";
  import Settings from "./lib/Settings.svelte";
  import BigPicture from "./lib/BigPicture.svelte";
  import PlayScreen from "./lib/PlayScreen.svelte";
  import ConflictDialog from "./lib/ConflictDialog.svelte";
  import OfflineDialog from "./lib/OfflineDialog.svelte";
  import ElsewhereDialog from "./lib/ElsewhereDialog.svelte";
  import MetadataMatch from "./lib/MetadataMatch.svelte";
  import ArtPicker from "./lib/ArtPicker.svelte";
  import Toasts from "./lib/Toasts.svelte";
  import AppUpdateBar from "./lib/AppUpdateBar.svelte";
  import Ambient from "./lib/Ambient.svelte";
  import AndroidBack from "./lib/AndroidBack.svelte";
  import { theme } from "./lib/theme.svelte";

  onMount(() => {
    store.init();
  });
</script>

{#if !store.ready && !store.playId}
  <div class="splash"></div>
{:else if store.playId}
  <PlayScreen />
{:else if store.bp}
  <BigPicture />
{:else}
  <div class="shell">
    {#if theme.graphite}<Ambient />{/if}
    <Sidebar />
    <main>
      {#if store.setupPending && store.view !== "settings"}
        <div class="nosetup">
          <h1>No server yet</h1>
          <p class="muted">Plume shows the games on your own Plume server. Enter its address to get started.</p>
          <button class="btn primary" onclick={() => (store.view = "settings")}>Set up the server</button>
        </div>
      {:else if store.view === "library"}
        <Library />
      {:else if store.view === "discover"}
        <Discover />
      {:else if store.view === "wishlist"}
        <Wishlist />
      {:else if store.view === "devices"}
        <Devices />
      {:else}
        <Settings />
      {/if}
    </main>
  </div>
  {#if !store.android}<AppUpdateBar />{/if}
{/if}

{#if store.matchFor}<MetadataMatch />{/if}
{#if store.artFor}<ArtPicker />{/if}
{#if store.launchFor}<LaunchPicker />{/if}
{#if store.conflict}<ConflictDialog />{/if}
{#if store.offline}<OfflineDialog />{/if}
{#if store.elsewhere}<ElsewhereDialog />{/if}
<Toasts />
{#if store.android && store.ready}<AndroidBack />{/if}

<style>
  .shell { display: grid; grid-template-columns: 208px 1fr; height: 100%; }
  .splash { height: 100%; background: var(--bg-deep); }
  .nosetup { height: 100%; display: grid; place-content: center; justify-items: center; gap: 14px; padding: 24px; text-align: center; }
  .nosetup h1 { margin: 0; font-size: 22px; }
  .nosetup p { margin: 0; max-width: 340px; }
  main { min-width: 0; min-height: 0; background: radial-gradient(1200px 600px at 70% -10%, var(--main-glow) 0%, var(--bg) 55%, var(--bg-deep) 100%); }
</style>
