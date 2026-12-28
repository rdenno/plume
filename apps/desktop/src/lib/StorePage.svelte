<script lang="ts">
  import CompatChips from "./CompatChips.svelte";
  import { store } from "./store.svelte";
  import { discover, librarySummary, releaseLabel, show, storeName } from "./discover-state.svelte";
  import { openExternal } from "./api";
  import { platformLabel } from "./icons";
  import type { DiscoverItem } from "./types";
  import RImg from "./RImg.svelte";
  import Poster from "./Poster.svelte";
  import Shelf from "./Shelf.svelte";
  import FeedbackMenu from "./FeedbackMenu.svelte";
  import StoreCard from "./StoreCard.svelte";
  import Lightbox from "./Lightbox.svelte";
  import { theme } from "./theme.svelte";
  import { bytes, sizeLabel, sizeTitle } from "./format";
  import { ambient } from "./ambient-state.svelte";

  const route = $derived(discover.route.page === "item" ? discover.route : null);
  const d = $derived(discover.detail);
  const item = $derived<DiscoverItem | null>(show(d?.item ?? route?.hint ?? null));
  const wid = $derived(item ? discover.wishlistId(item) : null);
  const shots = $derived(d?.screenshots ?? []);
  const videos = $derived(d?.videos ?? []);
  const paras = $derived((librarySummary(item) ?? d?.description ?? "").split(/\n{2,}/).map((p) => p.trim()).filter(Boolean));
  let lb = $state<number | null>(null);
  let expanded = $state(false);
  type Media = { kind: "image"; src: string } | { kind: "video"; src: string; poster?: string | null };
  const media = $derived<Media[]>(shots.map((src) => ({ kind: "image" as const, src })));
  let vlb = $state<Media[] | null>(null);
  let vidx = $state(0);

  $effect(() => { void route?.key; expanded = false; lb = null; });
  $effect(() => {
    if (theme.graphite && item) ambient.src = item.hero_url ?? item.header_url ?? item.cover_url ?? null;
  });

  function tagBrowse(t: string) {
    const c = discover.categories.find((x) => x.name.toLowerCase() === t.toLowerCase());
    discover.openBrowse(c ? { category: c.id } : { q: t });
  }
  function playVideo(v: { url: string | null; page_url: string | null; thumbnail: string | null }) {
    if (v.url) { vlb = [{ kind: "video", src: v.url, poster: v.thumbnail }]; vidx = 0; }
    else if (v.page_url) void openExternal(v.page_url);
  }
</script>

