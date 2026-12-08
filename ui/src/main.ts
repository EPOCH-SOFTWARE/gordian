import { mount } from "svelte";
import "./app.css";
import App from "./App.svelte";

// Outside the Tauri webview during development, talk to the running app
// over the dev bridge. `import.meta.env.DEV` is false in production builds,
// so this branch and the bridge module are dropped entirely.
if (import.meta.env.DEV && !("__TAURI_INTERNALS__" in window)) {
  const { installBridge } = await import("./dev/bridge");
  installBridge();
}

mount(App, { target: document.getElementById("app")! });
