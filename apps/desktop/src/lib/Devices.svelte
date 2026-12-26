<script lang="ts">
  import { onMount } from "svelte";
  import { api, errMsg } from "./api";
  import { store } from "./store.svelte";
  import { ago, bytes, duration, isReady } from "./format";
  import { RateMeter, type Rate } from "./rate";
  import Select from "./Select.svelte";
  import type { CommandAction, CommandStatus, Device, DeviceCommand } from "./types";

  const REFRESH_MS = 4000;
  const FINISHED_SHOWN = 4;
  /** A device with more games than this shows a filter and only the first COLLAPSED_SHOWN. */
  const COLLAPSE_OVER = 6;
  const COLLAPSED_SHOWN = 5;

  let devices = $state<Device[] | null>(null);
  let error = $state<string | null>(null);
  /** Chosen game per device in the "install" picker. */
  let pick = $state<Record<string, string>>({});
  /** `<device>` or `<device>/<game>` waiting for a second click. */
  let confirming = $state<string | null>(null);
  /** Per device: its whole game list shown, and the filter typed into it. */
  let expanded = $state<Record<string, boolean>>({});
  let filter = $state<Record<string, string>>({});

  const thisDevice = $derived(store.config?.device_id);
  /** Android without file access: games already on the phone cannot be seen. */
  let blind = $state(false);

  async function checkAccess() {
    if (!store.android) return;
    try {
      blind = !(await api.androidStatus()).storage_access;
    } catch {
      blind = false;
    }
  }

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
    void checkAccess();
    const timer = setInterval(load, REFRESH_MS);
    // File access is granted on a system screen: look again when the app comes back.
    const onVisible = () => { if (!document.hidden) void checkAccess(); };
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", onVisible);
    };
  });

  async function act(run: () => Promise<unknown>) {
    confirming = null;
    try {
      await run();
    } catch (e) {
      store.fail(e);
    }
    await load();
  }

  const title = (id: string) => store.games.find((g) => g.info.id === id)?.info.title ?? id;
  const long = (d: Device) => d.installed.length > COLLAPSE_OVER;
  /** The games of a device to list: those needing attention (an update, a queued action)
   *  first, then by title; filtered, or cut short until "Show all". */
  function listed(d: Device) {
    const busy = (id: string, hash: string) => !!openFor(d, id) || outdated(id, hash);
    const all = [...d.installed].sort(
      (a, b) =>
        Number(busy(b.game_id, b.manifest_hash)) - Number(busy(a.game_id, a.manifest_hash)) ||
        title(a.game_id).localeCompare(title(b.game_id)),
    );
    const q = (filter[d.id] ?? "").trim().toLowerCase();
    if (q) return all.filter((g) => title(g.game_id).toLowerCase().includes(q));
    return long(d) && !expanded[d.id] ? all.slice(0, COLLAPSED_SHOWN) : all;
  }
  const isOpen = (c: DeviceCommand) => c.status === "pending" || c.status === "running";
  const openFor = (d: Device, game: string) => d.commands.find((c) => c.game_id === game && isOpen(c));
  const outdated = (game: string, hash: string) => {
    const g = store.games.find((x) => x.info.id === game);
    return !!g && !g.removed_from_server && isReady(g) && g.info.manifest_hash !== hash;
  };
  const installable = (d: Device) =>
    store.games.filter((g) => !g.removed_from_server && isReady(g) && !d.installed.some((i) => i.game_id === g.info.id) && !openFor(d, g.info.id));
  /** Open commands first, then the latest finished ones. */
  const shown = (d: Device) => {
    const newest = [...d.commands].reverse();
    return [...newest.filter(isOpen), ...newest.filter((c) => !isOpen(c)).slice(0, FINISHED_SHOWN)];
  };

  function send(d: Device, action: CommandAction, game: string) {
    return act(() => api.sendDeviceCommand(d.id, action, game));
  }
  async function install(d: Device) {
    const game = pick[d.id];
    if (!game) return;
    pick[d.id] = "";
    await send(d, "install", game);
  }

  // ---- speed and time left of running installs ----
  const meter = new RateMeter();
  let rates = $state<Record<number, Rate>>({});

  /** Bytes of a running command: this device's own live count, else the fraction it reported
   *  of the game's size. */
  function amount(d: Device, c: DeviceCommand): { done: number; total: number } | null {
    if (d.id === thisDevice) {
      const a = store.activity[c.game_id];
      if (a?.kind === "installing" && a.progress && a.progress.bytes_total > 0) {
        return { done: a.progress.bytes_done, total: a.progress.bytes_total };
      }
    }
    const size = store.games.find((g) => g.info.id === c.game_id)?.info.total_size ?? 0;
    if (c.progress == null || size <= 0) return null;
    return { done: c.progress * size, total: size };
  }
  const running = (c: DeviceCommand) => c.status === "running" && c.action === "install";

  // Sampled on every refresh and on every progress event of this device's own installs.
  $effect(() => {
    if (!devices) return;
    const keep = new Set<string>();
    const next: Record<number, Rate> = {};
    for (const d of devices) {
      for (const c of d.commands.filter(running)) {
        const a = amount(d, c);
        if (!a) continue;
        keep.add(String(c.id));
        next[c.id] = meter.sample(String(c.id), a.done, a.total);
      }
    }
    meter.prune(keep);
    rates = next;
  });

  function fraction(d: Device, c: DeviceCommand): number | null {
    const a = amount(d, c);
    return a ? Math.min(1, a.done / a.total) : c.progress;
  }
  /** "43% · 1.2 GB of 2.8 GB · 12.4 MB/s · 2m left" */
  function stats(d: Device, c: DeviceCommand): string {
    const parts: string[] = [];
    const f = fraction(d, c);
    if (f != null) parts.push(`${Math.floor(f * 100)}%`);
    const a = amount(d, c);
    if (a) parts.push(`${bytes(a.done)} of ${bytes(a.total)}`);
    const r = rates[c.id];
    if (r?.bps != null) parts.push(`${bytes(r.bps)}/s`);
    if (r?.etaSecs != null) parts.push(`${duration(r.etaSecs)} left`);
    return parts.join(" · ");
  }

  const platformName = { windows: "Windows", linux: "Linux", macos: "macOS", android: "Android" };
  const tone: Record<CommandStatus, string> = { pending: "", running: "info", done: "ok", failed: "warn", cancelled: "" };
  const verb: Record<CommandAction, string> = { install: "Install", uninstall: "Uninstall" };
