<script lang="ts">
  import { onMount } from "svelte";
  import { api, openExternal } from "./api";
  import { bytes } from "./format";
  import { store } from "./store.svelte";
  import { windows } from "./winsupport.svelte";
  import type { WindowsStageState } from "./types";

  /** `compact` is the offer on a game's page; otherwise the whole Settings section. */
  let { compact = false }: { compact?: boolean } = $props();

  const status = $derived(windows.status);
  const job = $derived(windows.job);
  const partial = $derived(status?.components.some((c) => c.downloaded_bytes > 0) ?? false);
  const installLabel = $derived(
    status?.update_available ? "Update" : partial ? "Resume install" : "Install Windows support",
  );
  const onDisk = $derived(status?.components.reduce((n, c) => n + c.unpacked_bytes, 0) ?? 0);
  const percent = $derived.by(() => {
    const p = windows.progress;
    return p && p.total ? Math.min(100, Math.round((p.done / p.total) * 100)) : 0;
  });
  const mark: Record<WindowsStageState, string> = {
    running: "…", passed: "✓", warning: "!", failed: "✕", skipped: "–",
  };
  let confirmRemove = $state(false);
  let copied = $state(false);

  async function share() {
    try {
      await api.windowsShareLog();
    } catch (e) {
      store.fail(e);
    }
  }

  async function copy() {
    try {
      await navigator.clipboard.writeText(windows.status?.report ?? "");
      copied = true;
      setTimeout(() => (copied = false), 2000);
    } catch (e) {
      store.fail(e);
    }
  }

  onMount(() => void windows.refresh());
</script>

