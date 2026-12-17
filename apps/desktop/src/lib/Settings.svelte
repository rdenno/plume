<script lang="ts">
  import { api, errMsg } from "./api";
  import { store } from "./store.svelte";
  import type { Config, ServerInfo } from "./types";
  import logo from "./logo.svg";

  let draft = $state<Config | null>(null);
  let token = $state("");
  let proton = $state("");
  let ludusavi = $state("");
  let testing = $state(false);
  let saving = $state(false);
  let result = $state<{ ok: boolean; text: string } | null>(null);

  $effect(() => {
    if (store.config && !draft) {
      draft = { ...store.config };
      token = draft.token ?? "";
      proton = draft.default_proton ?? "";
      ludusavi = draft.ludusavi_manifest ?? "";
    }
  });

  function build(): Config {
    return {
      ...draft!,
      server_url: draft!.server_url.trim().replace(/\/+$/, ""),
      token: token.trim() || null,
      default_proton: proton.trim() || null,
      ludusavi_manifest: ludusavi.trim() || null,
    };
  }
  const describe = (i: ServerInfo) =>
    `Connected to ${i.name} v${i.version} (API ${i.api_version})${i.auth_required ? "" : " — authentication disabled on server"}`;

  async function test() {
    testing = true;
    result = null;
    try {
      result = { ok: true, text: describe(await api.testConnection(build())) };
    } catch (e) {
      result = { ok: false, text: errMsg(e) };
    } finally {
      testing = false;
    }
  }

  async function save() {
    saving = true;
    try {
      const info = await api.saveConfig(build());
      store.config = build();
      result = { ok: true, text: describe(info) };
      store.toast("success", "Settings saved");
      store.view = "library";
      await store.refresh();
    } catch (e) {
      store.config = build();
      result = { ok: false, text: errMsg(e) };
      store.fail(e);
    } finally {
      saving = false;
    }
  }
</script>

<div class="page">
  {#if draft}
    <header>
      {#if store.needsSetup()}
        <img src={logo} alt="" width="72" height="72" />
        <div>
          <h1>Welcome to Plume</h1>
          <p class="muted">Connect to your self-hosted Plume server to get started.</p>
        </div>
      {:else}
        <h1>Settings</h1>
      {/if}
    </header>

    <form onsubmit={(e) => { e.preventDefault(); save(); }}>
      <fieldset>
        <legend>Server</legend>
        <label class="field"><span>Server URL</span>
          <input bind:value={draft.server_url} placeholder="http://192.168.1.10:7878" required />
        </label>
        <label class="field"><span>Access token</span>
          <input type="password" bind:value={token} placeholder="Leave empty if the server has auth disabled" autocomplete="off" />
        </label>
        <label class="field"><span>Device name</span>
          <input bind:value={draft.device_name} required />
          <span class="hint">Shown on cloud saves uploaded from this device. Device ID: <code>{draft.device_id}</code></span>
        </label>
        <div class="testrow">
          <button type="button" class="btn" onclick={test} disabled={testing || !draft.server_url.trim()}>
            {testing ? "Testing…" : "Test connection"}
          </button>
          {#if result}<span class="result" class:ok={result.ok} class:bad={!result.ok}>{result.ok ? "✓" : "✕"} {result.text}</span>{/if}
        </div>
      </fieldset>

      <fieldset>
        <legend>Storage</legend>
        <label class="field"><span>Library directory (installed games)</span><input bind:value={draft.library_dir} required /></label>
        <label class="field"><span>Prefixes directory (Wine / Proton prefixes)</span><input bind:value={draft.prefixes_dir} required /></label>
        <label class="field"><span>Data directory (state, save backups)</span><input bind:value={draft.data_dir} required /></label>
      </fieldset>

      <fieldset>
        <legend>Compatibility &amp; saves</legend>
        <label class="field"><span>umu-run command</span><input bind:value={draft.umu_run} /></label>
        <label class="field"><span>Default Proton</span>
          <input bind:value={proton} placeholder="GE-Proton" />
          <span class="hint">Used as PROTONPATH for Windows games on Linux.</span>
        </label>
        <label class="field"><span>Ludusavi manifest path</span>
          <input bind:value={ludusavi} placeholder="Optional: path to manifest.yaml" />
        </label>
        <label class="field"><span>Download concurrency</span>
          <input type="number" min="1" max="16" bind:value={draft.download_concurrency} />
        </label>
      </fieldset>

      <div class="actions">
        <button class="btn primary" type="submit" disabled={saving}>{saving ? "Saving…" : "Save & connect"}</button>
        {#if !store.needsSetup()}<button type="button" class="btn ghost" onclick={() => (store.view = "library")}>Back</button>{/if}
      </div>
    </form>
  {/if}
</div>

<style>
  .page { height: 100%; overflow: auto; padding: 32px 40px; }
  header { display: flex; align-items: center; gap: 18px; max-width: 720px; margin: 0 auto 20px; }
  h1 { font-size: 26px; }
  header p { margin: 4px 0 0; }
  form { max-width: 720px; margin: 0 auto; display: grid; gap: 18px; padding-bottom: 40px; }
  fieldset { border: 1px solid var(--line); border-radius: 12px; padding: 16px 18px 18px; display: grid; gap: 14px; background: #0b1424aa; margin: 0; }
  legend { padding: 0 8px; color: var(--accent); font-weight: 600; }
  code { font-size: 11px; }
  .testrow { display: flex; gap: 14px; align-items: center; flex-wrap: wrap; }
  .result { font-size: 13px; }
  .result.ok { color: var(--ok); }
  .result.bad { color: var(--danger); }
  .actions { display: flex; gap: 10px; }
</style>