</script>

<div class="page devices">
  <header>
    <div>
      <h1>Devices</h1>
      <p class="muted">Install and remove games on your other devices. Requests wait until a device is online.</p>
    </div>
    <button class="btn" onclick={load}>Refresh</button>
  </header>

  {#if error}<p class="error">Couldn't load devices: {error}</p>{/if}
  {#if store.config && !store.config.remote_manage}
    <p class="note muted">
      Other devices can't manage this one.
      <button class="btn" onclick={() => (store.view = "settings")}>Change in Settings</button>
    </p>
  {/if}

  {#if devices === null}
    {#if !error}<p class="muted">Loading…</p>{/if}
  {:else if !devices.length}
    <p class="muted">No devices yet. They appear once Plume runs on them.</p>
  {:else}
    {#each devices as d (d.id)}
      <section aria-label={d.name}>
        <div class="head">
          <span class="dot" class:on={d.online} aria-hidden="true"></span>
          <h2>{d.name}</h2>
          {#if d.id === thisDevice}<span class="chip info">This device</span>{/if}
          <span class="chip">{platformName[d.platform]}</span>
          <span class="muted small">
            {d.online ? "Online" : `Last seen ${ago(d.last_seen_at)}`}{#if d.free_bytes != null}{" · "}{bytes(d.free_bytes)} free{/if}
          </span>
          <span class="grow"></span>
          {#if d.id !== thisDevice}
            {#if confirming === d.id}
              <button class="btn danger" onclick={() => act(() => api.forgetDevice(d.id))}>Forget device</button>
              <button class="btn ghost" onclick={() => (confirming = null)}>Keep</button>
            {:else}
              <button class="btn ghost" onclick={() => (confirming = d.id)}>Forget…</button>
            {/if}
          {/if}
        </div>

        {#if d.installed.length}
          {#if long(d)}
            <div class="listbar">
              <span class="muted small">{d.installed.length} games · {bytes(d.installed.reduce((n, g) => n + g.size_bytes, 0))}</span>
              <input type="search" class="filter" placeholder="Filter games…" aria-label="Filter games on {d.name}" bind:value={filter[d.id]} />
            </div>
          {/if}
          <ul>
            {#each listed(d) as g (g.game_id)}
              {@const queued = openFor(d, g.game_id)}
              <li>
                <span class="name">{title(g.game_id)}</span>
                <span class="muted small">{bytes(g.size_bytes)}</span>
                {#if queued}
                  <span class="chip info">{verb[queued.action]} {queued.status}</span>
                {:else if d.accepts_commands}
                  {#if outdated(g.game_id, g.manifest_hash)}
                    <button class="btn" onclick={() => send(d, "install", g.game_id)}>Update</button>
                  {/if}
                  {#if confirming === `${d.id}/${g.game_id}`}
                    <span class="muted small">Saves are kept.</span>
                    <button class="btn danger" onclick={() => send(d, "uninstall", g.game_id)}>Confirm uninstall</button>
                    <button class="btn ghost" onclick={() => (confirming = null)}>Keep</button>
                  {:else}
                    <button class="btn" onclick={() => (confirming = `${d.id}/${g.game_id}`)} aria-label="Uninstall {title(g.game_id)} from {d.name}">Uninstall</button>
                  {/if}
                {/if}
              </li>
            {:else}
              <li class="none muted small">No game matches “{filter[d.id]}”.</li>
            {/each}
          </ul>
          {#if long(d) && !(filter[d.id] ?? "").trim()}
            <button class="btn ghost more" onclick={() => (expanded[d.id] = !expanded[d.id])}>
              {expanded[d.id] ? "Show fewer" : `Show all ${d.installed.length}`}
            </button>
          {/if}
        {:else}
          <p class="muted small">No games installed.</p>
          {#if blind && d.id === thisDevice}
            <p class="note muted small">
              Plume can't see games already on this phone without file access.
              <button class="btn" onclick={() => act(api.androidRequestStorage)}>Allow</button>
            </p>
          {/if}
        {/if}

        {#if d.accepts_commands}
          <form onsubmit={(e) => { e.preventDefault(); void install(d); }}>
            <Select
              bind:value={pick[d.id]}
              label="Game to install on {d.name}"
              placeholder="Choose a game to install…"
              options={installable(d).map((g) => ({ value: g.info.id, label: `${g.info.title} (${bytes(g.info.total_size)})` }))}
            />
            <button class="btn primary" type="submit" disabled={!pick[d.id]}>Install</button>
          </form>
        {:else}
          <p class="muted small">Remote management is off on this device. Turn it on in its settings to install from here.</p>
        {/if}

        {#if d.commands.length}
          <h3>Activity</h3>
          <ul class="activity">
            {#each shown(d) as c (c.id)}
              <li>
                <span class="chip {tone[c.status]}">{c.status}</span>
                <span class="name">
                  {verb[c.action]} {title(c.game_id)}
                  {#if c.message}<span class="muted small msg">{c.message}</span>{/if}
                  {#if c.status === "running"}
                    <progress max="1" value={fraction(d, c) ?? 0} aria-label="{verb[c.action]} progress"></progress>
                    {#if stats(d, c)}<span class="muted small stats">{stats(d, c)}</span>{/if}
                  {/if}
                </span>
                <span class="muted small">{ago(c.updated_at)}</span>
                {#if c.status === "pending"}
                  <button class="btn" onclick={() => act(() => api.cancelDeviceCommand(d.id, c.id))}>Cancel</button>
                {/if}
              </li>
            {/each}
          </ul>
        {/if}
      </section>
    {/each}
  {/if}
</div>

<style>
  .page { height: 100%; overflow: auto; padding: 28px 40px 48px; max-width: 900px; margin: 0 auto; }
  header { display: flex; justify-content: space-between; align-items: center; gap: 16px; margin-bottom: 18px; }
  h1 { font-size: 26px; }
  header p { margin: 4px 0 0; }
  h2 { font-size: 17px; }
  h3 { font-size: 12px; color: var(--muted); text-transform: uppercase; letter-spacing: .08em; }
  .note { display: flex; align-items: center; gap: 12px; flex-wrap: wrap; }
  .error { color: var(--danger); }
  /* One column as wide as the card: a long game name in the picker shortens ("…") instead of
     widening the card past a phone's screen. */
  section { background: var(--panel); border: 1px solid var(--line); border-radius: calc(10px * var(--rs)); padding: 14px 16px; margin-bottom: 14px; display: grid; grid-template-columns: minmax(0, 1fr); gap: 10px; }
  section p { margin: 0; }
  .head { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
  .grow { flex: 1; }
  .dot { width: 8px; height: 8px; border-radius: 50%; background: var(--muted); flex: none; }
  .dot.on { background: var(--ok); }
  ul { list-style: none; margin: 0; padding: 0; display: grid; gap: 6px; }
  li { display: flex; align-items: center; gap: 10px; background: var(--panel-2); border-radius: calc(6px * var(--rs)); padding: 6px 8px 6px 12px; min-height: 46px; }
  .activity li { background: none; border-top: 1px solid var(--line); border-radius: 0; padding-left: 0; }
  .name { flex: 1; min-width: 0; display: grid; gap: 3px; }
  .msg { overflow-wrap: anywhere; }
  .small { font-size: 12px; }
  progress { width: 100%; height: 6px; accent-color: var(--accent); }
  form { display: flex; gap: 8px; }
  form > :global(.sel-root) { flex: 1; min-width: 0; }
  .stats { font-variant-numeric: tabular-nums; }
  .listbar { display: flex; align-items: center; gap: 10px; }
  .listbar .filter { margin-left: auto; width: min(260px, 50%); }
  li.none { background: none; min-height: 0; padding-left: 0; }
  .more { justify-self: start; }
</style>
