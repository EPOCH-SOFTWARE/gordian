import { defineConfig } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";

// Tauri serves the dev build from a fixed port and loads the production
// build from ../dist; both paths are referenced in src-tauri/tauri.conf.json.
export default defineConfig({
  root: "ui",
  plugins: [svelte({ configFile: "../svelte.config.js" })],
  clearScreen: false,
  build: {
    outDir: "../dist",
    emptyOutDir: true,
    // WKWebView on macOS 13+ is the oldest engine we ship to.
    target: "safari16",
  },
  server: {
    port: 1420,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**", "**/target/**", "**/bench-data/**"] },
    // Development-only: lets the UI run in a browser against the running app
    // (see src-tauri/src/devbridge.rs).
    proxy: { "/__bridge": { target: "http://127.0.0.1:1430", rewrite: (p) => p.replace(/^\/__bridge/, "") } },
  },
});
