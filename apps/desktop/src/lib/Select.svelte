<script lang="ts" module>
  export type SelectOption<T extends string = string> = { value: T; label: string; disabled?: boolean };
</script>

<script lang="ts" generics="V extends string">
  /** A dropdown in the app's own style, for where a native `<select>` would open the system's
   *  picker (a grey Android sheet). The field looks like the other inputs; the list is the same
   *  panel as the "⋯" menus. Opens upwards when there is no room below. */

  let {
    value = $bindable(),
    options,
    placeholder = "Choose…",
    label,
    disabled = false,
    onchange,
  }: {
    value: V | "" | null | undefined;
    options: SelectOption<V>[];
    placeholder?: string;
    /** Accessible name, when no visible label names the field. */
    label?: string;
    disabled?: boolean;
    onchange?: (value: V) => void;
  } = $props();

  let open = $state(false);
  let root: HTMLDivElement | undefined = $state();
  let btn: HTMLButtonElement | undefined = $state();
  let list: HTMLDivElement | undefined = $state();
  let pos = $state({ top: 0, left: 0, width: 0, maxHeight: 0, up: false });
  const current = $derived(options.find((o) => o.value === value));

  function place() {
    if (!btn) return;
    const r = btn.getBoundingClientRect();
    const below = window.innerHeight - r.bottom - 12;
    const above = r.top - 12;
    const up = below < 220 && above > below;
    const maxHeight = Math.min(360, up ? above : below);
    pos = { top: up ? r.top - 6 : r.bottom + 6, left: r.left, width: r.width, maxHeight, up };
  }

  async function show() {
    if (disabled) return;
    place();
    open = true;
    await Promise.resolve();
    // Focus the chosen option (or the first) so arrows and Enter work right away.
    const items = buttons();
    (items.find((b) => b.dataset.value === value) ?? items.find((b) => !b.disabled))?.focus();
  }
  function hide(refocus = true) {
    open = false;
    if (refocus) btn?.focus();
  }
  function buttons(): HTMLButtonElement[] {
    return list ? [...list.querySelectorAll<HTMLButtonElement>("button[role=option]")] : [];
  }
  function choose(o: SelectOption<V>) {
    if (o.disabled) return;
    value = o.value;
    onchange?.(o.value);
    hide();
  }

  function onFieldKey(e: KeyboardEvent) {
    if (["ArrowDown", "ArrowUp", "Enter", " "].includes(e.key)) {
      e.preventDefault();
      void show();
    }
  }
  function onListKey(e: KeyboardEvent) {
    const items = buttons().filter((b) => !b.disabled);
    const i = items.indexOf(document.activeElement as HTMLButtonElement);
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const next = e.key === "ArrowDown" ? Math.min(items.length - 1, i + 1) : Math.max(0, i - 1);
      items[next]?.focus();
    } else if (e.key === "Home" || e.key === "End") {
      e.preventDefault();
      (e.key === "Home" ? items[0] : items[items.length - 1])?.focus();
    } else if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      hide();
    } else if (e.key === "Tab") {
      hide(false);
    }
  }
  function onDoc(e: PointerEvent) {
    if (open && root && !root.contains(e.target as Node)) hide(false);
  }
  function onScroll(e: Event) {
    // Scrolling the page moves the field away from the list; scrolling the list itself is fine.
    if (open && !(list && list.contains(e.target as Node))) hide(false);
  }
</script>

<svelte:document onpointerdown={onDoc} onscrollcapture={onScroll} />
<svelte:window onresize={() => open && hide(false)} />

<div class="sel-root" bind:this={root}>
  <button
    type="button"
    class="sel"
    class:placeholder={!current}
    class:open
    bind:this={btn}
    {disabled}
    aria-haspopup="listbox"
    aria-expanded={open}
    aria-label={label}
    onclick={() => (open ? hide() : show())}
    onkeydown={onFieldKey}
  >
    <span class="text">{current?.label ?? placeholder}</span>
    <svg class="chev" viewBox="0 0 24 24" width="14" height="14" aria-hidden="true"><path d="M6 9l6 6 6-6" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" /></svg>
  </button>
  {#if open}
    <!-- svelte-ignore a11y_interactive_supports_focus -->
    <div
      class="menu"
      class:up={pos.up}
      role="listbox"
      aria-label={label}
      bind:this={list}
      onkeydown={onListKey}
      style:top="{pos.top}px"
      style:left="{pos.left}px"
      style:min-width="{pos.width}px"
      style:max-width="calc(100vw - {pos.left + 8}px)"
      style:max-height="{pos.maxHeight}px"
    >
      {#each options as o (o.value)}
        <button
          type="button"
          role="option"
          aria-selected={o.value === value}
          class:on={o.value === value}
          disabled={o.disabled}
          data-value={o.value}
          onclick={() => choose(o)}>{o.label}</button>
      {:else}
        <p class="empty muted small">Nothing to choose from.</p>
      {/each}
    </div>
  {/if}
</div>

<style>
  .sel-root { position: relative; min-width: 0; }
  /* The field takes the shared input look (app.css and the themes style `.sel` with inputs). */
  .sel { display: flex; align-items: center; gap: 8px; text-align: left; cursor: pointer; min-width: 0; }
  .sel:disabled { cursor: default; opacity: .55; }
  .sel .text { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .sel.placeholder .text { color: var(--muted); }
  .chev { flex: none; color: var(--muted); transition: transform .15s; }
  .sel.open .chev { transform: rotate(180deg); }

  /* Same panel as the library's "⋯ Options" menu (GameDetail) and FeedbackMenu. */
  .menu { position: fixed; z-index: 60; box-sizing: border-box; background: var(--panel); border: 1px solid var(--line); border-radius: calc(10px * var(--rs)); padding: 6px; box-shadow: 0 16px 40px #000c; display: grid; align-content: start; overflow-y: auto; overscroll-behavior: contain; }
  .menu.up { transform: translateY(-100%); }
  .menu button { background: none; border: 0; text-align: left; padding: 8px 10px; border-radius: calc(6px * var(--rs)); cursor: pointer; color: inherit; font: inherit; display: flex; justify-content: space-between; align-items: center; gap: 12px; }
  .menu button:hover:not(:disabled), .menu button:focus-visible { background: var(--panel-2); outline: none; }
  .menu button:disabled { color: var(--muted); cursor: default; }
  .menu button.on::after { content: "✓"; color: var(--accent); font-weight: 700; }
  .empty { margin: 6px 10px; }
  :global(:root[data-mobile]) .menu button { min-height: 44px; }
</style>
