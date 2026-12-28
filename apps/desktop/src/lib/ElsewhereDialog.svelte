<script lang="ts">
  /** Asked before Play when the game is open on another device: two copies playing at once
   *  end in clashing saves, and one of them loses its progress. */
  import { store } from "./store.svelte";
  import { when } from "./format";
  import { trapScope } from "./nav";
  import Glyph from "./Glyph.svelte";

  const e = $derived(store.elsewhere!);
  const names = $derived(e.playing.map((p) => p.device_name ?? "another device"));
  const since = $derived(Math.min(...e.playing.map((p) => p.started_at)));
  const long = $derived(Date.now() / 1000 - since > 6 * 3600);
</script>

<div class="backdrop" class:console={store.consoleUi}>
  <div class="modal" role="alertdialog" aria-modal="true" aria-labelledby="et" use:trapScope={{ onBack: () => store.answerElsewhere(false) }}>
    <h2 id="et"><span class="warn" aria-hidden="true">⚠</span> Open on {names.length > 1 ? "other devices" : names[0]}</h2>
    <p>
      <strong>{e.title}</strong> is open on <strong>{names.join(" and ")}</strong> (started {when(since)}).
      Playing here too gives two different saves, and only one can be kept.
      Close it there first.
    </p>
    {#if long}
      <p class="muted">It has been open a long time. If you played elsewhere since, the copy there still has the older progress: close it without playing on.</p>
    {/if}
    <div class="actions">
      <button class="btn" data-autofocus onclick={() => store.answerElsewhere(false)}>Cancel</button>
      <button class="btn primary" onclick={() => store.answerElsewhere(true)}>Play anyway</button>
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
  .modal { width: min(500px, 92vw); background: var(--bg); border: 1px solid var(--warn-line); border-radius: calc(14px * var(--rs)); padding: 24px; box-shadow: 0 20px 60px #000a; }
  h2 { font-size: 18px; display: flex; gap: 8px; align-items: center; }
  .warn { color: var(--warn); }
  p { line-height: 1.5; margin: 12px 0 0; }
  p.muted { font-size: 13px; }
  .actions { display: flex; justify-content: flex-end; gap: 10px; margin-top: 20px; }
  .hints { display: flex; gap: 22px; justify-content: center; margin-top: 18px; color: var(--muted); font-size: 14px; }
  .hints span { display: inline-flex; align-items: center; gap: 8px; }
  .console .modal { width: min(820px, 94vw); padding: 36px 40px; border-radius: calc(24px * var(--rs)); border-width: 2px; }
  .console h2 { font-size: 32px; gap: 14px; }
  .console p { font-size: 21px; margin-top: 18px; }
  .console p.muted { font-size: 17px; }
  .console .actions { margin-top: 30px; }
  .console .btn { padding: 14px 34px; font-size: 20px; border-radius: calc(14px * var(--rs)); transition: transform .12s, box-shadow .12s; }
  .console .btn:focus { border-color: var(--accent); box-shadow: 0 0 0 4px rgb(var(--accent-rgb) / .4), 0 0 28px rgb(var(--accent-rgb) / .53333333); transform: scale(1.06); outline: none; }
  .console .hints { font-size: 17px; margin-top: 24px; }
</style>
