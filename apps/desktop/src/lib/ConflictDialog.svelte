<script lang="ts">
  import { store } from "./store.svelte";
  import { bytes, when, short } from "./format";
  import { trapScope } from "./nav";
  import Glyph from "./Glyph.svelte";

  const c = $derived(store.conflict!.conflict);
  /** Saves other devices made since this one last synced: the local saves don't have them. */
  const since = $derived(c.since_sync ?? []);
  const behind = $derived(since.length > 0);
  const others = $derived([...new Set(since.map((r) => r.device_name ?? "another device"))]);
  const list = (xs: string[]) => (xs.length < 2 ? xs.join("") : `${xs.slice(0, -1).join(", ")} and ${xs[xs.length - 1]}`);
</script>

<div class="backdrop" class:console={store.consoleUi}>
  <div class="modal" role="dialog" aria-modal="true" aria-labelledby="ct" use:trapScope={{ onBack: () => store.answerConflict("cancel") }}>
    <h2 id="ct">Cloud save conflict</h2>
    <p class="lead">
      <strong>{c.title}</strong> has save data on this device and in the cloud that don't match.
      Which would you like to keep?
    </p>
    {#if behind}
      <div class="behind" role="note">
        <strong>The saves on this device are older than they look.</strong>
        This device last synced {c.last_synced_at ? when(c.last_synced_at) : "before the oldest save in the cloud history"}.
        Since then, {list(others)} saved {since.length === 1 ? "once" : `${since.length} times`}, most recently {when(since[0].created_at)}.
        The saves here carry on from before that, so that progress isn't in them, even if they changed later.
        Keep local only if you played more here.
      </div>
    {/if}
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
    <p class="note">The version you don't pick is kept as a backup for 30 days. Earlier cloud saves can also be restored from the game's Cloud saves list.</p>
    <div class="actions">
      <button class="btn ghost" onclick={() => store.answerConflict("cancel")}>Cancel</button>
      <span class="spacer"></span>
      <button class="btn" class:primary={behind} data-autofocus onclick={() => store.answerConflict("use_cloud")}>{behind ? "Use Cloud (recommended)" : "Use Cloud"}</button>
      <button class="btn" class:primary={!behind} onclick={() => store.answerConflict("keep_local")}>Keep Local</button>
    </div>
    {#if store.consoleUi}
      <div class="hints">
        <span><Glyph btn="DPad" size={22} /> Move</span>
        <span><Glyph btn="A" size={22} /> Choose</span>
        <span><Glyph btn="B" size={22} /> Cancel</span>
      </div>
    {/if}
  </div>
</div>

<style>
  .backdrop { position: fixed; inset: 0; background: rgb(var(--scrim-rgb) / .85098039); backdrop-filter: blur(6px); display: grid; place-items: center; z-index: 50; }
  .modal { width: min(680px, 92vw); background: var(--bg); border: 1px solid var(--accent-dim); border-radius: calc(14px * var(--rs)); padding: 24px; box-shadow: 0 20px 60px #000a; }
  h2 { font-size: 20px; }
  .lead { color: var(--muted); margin: 8px 0 18px; }
  .lead strong { color: var(--text); }
  .behind { margin: -6px 0 16px; padding: 12px 14px; border: 1px solid var(--warn-line); border-radius: calc(10px * var(--rs)); background: var(--panel); font-size: 13px; line-height: 1.5; color: var(--muted); }
  .behind strong { color: var(--warn); display: block; margin-bottom: 2px; }
  .cards { display: grid; grid-template-columns: 1fr 1fr; gap: 14px; }
  .card { background: var(--panel); border: 1px solid var(--line); border-radius: calc(10px * var(--rs)); padding: 14px; }
  .card h3 { font-size: 15px; color: var(--accent); margin-bottom: 10px; }
  dl { display: grid; grid-template-columns: auto 1fr; gap: 6px 12px; margin: 0; }
  dt { color: var(--muted); }
  dd { margin: 0; text-align: right; }
  .mono { font-family: ui-monospace, monospace; }
  .note { font-size: 12px; color: var(--muted); margin: 14px 0; }
  .actions { display: flex; gap: 10px; }
  .spacer { flex: 1; }
  .hints { display: flex; gap: 22px; justify-content: center; margin-top: 18px; color: var(--muted); font-size: 14px; }
  .hints span { display: inline-flex; align-items: center; gap: 8px; }

  .console .modal { width: min(1020px, 94vw); padding: 36px 40px; border-radius: calc(24px * var(--rs)); border-width: 2px; }
  .console h2 { font-size: 34px; }
  .console .lead { font-size: 20px; margin-bottom: 24px; }
  .console .cards { gap: 22px; }
  .console .card { padding: 20px 24px; border-radius: calc(16px * var(--rs)); font-size: 18px; }
  .console .card h3 { font-size: 22px; }
  .console dl { gap: 10px 16px; }
  .console .note { font-size: 15px; margin: 20px 0; }
  .console .behind { font-size: 17px; padding: 16px 20px; margin-bottom: 22px; }
  .console .btn { padding: 14px 34px; font-size: 20px; border-radius: calc(14px * var(--rs)); }
  .console .btn:focus { border-color: var(--accent); box-shadow: 0 0 0 4px rgb(var(--accent-rgb) / .4), 0 0 28px rgb(var(--accent-rgb) / .53333333); transform: scale(1.06); outline: none; }
  .console .btn { transition: transform .12s, box-shadow .12s; }
  .console .hints { font-size: 17px; margin-top: 24px; }
</style>
