<script lang="ts">
  import { store } from "./store.svelte";
  import { trapScope } from "./nav";
  import Glyph from "./Glyph.svelte";
</script>

<div class="backdrop" class:console={store.consoleUi}>
  <div class="modal" role="alertdialog" aria-modal="true" aria-labelledby="ot" use:trapScope={{ onBack: () => store.answerOffline(false) }}>
    <h2 id="ot"><span class="warn" aria-hidden="true">⚠</span> Server unreachable</h2>
    <p>
      Couldn't reach Plume server to verify latest save for <strong>{store.offline?.title}</strong>.
      Launch anyway? <span class="muted">(Risk of offline divergence.)</span>
    </p>
    <div class="actions">
      <button class="btn" data-autofocus onclick={() => store.answerOffline(false)}>Cancel</button>
      <button class="btn primary" onclick={() => store.answerOffline(true)}>Launch Offline</button>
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
  .modal { width: min(460px, 92vw); background: var(--bg); border: 1px solid var(--warn-line); border-radius: calc(14px * var(--rs)); padding: 24px; box-shadow: 0 20px 60px #000a; }
  h2 { font-size: 18px; display: flex; gap: 8px; align-items: center; }
  .warn { color: var(--warn); }
  p { line-height: 1.5; margin: 12px 0 20px; }
  .actions { display: flex; justify-content: flex-end; gap: 10px; }
  .hints { display: flex; gap: 22px; justify-content: center; margin-top: 18px; color: var(--muted); font-size: 14px; }
  .hints span { display: inline-flex; align-items: center; gap: 8px; }
  .console .modal { width: min(820px, 94vw); padding: 36px 40px; border-radius: calc(24px * var(--rs)); border-width: 2px; }
  .console h2 { font-size: 32px; gap: 14px; }
  .console p { font-size: 21px; margin: 18px 0 30px; }
  .console .btn { padding: 14px 34px; font-size: 20px; border-radius: calc(14px * var(--rs)); transition: transform .12s, box-shadow .12s; }
  .console .btn:focus { border-color: var(--accent); box-shadow: 0 0 0 4px rgb(var(--accent-rgb) / .4), 0 0 28px rgb(var(--accent-rgb) / .53333333); transform: scale(1.06); outline: none; }
  .console .hints { font-size: 17px; margin-top: 24px; }
</style>
