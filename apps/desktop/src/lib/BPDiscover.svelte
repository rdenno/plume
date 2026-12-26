<script lang="ts">
  import { onMount } from "svelte";
  import { discover, releaseLabel, show } from "./discover-state.svelte";
  import { reveal } from "./bp";
  import type { BrowseQuery, DiscoverItem } from "./types";
  import BPStoreTile from "./BPStoreTile.svelte";

  let { onopen, onbrowse }: { onopen: (it: DiscoverItem) => void; onbrowse: (q: BrowseQuery) => void } = $props();
  const home = $derived(discover.home);
  const secs = $derived((home?.sections ?? []).filter((s) => s.items.length));
  const first = $derived(secs[0]?.items[0] ?? null);
  const f = $derived(show(discover.focusedItem ?? first));

  onMount(() => { void discover.loadHome(); });

  // The store front loads asynchronously: once it appears, give the first tile focus if nothing has it.
  let host: HTMLElement | undefined = $state();
  $effect(() => {
    if (!secs.length || !host) return;
    queueMicrotask(() => {
      const a = document.activeElement;
      if (a && a !== document.body && !a.matches("[data-nav-tab]")) return;
      host?.querySelector<HTMLElement>("[data-tile]")?.focus({ preventScroll: true });
    });
  });

  function onFocus(e: FocusEvent) {
    const el = (e.target as HTMLElement | null)?.closest<HTMLElement>("[data-tile]");
    if (!el) return;
    const it = el.dataset.kind === "store" && el.dataset.tile ? discover.find(el.dataset.tile) : null;
    if (it) discover.focusedItem = it;
    reveal(el);
  }
</script>

{#if home && secs.length}
  {#if f}
    <section class="stage">
      {#key f.key}
        <h1>{f.title}</h1>
        <div class="chips">
          {#if f.owned_game_id}<span class="chip info">✓ In library</span>{/if}
          {#if discover.wishlistId(f) != null}<span class="chip warn">♥ On wishlist</span>{/if}
          {#if f.coming_soon}<span class="chip info">Coming soon</span>{/if}
          {#if f.rating != null}<span class="chip info">★ {Math.round(f.rating)}</span>{/if}
        </div>
        <p class="meta">
          {#if f.genres?.length}<span>{f.genres.slice(0, 3).join(" · ")}</span>{/if}
          {#if releaseLabel(f)}<span>{releaseLabel(f)}</span>{/if}
        </p>
      {/key}
    </section>
  {/if}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="shelves" data-shelves bind:this={host} onfocusin={onFocus}>
    {#each secs as sec (sec.id)}
      <section class="shelf" data-shelf>
        <h3>{sec.title}</h3>
        <div class="row" data-row>
          {#each sec.items as it (it.key)}<BPStoreTile item={it} {onopen} />{/each}
          {#if sec.browse}
            <button class="more" data-tile={"all-" + sec.id} data-kind="all" onclick={() => onbrowse(sec.browse!)}>
              <span class="arrow">›</span><span>See all</span>
            </button>
          {/if}
        </div>
      </section>
    {/each}
  </div>
{:else if discover.homeError}
  <div class="state">
    <h2>Couldn't load Discover</h2>
    <p class="muted">{discover.homeError}</p>
    <button class="btn primary big" onclick={() => discover.loadHome(true)}>Try again</button>
  </div>
{:else}
  <div class="state" aria-busy="true">
    {#if discover.homeLoading || !home}
      <div class="skrow">{#each Array(7) as _}<div class="sk"></div>{/each}</div>
    {:else}
      <h2>Nothing to show yet</h2>
      <p class="muted">The server returned an empty store front.</p>
      <button class="btn primary big" onclick={() => discover.loadHome(true)}>Refresh</button>
    {/if}
  </div>
{/if}

<style>
  .stage { height: 156px; padding: 8px 56px 10px; display: grid; gap: 8px; align-content: end; flex: none; max-width: 900px; }
  h1 { font-size: 40px; line-height: 1.05; text-shadow: 0 4px 24px #000; letter-spacing: -.01em; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .chips { display: flex; gap: 8px; align-items: center; }
  .chips .chip { font-size: 13px; padding: 3px 11px; }
  .meta { margin: 0; display: flex; gap: 16px; color: var(--text-mid); font-size: 15px; }
  /* The top padding is the faded band: bp.ts `reveal` puts the focused heading just below it. */
  .shelves { -webkit-mask-image: linear-gradient(to bottom, transparent 0, #000 26px); mask-image: linear-gradient(to bottom, transparent 0, #000 26px); flex: 1; min-height: 0; overflow: hidden; position: relative; padding: 26px 0 60px; }
  .shelf h3 { font-size: 17px; letter-spacing: .1em; text-transform: uppercase; color: var(--text-mid); padding: 0 56px; margin-top: 4px; }
  .row { position: relative; display: flex; gap: 24px; overflow-x: hidden; overflow-y: hidden; padding: 20px 56px 38px; }
  .more { flex: none; width: 188px; height: 251px; background: rgb(var(--bg-rgb) / .66666667); border: 2px dashed rgb(var(--accent-rgb) / .33333333); border-radius: calc(14px * var(--rs)); color: var(--accent); font-size: 20px; font-weight: 700; display: grid; place-content: center; justify-items: center; gap: 4px; cursor: pointer; transition: transform .16s, border-color .16s, box-shadow .16s; }
  .more .arrow { font-size: 54px; line-height: 1; }
  .more:focus { outline: none; transform: scale(1.1); border: 2px solid var(--accent); box-shadow: 0 0 0 4px rgb(var(--accent-rgb) / .4), 0 0 34px rgb(var(--accent-rgb) / .46666667); }
  .state { padding: 70px 56px; display: grid; gap: 14px; justify-items: start; font-size: 20px; }
  .state h2 { font-size: 30px; }
  .skrow { display: flex; gap: 24px; } .sk { width: 188px; height: 251px; border-radius: calc(14px * var(--rs)); background: linear-gradient(100deg, var(--art-base) 30%, var(--art-hi) 50%, var(--art-base) 70%); background-size: 200% 100%; animation: shim 1.4s infinite linear; }
  @keyframes shim { from { background-position: 150% 0; } to { background-position: -50% 0; } }
</style>
