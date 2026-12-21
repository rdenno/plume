// The Android back button walks the WebView's history (Tauri's default), so every open layer
// (a dialog, a game page, a tab other than the start one) owns one history entry. Back pops
// the entry, and the topmost layer closes. Does nothing until enabled.

type Layer = { close: () => void; rank: number };

const layers: Layer[] = [];
/** History entries currently owned by layers. */
let depth = 0;
let rewinding = false;
let queued = false;
let enabled = false;

/** Make the history match the number of open layers (batched: layers change in bursts). */
function reconcile() {
  queued = false;
  if (rewinding) return;
  while (depth < layers.length) history.pushState({ plume: ++depth }, "");
  if (depth > layers.length) {
    rewinding = true;
    history.go(layers.length - depth);
  }
}
function schedule() {
  if (queued) return;
  queued = true;
  queueMicrotask(reconcile);
}

function onPop(e: PopStateEvent) {
  depth = (e.state as { plume?: number } | null)?.plume ?? 0;
  if (rewinding) rewinding = false;
  else {
    // The user went back: close from the highest rank down, latest first.
    while (layers.length > depth) {
      let top = 0;
      layers.forEach((l, i) => { if (l.rank >= layers[top].rank) top = i; });
      layers.splice(top, 1)[0].close();
    }
  }
  schedule();
}

export function enableBack() {
  if (enabled) return;
  enabled = true;
  history.replaceState({ plume: 0 }, "");
  window.addEventListener("popstate", onPop);
}

/** Register an open layer; call the result when it closes some other way. */
export function backLayer(close: () => void, rank = 1): () => void {
  if (!enabled) return () => {};
  const layer = { close, rank };
  layers.push(layer);
  schedule();
  return () => {
    const i = layers.indexOf(layer);
    if (i < 0) return;
    layers.splice(i, 1);
    schedule();
  };
}
