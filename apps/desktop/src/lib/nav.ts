// Reusable focus / spatial-navigation manager driven by keyboard and the Gamepad API.
//
// * `scope` (modal dialogs): focus is trapped inside the element; B / Escape call `onBack`.
// * `onAction` layers (Big Picture screens): receive X / Y / LB / RB / Start / B presses.
// * Directions are resolved geometrically: nearest focusable in the pressed direction.

export type Action =
  | "up" | "down" | "left" | "right"
  | "accept" | "back" | "x" | "y" | "lb" | "rb" | "start" | "select";

export type Dir = "up" | "down" | "left" | "right";
type Handler = (a: Action) => boolean | void;
type Scope = { el: HTMLElement; onBack?: () => void; onAction?: Handler };

const FOCUSABLE =
  'button:not([disabled]), a[href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

const scopes: Scope[] = [];
const layers: Handler[] = [];
let consoleMode = false;
let onSelect: (() => void) | null = null;
let onInputKind: ((k: "keyboard" | "gamepad") => void) | null = null;

export function configure(opts: {
  consoleMode?: boolean;
  onSelect?: (() => void) | null;
  onInputKind?: ((k: "keyboard" | "gamepad") => void) | null;
}) {
  if (opts.consoleMode !== undefined) consoleMode = opts.consoleMode;
  if (opts.onSelect !== undefined) onSelect = opts.onSelect;
  if (opts.onInputKind !== undefined) onInputKind = opts.onInputKind;
}

/** Registers a handler layer (latest registered gets the action first). Returns unregister. */
export function pushLayer(h: Handler): () => void {
  layers.push(h);
  return () => {
    const i = layers.indexOf(h);
    if (i >= 0) layers.splice(i, 1);
  };
}

/** Svelte action: trap focus inside a modal and route B/Escape to `onBack`. */
export function trapScope(el: HTMLElement, opts: { onBack?: () => void; onAction?: Handler } = {}) {
  const previous = document.activeElement as HTMLElement | null;
  const scope: Scope = { el, ...opts };
  scopes.push(scope);
  queueMicrotask(() => {
    const first =
      el.querySelector<HTMLElement>("[data-autofocus]") ?? focusables(el)[0];
    first?.focus({ preventScroll: true });
  });
  return {
    update(o: { onBack?: () => void; onAction?: Handler }) {
      scope.onBack = o?.onBack;
      scope.onAction = o?.onAction;
    },
    destroy() {
      const i = scopes.indexOf(scope);
      if (i >= 0) scopes.splice(i, 1);
      if (previous && document.contains(previous)) previous.focus({ preventScroll: true });
    },
  };
}

function isVisible(el: HTMLElement): boolean {
  if (el.closest("[inert], [aria-hidden='true'], [hidden]")) return false;
  const r = el.getBoundingClientRect();
  if (r.width === 0 && r.height === 0) return false;
  return getComputedStyle(el).visibility !== "hidden";
}

