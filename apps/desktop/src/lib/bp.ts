import { store } from "./store.svelte";

const scrollBehavior = (): ScrollBehavior => (matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth");

/** Scrolls a focused tile into view inside its shelf row and shelves container (manual, so nothing else scrolls). */
export function reveal(el: HTMLElement) {
  const row = el.closest<HTMLElement>("[data-row]");
  if (row) {
    row.scrollTo({ left: Math.max(0, el.offsetLeft - (row.clientWidth - el.offsetWidth) / 2), behavior: scrollBehavior() });
  }
  const shelves = el.closest<HTMLElement>("[data-shelves]");
  const shelf = el.closest<HTMLElement>("[data-shelf]");
  // The focused shelf's heading goes just below the shelves' faded top edge, which is as
  // tall as their top padding, so every row settles in the same place, fully visible.
  if (shelves && shelf) {
    const fade = parseFloat(getComputedStyle(shelves).paddingTop) || 0;
    shelves.scrollTo({ top: Math.max(0, shelf.offsetTop - fade), behavior: scrollBehavior() });
  }
}

/** `focusin` delegate: tracks the focused game (hero backdrop) and reveals its tile. */
export function onTileFocus(e: FocusEvent) {
  const el = (e.target as HTMLElement | null)?.closest<HTMLElement>("[data-tile]");
  if (!el) return;
  const id = el.dataset.tile;
  if (id && el.dataset.kind === "game") store.focusedId = id;
  reveal(el);
}

/** Focuses the tile for a game (first match), or the first focusable tile. */
export function focusTile(id?: string | null) {
  const root = document.querySelector<HTMLElement>("[data-shelves]");
  const el =
    (id ? root?.querySelector<HTMLElement>(`[data-tile="${CSS.escape(id)}"]`) : null) ??
    root?.querySelector<HTMLElement>("[data-tile]");
  el?.focus({ preventScroll: true });
  if (el) reveal(el);
}
