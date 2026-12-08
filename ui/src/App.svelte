<script lang="ts">
  import { listen } from "@tauri-apps/api/event";
  import { getCurrentWebview } from "@tauri-apps/api/webview";
  import { onMount } from "svelte";
  import type { Row } from "./lib/api";
  import Breadcrumbs from "./lib/Breadcrumbs.svelte";
  import CommandPalette from "./lib/CommandPalette.svelte";
  import ContextMenu from "./lib/ContextMenu.svelte";
  import ErrorView from "./lib/ErrorView.svelte";
  import { formatBytes } from "./lib/format";
  import Icon from "./lib/Icon.svelte";
  import Inspector from "./lib/Inspector.svelte";
  import Loading from "./lib/Loading.svelte";
  import SearchPanel from "./lib/SearchPanel.svelte";
  import StatusBar from "./lib/StatusBar.svelte";
  import TableView from "./lib/TableView.svelte";
  import { store } from "./lib/store.svelte";
  import Toast from "./lib/Toast.svelte";
  import TreeView from "./lib/TreeView.svelte";
  import Welcome from "./lib/Welcome.svelte";

  const WIDTH_KEY = "gordian.inspectorWidth";
  /** In the real app the native menu owns the shortcuts. In a browser tab
   *  (development bridge) there is no menu, so the page handles them. */
  const native = !(window as unknown as { __GORDIAN_BRIDGE__?: boolean }).__GORDIAN_BRIDGE__;

  function stored(key: string): string | null {
    try {
      return localStorage.getItem(key) ?? localStorage.getItem(key.replace(/^gordian\./, "arbor."));
    } catch {
      return null;
    }
  }

  let inspectorWidth = $state(Number(stored(WIDTH_KEY)) || 400);
  let menu = $state<{ row: Row; x: number; y: number } | null>(null);
  let resizing = $state(false);
  let search = $state<SearchPanel>();
  const tab = $derived(store.tab);

  $effect(() => {
    document.documentElement.dataset.theme = store.theme;
  });

  /** Every command, shared by the native menu, keyboard and buttons. */
  async function action(id: string) {
    const t = store.tab;
    const row = t ? await t.rowAt(t.selected) : undefined;
    switch (id) {
      case "open":
        return store.pickAndOpen();
      case "paste-open":
        return store.openClipboard();
      case "url-open":
        return store.openPalette("url");
      case "palette":
        return store.openPalette("all");
      case "theme":
        return store.toggleTheme();
      case "auto-reload":
        return store.toggleAutoReload();
      case "inspector":
        store.inspectorOpen = !store.inspectorOpen;
        return;
    }
    if (!t) return;
    switch (id) {
      case "goto":
        return store.openPalette("path");
      case "close-tab":
        return store.close();
      case "next-tab":
        return store.cycle(1);
      case "prev-tab":
        return store.cycle(-1);
      case "back":
        return t.goBack();
      case "forward":
        return t.goForward();
      case "find":
        t.openSearch();
        return search?.focus();
      case "find-next":
        return t.gotoHit(t.search.current + 1);
      case "find-prev":
        return t.gotoHit(t.search.current - 1);
      case "collapse":
        return t.collapseAll();
      case "expand":
        return row && t.expandAll(row);
      case "copy-path":
        return row && t.copyPath(row, store.pathStyle);
      case "export":
        return row && t.exportValue(row, "pretty");
      case "table":
        if (t.view.kind === "table") return t.closeTable();
        if (!row || !t.openTable(row)) store.notify("Select an array or object to see it as a table", "warn");
        return;
    }
  }

  onMount(() => {
    void store.init();
    const cleanups: (() => void)[] = [];
    void listen<string>("menu", (e) => void action(e.payload)).then((u) => cleanups.push(u));
    void getCurrentWebview()
      .onDragDropEvent((e) => {
        const p = e.payload;
        if (p.type === "enter" || p.type === "over") store.dragging = true;
        else if (p.type === "leave") store.dragging = false;
        else if (p.type === "drop") {
          store.dragging = false;
          void (async () => {
            for (const path of p.paths) await store.open(path);
          })();
        }
      })
      .then((u) => cleanups.push(u));

    // ⌘C with nothing selected copies the selected node. Handling the copy
    // event (rather than the key) works for the menu item and the shortcut.
    const onCopy = (e: ClipboardEvent) => {
      if (typing() || window.getSelection()?.toString() || !store.tab) return;
      e.preventDefault();
      const t = store.tab;
      void t.rowAt(t.selected).then((row) => row && t.copyValue(row, "text"));
    };
    // ⌘V outside a text field opens the clipboard's JSON in a new tab.
    const onPaste = (e: ClipboardEvent) => {
      if (typing()) return;
      e.preventDefault();
      void store.openClipboard();
    };
    // Mouse side buttons: back and forward, as in a browser.
    const onMouse = (e: MouseEvent) => {
      if (e.button === 3) void store.tab?.goBack();
      if (e.button === 4) void store.tab?.goForward();
    };
    document.addEventListener("copy", onCopy);
    document.addEventListener("paste", onPaste);
    window.addEventListener("mouseup", onMouse);
    return () => {
      cleanups.forEach((u) => u());
      document.removeEventListener("copy", onCopy);
      document.removeEventListener("paste", onPaste);
      window.removeEventListener("mouseup", onMouse);
    };
  });

  function startResize(e: PointerEvent) {
    resizing = true;
    const startX = e.clientX;
    const startW = inspectorWidth;
    const move = (ev: PointerEvent) => {
      inspectorWidth = Math.max(280, Math.min(window.innerWidth * 0.6, startW - (ev.clientX - startX)));
    };
    const up = () => {
      resizing = false;
      try {
        localStorage.setItem(WIDTH_KEY, String(Math.round(inspectorWidth)));
      } catch {
        /* ignore */
      }
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  }

  function typing(): boolean {
    const el = document.activeElement;
    return el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement;
  }

  /** Shortcuts the native menu also defines; handled here only in a browser. */
  const menuKeys: Record<string, string> = {
    o: "open",
    w: "close-tab",
    k: "palette",
    l: "goto",
    f: "find",
    g: "find-next",
    "shift+g": "find-prev",
    i: "inspector",
    e: "expand",
    "shift+e": "collapse",
    "shift+c": "copy-path",
    "shift+s": "export",
    "shift+v": "paste-open",
    "shift+o": "url-open",
    t: "table",
    "[": "back",
    "]": "forward",
    "shift+[": "prev-tab",
    "shift+]": "next-tab",
    "shift+{": "prev-tab",
    "shift+}": "next-tab",
  };

  function onKey(e: KeyboardEvent) {
    const mod = e.metaKey || e.ctrlKey;
    if (e.key === "Escape" && store.tab?.search.open && !store.palette) {
      store.tab.closeSearch();
      return;
    }
    // Ctrl+Tab and ⌘1…9 switch tabs everywhere, like a browser.
    if (e.ctrlKey && e.key === "Tab") {
      e.preventDefault();
      store.cycle(e.shiftKey ? -1 : 1);
      return;
    }
    if (mod && /^[1-9]$/.test(e.key)) {
      const t = e.key === "9" ? store.tabs.at(-1) : store.tabs[Number(e.key) - 1];
      if (t) {
        e.preventDefault();
        store.activate(t);
      }
      return;
    }
    if (native || !mod) return;
    const id = menuKeys[(e.shiftKey ? "shift+" : "") + e.key.toLowerCase()];
    if (!id || (typing() && !["palette", "goto", "find", "open"].includes(id))) return;
    e.preventDefault();
    void action(id);
  }
</script>

<svelte:window onkeydown={onKey} />

<div class="app" class:resizing>
  <header class="toolbar" data-tauri-drag-region>
    {#if tab}
      <div class="nav">
        <button class="icon-btn" title="Back (⌘[)" disabled={tab.back.length === 0} onclick={() => tab.goBack()}>
          <Icon name="back" />
        </button>
        <button class="icon-btn" title="Forward (⌘])" disabled={tab.forward.length === 0} onclick={() => tab.goForward()}>
          <Icon name="forward" />
        </button>
      </div>
      <div class="doc" data-tauri-drag-region>
        <span class="name" title={tab.doc.path}>{tab.doc.name}</span>
        <span class="size">{formatBytes(tab.doc.size)}</span>
      </div>
      <button class="find" class:active={tab.search.open && tab.search.query} onclick={() => action("find")}>
        <Icon name="search" size={14} />
        <span>{tab.search.open && tab.search.query ? tab.search.query : "Search keys and values"}</span>
        <kbd>⌘F</kbd>
      </button>
      <div class="tools">
        <button class="icon-btn" title="Command palette (⌘K)" onclick={() => store.openPalette()}><Icon name="command" /></button>
        <button class="icon-btn" title="Collapse everything (⇧⌘E)" onclick={() => tab.collapseAll()}><Icon name="collapse" /></button>
        <button class="icon-btn" title="Open file (⌘O)" onclick={() => store.pickAndOpen()}><Icon name="open" /></button>
        <button
          class="icon-btn"
          class:on={store.inspectorOpen}
          title="Toggle inspector (⌘I)"
          onclick={() => (store.inspectorOpen = !store.inspectorOpen)}
        >
          <Icon name="panel" />
        </button>
      </div>
    {:else}
      <div class="doc" data-tauri-drag-region></div>
    {/if}
  </header>

  {#if store.tabs.length > 1}
    <div class="tabs" role="tablist">
      {#each store.tabs as t, i (t.key)}
        <div
          class="tab"
          class:on={t === tab}
          role="tab"
          tabindex="0"
          aria-selected={t === tab}
          title={t.doc.path}
          onmousedown={(e) => e.button === 0 && store.activate(t)}
          onauxclick={(e) => e.button === 1 && store.close(t)}
          onkeydown={(e) => e.key === "Enter" && store.activate(t)}
        >
          <Icon name="file" size={13} />
          <span class="tab-name">{t.doc.name}</span>
          {#if i < 9}<span class="tab-key">⌘{i + 1}</span>{/if}
          <button class="tab-close" title="Close tab (⌘W)" onmousedown={(e) => e.stopPropagation()} onclick={() => store.close(t)}>
            <Icon name="close" size={11} stroke={2.2} />
          </button>
        </div>
      {/each}
      <button class="icon-btn tab-new" title="Open file (⌘O)" onclick={() => store.pickAndOpen()}><Icon name="plus" size={14} /></button>
    </div>
  {/if}

  {#if tab && !store.error}
    {#if tab.changed}
      <div class="changed" role="status">
        <Icon name="alert" size={14} />
        <span><b>{tab.doc.name}</b> changed on disk.</span>
        <button class="btn primary" onclick={() => store.reload(tab)}>Reload</button>
        <button class="btn" onclick={() => (store.toggleAutoReload(), store.reload(tab))}>Always reload</button>
        <button class="icon-btn" title="Dismiss" onclick={() => store.dismissChange(tab)}><Icon name="close" size={13} /></button>
      </div>
    {/if}
    {#key tab.key}
      <Breadcrumbs {tab} />
    {/key}
  {/if}

  <main>
    {#if store.error}
      <ErrorView />
    {:else if tab}
      {#key tab.key}
        <div class="work">
          {#if tab.search.open}
            <div class="side"><SearchPanel bind:this={search} {tab} /></div>
          {/if}
          <section class="tree" class:dropping={store.dragging}>
            {#if tab.view.kind === "table"}
              {#key tab.view.node}
                <TableView {tab} node={tab.view.node} label={tab.view.label} />
              {/key}
            {:else}
              <TreeView {tab} oncontext={(row, x, y) => (menu = { row, x, y })} />
            {/if}
          </section>
          {#if store.inspectorOpen}
            <div class="resizer" role="separator" aria-orientation="vertical" onpointerdown={startResize}></div>
            <div class="inspector" style:width="{inspectorWidth}px"><Inspector {tab} /></div>
          {/if}
        </div>
      {/key}
    {:else}
      <Welcome />
    {/if}
  </main>

  <StatusBar />
</div>

<Loading />
<Toast />
{#if menu && tab}
  <ContextMenu {tab} row={menu.row} x={menu.x} y={menu.y} onclose={() => (menu = null)} />
{/if}
{#if store.palette}
  {#key store.palette.seq}
    <CommandPalette mode={store.palette.mode} />
  {/key}
{/if}

<style>
  .app {
    display: flex;
    flex-direction: column;
    height: 100%;
  }
  .app.resizing {
    cursor: col-resize;
  }

  .toolbar {
    flex: none;
    display: flex;
    align-items: center;
    gap: 10px;
    height: 46px;
    /* Room for the macOS traffic lights drawn over the overlay title bar. */
    padding: 0 10px 0 84px;
    background: var(--bg-raised);
    border-bottom: 1px solid var(--border);
  }
  .nav {
    display: flex;
    gap: 2px;
  }
  .nav .icon-btn {
    color: var(--text);
  }
  .nav .icon-btn:disabled {
    color: var(--text-faint);
    opacity: 0.4;
    background: none;
  }
  .doc {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: baseline;
    gap: 10px;
    height: 100%;
    padding-top: 15px;
  }
  .name {
    font-weight: 600;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .size {
    color: var(--text-faint);
    font-size: 12px;
    flex: none;
  }

  .find {
    flex: 0 1 340px;
    display: flex;
    align-items: center;
    gap: 8px;
    height: 30px;
    padding: 0 8px 0 11px;
    border-radius: var(--radius);
    background: var(--bg-sunken);
    border: 1px solid var(--border);
    color: var(--text-faint);
    font-size: 12.5px;
    transition: border-color 0.12s;
  }
  .find:hover {
    border-color: var(--border-strong);
    color: var(--text-muted);
  }
  .find span {
    flex: 1;
    text-align: left;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .find.active {
    color: var(--text);
    border-color: var(--border-strong);
  }
  .tools {
    flex: 1;
    display: flex;
    justify-content: flex-end;
    gap: 2px;
  }

  .tabs {
    flex: none;
    display: flex;
    align-items: flex-end;
    gap: 2px;
    height: 36px;
    padding: 0 8px;
    background: var(--bg-raised);
    border-bottom: 1px solid var(--border);
    overflow-x: auto;
    scrollbar-width: none;
  }
  .tab {
    flex: 0 1 220px;
    min-width: 120px;
    display: flex;
    align-items: center;
    gap: 7px;
    height: 30px;
    padding: 0 6px 0 12px;
    border-radius: 8px 8px 0 0;
    color: var(--text-muted);
    font-size: 12.5px;
    position: relative;
  }
  .tab:hover {
    background: var(--hover);
    color: var(--text);
  }
  .tab.on {
    background: var(--bg);
    color: var(--text);
    box-shadow: inset 0 2px 0 var(--accent), 1px 0 0 var(--border), -1px 0 0 var(--border);
  }
  .tab-name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .tab-key {
    font-size: 10.5px;
    color: var(--text-faint);
    opacity: 0;
  }
  .tab:hover .tab-key {
    opacity: 1;
  }
  .tab-close {
    display: grid;
    place-items: center;
    width: 18px;
    height: 18px;
    border-radius: 4px;
    color: var(--text-faint);
    opacity: 0;
  }
  .tab.on .tab-close,
  .tab:hover .tab-close {
    opacity: 1;
  }
  .tab-close:hover {
    background: var(--hover);
    color: var(--text);
  }
  .tab-new {
    align-self: center;
  }

  main {
    flex: 1;
    min-height: 0;
  }
  .changed {
    flex: none;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 6px 12px;
    font-size: 12.5px;
    color: var(--text);
    background: color-mix(in srgb, var(--warn) 14%, var(--bg-raised));
    border-bottom: 1px solid var(--border);
  }
  .changed :global(svg) {
    color: var(--warn);
  }
  .changed span {
    flex: 1;
  }
  .changed .btn {
    height: 24px;
    padding: 0 10px;
  }
  .work {
    display: flex;
    height: 100%;
  }
  .side {
    flex: none;
    width: 320px;
  }
  .tree {
    flex: 1;
    min-width: 0;
    background: var(--bg);
    transition: box-shadow 0.15s;
  }
  .tree.dropping {
    box-shadow: inset 0 0 0 2px var(--accent);
  }
  .resizer {
    flex: none;
    width: 5px;
    margin-right: -5px;
    position: relative;
    z-index: 2;
    cursor: col-resize;
  }
  .resizer:hover,
  .resizing .resizer {
    background: var(--accent-soft);
  }
  .inspector {
    flex: none;
    min-width: 0;
  }
</style>
