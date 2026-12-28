<script lang="ts">
  import { onMount } from "svelte";
  import { discover, releaseLabel, show, storeName } from "./discover-state.svelte";
  import type { DiscoverItem } from "./types";
  import RImg from "./RImg.svelte";
  import { theme } from "./theme.svelte";
  import { ambient } from "./ambient-state.svelte";

  let { items: raw, interval = 7000 }: { items: DiscoverItem[]; interval?: number } = $props();
  const items = $derived(raw.map((i) => show(i)));
  let i = $state(0);
  let hover = $state(false);
  let focus = $state(false);
  const paused = $derived(hover || focus);
  const cur = $derived(items[i] ?? items[0]);

  const go = (n: number) => (i = (n + items.length) % items.length);

  onMount(() => {
    const t = setInterval(() => { if (!paused && !document.hidden && items.length > 1) go(i + 1); }, interval);
    return () => clearInterval(t);
  });
  $effect(() => { if (i >= items.length) i = 0; });
  $effect(() => {
    if (theme.graphite && cur) ambient.src = cur.hero_url ?? cur.header_url ?? cur.cover_url ?? null;
  });
</script>

{#if cur}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="spot" role="region" aria-roledescription="carousel" aria-label="Spotlight"
    onmouseenter={() => (hover = true)} onmouseleave={() => (hover = false)}
    onfocusin={() => (focus = true)} onfocusout={() => (focus = false)}>
    {#each items as it, n (it.key)}
      <div class="slide" class:on={n === i} aria-hidden={n !== i} inert={n !== i}>
        <div class="bg"><RImg src={it.hero_url} fallback={[it.header_url, it.cover_url]} alt="" pos="70% 30%" eager={n < 2} /></div>
        <div class="shade"></div>
        <div class="sinfo">
          <div class="chips">
            {#if it.coming_soon}<span class="chip info">Coming soon</span>{/if}
            {#if it.owned_game_id}<span class="chip info">✓ In library</span>{/if}
            {#if discover.wishlistId(it) != null}<span class="chip warn">♥ On wishlist</span>{/if}
          </div>
          <h2>{it.title}</h2>
          <p class="meta">
            {#if it.genres?.length}<span>{it.genres.slice(0, 3).join(" · ")}</span>{/if}
            {#if releaseLabel(it)}<span>{releaseLabel(it)}</span>{/if}
            {#if it.rating != null}<span>★ {Math.round(it.rating)}</span>{/if}
            {#if it.stores?.[0]}<span>{storeName(it.stores[0].store)}</span>{/if}
          </p>
          <div class="buy">
            <button class="btn primary" onclick={() => discover.openItem(it)}>View store page</button>
            <button class="btn" onclick={() => discover.toggleWishlist(it)} aria-pressed={discover.wishlistId(it) != null}>
              {discover.wishlistId(it) != null ? "✓ On wishlist" : "♥ Add to wishlist"}
            </button>
          </div>
        </div>
      </div>
    {/each}

    {#if items.length > 1}
      <button class="nav l" onclick={() => go(i - 1)} aria-label="Previous">‹</button>
      <button class="nav r" onclick={() => go(i + 1)} aria-label="Next">›</button>
      <div class="dots" role="tablist" aria-label="Spotlight pages">
        {#each items as it, n (it.key)}
          <button role="tab" class:on={n === i} aria-selected={n === i} aria-label={it.title} onclick={() => (i = n)}>
            {#if n === i && !paused}<span class="prog" style:animation-duration="{interval}ms"></span>{/if}
          </button>
        {/each}
      </div>
    {/if}
  </div>
{/if}

<style>
  .spot { position: relative; height: 380px; margin: 20px 28px 8px; border-radius: calc(18px * var(--rs)); overflow: hidden; border: 1px solid var(--line); background: var(--bg); box-shadow: 0 18px 50px #000a; }
  .slide { position: absolute; inset: 0; opacity: 0; transition: opacity .6s ease; pointer-events: none; }
  .slide.on { opacity: 1; pointer-events: auto; }
  .bg { position: absolute; inset: 0; transform: scale(1.04); transition: transform 8s ease-out; }
  .slide.on .bg { transform: scale(1); }
  .shade { position: absolute; inset: 0; background: linear-gradient(90deg, var(--bg-deep) 0%, rgb(var(--deep-rgb) / .93333333) 24%, rgb(var(--deep-rgb) / .53333333) 52%, rgb(var(--deep-rgb) / .0627451) 78%), linear-gradient(to top, rgb(var(--deep-rgb) / .8) 0%, transparent 42%); }
  .sinfo { position: absolute; left: 36px; bottom: 46px; max-width: 520px; display: grid; gap: 12px; }
  .chips { display: flex; gap: 6px; min-height: 22px; }
  h2 { font-size: 40px; line-height: 1.05; letter-spacing: -.015em; text-shadow: 0 4px 24px #000; font-weight: 800; display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
  .meta { margin: 0; display: flex; gap: 6px 12px; flex-wrap: wrap; color: var(--text-mid); font-size: 13.5px; }
  .meta span + span::before { content: "·"; margin-right: 12px; color: var(--muted); }
  .buy { display: flex; gap: 10px; align-items: center; margin-top: 4px; flex-wrap: wrap; }
  .nav { position: absolute; top: 50%; transform: translateY(-50%); width: 40px; height: 72px; border: 1px solid #ffffff1a; background: rgb(var(--deep-rgb) / .70196078); color: var(--text); font-size: 28px; cursor: pointer; opacity: 0; transition: opacity .15s; z-index: 4; }
  .spot:hover .nav, .nav:focus-visible { opacity: 1; }
  .nav.l { left: 0; border-radius: 0 calc(12px * var(--rs)) calc(12px * var(--rs)) 0; border-left: 0; }
  .nav.r { right: 0; border-radius: calc(12px * var(--rs)) 0 0 calc(12px * var(--rs)); border-right: 0; }
  .dots { position: absolute; right: 24px; bottom: 18px; display: flex; gap: 8px; z-index: 4; }
  .dots button { width: 26px; height: 6px; border-radius: var(--r-pill); border: 0; background: #ffffff33; cursor: pointer; padding: 0; overflow: hidden; position: relative; }
  .dots button.on { background: #ffffff55; }
  .dots button:hover { background: #ffffff88; }
  .prog { position: absolute; inset: 0; background: var(--accent); transform-origin: left; animation: fill linear forwards; }
  .dots button.on:has(.prog) { background: #ffffff33; }
  .dots button.on:not(:has(.prog)) { background: var(--accent); }
  @keyframes fill { from { transform: scaleX(0); } to { transform: scaleX(1); } }
</style>
