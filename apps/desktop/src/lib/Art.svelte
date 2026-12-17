<script lang="ts">
  import type { Snippet } from "svelte";
  import { store } from "./store.svelte";
  import { hasArt } from "./format";
  import type { ArtKind, GameInfo } from "./types";

  let { info, kind, alt = "", children }: { info: GameInfo; kind: ArtKind; alt?: string; children?: Snippet } = $props();
  const wanted = $derived(hasArt(info, kind));
  const url = $derived(wanted ? store.art[`${info.id}:${kind}`] : null);

  $effect(() => {
    if (wanted) void store.ensureArt(info.id, kind);
  });
</script>

{#if url}
  <img src={url} {alt} draggable="false" class="art-{kind}" />
{:else}
  {@render children?.()}
{/if}

<style>
  img { width: 100%; height: 100%; object-fit: cover; display: block; }
  img.art-logo { object-fit: contain; object-position: left bottom; width: auto; height: auto; max-width: 100%; max-height: 100%; }
</style>
