<script lang="ts">
  import { untrack } from "svelte";
  import { ambient } from "./ambient-state.svelte";

  // Crossfade: every change gets a fresh layer that fades in once its image has loaded; the
  // layers underneath stay until it is fully opaque, so switching (or switching back) never
  // cuts. A new layer always gets a new key, so returning to an earlier image fades it in again.
  type Layer = { key: number; src: string; loaded: boolean; full: boolean };
  let layers = $state<Layer[]>([]);
  let next = 0;

  $effect(() => {
    const src = ambient.src;
    untrack(() => {
      if (!src || layers[layers.length - 1]?.src === src) return;
      // Rapid hovering: keep the topmost fully shown layer and at most two still fading in.
      let base = layers.length - 1;
      while (base >= 0 && !layers[base].full) base--;
      const fading = layers.slice(base + 1).slice(-2);
      layers = [...(base >= 0 ? [layers[base]] : []), ...fading, { key: next++, src, loaded: false, full: false }];
    });
  });

  function onload(l: Layer, img: HTMLImageElement) {
    // Next frame, so the opacity transition always has a starting point (cached images).
    requestAnimationFrame(() => {
      l.loaded = true;
      // `transitionend` does not fire for a (near) zero duration and can be missed: also settle
      // the layer once its fade must be over, so covered layers never pile up.
      const secs = parseFloat(getComputedStyle(img).transitionDuration) || 0;
      setTimeout(() => settle(l), secs * 1000 + 150);
    });
  }
  function onshown(l: Layer, e: TransitionEvent) {
    if (e.propertyName === "opacity" && l.loaded) settle(l);
  }
  function settle(l: Layer) {
    const i = layers.indexOf(l);
    if (i < 0 || l.full) return;
    l.full = true;
    if (i > 0) layers = layers.slice(i);
  }
</script>

<div class="ambient" aria-hidden="true">
  {#each layers as l (l.key)}
    <img src={l.src} alt="" draggable="false" class:ready={l.loaded} onload={(e) => onload(l, e.currentTarget as HTMLImageElement)}
      onerror={() => (layers = layers.filter((x) => x !== l))} ontransitionend={(e) => onshown(l, e)} />
  {/each}
  <div class="ambient-shade"></div>
</div>