{#snippet progressBar()}
  {#if job === "install"}
    <div class="progress" role="status">
      <div class="bar" role="progressbar" aria-valuenow={percent} aria-valuemin="0" aria-valuemax="100"><span style:width="{percent}%"></span></div>
      <p class="hint">
        {#if windows.progress}
          {windows.progress.phase === "download" ? "Downloading" : "Unpacking"} {windows.progress.name}:
          {windows.progress.phase === "download" ? `${bytes(windows.progress.done)} of ${bytes(windows.progress.total)}` : `${percent}%`}
        {:else}Starting…{/if}
        · Keep Plume open.
      </p>
      <button type="button" class="btn" onclick={() => windows.cancel()}>Cancel</button>
    </div>
  {/if}
{/snippet}

{#snippet body()}
  {#if !status}
    <p class="hint">Checking…</p>
  {:else if !status.supported}
    <p class="hint">Only the ARM64 build of Plume can run Windows programs.</p>
  {:else}
    {#if !compact}
      <p class="note">
        Downloads Proton and FEXCore to this device so that Plume can run Windows programs itself.
        This first step installs them and tests that programs run.
        <strong>Plume cannot launch games with it yet</strong>: there is no picture, sound or controls,
        so Play still opens the app chosen above.
      </p>
    {/if}
    <p class="state">
      {#if status.installed}<span class="chip ok">Installed</span> about {bytes(onDisk)} on this device
      {:else}
        <span class="chip" class:warn={status.update_available}>{status.update_available ? "Update available" : "Not installed"}</span>
        {bytes(status.download_bytes)} download · needs {bytes(status.required_bytes)} free{#if status.free_bytes != null}, you have {bytes(status.free_bytes)}{/if}
      {/if}
    </p>
    {@render progressBar()}
    {#if !job || job === "test" || job === "remove"}
      <div class="btns">
        {#if !status.installed}
          <button type="button" class="btn primary" disabled={!!job} onclick={() => windows.install()}>{installLabel}</button>
        {/if}
        {#if !compact}
          {#if status.installed}
            <button type="button" class="btn primary" disabled={!!job} onclick={() => windows.test()}>{job === "test" ? "Testing…" : "Run self test"}</button>
          {/if}
          {#if job === "test"}<button type="button" class="btn" onclick={() => windows.cancel()}>Cancel</button>{/if}
          {#if status.present}
            {#if confirmRemove}
              <button type="button" class="btn danger" disabled={!!job} onclick={() => { confirmRemove = false; void windows.remove(); }}>Remove it</button>
              <button type="button" class="btn ghost" onclick={() => (confirmRemove = false)}>Keep</button>
            {:else}
              <button type="button" class="btn ghost" disabled={!!job} onclick={() => (confirmRemove = true)}>{job === "remove" ? "Removing…" : "Remove"}</button>
            {/if}
          {/if}
        {:else if status.installed}
          <button type="button" class="btn" onclick={() => (store.view = "settings")}>Self test in Settings</button>
        {/if}
      </div>
    {/if}
    {#if windows.message && (!compact || !windows.message.ok)}<p class="result" class:ok={windows.message.ok} class:bad={!windows.message.ok} role="status">{windows.message.text}</p>{/if}

    {#if !compact}
      {#if job === "test"}<p class="hint">The first run sets up Windows and can take a few minutes. Keep Plume open.</p>{/if}
      {#if windows.stages.length}
        <ol class="stages">
          {#each windows.stages as s (s.id)}
            <li class={s.state}>
              <span class="mark" aria-label={s.state}>{mark[s.state]}</span>
              <span>{s.title}{#if s.detail && s.state !== "passed"}<span class="hint">{s.detail}</span>{/if}</span>
              <span class="hint secs">{s.state === "running" ? "" : `${s.seconds.toFixed(1)} s`}</span>
            </li>
          {/each}
        </ol>
      {/if}
      {#if status.report && !job}
        <div class="btns">
          <button type="button" class="btn" onclick={share}>Share log</button>
          <button type="button" class="btn ghost" onclick={copy}>{copied ? "Copied" : "Copy log"}</button>
        </div>
        <details>
          <summary>Last self test log</summary>
          <pre>{status.report}</pre>
        </details>
      {/if}
      <details>
        <summary>What gets downloaded</summary>
        <ul class="parts">
          {#each status.components as c (c.id)}
            <li>
              <strong>{c.name}</strong> {c.version} · {bytes(c.download_bytes)}
              <span class="hint">Licence: {c.license}</span>
              <span class="hint">From <code>{new URL(c.url).host}</code>, checked against a fixed checksum ·
                <button type="button" class="link" onclick={() => openExternal(c.source)}>source</button></span>
            </li>
          {/each}
        </ul>
      </details>
    {/if}
  {/if}
{/snippet}

{#if compact}
  {#if status?.supported && (!status.installed || job === "install")}
    <section class="offer">
      <h3>Windows support</h3>
      <p class="hint">A Windows game. Plume can download what it takes to run Windows programs, to test it on this device. It cannot launch games with it yet.</p>
      {@render body()}
    </section>
  {/if}
{:else}
  <fieldset>
    <legend>Windows support (experimental)</legend>
    {@render body()}
  </fieldset>
{/if}

<style>
  fieldset { border: 1px solid var(--line); border-radius: calc(12px * var(--rs)); padding: 16px 18px 18px; display: grid; gap: 12px; margin: 0; min-width: 0; }
  legend { padding: 0 8px; color: var(--accent); font-weight: 600; }
  .offer { border: 1px solid var(--line); border-radius: calc(10px * var(--rs)); background: var(--panel-2); padding: 12px 14px; display: grid; gap: 8px; margin: 0 0 12px; }
  .offer h3 { margin: 0; }
  p { margin: 0; }
  .hint { color: var(--muted); font-size: 12px; }
  .note, .state { font-size: 13px; }
  .state { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
  .btns { display: flex; flex-wrap: wrap; gap: 8px; }
  .progress { display: grid; gap: 8px; justify-items: start; }
  .bar { width: 100%; height: 6px; background: var(--bg-deep); border-radius: calc(3px * var(--rs)); overflow: hidden; }
  .bar span { display: block; height: 100%; background: var(--accent); }
  .result { font-size: 13px; }
  .result.ok { color: var(--ok); }
  .result.bad { color: var(--danger); }
  .stages { list-style: none; margin: 0; padding: 0; display: grid; gap: 6px; font-size: 13px; }
  .stages li { display: grid; grid-template-columns: 18px minmax(0, 1fr) auto; gap: 8px; }
  .stages .hint { display: block; overflow-wrap: anywhere; }
  .passed .mark { color: var(--ok); }
  .warning .mark { color: var(--warn); }
  .failed .mark { color: var(--danger); }
  .skipped { opacity: .6; }
  pre { max-height: 320px; overflow: auto; font-size: 11px; background: var(--bg-deep); padding: 10px; border-radius: calc(6px * var(--rs)); user-select: text; }
  summary { cursor: pointer; font-size: 13px; color: var(--accent); }
  .parts { padding-left: 18px; font-size: 13px; display: grid; gap: 8px; }
  .parts .hint { display: block; overflow-wrap: anywhere; }
  .link { background: none; border: 0; padding: 0; color: var(--accent); text-decoration: underline; font: inherit; cursor: pointer; }
</style>
