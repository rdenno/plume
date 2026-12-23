<script lang="ts">
  /** "Install on another device", on a game page. */
  import { onMount } from "svelte";
  import { api, errMsg } from "./api";
  import { store } from "./store.svelte";
  import { prefs } from "./prefs.svelte";
  import { isReady } from "./format";
  import Select from "./Select.svelte";
  import type { Device, GameView } from "./types";

  let { game, primary }: { game: GameView; primary: boolean } = $props();
  const id = $derived(game.info.id);

  let devices = $state<Device[] | null>(null);
  let error = $state<string | null>(null);
  let sending = $state(false);

  const others = $derived(
    (devices ?? [])
      .filter((d) => d.id !== store.config?.device_id && d.accepts_commands)
      .sort((a, b) => Number(b.online) - Number(a.online) || b.last_seen_at - a.last_seen_at),
  );
  const target = $derived(others.find((d) => d.id === prefs.remoteDevice) ?? others[0] ?? null);
  const installed = $derived(target?.installed.find((i) => i.game_id === id) ?? null);
  const outdated = $derived(!!installed && installed.manifest_hash !== game.info.manifest_hash);
  /** The latest request for this game on the target. */
  const last = $derived(target?.commands.filter((c) => c.game_id === id).slice(-1)[0] ?? null);
  const open = $derived(last?.status === "pending" || last?.status === "running" ? last : null);

  async function load() {
    try {
      devices = await api.devices();
      error = null;
    } catch (e) {
      error = errMsg(e);
    }
  }
  onMount(() => {
    void load();
    const timer = setInterval(load, 5000);
    return () => clearInterval(timer);
  });

  async function send() {
    if (!target) return;
    sending = true;
    try {
      prefs.setRemoteDevice(target.id);
      await api.sendDeviceCommand(target.id, "install", id);
      store.toast("success", target.online ? `Sent to ${target.name}` : `Queued for ${target.name} until it is online`);
      await load();
    } catch (e) {
      store.fail(e);
    } finally {
      sending = false;
    }
  }
</script>

<div class="remote">
  {#if error}
    <p class="muted">Couldn't load your other devices: {error}</p>
  {:else if !devices}
    <p class="muted">Looking for your other devices…</p>
  {:else if !target}
    <p class="muted">To install on another device, open Plume there and turn on “Allow other devices to manage installs on this one” in its Settings.</p>
  {:else}
    <div class="row">
      {#if open}
        <span class="state">{open.status === "running" ? `Installing on ${target.name} · ${Math.round((open.progress ?? 0) * 100)}%` : `Install queued for ${target.name}`}</span>
      {:else if installed && !outdated}
        <span class="state">Installed on {target.name}</span>
      {:else}
        <button class="btn send" class:primary disabled={sending || !isReady(game)} onclick={send}>
          {installed ? "Update on" : "Install on"} {target.name}
        </button>
      {/if}
      {#if others.length > 1}
        <Select
          label="Other device"
          value={target.id}
          onchange={(v) => prefs.setRemoteDevice(v)}
          options={others.map((d) => ({ value: d.id, label: `${d.name}${d.online ? "" : " (offline)"}` }))}
        />
      {/if}
    </div>
    {#if open?.status === "pending" && !target.online}
      <p class="muted small">It starts when {target.name} is online with Plume open.</p>
    {:else if last?.status === "failed" && !installed}
      <p class="failed small">The last install there failed: {last.message ?? "unknown error"}</p>
    {/if}
  {/if}
</div>

<style>
  .remote { display: grid; gap: 6px; }
  .remote p { margin: 0; font-size: 12.5px; }
  .row { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
  .send, .state { flex: 1 1 180px; min-width: 0; }
  .state { color: var(--text-soft); }
  .row > :global(.sel-root) { flex: 1 1 120px; min-width: 0; }
  .small { font-size: 12px; }
  .failed { color: var(--danger); }
</style>
