<script lang="ts">
  import { onMount } from "svelte";
  import { store } from "./store.svelte";
  import { bytes, when, short } from "./format";

  const c = $derived(store.conflict!.conflict);
  let first: HTMLButtonElement | undefined = $state();
  onMount(() => first?.focus());

  function key(e: KeyboardEvent) {
    if (e.key === "Escape") store.answerConflict("cancel");
  }
</script>

<svelte:window onkeydown={key} />
<div class="backdrop">
  <div class="modal" role="dialog" aria-modal="true" aria-labelledby="ct">
    <h2 id="ct">Cloud save conflict</h2>
    <p class="lead">
      <strong>{c.title}</strong> has save data on this device and in the cloud that don't match.
      Which would you like to keep?
    </p>
    <div class="cards">
      {#each [{ label: "Local save", s: c.local, icon: "💻" }, { label: "Cloud save", s: c.cloud, icon: "☁" }] as side}
        <section class="card">
          <h3><span aria-hidden="true">{side.icon}</span> {side.label}</h3>
          <dl>
            <dt>Device</dt><dd>{side.s.device_name ?? "Unknown device"}</dd>
            <dt>Modified</dt><dd>{when(side.s.modified_at)}</dd>
            <dt>Size</dt><dd>{bytes(side.s.size_bytes)}</dd>
            <dt>Files</dt><dd>{side.s.file_count}</dd>
            <dt>Revision</dt><dd class="mono">{short(side.s.revision)}</dd>
          </dl>
        </section>
      {/each}
    </div>
    <p class="note">The version you don't pick is kept as a backup for 30 days.</p>
    <div class="actions">
      <button class="btn ghost" onclick={() => store.answerConflict("cancel")}>Cancel</button>
      <span class="spacer"></span>
      <button class="btn" bind:this={first} onclick={() => store.answerConflict("use_cloud")}>Use Cloud</button>
      <button class="btn primary" onclick={() => store.answerConflict("keep_local")}>Keep Local</button>
    </div>
  </div>
</div>

<style>
  .backdrop { position: fixed; inset: 0; background: #020617cc; backdrop-filter: blur(4px); display: grid; place-items: center; z-index: 50; }
  .modal { width: min(680px, 92vw); background: var(--bg); border: 1px solid var(--accent-dim); border-radius: 14px; padding: 24px; box-shadow: 0 20px 60px #000a; }
  h2 { font-size: 20px; }
  .lead { color: var(--muted); margin: 8px 0 18px; }
  .lead strong { color: var(--text); }
  .cards { display: grid; grid-template-columns: 1fr 1fr; gap: 14px; }
  .card { background: var(--panel); border: 1px solid var(--line); border-radius: 10px; padding: 14px; }
  .card h3 { font-size: 15px; color: var(--accent); margin-bottom: 10px; }
  dl { display: grid; grid-template-columns: auto 1fr; gap: 6px 12px; margin: 0; }
  dt { color: var(--muted); }
  dd { margin: 0; text-align: right; }
  .mono { font-family: ui-monospace, monospace; }
  .note { font-size: 12px; color: var(--muted); margin: 14px 0; }
  .actions { display: flex; gap: 10px; }
  .spacer { flex: 1; }
</style>
