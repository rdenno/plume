<script lang="ts">
  import type { Primary } from "./prefs.svelte";

  let { value = $bindable() }: { value: Primary | null } = $props();
  const choices: { id: Primary; title: string; blurb: string }[] = [
    { id: "play", title: "Play on this device", blurb: "Plume opens on your library, and Install puts the game on this phone or tablet." },
    { id: "manage", title: "Manage my other devices", blurb: "Plume opens on Devices, and Install queues the game on your PC or handheld." },
  ];
</script>

<div class="choices" role="radiogroup" aria-label="What Plume is for on this device">
  {#each choices as c (c.id)}
    <label class="choice" class:on={value === c.id}>
      <input type="radio" name="primary" value={c.id} bind:group={value} required />
      <span><strong>{c.title}</strong><span class="muted">{c.blurb}</span></span>
    </label>
  {/each}
</div>
<p class="muted note">You can do both either way: every game page offers this device and your others.</p>

<style>
  .choices { display: grid; gap: 8px; }
  .choice { display: flex; gap: 12px; align-items: flex-start; padding: 12px; cursor: pointer; border: 1px solid var(--line); border-radius: calc(10px * var(--rs)); background: var(--panel); }
  .choice.on { border-color: var(--accent); background: var(--panel-2); }
  .choice input { margin: 2px 0 0; accent-color: var(--accent); }
  .choice > span { display: grid; gap: 4px; }
  .note { margin: 0; font-size: 12px; }
</style>
