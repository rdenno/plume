<script lang="ts">
  /** Graphite's left-hand library list: every title at a glance, installed ones first. */
  import { store } from "./store.svelte";
  import { isReady, unpackProgress } from "./format";
  import type { GameView } from "./types";
  import Art from "./Art.svelte";

  let { games }: { games: GameView[] } = $props();
  const groups = $derived(
    [
      { label: "Installed", list: games.filter((g) => g.install) },
      { label: "No game files", list: games.filter((g) => !g.install && g.info.save_only) },
      { label: "Not installed", list: games.filter((g) => !g.install && !g.info.save_only) },
    ].filter((g) => g.list.length),
  );

  function onkey(e: KeyboardEvent) {
    if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
    const rows = [...(e.currentTarget as HTMLElement).querySelectorAll<HTMLElement>(".row")];
    const next = rows[rows.indexOf(document.activeElement as HTMLElement) + (e.key === "ArrowDown" ? 1 : -1)];
    if (next) { e.preventDefault(); next.focus(); next.scrollIntoView({ block: "nearest" }); }
  }
  const pct = (id: string) => {
    const a = store.activity[id];
    return a?.kind === "installing" && a.progress?.bytes_total ? Math.round((a.progress.bytes_done / a.progress.bytes_total) * 100) : 0;
  };
</script>

<nav class="g-list" aria-label="Games">
  <button class="home" class:on={!store.selectedId} onclick={() => (store.selectedId = null)}>
    <svg viewBox="0 0 24 24" width="14" height="14" fill="currentColor"><path d="M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z" /></svg>
    Library home
  </button>
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="scroll" onkeydown={onkey}>
    {#each groups as group (group.label)}
      <h3>{group.label} · {group.list.length}</h3>
      {#each group.list as g (g.info.id)}
        {@const act = store.activity[g.info.id]}
        <button class="row" class:on={store.selectedId === g.info.id} class:off={!g.install} title={g.info.title}
          aria-current={store.selectedId === g.info.id ? "true" : undefined} onclick={() => (store.selectedId = g.info.id)}>
          <span class="ic"><Art info={g.info} kind="cover">{g.info.title.slice(0, 1)}</Art></span>
          <span class="nm">{g.info.title}</span>
          {#if act?.kind === "installing"}<span class="st">{pct(g.info.id)}%</span>
          {:else if act?.kind === "running"}<span class="st run">▶</span>
          {:else if !isReady(g)}<span class="st" class:bad={g.info.source?.status === "failed"} class:warn={g.info.source?.status === "unsupported"} title={g.info.source?.status}>{g.info.source?.status === "failed" ? "✕" : g.info.source?.status === "unsupported" ? "!" : unpackProgress(g.info)?.percent != null ? `${unpackProgress(g.info)!.percent}%` : "…"}</span>
          {:else if g.removed_from_server}<span class="st warn" title="Removed from server">!</span>
          {:else if g.update_available}<span class="st warn" title="Update available">●</span>
          {:else if g.pending_upload}<span class="st" title="Saves pending upload">↑</span>{/if}
        </button>
      {/each}
    {/each}
  </div>
</nav>
