<script lang="ts">
  import type { LinuxCompat } from "./types";
  import { openExternal } from "./api";

  /** `link`: the ProtonDB chip opens its page (off in Big Picture, where focus is by controller). */
  let { c, link = true }: { c: LinuxCompat; link?: boolean } = $props();

  const TIER: Record<string, string> = {
    native: "Native", platinum: "Platinum", gold: "Gold", silver: "Silver", bronze: "Bronze", borked: "Borked", pending: "No reports",
  };
  const DECK: Record<string, string> = { verified: "Verified", playable: "Playable", unsupported: "Unsupported" };
  const tier = $derived(c.proton_tier ? (TIER[c.proton_tier] ?? c.proton_tier) : null);
  const tierTone = $derived(
    c.proton_tier === "native" || c.proton_tier === "platinum" || c.proton_tier === "gold" ? "ok"
    : c.proton_tier === "borked" || c.proton_tier === "bronze" ? "warn" : "",
  );
  const deck = $derived(c.deck_status ? DECK[c.deck_status] : undefined);
  const deckTone = $derived(c.deck_status === "verified" ? "ok" : c.deck_status === "unsupported" ? "warn" : "info");
  const tierTitle = $derived(
    [
      "ProtonDB: how well it runs on Linux with Proton, from players' reports",
      c.proton_reports ? `${c.proton_reports} reports` : null,
      c.proton_confidence ? `${c.proton_confidence} confidence` : null,
      c.proton_trending && c.proton_trending !== c.proton_tier ? `recently ${TIER[c.proton_trending] ?? c.proton_trending}` : null,
    ].filter(Boolean).join(" · "),
  );
  const deckTitle = $derived(["Steam Deck review by Valve", ...(c.deck_notes ?? [])].join("\n• "));
</script>

{#if tier && c.proton_tier !== "pending" && !link}
  <span class="chip {tierTone}" title={tierTitle}>ProtonDB {tier}</span>
{:else if tier && c.proton_tier !== "pending"}
  <button
    class="chip {tierTone} cc"
    title={tierTitle}
    onclick={(e) => { e.stopPropagation(); void openExternal(`https://www.protondb.com/app/${c.steam_appid}`); }}
  >ProtonDB {tier}</button>
{/if}
{#if deck}<span class="chip {deckTone}" title={deckTitle}>Deck {deck}</span>{/if}

<style>
  .cc { cursor: pointer; font: inherit; }
  .cc:hover { filter: brightness(1.15); }
</style>
