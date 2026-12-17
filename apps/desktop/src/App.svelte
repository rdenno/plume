<script lang="ts">
  import { onMount } from "svelte";
  import { store } from "./lib/store.svelte";
  import Sidebar from "./lib/Sidebar.svelte";
  import Library from "./lib/Library.svelte";
  import Wishlist from "./lib/Wishlist.svelte";
  import Settings from "./lib/Settings.svelte";
  import ConflictDialog from "./lib/ConflictDialog.svelte";
  import OfflineDialog from "./lib/OfflineDialog.svelte";
  import Toasts from "./lib/Toasts.svelte";

  onMount(() => {
    store.init();
  });
</script>

<div class="shell">
  <Sidebar />
  <main>
    {#if store.view === "library"}
      <Library />
    {:else if store.view === "wishlist"}
      <Wishlist />
    {:else}
      <Settings />
    {/if}
  </main>
</div>

{#if store.conflict}<ConflictDialog />{/if}
{#if store.offline}<OfflineDialog />{/if}
<Toasts />

<style>
  .shell { display: grid; grid-template-columns: 208px 1fr; height: 100%; }
  main { min-width: 0; min-height: 0; background: radial-gradient(1200px 600px at 70% -10%, #11233f 0%, var(--bg) 55%, var(--bg-deep) 100%); }
</style>
