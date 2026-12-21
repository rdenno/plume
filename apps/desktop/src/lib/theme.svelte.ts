// The UI theme. `public/theme-boot.js` puts the saved id on <html data-theme> before first paint;
// all styling hangs off that attribute (see src/themes/). Components only check `theme.graphite`
// where the Graphite layout needs markup that Classic does not have.
export type ThemeId = "graphite" | "classic";

export const THEMES: { id: ThemeId; name: string; blurb: string }[] = [
  { id: "graphite", name: "Graphite", blurb: "Dense, square-edged slate with acrylic surfaces and artwork behind it" },
  { id: "classic", name: "Classic", blurb: "The original rounded navy and sky-blue look" },
];

const KEY = "plume.theme";

function saved(): ThemeId {
  let id: string | null | undefined = document.documentElement.dataset.theme;
  if (!id) {
    try { id = localStorage.getItem(KEY); } catch { /* storage unavailable: keep the default */ }
  }
  return id === "classic" ? "classic" : "graphite";
}

class Theme {
  id = $state<ThemeId>(saved());

  constructor() {
    // theme-boot.js normally did this already; without the attribute the Classic base CSS
    // would show under Graphite's markup.
    document.documentElement.dataset.theme = this.id;
  }

  get graphite(): boolean {
    return this.id === "graphite";
  }

  set(id: ThemeId) {
    this.id = id;
    document.documentElement.dataset.theme = id;
    try { localStorage.setItem(KEY, id); } catch { /* not persisted */ }
  }
}

export const theme = new Theme();
