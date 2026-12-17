<script lang="ts">
  import type { Price } from "./types";
  let { price, size = "md", comingSoon = false }: { price?: Price | null; size?: "sm" | "md" | "lg"; comingSoon?: boolean } = $props();
</script>

{#if price}
  <span class="price {size}" class:sale={price.discount_percent > 0}>
    {#if price.discount_percent > 0}
      <span class="disc">-{price.discount_percent}%</span>
      <span class="amt">
        {#if price.base_formatted}<s>{price.base_formatted}</s>{/if}
        <b>{price.final_formatted}</b>
      </span>
    {:else if price.is_free}
      <b class="free">Free</b>
    {:else}
      <b>{price.final_formatted}</b>
    {/if}
  </span>
{:else if comingSoon}
  <span class="price {size}"><span class="soon">Coming soon</span></span>
{/if}

<style>
  .price { display: inline-flex; align-items: stretch; border-radius: 6px; overflow: hidden; font-variant-numeric: tabular-nums; vertical-align: middle; }
  .disc { background: #4ade80; color: #052e16; font-weight: 800; padding: 0 7px; display: grid; place-items: center; }
  .amt { display: flex; flex-direction: column; justify-content: center; padding: 1px 8px; line-height: 1.15; background: #0a1a12; align-items: flex-end; }
  .sale .amt { background: #0a1f17; }
  s { color: #7f98b8; font-size: .78em; text-decoration-thickness: 1px; }
  b { font-weight: 700; color: var(--text); }
  .sale b { color: #86efac; }
  .free { color: #86efac; }
  .soon { color: var(--muted); font-weight: 600; }
  .sm { font-size: 12px; } .md { font-size: 14px; } .lg { font-size: 20px; }
  .lg .disc { padding: 0 11px; font-size: 22px; } .lg .amt { padding: 4px 12px; }
  .price:not(.sale) { background: transparent; }
  .price:not(.sale) b { padding: 0; }
</style>
