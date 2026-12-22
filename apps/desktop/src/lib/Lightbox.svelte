<script lang="ts">
  import { trapScope } from "./nav";
  import { backLayer } from "./back";
  import type { Action } from "./nav";

  type Media = { kind: "image"; src: string } | { kind: "video"; src: string; poster?: string | null };
  let { items, index = $bindable(0), onclose }: { items: Media[]; index: number; onclose: () => void } = $props();
  const cur = $derived(items[index]);
  const step = (d: number) => (index = (index + d + items.length) % items.length);
  function onAction(a: Action): boolean {
    if (a === "left") { step(-1); return true; }
    if (a === "right") { step(1); return true; }
    if (a === "lb") { step(-1); return true; }
    if (a === "rb") { step(1); return true; }
    return false;
  }
  $effect(() => backLayer(() => onclose(), 4));
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="lb" tabindex="-1" role="dialog" aria-modal="true" aria-label="Media viewer" use:trapScope={{ onBack: onclose, onAction }} onclick={(e) => { if (e.target === e.currentTarget) onclose(); }}>
  <button class="x" data-autofocus onclick={onclose} aria-label="Close">✕</button>
  {#if items.length > 1}
    <button class="a l" onclick={() => step(-1)} aria-label="Previous">‹</button>
    <button class="a r" onclick={() => step(1)} aria-label="Next">›</button>
  {/if}
  <figure>
    {#if cur?.kind === "video"}
      <!-- svelte-ignore a11y_media_has_caption -->
      <video src={cur.src} poster={cur.poster ?? undefined} controls autoplay></video>
    {:else if cur}
      <img src={cur.src} alt="Screenshot {index + 1} of {items.length}" />
    {/if}
    <figcaption>{index + 1} / {items.length}</figcaption>
  </figure>
</div>

<style>
  .lb { position: fixed; inset: 0; z-index: 60; background: rgb(var(--lightbox-rgb) / .90196078); backdrop-filter: blur(8px); display: grid; place-items: center; animation: f .15s; }
  @keyframes f { from { opacity: 0; } }
  figure { margin: 0; display: grid; gap: 10px; justify-items: center; max-width: 92vw; }
  img, video { max-width: 90vw; max-height: 82vh; border-radius: calc(10px * var(--rs)); box-shadow: 0 30px 80px #000; background: #000; }
  figcaption { color: var(--muted); font-size: 13px; }
  .x { position: absolute; top: 18px; right: 22px; width: 40px; height: 40px; border-radius: 50%; border: 1px solid var(--line); background: var(--bg); color: var(--text); font-size: 16px; cursor: pointer; }
  .a { position: absolute; top: 50%; transform: translateY(-50%); width: 48px; height: 88px; border: 1px solid var(--line); background: rgb(var(--bg-rgb) / .8); color: var(--text); font-size: 34px; cursor: pointer; border-radius: calc(12px * var(--rs)); }
  .a.l { left: 18px; } .a.r { right: 18px; }
  .x:focus-visible, .a:focus-visible { outline: 2px solid var(--accent); }
</style>
