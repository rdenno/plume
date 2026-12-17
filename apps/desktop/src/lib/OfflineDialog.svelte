<script lang="ts">
  import { onMount } from "svelte";
  import { store } from "./store.svelte";
  let cancelBtn: HTMLButtonElement | undefined = $state();
  onMount(() => cancelBtn?.focus());
</script>

<svelte:window onkeydown={(e) => e.key === "Escape" && store.answerOffline(false)} />
<div class="backdrop">
  <div class="modal" role="alertdialog" aria-modal="true" aria-labelledby="ot">
    <h2 id="ot"><span class="warn" aria-hidden="true">⚠</span> Server unreachable</h2>
    <p>
      Couldn't reach Plume server to verify latest save for <strong>{store.offline?.title}</strong>.
      Launch anyway? <span class="muted">(Risk of offline divergence.)</span>
    </p>
    <div class="actions">
      <button class="btn" bind:this={cancelBtn} onclick={() => store.answerOffline(false)}>Cancel</button>
      <button class="btn primary" onclick={() => store.answerOffline(true)}>Launch Offline</button>
    </div>
  </div>
</div>

<style>
  .backdrop { position: fixed; inset: 0; background: #020617cc; backdrop-filter: blur(4px); display: grid; place-items: center; z-index: 50; }
  .modal { width: min(460px, 92vw); background: var(--bg); border: 1px solid #78350f; border-radius: 14px; padding: 24px; box-shadow: 0 20px 60px #000a; }
  h2 { font-size: 18px; display: flex; gap: 8px; align-items: center; }
  .warn { color: var(--warn); }
  p { line-height: 1.5; margin: 12px 0 20px; }
  .actions { display: flex; justify-content: flex-end; gap: 10px; }
</style>
