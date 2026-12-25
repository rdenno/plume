<script lang="ts">
  import { api, errMsg, openExternal } from "./api";
  import { store } from "./store.svelte";
  import type { Config, ServerInfo } from "./types";
  import logo from "./logo.svg";
  import ThemePicker from "./ThemePicker.svelte";
  import AndroidSettings from "./AndroidSettings.svelte";
  import PrimaryChoice from "./PrimaryChoice.svelte";
  import { prefs } from "./prefs.svelte";
  import { ago } from "./format";
  import type { AppUpdates } from "./types";

  const updateChoices: { id: AppUpdates; title: string; blurb: string }[] = [
    { id: "auto", title: "Automatic", blurb: "Downloads new versions in the background. They install when you quit Plume, while it sits in the tray, or right away with Install & restart." },
    { id: "ask", title: "Ask first", blurb: "Tells you when a new version is out and installs it when you say so." },
    { id: "off", title: "Off", blurb: "Never checks. Check now still works." },
  ];
  let checkingApp = $state(false);

  // Tray mode: start at login is the system's setting, applied right away.
  let autostart = $state<boolean | null>(null);
  let bgStatus = $state("");
  $effect(() => {
    if (store.android) return;
    api.autostartEnabled().then((v) => (autostart = v)).catch(() => (autostart = null));
    api.autoSyncStatus().then((s) => (bgStatus = s)).catch(() => {});
  });
  async function toggleAutostart(on: boolean) {
    try {
      autostart = await api.setAutostart(on);
    } catch (e) {
      store.fail(e);
      autostart = !on;
    }
  }
  async function syncNow() {
    await api.autoSyncNow();
    store.toast("info", "Syncing saves in the background…");
  }
  async function checkApp() {
    checkingApp = true;
    try { await store.checkAppUpdate(); } finally { checkingApp = false; }
  }

  let draft = $state<Config | null>(null);
  let token = $state("");
  let proton = $state("");
  let ludusavi = $state("");
  let primary = $state(prefs.primary);
  let testing = $state(false);
  let saving = $state(false);
  let result = $state<{ ok: boolean; text: string } | null>(null);
  const installedIds = $derived(store.games.filter((g) => g.install).map((g) => g.info.id));
  // Games the server deleted have no artwork to add with; they can still be taken out of Steam.
  const addableIds = $derived(store.games.filter((g) => g.install && !g.removed_from_server).map((g) => g.info.id));
  // A game installed outside Plume whose saves Plume should keep.
  let soTitle = $state("");
  let soAppid = $state("");
  let soAdding = $state(false);

  async function addSaveOnly() {
    const title = soTitle.trim();
    if (!title || soAdding) return;
    const appid = /^\d+$/.test(soAppid.trim()) ? Number(soAppid.trim()) : null;
    soAdding = true;
    if (await store.addSaveOnly(title, appid)) {
      soTitle = "";
      soAppid = "";
      store.view = "library";
    }
    soAdding = false;
  }

  $effect(() => {
    if (!store.needsSetup() && !store.android) void store.loadSteam();
  });

  $effect(() => {
    if (store.config && !draft) {
      draft = { ...store.config };
      // Android's untouched default points at the phone itself; show the field as empty.
      if (store.setupPending) draft.server_url = "";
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

  /** What was saved, as the app has it: the device id is never the form's (Android may have
   *  replaced it after the form opened). */
  async function saved(): Promise<Config> {
    try {
      return await api.getConfig();
    } catch {
      return { ...build(), device_id: store.config?.device_id ?? build().device_id };
    }
  }

  async function save() {
    saving = true;
    if (store.android && primary) prefs.setPrimary(primary);
    try {
      const info = await api.saveConfig(build());
      store.config = await saved();
      // "Play on this device": start downloading what Windows games need right away.
      store.prepareWindowsRuntime();
      result = { ok: true, text: describe(info) };
      store.toast("success", "Settings saved");
      store.view = store.home;
      await store.refresh();
    } catch (e) {
      store.config = await saved();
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

      {#if store.android}
      <fieldset>
        <legend>On this device</legend>
        <PrimaryChoice bind:value={primary} />
      </fieldset>
      <AndroidSettings bind:draft={draft} />
      {:else}
      <fieldset>
        <legend>Storage</legend>
        <label class="field"><span>Library directory (installed games)</span><input bind:value={draft.library_dir} required /></label>
        <label class="field"><span>Prefixes directory (Wine / Proton prefixes)</span><input bind:value={draft.prefixes_dir} required /></label>
        <label class="field"><span>Data directory (state, save backups)</span><input bind:value={draft.data_dir} required /></label>
      </fieldset>
      {/if}

      {#if !store.android}
      <fieldset>
        <legend>Compatibility &amp; saves</legend>
        <label class="field"><span>umu-run command</span><input bind:value={draft.umu_run} /></label>
        <label class="field"><span>Default Proton</span>
          <input bind:value={proton} placeholder="GE-Proton" />
          <span class="hint">Used as PROTONPATH for Windows games on Linux.</span>
        </label>
        <details class="adv">
          <summary>Advanced</summary>
          <label class="field"><span>Local Ludusavi manifest override</span>
            <input bind:value={ludusavi} placeholder="Not needed — the server finds save locations for you" />
            <span class="hint">Save locations are resolved on the server (Ludusavi database) and learned automatically on first play. Only set this to force a local manifest file.</span>
          </label>
        </details>
        <label class="field"><span>Download concurrency</span>
          <input type="number" min="1" max="16" bind:value={draft.download_concurrency} />
        </label>
      </fieldset>
      {/if}

      {#if !store.android && !store.needsSetup()}
      <fieldset>
        <legend>Add a game without its files</legend>
        <p class="muted small flat">Keep the saves of a game installed outside Plume, on Steam for example. It shows in your library with a Sync saves button; nothing is downloaded. The Steam app id helps find where it saves.</p>
        <div class="addrow">
          <input bind:value={soTitle} placeholder="Game title, e.g. Hades II" aria-label="Game title"
            onkeydown={(e) => { if (e.key === "Enter") { e.preventDefault(); void addSaveOnly(); } }} />
          <input class="appid" bind:value={soAppid} inputmode="numeric" placeholder="Steam app id (optional)" aria-label="Steam app id" />
          <button type="button" class="btn" disabled={!soTitle.trim() || soAdding} onclick={addSaveOnly}>{soAdding ? "Adding…" : "Add"}</button>
        </div>
      </fieldset>
      {/if}

      {#if !store.android && !store.needsSetup()}
      <fieldset>
        <legend>Background</legend>
        <label class="check">
          <input type="checkbox" bind:checked={draft.run_in_tray} />
          <span>
            <strong>Keep running in the tray when the window is closed</strong>
            <span class="muted small">Plume stays in the system tray, syncing saves and updating itself. Quit it from the tray icon's menu.</span>
          </span>
        </label>
        {#if autostart !== null}
          <label class="check">
            <input type="checkbox" checked={autostart} onchange={(e) => toggleAutostart(e.currentTarget.checked)} />
            <span>
              <strong>Start Plume when you sign in</strong>
              <span class="muted small">It starts in the tray, without a window. Applies right away.</span>
            </span>
          </label>
        {/if}
        <label class="check">
          <input type="checkbox" bind:checked={draft.auto_sync_saves} />
          <span>
            <strong>Sync saves automatically</strong>
            <span class="muted small">While Plume runs, saves you made outside it (in a game started from Steam, say) go up once their files stop changing. Newer saves come down by themselves only for games without files in Plume, only when the game is not running and this device's saves have not changed. Anything else, such as saves changed on two devices, waits for Sync saves.</span>
          </span>
        </label>
        <div class="row">
          <p class="muted small">{bgStatus || "Not synced in the background yet"}</p>
          <div class="btns"><button type="button" class="btn" onclick={syncNow}>Sync saves now</button></div>
        </div>
      </fieldset>
      {/if}

      {#if !store.android && store.appUpdate}
      {@const u = store.appUpdate}
      <fieldset>
        <legend>Plume updates</legend>
        <div class="choices" role="radiogroup" aria-label="How Plume updates itself">
          {#each updateChoices as c (c.id)}
            <label class="choice" class:on={u.mode === c.id}>
              <input type="radio" name="app_updates" value={c.id} checked={u.mode === c.id} onchange={() => store.setAppUpdates(c.id)} />
              <span><strong>{c.title}</strong><span class="muted small">{c.blurb}</span></span>
            </label>
          {/each}
        </div>
        {#if !u.enabled}
          <p class="muted small">{u.disabled_reason} Get new versions from the <button type="button" class="link" onclick={() => openExternal("https://github.com/rdenno/plume/releases")}>release page</button>.</p>
        {/if}
        <div class="row">
          <p class="muted small">
            Plume {u.current_version}{#if u.last_result} · {u.last_result}{/if}{#if u.phase === "downloading"} · downloading{u.total ? ` ${Math.floor((u.downloaded / u.total) * 100)}%` : "…"}{/if} · checked {ago(u.last_check)}
          </p>
          <div class="btns">
            {#if u.phase === "available" || u.phase === "ready"}
              <button type="button" class="btn primary" onclick={() => store.installAppUpdate()}>{u.install_kind === "manual" || !u.version ? "Download" : "Install & restart"}</button>
            {/if}
            <button type="button" class="btn" disabled={!u.enabled || checkingApp || u.phase === "checking" || u.phase === "downloading" || u.phase === "installing"} onclick={checkApp}>{checkingApp || u.phase === "checking" ? "Checking…" : "Check now"}</button>
          </div>
        </div>
      </fieldset>
      {/if}

      <fieldset>
        <legend>Game updates</legend>
        <label class="check">
          <input type="checkbox" checked={store.autoUpdate} onchange={(e) => prefs.setAutoUpdate(e.currentTarget.checked)} />
          <span>
            <strong>Update installed games automatically</strong>
            <span class="muted small">When the server has a new build of an installed game, Plume downloads only the changed files, one game at a time and never while it is running. Applies on this device right away.</span>
          </span>
        </label>
      </fieldset>

      <fieldset>
        <legend>Linux</legend>
        <label class="check">
          <input type="checkbox" checked={store.showCompat} onchange={(e) => prefs.setShowCompat(e.currentTarget.checked)} />
          <span>
            <strong>Show ProtonDB and Steam Deck ratings</strong>
            <span class="muted small">How well each Windows game runs on Linux, on game and store pages. On by default only on Linux and Steam Deck.</span>
          </span>
        </label>
      </fieldset>

      <fieldset>
        <legend>Remote management</legend>
        <label class="check">
          <input type="checkbox" bind:checked={draft.remote_manage} />
          <span>
            <strong>Allow other devices to manage installs on this one</strong>
            {#if store.android}
              <span class="muted small">Anyone with your server's access token can then install and uninstall games here. Requests run only while Plume is open: Android pauses apps in the background. Installing needs file access, a native Android game still has to be confirmed here, and a remote uninstall leaves an installed app in place.</span>
            {:else}
              <span class="muted small">Anyone with your server's access token can then install and uninstall games here while Plume is running. Uninstalling this way never deletes saves or prefixes.</span>
            {/if}
          </span>
        </label>
      </fieldset>

      {#if !store.android}
      <fieldset>
        <legend>Achievements</legend>
        <label class="check">
          <input type="checkbox" checked={draft.galaxy_stand_in ?? true} onchange={(e) => (draft!.galaxy_stand_in = e.currentTarget.checked)} />
          <span>
            <strong>Capture achievements of GOG builds</strong>
            <span class="muted small">Plume answers the GOG Galaxy SDK inside the game on this computer, without a GOG account. It needs the game's achievement definitions on the server and downloads GOG's Galaxy peer library from GOG's public servers the first time. Steam API emulator setups (<code>steam_settings/</code>) are always picked up.</span>
          </span>
        </label>
      </fieldset>
      {/if}

      <fieldset>
        <legend>Interface</legend>
        <div class="themerow">
          <div>
            <strong>Theme</strong>
            <p class="muted small">Applies immediately, on this device.</p>
          </div>
          <ThemePicker />
        </div>
        {#if !store.android}
        <div class="row">
          <div>
            <strong>Big Picture mode</strong>
            <p class="muted small">Fullscreen, controller-first layout for TVs and the Steam Deck. Toggle any time with F11 or the Select button.</p>
          </div>
          <button type="button" class="btn" onclick={() => store.setBigPicture(true)}>Enter Big Picture</button>
        </div>
        {/if}
      </fieldset>

      {#if !store.android}

      <fieldset>
        <legend>Steam</legend>
        {#if !store.steam}
          <p class="muted small">Checking for Steam…</p>
        {:else if store.steam.steam_root}
          <p class="steamrow">
            <span class="chip ok">Steam found</span>
            <span class="muted small">{store.steam.users.length} user{store.steam.users.length === 1 ? "" : "s"} · <span class="path" title={store.steam.steam_root}>{store.steam.steam_root}</span></span>
          </p>
          {#if store.steam.running}
            <p class="warnbox">Steam is running. Shortcuts only appear after you restart Steam.</p>
          {/if}
        {:else}
          <p class="steamrow"><span class="chip warn">Steam not found</span><span class="muted small">Install Steam (or run it once) to add Plume games as non-Steam shortcuts.</span></p>
        {/if}
        <div class="row">
          <p class="muted small">Adds each installed game as a Steam shortcut with artwork. It launches through Plume (<code>--play</code>), so cloud saves sync even from Gaming Mode.</p>
          <div class="btns">
            <button type="button" class="btn" disabled={!store.steam?.steam_root || !addableIds.length} onclick={() => store.addToSteam(addableIds)}>Add all installed games ({addableIds.length})</button>
            <button type="button" class="btn ghost" disabled={!store.steam?.steam_root || !installedIds.length} onclick={() => store.removeFromSteam(installedIds)}>Remove</button>
          </div>
        </div>
      </fieldset>

      {/if}

      <div class="actions">
        <button class="btn primary" type="submit" disabled={saving}>{saving ? "Saving…" : "Save & connect"}</button>
        {#if !store.needsSetup()}<button type="button" class="btn ghost" onclick={() => (store.view = store.home)}>Back</button>{/if}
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
  fieldset { border: 1px solid var(--line); border-radius: calc(12px * var(--rs)); padding: 16px 18px 18px; display: grid; gap: 14px; background: rgb(var(--well-rgb) / .66666667); margin: 0; }
  legend { padding: 0 8px; color: var(--accent); font-weight: 600; }
  code { font-size: 11px; }
  .testrow { display: flex; gap: 14px; align-items: center; flex-wrap: wrap; }
  .result { font-size: 13px; }
  .result.ok { color: var(--ok); }
  .result.bad { color: var(--danger); }
  .actions { display: flex; gap: 10px; }
  .row { display: flex; gap: 18px; align-items: center; justify-content: space-between; }
  .row p { margin: 4px 0 0; }
  .btns { display: flex; gap: 8px; flex: none; }
  .themerow { display: grid; gap: 10px; }
  .themerow p { margin: 4px 0 0; }
  .small { font-size: 12px; }
  .check { display: flex; gap: 10px; align-items: flex-start; cursor: pointer; }
  .check input { width: auto; margin: 2px 0 0; accent-color: var(--accent); }
  .check span { display: grid; gap: 4px; }
  .steamrow { display: flex; gap: 10px; align-items: center; margin: 0; flex-wrap: wrap; }
  .path { font-family: ui-monospace, monospace; }
  .warnbox { margin: 0; background: var(--warn-bg); border: 1px solid var(--warn-line); color: var(--warn); border-radius: calc(8px * var(--rs)); padding: 8px 12px; font-size: 13px; }
  .adv summary { cursor: pointer; color: var(--muted); margin-bottom: 10px; }
  .flat { margin: 0; }
  .addrow { display: flex; gap: 8px; align-items: center; }
  .addrow .appid { max-width: 200px; }
  .choices { display: grid; gap: 8px; }
  .choice { display: flex; gap: 12px; align-items: flex-start; padding: 10px 12px; cursor: pointer; border: 1px solid var(--line); border-radius: calc(10px * var(--rs)); background: var(--panel); }
  .choice.on { border-color: var(--accent); background: var(--panel-2); }
  .choice input { width: auto; margin: 2px 0 0; accent-color: var(--accent); }
  .choice > span { display: grid; gap: 4px; }
  .link { background: none; border: 0; padding: 0; color: var(--accent); cursor: pointer; font: inherit; }
</style>
