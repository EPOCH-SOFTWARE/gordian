// Development-only: run the UI in a normal browser tab against the running
// app through the HTTP bridge in src-tauri/src/devbridge.rs. Tauri's own
// mocking API stands in for the IPC layer; every command is forwarded as-is.
// Not included in production builds (see main.ts).

import { emit } from "@tauri-apps/api/event";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";

export function installBridge(): void {
  // Tells the app there is no native menu, so it handles shortcuts itself.
  (window as unknown as { __GORDIAN_BRIDGE__: boolean }).__GORDIAN_BRIDGE__ = true;
  const openParam = new URLSearchParams(location.search).get("open");
  mockWindows("main");
  mockIPC(
    async (cmd, payload) => {
      if (cmd === "plugin:dialog|open") return window.prompt("Path of the file to open");
      if (cmd === "plugin:dialog|save") return window.prompt("Save to path");
      if (cmd.startsWith("plugin:")) return null;
      if (cmd === "take_pending_paths" && openParam) return [openParam];
      const res = await fetch(`/__bridge/invoke/${cmd}`, { method: "POST", body: JSON.stringify(payload ?? {}) });
      const body: unknown = await res.json();
      if (!res.ok) throw body;
      return body;
    },
    { shouldMockEvents: true },
  );
  const poll = async () => {
    try {
      const events = (await (await fetch("/__bridge/events")).json()) as { event: string; payload: unknown }[];
      for (const e of events) await emit(e.event, e.payload);
    } catch {
      /* app restarting; keep polling */
    }
    setTimeout(poll, 80);
  };
  void poll();
}
