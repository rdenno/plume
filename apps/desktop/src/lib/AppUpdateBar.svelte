<script lang="ts">
  import { openExternal } from "./api";
  import { store } from "./store.svelte";

  const u = $derived(store.appUpdate);
  /** Nothing to install here: a link to the release instead. */
  const manual = $derived(!!u && (u.install_kind === "manual" || !u.version));
  const key = $derived(u?.version ?? "release");
  const show = $derived(
    !!u && u.enabled && store.appUpdateDismissed !== key && (
      u.phase === "ready" || u.phase === "installing" ||
      // Automatic mode downloads on its own; the notice waits until that is done.
      (u.phase === "available" && (u.mode !== "auto" || manual)) ||
      (u.phase === "downloading" && u.mode !== "auto")
    ),
  );
  const pct = $derived(u?.total ? Math.floor((u.downloaded / u.total) * 100) : null);
  const name = $derived(u?.version ? `Plume ${u.version}` : "A new version of Plume");
</script>

{#if show && u}
  <div class="bar" role="status">
    <span class="text">
      {#if u.phase === "installing"}
        Installing {name}…
      {:else if u.phase === "downloading"}
        Downloading {name}…{pct != null ? ` ${pct}%` : ""}
      {:else if manual}
        {name} is out. Download it from the release page.
      {:else if u.phase === "ready" && u.install_kind === "elevated"}
        {name} is ready to install. Your system asks for your password.
      {:else if u.phase === "ready" && u.mode === "auto"}
        {name} is ready. It installs when you quit Plume.
      {:else}
        {name} is available.
      {/if}
      {#if u.release_url && !manual}<button class="link" onclick={() => openExternal(u.release_url!)}>What's new</button>{/if}
    </span>
    {#if u.phase !== "installing" && u.phase !== "downloading"}
      <span class="btns">
        <button class="btn primary" onclick={() => store.installAppUpdate()}>
          {manual ? "Download" : u.phase === "ready" && u.mode === "auto" && u.install_kind === "silent" ? "Restart now" : "Install & restart"}
        </button>
        <button class="btn ghost" onclick={() => (store.appUpdateDismissed = key)}>Later</button>
      </span>
    {/if}
  </div>
{/if}

<style>
  /* Never wider than the window: a window snapped to half a screen is only about 640px wide. */
  .bar { position: fixed; left: 224px; bottom: 16px; z-index: 90; max-width: min(560px, calc(100vw - 240px)); display: flex; gap: 14px; align-items: center; padding: 10px 12px 10px 16px; border-radius: calc(10px * var(--rs)); background: var(--panel-2); border: 1px solid var(--accent-dim); box-shadow: 0 8px 24px #0008; font-size: 13px; }
  @media (max-width: 799px) { .bar { left: 16px; max-width: calc(100vw - 32px); } }
  .text { min-width: 0; display: flex; gap: 10px; align-items: baseline; flex-wrap: wrap; }
  .btns { display: flex; gap: 8px; flex: none; }
  .link { background: none; border: 0; padding: 0; color: var(--accent); cursor: pointer; font: inherit; }
  .link:hover { text-decoration: underline; }
</style>