export function focusables(root: ParentNode): HTMLElement[] {
  return [...root.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(isVisible);
}

function activeRoot(): ParentNode {
  const top = scopes[scopes.length - 1];
  return top ? top.el : (document.getElementById("app") ?? document.body);
}

/** Moves focus to the nearest focusable in `dir`. Returns whether focus moved. */
export function move(dir: Dir, root: ParentNode = activeRoot()): boolean {
  const cur = document.activeElement as HTMLElement | null;
  const all = focusables(root);
  if (!all.length) return false;
  if (!cur || cur === document.body || !all.includes(cur)) {
    focusEl(all[0]);
    return true;
  }
  const a = cur.getBoundingClientRect();
  const ax = a.left + a.width / 2;
  const ay = a.top + a.height / 2;
  let best: HTMLElement | null = null;
  let bestScore = Infinity;
  for (const el of all) {
    if (el === cur) continue;
    const r = el.getBoundingClientRect();
    const dx = r.left + r.width / 2 - ax;
    const dy = r.top + r.height / 2 - ay;
    let primary: number, ortho: number;
    switch (dir) {
      case "right": primary = r.left - a.right + a.width / 2 > 0 ? dx : -1; ortho = Math.abs(dy); break;
      case "left": primary = a.left - r.right + a.width / 2 > 0 ? -dx : -1; ortho = Math.abs(dy); break;
      case "down": primary = r.top - a.bottom + a.height / 2 > 0 ? dy : -1; ortho = Math.abs(dx); break;
      default: primary = a.top - r.bottom + a.height / 2 > 0 ? -dy : -1; ortho = Math.abs(dx); break;
    }
    if (primary <= 0) continue;
    const score = primary + ortho * 2.5;
    if (score < bestScore) { bestScore = score; best = el; }
  }
  if (!best) return false;
  focusEl(best);
  return true;
}

function focusEl(el: HTMLElement) {
  el.focus({ preventScroll: true });
  // Big Picture shelves place their focused tile themselves (bp.ts `reveal`, run on focus):
  // scrolling it into view here as well moved the row to whichever edge was nearest, so a
  // row reached with the arrows sat too high or too low, unlike one reached with the mouse.
  if (el.closest("[data-shelf]")?.closest("[data-shelves]")) return;
  el.scrollIntoView({ block: "nearest", inline: "nearest" });
}

function isTextInput(el: Element | null): boolean {
  return !!el && (el.tagName === "INPUT" || el.tagName === "TEXTAREA") &&
    !["checkbox", "radio", "button", "submit"].includes((el as HTMLInputElement).type);
}

/** Core dispatcher used by both input sources. */
export function dispatch(a: Action): boolean {
  const top = scopes[scopes.length - 1];
  if (top) {
    if (top.onAction?.(a)) return true;
    if (a === "back") { top.onBack?.(); return true; }
    return defaultAction(a, top.el);
  }
  if (a === "select") { onSelect?.(); return true; }
  for (let i = layers.length - 1; i >= 0; i--) if (layers[i](a)) return true;
  return defaultAction(a, activeRoot());
}

function defaultAction(a: Action, root: ParentNode): boolean {
  if (a === "up" || a === "down" || a === "left" || a === "right") { move(a, root); return true; }
  if (a === "accept") {
    const el = document.activeElement as HTMLElement | null;
    if (el && el !== document.body && !isTextInput(el)) { el.click(); return true; }
  }
  return false;
}

// ---- keyboard ------------------------------------------------------------------------------

const DIR_KEYS: Record<string, Dir> = { ArrowUp: "up", ArrowDown: "down", ArrowLeft: "left", ArrowRight: "right" };
const EXTRA_KEYS: Record<string, Action> = {
  x: "x", X: "x", y: "y", Y: "y", "/": "y", q: "lb", Q: "lb", PageUp: "lb", e: "rb", E: "rb", PageDown: "rb", F1: "start",
};

function onKey(e: KeyboardEvent) {
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  if (e.key === "F11") { e.preventDefault(); onInputKind?.("keyboard"); onSelect?.(); return; }
  const top = scopes[scopes.length - 1];
  if (!top && !consoleMode) return;
  const typing = isTextInput(e.target as Element);
  onInputKind?.("keyboard");

  if (e.key === "Tab" && top) {
    const f = focusables(top.el);
    if (!f.length) return;
    const i = f.indexOf(document.activeElement as HTMLElement);
    const n = e.shiftKey ? (i <= 0 ? f.length - 1 : i - 1) : (i + 1) % f.length;
    e.preventDefault();
    f[n].focus();
    return;
  }
  if (e.key === "Escape" || (e.key === "Backspace" && !typing)) {
    if (dispatch("back")) e.preventDefault();
    return;
  }
  const dir = DIR_KEYS[e.key];
  if (dir) {
    // Inside text fields only vertical arrows leave the field.
    if (typing && (dir === "left" || dir === "right")) return;
    if (dispatch(dir)) e.preventDefault();
    return;
  }
  if (typing) return;
  const extra = EXTRA_KEYS[e.key];
  if (extra && dispatch(extra)) { e.preventDefault(); return; }
  // Enter / Space activate focused buttons natively.
}

// ---- gamepad -------------------------------------------------------------------------------

const BUTTONS: Record<number, Action> = { 0: "accept", 1: "back", 2: "x", 3: "y", 4: "lb", 5: "rb", 8: "select", 9: "start" };
const DEADZONE = 0.5;
const REPEAT_DELAY = 350;
const REPEAT_RATE = 120;

type PadState = { buttons: boolean[]; dir: Dir | null; next: number };
const padStates = new Map<number, PadState>();
let raf = 0;

function padDir(p: Gamepad): Dir | null {
  const b = (i: number) => !!p.buttons[i]?.pressed;
  if (b(12)) return "up";
  if (b(13)) return "down";
  if (b(14)) return "left";
  if (b(15)) return "right";
  const x = p.axes[0] ?? 0;
  const y = p.axes[1] ?? 0;
  if (Math.max(Math.abs(x), Math.abs(y)) < DEADZONE) return null;
  return Math.abs(x) > Math.abs(y) ? (x > 0 ? "right" : "left") : (y > 0 ? "down" : "up");
}

function poll(now: number) {
  raf = requestAnimationFrame(poll);
  const pads = navigator.getGamepads?.() ?? [];
  for (const p of pads) {
    if (!p || !p.connected) continue;
    const st = padStates.get(p.index) ?? { buttons: [], dir: null, next: 0 };
    padStates.set(p.index, st);
    for (const [idx, action] of Object.entries(BUTTONS)) {
      const i = Number(idx);
      const down = !!p.buttons[i]?.pressed;
      if (down && !st.buttons[i]) { onInputKind?.("gamepad"); dispatch(action); }
      st.buttons[i] = down;
    }
    const dir = padDir(p);
    if (dir !== st.dir) {
      st.dir = dir;
      if (dir) { onInputKind?.("gamepad"); dispatch(dir); st.next = now + REPEAT_DELAY; }
    } else if (dir && now >= st.next) {
      dispatch(dir);
      st.next = now + REPEAT_RATE;
    }
  }
}

let started = false;
/** Installs keyboard handling and starts the gamepad poll loop (idempotent). */
export function start() {
  if (started) return;
  started = true;
  window.addEventListener("keydown", onKey, true);
  raf = requestAnimationFrame(poll);
}

export function stop() {
  started = false;
  window.removeEventListener("keydown", onKey, true);
  cancelAnimationFrame(raf);
}
