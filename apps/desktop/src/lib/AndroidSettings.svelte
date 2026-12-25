<script lang="ts">
  import { onMount } from "svelte";
  import { api } from "./api";
  import Select from "./Select.svelte";
  import { store } from "./store.svelte";
  import type { AndroidStatus, Config, RuntimeStatus } from "./types";

  let { draft = $bindable() }: { draft: Config } = $props();
  let status = $state<AndroidStatus | null>(null);
  const installed = $derived(status?.apps.filter((a) => a.installed) ?? []);
  const runtime = $derived(status?.runtime ?? null);
  // The built-in runtime, unless an app that is still installed was picked.
  const builtin = $derived(
    !draft.android_compat_app || draft.android_compat_app === "builtin" ||
      !installed.some((a) => a.id === draft.android_compat_app),
  );
  const winlatorFork = $derived(!builtin && !!draft.android_compat_app?.startsWith("winlator-"));

  async function refresh() {
    try {
      status = await api.androidStatus();
    } catch (e) {
      store.fail(e);
    }
  }

  async function grant(request: () => Promise<unknown>) {
    try {
      await request();
    } catch (e) {
      store.fail(e);
    }
  }

  async function sendLog() {
    try {
      const name = await api.androidSendRuntimeLog();
      store.toast("success", `Log sent to your Plume server as ${name}`);
    } catch (e) {
      store.fail(e);
    }
  }

  async function setUp() {
    await grant(api.androidPrepareRuntime);
    await refresh();
  }

  function setupText(r: RuntimeStatus): string {
    const mb = (n: number) => Math.round(n / 1048576);
    const pct = r.total > 0 ? ` ${Math.floor((r.done * 100) / r.total)}%` : "";
    switch (r.stage) {
      case "download": return `Downloading Winlator, ${mb(r.done)} of ${mb(r.total)} MB`;
      case "verify": return "Checking the download…";
      case "unpack": return `Unpacking${pct}`;
      case "system": return `Installing Wine${pct}`;
      case "container": return "Creating the Windows environment…";
      default: return "Setting up…";
    }
  }

  // While setup runs, look again every second.
  $effect(() => {
    if (!runtime?.preparing) return;
    const t = setTimeout(() => void refresh(), 1000);
    return () => clearTimeout(t);
  });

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
        value={builtin ? "" : (draft.android_compat_app ?? "")}
        onchange={(v) => (draft.android_compat_app = v || null)}
        options={[
          { value: "", label: "Plume (built-in Winlator)" },
          ...installed.map((a) => ({ value: a.id, label: `${a.name}${a.direct ? "" : " (opens the app only)"}` })),
        ]}
      />
      <span class="hint">
        {builtin
          ? "Plume runs Windows games itself, with Wine and Box64 from Winlator 11.3. Nothing else to install."
          : "The app you picked runs the game; Plume hands it over."}
      </span>
    </label>
    {#if runtime}
      <div class="row">
        <span>Windows runtime
          <span class="hint">
            {#if !runtime.supported}{runtime.unsupported_reason}
            {:else if runtime.preparing}{setupText(runtime)}
            {:else if runtime.ready}Winlator 11.3, ready. Its own settings hold the graphics driver, DXVK, Box64 and on-screen controls.
            {:else if runtime.error}Setup failed: {runtime.error}
            {:else}Set up the first time you play a Windows game: about 160 MB to download, about 1 GB on the device.{/if}
          </span>
        </span>
        {#if runtime.supported && runtime.ready}
          <span class="buttons">
            <button type="button" class="btn" onclick={sendLog} title="Send the record of the last Windows game run here to your Plume server">Send log</button>
            <button type="button" class="btn" onclick={() => grant(api.androidOpenRuntimeSettings)}>Settings</button>
          </span>
        {:else if runtime.supported && !runtime.preparing}
          <button type="button" class="btn" onclick={setUp}>{runtime.error ? "Try again" : "Set up now"}</button>
        {/if}
      </div>
      {#if runtime.preparing && runtime.total > 0}
        <progress max={runtime.total} value={runtime.done}></progress>
      {/if}
    {/if}
    {#if winlatorFork}
      <label class="field"><span>Winlator container number</span>
        <input type="number" min="1" bind:value={draft.winlator_container} />
      </label>
    {/if}
    <p class="note">
      {builtin
        ? "Play time is recorded for Windows games run here. Saves a game keeps in its own folder are synced; saves it writes elsewhere (AppData, Documents) are not yet."
        : "Play time and achievements are not recorded for games run in other apps: Plume cannot watch them."}
    </p>
  {:else}
    <p class="hint">Checking this device…</p>
  {/if}
</fieldset>

<style>
  fieldset { border: 1px solid var(--line); border-radius: 12px; padding: 16px 18px 18px; display: grid; gap: 14px; margin: 0; }
  legend { padding: 0 8px; color: var(--accent); font-weight: 600; }
  .row { display: flex; gap: 14px; align-items: center; justify-content: space-between; }
  .row .hint { display: block; }
  .buttons { display: flex; gap: 8px; flex: none; }
  p { margin: 0; }
  .note { font-size: 12px; color: var(--muted); }
  progress { width: 100%; height: 6px; accent-color: var(--accent); }
</style>
