<script lang="ts">
  import { store, type View } from "./store.svelte";
  import { discover } from "./discover-state.svelte";
  import logo from "./logo.svg";

  const items: { id: View; label: string; icon: string }[] = [
    { id: "library", label: "Library", icon: "M4 5h6v6H4zM14 5h6v6h-6zM4 13h6v6H4zM14 13h6v6h-6z" },
    { id: "discover", label: "Discover", icon: "M12 3l2.4 5.6L20 11l-5.6 2.4L12 19l-2.4-5.6L4 11l5.6-2.4zM19 3v4M17 5h4" },
    { id: "wishlist", label: "Wishlist", icon: "M12 21s-7-4.6-9.3-9A5.4 5.4 0 0 1 12 6a5.4 5.4 0 0 1 9.3 6c-2.3 4.4-9.3 9-9.3 9z" },
    { id: "devices", label: "Devices", icon: "M3 5h13v4M3 5v10h9M7 19h5M10 15v4M15 10h6v10h-6zM17.5 17.5h1" },
    { id: "settings", label: "Settings", icon: "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM19 12l2-1-2-4-2 .6-1.5-1L15 4h-4l-.5 2.6-1.5 1L7 7l-2 4 2 1v2l-2 1 2 4 2-.6 1.5 1L11 22h4l.5-2.6 1.5-1 2 .6 2-4-2-1z" },
  ];
</script>

<nav>
  <div class="brand">
    <img src={logo} alt="" width="34" height="34" />
    <span>Plume</span>
  </div>
  <ul role="tablist">
    {#each items as it}
      <li>
        <button class:active={store.view === it.id} role="tab" aria-selected={store.view === it.id}
          onclick={() => {
            // Choosing the tab you are already on goes to that tab's home, like Steam:
            // Discover's front page, the library grid, a fresh wishlist.
            if (store.view === it.id) {
              if (it.id === "discover") discover.reset();
              else if (it.id === "library") store.selectedId = null;
              else if (it.id === "wishlist") void store.loadWishlist();
            }
            store.view = it.id;
          }}>
          <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"><path d={it.icon} /></svg>
          {it.label}
        </button>
      </li>
    {/each}
  </ul>
  <button class="bpbtn" onclick={() => store.setBigPicture(true)} title="Fullscreen controller mode (F11)">
    <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round" stroke-linecap="round"><path d="M7 8h10a4 4 0 0 1 4 4v1a3 3 0 0 1-5 2.2L14.6 14H9.4L8 15.2A3 3 0 0 1 3 13v-1a4 4 0 0 1 4-4z" /><path d="M8 11v2M7 12h2M16 11.5h.01M18 12.5h.01" /></svg>
    <span class="bplabel">Big Picture</span>
  </button>
  <div class="status" title={store.online === true ? "Connected" : store.online === false ? "Offline" : "Not connected"}>
    <div class="row">
      <span class="dot" class:on={store.online === true} class:off={store.online === false}></span>
      <span class="stext">{#if store.online === true}Connected{:else if store.online === false}Offline{:else}Not connected{/if}</span>
    </div>
    {#if store.server}<div class="muted small">{store.server.name} v{store.server.version}</div>{/if}
    {#if store.config}<div class="muted small" title={store.config.server_url}>{store.config.device_name}</div>{/if}
  </div>
</nav>

<style>
  nav { background: var(--bg-deep); border-right: 1px solid var(--line); display: flex; flex-direction: column; padding: 14px 10px; gap: 14px; }
  .brand { display: flex; align-items: center; gap: 10px; font-size: 20px; font-weight: 700; padding: 4px 8px; letter-spacing: .03em; }
  .brand img { border-radius: calc(8px * var(--rs)); }
  ul { list-style: none; margin: 0; padding: 0; display: grid; gap: 2px; }
  li button { width: 100%; display: flex; align-items: center; gap: 10px; text-align: left; background: none; border: 0; padding: 10px 12px; border-radius: calc(8px * var(--rs)); color: var(--muted); cursor: pointer; }
  li button:hover { background: var(--panel); color: var(--text); }
  li button.active { background: var(--panel-2); color: var(--accent); box-shadow: inset 3px 0 0 var(--accent); }
  .bpbtn { margin-top: auto; display: flex; align-items: center; gap: 10px; background: none; border: 1px solid var(--line); border-radius: calc(8px * var(--rs)); padding: 9px 12px; color: var(--muted); cursor: pointer; }
  .bpbtn:hover { color: var(--accent); border-color: var(--accent-dim); }
  .status { padding: 8px; font-size: 12px; display: grid; gap: 3px; }
  .small { font-size: 11px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .row { display: flex; align-items: center; gap: 8px; }
  .dot { width: 8px; height: 8px; border-radius: 50%; background: var(--muted); }
  .dot.on { background: var(--ok); box-shadow: 0 0 6px var(--ok); }
  .dot.off { background: var(--danger); }
</style>
