import { mount } from "svelte";
import "./app.css";
import App from "./App.svelte";

// Browser preview harness (dev server only; tree-shaken from production builds).
if (import.meta.env.DEV && new URLSearchParams(location.search).has("mock")) {
  await import("../dev/mock");
}

export default mount(App, { target: document.getElementById("app")! });
