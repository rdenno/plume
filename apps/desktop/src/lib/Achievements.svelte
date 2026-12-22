<script lang="ts">
  import { untrack } from "svelte";
  import { api } from "./api";
  import type { AchievementDef, GameAchievements, GameInfo } from "./types";
  import { when } from "./format";
  import { store } from "./store.svelte";

  let { info }: { info: GameInfo } = $props();
  const summary = $derived(info.achievements);
  let data = $state<GameAchievements | null>(null);
  let err = $state<string | null>(null);
  let showHidden = $state(false);
  let icons = $state<Record<string, string | null>>({});

  $effect(() => {
    const id = info.id;
    // reload after a session changed the counts
    void summary?.unlocked;
    void summary?.total;
    if (!summary || (summary.sdk === "none" && !summary.total)) {
      data = null;
      return;
    }
    err = null;
    api.achievements(id)
      .then((g) => { if (id === info.id) data = g; })
      .catch((e) => { if (id === info.id) err = String(e); });
  });

  const defs = $derived(data?.schema?.achievements ?? []);
  const unlockedAt = (key: string) => data?.state.unlocks.find((u) => u.key === key)?.unlocked_at;
  const isUnlocked = (key: string) => unlockedAt(key) !== undefined;
  const unlockedCount = $derived(defs.filter((a) => isUnlocked(a.key)).length);
  const visible = $derived(
    [...defs]
      .filter((a) => showHidden || !a.hidden || isUnlocked(a.key))
      .sort((a, b) => Number(isUnlocked(b.key)) - Number(isUnlocked(a.key)) || (unlockedAt(b.key) ?? 0) - (unlockedAt(a.key) ?? 0)),
  );
  const hiddenLocked = $derived(defs.filter((a) => a.hidden && !isUnlocked(a.key)).length);
  const pct = $derived(defs.length ? Math.round((unlockedCount / defs.length) * 100) : 0);

  const iconKey = (a: AchievementDef) => `${info.id}:${a.key}:${!isUnlocked(a.key)}`;

  // Fetch icons for what is shown (cached by the backend; never mutate state while rendering).
  $effect(() => {
    const id = info.id;
    const want = visible.filter((a) => a.icon || a.icon_locked).map((a) => [a, iconKey(a)] as const);
    untrack(() => {
      for (const [a, k] of want) {
        if (k in icons) continue;
        icons[k] = null;
        api.achievementIcon(id, a.key, !isUnlocked(a.key)).then((u) => (icons[k] = u)).catch(() => {});
      }
    });
  });

  const sdkText: Record<string, string> = {
    goldberg: "Steam API emulator",
    galaxy: "GOG Galaxy SDK",
    steam: "Steamworks",
    epic: "Epic Online Services",
  };
</script>

{#if summary && (summary.sdk !== "none" || summary.total)}
  <section class="ach">
    <h3>Achievements</h3>
    {#if err}
      <p class="muted">{err}</p>
    {:else if defs.length}
      <div class="head">
        <span><b>{unlockedCount}</b> / {defs.length} unlocked</span>
        <span class="muted">{sdkText[data?.sdk ?? summary.sdk] ?? ""}{data?.schema?.origin === "steam" ? " · names from Steam" : ""}</span>
      </div>
      <div class="track" role="progressbar" aria-valuenow={pct} aria-valuemin="0" aria-valuemax="100"><div class="fill" style:width="{pct}%"></div></div>
      <ul>
        {#each visible as a (a.key)}
          {@const at = unlockedAt(a.key)}
          {@const src = icons[iconKey(a)]}
          <li class:locked={at === undefined}>
            <span class="icon">{#if src}<img {src} alt="" />{:else}<span aria-hidden="true">{at === undefined ? "🔒" : "🏆"}</span>{/if}</span>
            <span class="text">
              <span class="name">{a.name}</span>
              {#if a.description}<span class="muted small">{a.description}</span>{/if}
            </span>
            <span class="meta muted small">
              {#if at !== undefined}{at > 0 ? when(at) : "unlocked"}{/if}
              {#if a.global_percent != null}<span title="Share of Steam players who unlocked it">{a.global_percent.toFixed(1)}%</span>{/if}
            </span>
          </li>
        {/each}
      </ul>
      {#if hiddenLocked && !showHidden}
        <button class="link" onclick={() => (showHidden = true)}>Show {hiddenLocked} hidden achievement{hiddenLocked === 1 ? "" : "s"}</button>
      {/if}
    {:else if data && (data.sdk === "galaxy" || data.sdk === "goldberg")}
      <p class="muted">
        {sdkText[data.sdk]} found, but Plume has no achievement definitions for this game yet.
        {#if data.sdk === "galaxy" && !store.android}Add them as <span class="mono">.plume/achievements.json</span> in the game's library folder on the server.{/if}
      </p>
    {:else if data}
      <p class="muted">
        {sdkText[data.sdk] ?? "This build"} reports achievements to its store only, so Plume can't track them.
        {#if data.sdk === "steam" && !store.android}A Steam API emulator you set up yourself (with <span class="mono">steam_settings/</span>) is picked up automatically.{/if}
      </p>
    {/if}
  </section>
{/if}

<style>
  h3 { font-size: 13px; text-transform: uppercase; letter-spacing: .08em; color: var(--accent); margin-bottom: 8px; }
  .head { display: flex; justify-content: space-between; gap: 10px; font-size: 13px; margin-bottom: 6px; }
  .track { height: 6px; background: var(--bg-deep); border-radius: 99px; overflow: hidden; border: 1px solid var(--line); margin-bottom: 10px; }
  .fill { height: 100%; background: linear-gradient(90deg, var(--accent-dim), var(--accent)); }
  ul { list-style: none; margin: 0; padding: 0; display: grid; gap: 4px; max-height: 340px; overflow: auto; }
  li { display: flex; align-items: center; gap: 10px; padding: 6px 8px; border-radius: 8px; background: var(--panel); }
  li.locked { opacity: .62; }
  li.locked .icon img { filter: grayscale(1); }
  .icon { width: 36px; height: 36px; flex: none; border-radius: 6px; overflow: hidden; background: var(--bg-deep); display: grid; place-items: center; font-size: 16px; }
  .icon img { width: 100%; height: 100%; object-fit: cover; }
  .text { flex: 1; min-width: 0; display: grid; }
  .name { font-weight: 600; font-size: 13px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .small { font-size: 12px; }
  .text .small { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .meta { display: grid; justify-items: end; gap: 2px; flex: none; }
  .link { background: none; border: 0; color: var(--accent); cursor: pointer; padding: 6px 0 0; font-size: 12.5px; }
  .link:hover { text-decoration: underline; }
  .mono { font-family: ui-monospace, monospace; color: var(--accent); }
</style>
