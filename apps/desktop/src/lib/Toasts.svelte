<script lang="ts">
  import { store } from "./store.svelte";
</script>

<div class="toasts" class:console={store.consoleUi} aria-live="polite">
  {#each store.toasts as t (t.id)}
    <div class="toast {t.kind}" role={t.kind === "error" ? "alert" : "status"}>
      <span>{t.text}</span>
      <button aria-label="Dismiss" onclick={() => store.dismiss(t.id)}>×</button>
    </div>
  {/each}
</div>

<style>
  .toasts { position: fixed; right: 16px; bottom: 16px; display: grid; gap: 8px; z-index: 100; max-width: 420px; }
  .toasts.console { bottom: 84px; right: 32px; max-width: 560px; font-size: 18px; }
  .toast { display: flex; gap: 12px; align-items: center; justify-content: space-between; padding: 10px 14px; border-radius: calc(8px * var(--rs)); background: var(--panel-2); border: 1px solid var(--line); box-shadow: 0 8px 24px #0008; animation: in .18s ease-out; word-break: break-word; }
  .toast.error { border-color: var(--danger-line); background: var(--danger-bg); color: var(--danger-text); }
  .toast.success { border-color: var(--ok-line); background: var(--ok-bg); color: var(--ok-text); }
  button { flex: none; display: grid; place-items: center; padding: 0; background: none; border: 0; color: inherit; font-size: 18px; line-height: 1; cursor: pointer; opacity: .7; }
  button:hover { opacity: 1; }
  @keyframes in { from { transform: translateY(8px); opacity: 0; } }
</style>
