import { mount } from "svelte";
import "./themes/classic.css";
import "./app.css";
import "./themes/graphite/tokens.css";
import "./themes/graphite/desktop.css";
import "./themes/graphite/discover.css";
import "./themes/graphite/overlays.css";
import "./themes/graphite/bigpicture.css";
// Last, so its rules win over both themes on phones and tablets.
import "./themes/mobile.css";
import App from "./App.svelte";

// Browser preview harness (dev server only; tree-shaken from production builds).
if (import.meta.env.DEV && new URLSearchParams(location.search).has("mock")) {
  await import("../dev/mock");
}

export default mount(App, { target: document.getElementById("app")! });
