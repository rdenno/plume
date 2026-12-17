<script lang="ts">
  /** Xbox-style controller button glyph drawn as inline SVG. */
  let { btn, size = 26 }: { btn: "A" | "B" | "X" | "Y" | "LB" | "RB" | "Select" | "Start" | "DPad"; size?: number } = $props();
  const colors: Record<string, string> = { A: "#4ade80", B: "#f87171", X: "#38bdf8", Y: "#fbbf24" };
  const face = $derived(btn.length === 1);
  const label = $derived(btn === "Select" ? "⧉" : btn === "Start" ? "≡" : btn);
</script>

{#if face}
  <svg width={size} height={size} viewBox="0 0 32 32" role="img" aria-label="{btn} button">
    <circle cx="16" cy="16" r="14" fill="#0b1320" stroke={colors[btn]} stroke-width="2.2" />
    <text x="16" y="21.6" text-anchor="middle" font-size="16" font-weight="800" fill={colors[btn]} font-family="Inter, system-ui, sans-serif">{btn}</text>
  </svg>
{:else if btn === "DPad"}
  <svg width={size} height={size} viewBox="0 0 32 32" role="img" aria-label="D-pad">
    <path d="M12 3h8v9h9v8h-9v9h-8v-9H3v-8h9z" fill="#0b1320" stroke="#7f98b8" stroke-width="2" stroke-linejoin="round" />
  </svg>
{:else}
  <svg width={size * (btn === "LB" || btn === "RB" ? 1.6 : 1.5)} height={size} viewBox="0 0 {btn === "LB" || btn === "RB" ? 52 : 48} 32" role="img" aria-label="{btn} button">
    <rect x="2" y="6" width={btn === "LB" || btn === "RB" ? 48 : 44} height="20" rx="10" fill="#0b1320" stroke="#7f98b8" stroke-width="2" />
    <text x={btn === "LB" || btn === "RB" ? 26 : 24} y="21" text-anchor="middle" font-size={btn === "LB" || btn === "RB" ? 13 : 15} font-weight="800" fill="#cfe6f7" font-family="Inter, system-ui, sans-serif">{label}</text>
  </svg>
{/if}

<style>
  svg { flex: none; display: block; }
</style>