<div class="page">
  {#if discover.detailError && !d}
    <div class="state">
      <h2>Couldn't load this page</h2>
      <p class="muted">{discover.detailError}</p>
      <div class="row">
        <button class="btn primary" onclick={() => route && discover.loadItem(route.key, true)}>Try again</button>
        <button class="btn" onclick={() => discover.back()}>Go back</button>
      </div>
    </div>
  {:else if item}
    <section class="hero">
      <div class="bg"><RImg src={item.hero_url} fallback={[item.header_url, item.cover_url]} alt="" pos="60% 20%" eager /></div>
      <div class="shade"></div>
      <div class="hrow">
        <div class="cover"><Poster cover={item.cover_url} header={item.header_url} eager /></div>
        <div class="titles">
          <div class="chips">
            {#if item.owned_game_id}<span class="chip info">✓ In your library</span>{/if}
            {#if wid != null}<span class="chip warn">♥ On wishlist</span>{/if}
            {#if item.coming_soon}<span class="chip info">Coming soon</span>{/if}
            {#if d?.linux_compat && store.showCompat}<CompatChips c={d.linux_compat} />{/if}
          </div>
          <h1>{item.title}</h1>
          <p class="meta">
            {#if releaseLabel(item)}<span>{releaseLabel(item)}</span>{/if}
            {#if d?.developers?.length}<span>{d.developers.join(", ")}</span>{/if}
            {#if item.genres?.length}<span>{item.genres.slice(0, 4).join(" · ")}</span>{/if}
            {#if item.size}<span title={sizeTitle(item.size)}>{sizeLabel(item.size)}</span>{/if}
            {#if item.rating != null}<span>★ {Math.round(item.rating)} / 100</span>{/if}
          </p>
          <div class="buy">
            {#if item.owned_game_id}
              <button class="btn primary" onclick={() => discover.openOwned(item.owned_game_id!)}>View in library</button>
            {/if}
            {#if !item.owned_game_id || wid != null}
            <button class="btn" class:primary={!item.owned_game_id} onclick={() => discover.toggleWishlist(item)} aria-pressed={wid != null}>
              {wid != null ? "✓ On wishlist" : "♥ Add to wishlist"}
            </button>
            {/if}
            {#if !item.owned_game_id}<FeedbackMenu {item} variant="button" />{/if}
          </div>
        </div>
      </div>
    </section>

    <div class="body">
      <div class="col">
        {#if discover.detailLoading && !d}
          <div class="sk gal"></div>
          <div class="sk line"></div><div class="sk line"></div><div class="sk line short"></div>
        {:else}
          {#if shots.length || videos.length}
            <div class="gallery">
              {#if shots.length}
                <button class="big" onclick={() => (lb = 0)} aria-label="Open screenshot 1"><RImg src={shots[0]} alt="Screenshot" eager /></button>
                <div class="thumbs" style:grid-template-rows="repeat({Math.min(4, shots.length - 1) + (shots.length > 5 ? 1 : 0) || 1}, minmax(0, 1fr))">
                  {#each shots.slice(1, 5) as s, i}
                    <button onclick={() => (lb = i + 1)} aria-label="Open screenshot {i + 2}"><RImg src={s} alt="" /></button>
                  {/each}
                  {#if shots.length > 5}<button class="morebtn" onclick={() => (lb = 5)}>+{shots.length - 5}</button>{/if}
                </div>
              {/if}
            </div>
          {/if}
          {#if videos.length}
            <h3>Videos</h3>
            <div class="vids">
              {#each videos as v}
                <button class="vid" onclick={() => playVideo(v)} aria-label={v.url ? "Play video" : "Open video in browser"}>
                  <RImg src={v.thumbnail} alt="" />
                  <span class="play">▶</span>
                  {#if !v.url}<span class="ext">↗ opens in browser</span>{/if}
                </button>
              {/each}
            </div>
          {/if}
          <h3>About</h3>
          {#if paras.length}
            <div class="desc" class:clamp={!expanded && paras.join("").length > 700}>
              {#each paras as p}<p>{p}</p>{/each}
            </div>
            {#if paras.join("").length > 700}
              <button class="link" onclick={() => (expanded = !expanded)}>{expanded ? "Show less" : "Read more"}</button>
            {/if}
          {:else}
            <p class="muted">No description available.</p>
          {/if}
        {/if}
      </div>

      <aside>
        <dl class="facts">
          {#if releaseLabel(item)}<dt>{item.coming_soon ? "Release" : "Released"}</dt><dd>{releaseLabel(item)}</dd>{/if}
          {#if d?.developers?.length}<dt>Developer</dt><dd>{d.developers.join(", ")}</dd>{/if}
          {#if d?.publishers?.length}<dt>Publisher</dt><dd>{d.publishers.join(", ")}</dd>{/if}
          {#if item.platforms?.length}<dt>Platforms</dt><dd>{item.platforms.map((p) => platformLabel[p] ?? p).join(", ")}</dd>{/if}
          {#if item.size}<dt>Size</dt><dd title={sizeTitle(item.size)}>{sizeLabel(item.size)}{#if item.size.dlc_bytes}<br /><span class="muted">DLC: {bytes(item.size.dlc_bytes)} more</span>{/if}</dd>{/if}
          {#if item.rating != null}<dt>Rating</dt><dd>{Math.round(item.rating)} / 100</dd>{/if}
          {#if item.genres?.length}<dt>Genres</dt><dd>{item.genres.join(", ")}</dd>{/if}
        </dl>
        {#if item.stores?.length}
          <h3>Store pages</h3>
          <div class="refs">{#each item.stores as s (s.url)}<a href={s.url} onclick={(e) => { e.preventDefault(); void openExternal(s.url); }}>{storeName(s.store)} ↗</a>{/each}</div>
        {/if}
        {#if d?.features?.length}
          <h3>Features</h3>
          <div class="tags">{#each d.features as f}<span class="chip">{f}</span>{/each}</div>
        {/if}
        {#if d?.tags?.length}
          <h3>Tags</h3>
          <div class="tags">{#each d.tags as t}<button class="chip tagbtn" onclick={() => tagBrowse(t)}>{t}</button>{/each}</div>
        {/if}
      </aside>
    </div>

    {#if d?.similar?.length}
      <div class="similar">
        <Shelf title="More like this">
          {#each d.similar as s (s.key)}<StoreCard item={s} />{/each}
        </Shelf>
      </div>
    {/if}
  {:else}
    <div class="skel-hero sk"></div>
  {/if}
</div>

{#if lb != null && media.length}<Lightbox items={media} bind:index={lb} onclose={() => (lb = null)} />{/if}
{#if vlb}<Lightbox items={vlb} bind:index={vidx} onclose={() => (vlb = null)} />{/if}

<style>
  .hero { position: relative; padding: 32px 28px 26px; min-height: 270px; display: flex; align-items: flex-end; overflow: hidden; border-bottom: 1px solid var(--line); }
  .bg { position: absolute; inset: -10px; filter: blur(2px) brightness(.7) saturate(1.15); }
  .shade { position: absolute; inset: 0; background: linear-gradient(90deg, rgb(var(--bg-rgb) / .94901961) 0%, rgb(var(--bg-rgb) / .66666667) 50%, rgb(var(--bg-rgb) / .26666667) 100%), linear-gradient(to top, var(--bg) 0%, transparent 60%); }
  .hrow { position: relative; display: flex; gap: 26px; align-items: flex-end; width: 100%; }
  .cover { width: 176px; aspect-ratio: 342 / 482; flex: none; border-radius: calc(12px * var(--rs)); overflow: hidden; border: 1px solid rgb(var(--accent-rgb) / .33333333); box-shadow: 0 18px 44px #000c; }
  .titles { display: grid; gap: 10px; min-width: 0; }
  .chips { display: flex; gap: 6px; min-height: 22px; flex-wrap: wrap; }
  h1 { font-size: 34px; line-height: 1.1; letter-spacing: -.01em; text-shadow: 0 3px 18px #000; font-weight: 800; }
  .meta { margin: 0; display: flex; gap: 4px 12px; flex-wrap: wrap; color: var(--text-mid); font-size: 13.5px; }
  .meta span + span::before { content: "·"; margin-right: 12px; color: var(--muted); }
  .buy { display: flex; gap: 10px; align-items: center; flex-wrap: wrap; margin-top: 6px; }
  .body { display: grid; grid-template-columns: minmax(0, 1fr) 300px; gap: 32px; padding: 24px 28px; }
  h3 { font-size: 12px; letter-spacing: .1em; text-transform: uppercase; color: var(--accent); margin: 22px 0 10px; }
  .col > h3:first-child { margin-top: 0; }
  .gallery { display: grid; grid-template-columns: minmax(0, 1fr) 132px; gap: 8px; height: 330px; }
  .big { all: unset; display: block; cursor: zoom-in; border-radius: calc(12px * var(--rs)); overflow: hidden; border: 1px solid var(--line); box-shadow: 0 10px 30px #0008; }
  .thumbs { display: grid; gap: 8px; min-height: 0; }
  .thumbs button { all: unset; cursor: zoom-in; border-radius: calc(8px * var(--rs)); overflow: hidden; border: 1px solid var(--line); position: relative; transition: border-color .12s, transform .12s; }
  .thumbs button:hover, .thumbs button:focus-visible, .big:focus-visible { border-color: var(--accent); transform: translateY(-1px); outline: none; }
  .thumbs button.morebtn { display: grid; place-items: center; background: var(--panel-2); font-weight: 700; color: var(--accent); }
  .vids { display: flex; gap: 10px; flex-wrap: wrap; }
  .vid { all: unset; position: relative; width: 200px; aspect-ratio: 16 / 9; border-radius: calc(10px * var(--rs)); overflow: hidden; cursor: pointer; border: 1px solid var(--line); }
  .vid:hover, .vid:focus-visible { border-color: var(--accent); }
  .play { position: absolute; inset: 0; display: grid; place-items: center; font-size: 26px; color: white; text-shadow: 0 2px 10px #000; background: #0006; }
  .ext { position: absolute; bottom: 5px; left: 6px; font-size: 10px; color: var(--text-soft); background: rgb(var(--deep-rgb) / .8); padding: 1px 6px; border-radius: calc(4px * var(--rs)); }
  .desc { color: var(--text-body); line-height: 1.65; }
  .desc p { margin: 0 0 12px; }
  .desc.clamp { max-height: 190px; overflow: hidden; mask-image: linear-gradient(to bottom, #000 60%, transparent); -webkit-mask-image: linear-gradient(to bottom, #000 60%, transparent); }
  .link { background: none; border: 0; color: var(--accent); cursor: pointer; padding: 4px 0; }
  aside { background: var(--panel); border: 1px solid var(--line); border-radius: calc(12px * var(--rs)); padding: 16px 18px; align-self: start; }
  aside h3 { margin-top: 18px; }
  .facts { display: grid; grid-template-columns: max-content 1fr; gap: 8px 14px; margin: 0; font-size: 13px; }
  .facts dt { color: var(--muted); }
  .facts dd { margin: 0; }
  .refs { display: flex; gap: 12px; font-size: 12px; }
  .refs a { color: var(--muted); text-decoration: none; }
  .refs a:hover { color: var(--accent); text-decoration: underline; }
  .tags { display: flex; flex-wrap: wrap; gap: 6px; }
  .tagbtn { cursor: pointer; font-family: inherit; }
  .tagbtn:hover { border-color: var(--accent-dim); color: var(--accent); }
  .similar { padding-bottom: 20px; border-top: 1px solid var(--line); padding-top: 20px; margin-top: 4px; }
  .sk { background: linear-gradient(100deg, var(--art-base) 30%, var(--art-hi) 50%, var(--art-base) 70%); background-size: 200% 100%; animation: shim 1.4s infinite linear; border-radius: calc(10px * var(--rs)); }
  .gal { aspect-ratio: 16 / 9; margin-bottom: 18px; }
  .line { height: 14px; margin: 10px 0; } .line.short { width: 60%; }
  .skel-hero { height: 300px; border-radius: 0; }
  @keyframes shim { from { background-position: 150% 0; } to { background-position: -50% 0; } }
  .state { text-align: center; padding: 100px 20px; display: grid; gap: 12px; justify-items: center; }
  .row { display: flex; gap: 10px; }
</style>
