<script lang="ts">
  import { onMount } from "svelte";
  import { api } from "./api";
  import Select from "./Select.svelte";
  import { store } from "./store.svelte";
  import type { AndroidStatus, Config } from "./types";

  let { draft = $bindable() }: { draft: Config } = $props();
  let status = $state<AndroidStatus | null>(null);
  const installed = $derived(status?.apps.filter((a) => a.installed) ?? []);

  async function refresh() {
    try {
      status = await api.androidStatus();
    } catch (e) {
      store.fail(e);
    }
  }

  async function grant(request: () => Promise<void>) {
    try {
      await request();
    } catch (e) {
      store.fail(e);
    }
  }

  onMount(() => {
    void refresh();
    // Permissions are granted on system screens: look again when the app comes back.
    const onVisible = () => { if (!document.hidden) void refresh(); };
    document.addEventListener("visibilitychange", onVisible);
    return () => document.removeEventListener("visibilitychange", onVisible);
  });
</script>

<fieldset>
  <legend>This Android device</legend>
  {#if status}
    <div class="row">
      <span>File access <span class="hint">Needed to install games into {status.library_dir} and to find the ones already there</span></span>
      {#if status.storage_access}<span class="chip ok">Allowed</span>
      {:else}<button type="button" class="btn" onclick={() => grant(api.androidRequestStorage)}>Allow</button>{/if}
    </div>
    <div class="row">
      <span>Install apps <span class="hint">Needed for native Android (.apk) games</span></span>
      {#if status.can_install_packages}<span class="chip ok">Allowed</span>
      {:else}<button type="button" class="btn" onclick={() => grant(api.androidRequestInstallPermission)}>Allow</button>{/if}
    </div>
    <label class="field"><span>Run Windows games with</span>
      <Select
        value={draft.android_compat_app ?? ""}
        onchange={(v) => (draft.android_compat_app = v || null)}
        options={[
          { value: "", label: "Automatic" },
          ...installed.map((a) => ({ value: a.id, label: `${a.name}${a.direct ? "" : " (opens the app only)"}` })),
        ]}
      />
      <span class="hint">
        {installed.length
          ? "Plume does not emulate Windows itself; the app you pick runs the game."
          : "No compatibility app found. Install GameNative or Winlator to run Windows games."}
      </span>
    </label>
    <label class="field"><span>Winlator container number</span>
      <input type="number" min="1" bind:value={draft.winlator_container} />
    </label>
    <p class="note">Play time and achievements are not recorded for games run on this device: they run in other apps, which Plume cannot watch.</p>
  {:else}
    <p class="hint">Checking this device…</p>
  {/if}
</fieldset>

<style>
  fieldset { border: 1px solid var(--line); border-radius: 12px; padding: 16px 18px 18px; display: grid; gap: 14px; margin: 0; }
  legend { padding: 0 8px; color: var(--accent); font-weight: 600; }
  .row { display: flex; gap: 14px; align-items: center; justify-content: space-between; }
  .row .hint { display: block; }
  p { margin: 0; }
  .note { font-size: 12px; color: var(--muted); }
</style>
