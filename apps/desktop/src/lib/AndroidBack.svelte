<script lang="ts">
  /** What the Android back button closes. Components with local state register their own. */
  import { store } from "./store.svelte";
  import { discover } from "./discover-state.svelte";
  import { backLayer } from "./back";

  const away = $derived(store.view !== store.home);
  const detail = $derived(store.view === "library" && !!store.selectedId);
  const matching = $derived(!!store.matchFor);
  const picking = $derived(!!store.launchFor);
  const conflict = $derived(!!store.conflict);
  const offline = $derived(!!store.offline);

  $effect(() => { if (away) return backLayer(() => (store.view = store.home), 0); });
  $effect(() => { if (detail) return backLayer(() => (store.selectedId = null)); });
  $effect(() => {
    // Re-registered on every page so each press goes back one.
    void discover.route;
    if (store.view === "discover" && discover.canGoBack) return backLayer(() => discover.back());
  });
  $effect(() => { if (matching) return backLayer(() => (store.matchFor = null), 3); });
  $effect(() => { if (store.artFor) return backLayer(() => (store.artFor = null), 3); });
  $effect(() => { if (picking) return backLayer(() => (store.launchFor = null), 3); });
  $effect(() => { if (conflict) return backLayer(() => void store.answerConflict("cancel"), 3); });
  $effect(() => { if (offline) return backLayer(() => void store.answerOffline(false), 3); });
  $effect(() => { if (store.elsewhere) return backLayer(() => store.answerElsewhere(false), 3); });
</script>
