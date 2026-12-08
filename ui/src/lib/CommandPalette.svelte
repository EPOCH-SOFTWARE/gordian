<script lang="ts">
  // ⌘K: one keyboard-driven entry point to everything. Recent files, open
  // tabs, every action, and "go to path" (⌘L opens it in path mode).

  import { formatBytes } from "./format";
  import Icon, { type IconName } from "./Icon.svelte";
  import { store } from "./store.svelte";

  interface Item {
    id: string;
    group: string;
    label: string;
    hint?: string;
    icon: IconName;
    keys?: string;
    run: () => unknown;
  }

  let { mode }: { mode: "all" | "path" | "url" } = $props();

  let query = $state("");
  let active = $state(0);
  let error = $state("");
  let input = $state<HTMLInputElement>();
  let listEl = $state<HTMLDivElement>();

  $effect(() => {
    queueMicrotask(() => input?.focus());
  });

  /** Does the text look like a path rather than a search for an item? */
  function looksLikePath(q: string): boolean {
    return /^[$./[]/.test(q) || (/[.[]/.test(q) && !/\s/.test(q));
  }

  /** Subsequence match with a bonus for word starts; -1 means no match. */
  function score(text: string, q: string): number {
    if (!q) return 0;
    const t = text.toLowerCase();
    const needle = q.toLowerCase();
    if (t.includes(needle)) return 100 - t.indexOf(needle);
    let ti = 0;
    let s = 0;
    for (const ch of needle) {
      const found = t.indexOf(ch, ti);
      if (found < 0) return -1;
      s += found === 0 || t[found - 1] === " " ? 3 : 1;
      ti = found + 1;
    }
    return s;
  }

  async function selectedRow() {
    const tab = store.tab;
    return tab ? tab.rowAt(tab.selected) : undefined;
  }

  const items = $derived.by((): Item[] => {
    const tab = store.tab;
    const out: Item[] = [];
    const q = query.trim();

    if (/^https?:\/\/\S+$/i.test(q) || (mode === "url" && q)) {
      out.push({
        id: "url",
        group: "Open URL",
        label: q,
        hint: "Download and open",
        icon: "download",
        keys: "↵",
        run: () => store.openUrl(q),
      });
    }
    if (mode === "url") return out;

    if (tab && q && (mode === "path" || looksLikePath(q))) {
      out.push({
        id: "path",
        group: "Go to path",
        label: q,
        hint: "Jump to this path",
        icon: "target",
        keys: "↵",
        run: async () => {
          const err = await tab.goToPath(q);
          if (err) {
            error = err;
            return false;
          }
        },
      });
    }
    if (mode === "path") return out;

    if (store.tabs.length > 1) {
      for (const t of store.tabs) {
        if (t === tab) continue;
        out.push({ id: `tab-${t.key}`, group: "Open tabs", label: t.doc.name, hint: formatBytes(t.doc.size), icon: "file", run: () => store.activate(t) });
      }
    }
    for (const r of store.recent) {
      if (store.tabs.some((t) => t.doc.path === r.path)) continue;
      out.push({ id: `recent-${r.path}`, group: "Recent files", label: r.name, hint: r.path, icon: "file", run: () => store.open(r.path) });
    }

    const actions: Omit<Item, "group">[] = [
      { id: "open", label: "Open file…", icon: "open", keys: "⌘O", run: () => store.pickAndOpen() },
      { id: "auto-reload", label: store.autoReload ? "Turn off auto-reload of changed files" : "Reload files automatically when they change", icon: "open", run: () => store.toggleAutoReload() },
      { id: "url-open", label: "Open URL…", icon: "download", keys: "⇧⌘O", run: () => { store.openPalette("url"); return false; } },
      { id: "paste-open", label: "Open JSON from the clipboard", icon: "copy", keys: "⇧⌘V", run: () => store.openClipboard() },
      { id: "theme", label: `Switch to ${store.theme === "dark" ? "light" : "dark"} theme`, icon: store.theme === "dark" ? "sun" : "moon", run: () => store.toggleTheme() },
    ];
    if (tab) {
      actions.unshift(
        { id: "goto", label: "Go to path…", icon: "target", keys: "⌘L", run: () => store.openPalette("path") },
        { id: "search", label: "Search keys and values", icon: "search", keys: "⌘F", run: () => tab.openSearch() },
        { id: "back", label: "Go back", icon: "back", keys: "⌘[", run: () => tab.goBack() },
        { id: "forward", label: "Go forward", icon: "forward", keys: "⌘]", run: () => tab.goForward() },
        { id: "copy", label: "Copy selected value", icon: "copy", keys: "⌘C", run: async () => { const r = await selectedRow(); if (r) await tab.copyValue(r, "text"); } },
        { id: "copypath", label: "Copy path of selection", icon: "copy", keys: "⇧⌘C", run: async () => { const r = await selectedRow(); if (r) await tab.copyPath(r, store.pathStyle); } },
        {
          id: "table",
          label: tab.view.kind === "table" ? "Back to the tree" : "Open selection as a table",
          icon: "table",
          keys: "⌘T",
          run: async () => {
            if (tab.view.kind === "table") return tab.closeTable();
            const r = await selectedRow();
            if (!r || !tab.openTable(r)) store.notify("Select an array or object to see it as a table", "warn");
          },
        },
        { id: "expand", label: "Expand everything below selection", icon: "expand", keys: "⌘E", run: async () => { const r = await selectedRow(); if (r) await tab.expandAll(r); } },
        { id: "collapse", label: "Collapse everything", icon: "collapse", keys: "⇧⌘E", run: () => tab.collapseAll() },
        { id: "export", label: "Export selection as JSON…", icon: "download", run: async () => { const r = await selectedRow(); if (r) await tab.exportValue(r, "pretty"); } },
        { id: "inspector", label: `${store.inspectorOpen ? "Hide" : "Show"} inspector`, icon: "panel", keys: "⌘I", run: () => (store.inspectorOpen = !store.inspectorOpen) },
        { id: "close", label: "Close tab", icon: "close", keys: "⌘W", run: () => store.close() },
      );
    }
    for (const a of actions) out.push({ ...a, group: "Actions" });

    if (!q || out[0]?.id === "path") return out.filter((i) => i.id === "path" || !q || score(i.label, q) >= 0);
    return out
      .map((i) => ({ i, s: Math.max(score(i.label, q), i.hint ? score(i.hint, q) - 20 : -1) }))
      .filter((x) => x.s >= 0)
      .sort((a, b) => b.s - a.s)
      .map((x) => x.i);
  });

  $effect(() => {
    void query;
    active = 0;
    error = "";
  });

  $effect(() => {
    const el = listEl?.querySelector<HTMLElement>(`[data-i="${active}"]`);
    el?.scrollIntoView({ block: "nearest" });
  });

  async function run(item: Item | undefined) {
    if (!item) return;
    const keepOpen = (await item.run()) === false;
    if (!keepOpen) store.closePalette();
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      active = Math.min(items.length - 1, active + 1);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      active = Math.max(0, active - 1);
    } else if (e.key === "Enter") {
      e.preventDefault();
      void run(items[active]);
    } else if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      store.closePalette();
    }
  }
</script>

<div class="scrim" role="presentation" onmousedown={() => store.closePalette()}>
  <div class="palette" role="dialog" aria-label="Command palette" tabindex="-1" onmousedown={(e) => e.stopPropagation()}>
    <div class="field">
      <Icon name={mode === "path" ? "target" : mode === "url" ? "download" : "search"} size={16} />
      <input
        bind:this={input}
        bind:value={query}
        onkeydown={onKey}
        placeholder={mode === "path"
          ? "Type a path, e.g. users[3].address.city or $.users[0]"
          : mode === "url"
            ? "Paste the URL of a JSON file or API endpoint"
            : "Search files and actions, type a path, or paste a URL"}
        spellcheck="false"
        autocomplete="off"
      />
      <kbd>esc</kbd>
    </div>
    {#if error}
      <div class="error"><Icon name="alert" size={13} /> {error}</div>
    {/if}
    <div class="list" bind:this={listEl}>
      {#each items as item, i (item.id)}
        {#if i === 0 || items[i - 1].group !== item.group}
          <div class="group">{item.group}</div>
        {/if}
        <button class="item" class:on={i === active} data-i={i} onmousemove={() => (active = i)} onclick={() => run(item)}>
          <span class="icon"><Icon name={item.icon} size={15} /></span>
          <span class="label">{item.label}</span>
          {#if item.hint}<span class="hint">{item.hint}</span>{/if}
          {#if item.keys}<kbd>{item.keys}</kbd>{/if}
        </button>
      {:else}
        <div class="empty">
          {mode === "path" ? "Paths look like users[3].name, $.a.b or /a/0" : mode === "url" ? "Addresses start with https://" : "No matching files or actions"}
        </div>
      {/each}
    </div>
  </div>
</div>

<style>
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 80;
    display: flex;
    justify-content: center;
    padding-top: 12vh;
    background: color-mix(in srgb, var(--bg) 40%, transparent);
  }
  .palette {
    width: min(640px, calc(100% - 32px));
    max-height: 60vh;
    display: flex;
    flex-direction: column;
    border-radius: 14px;
    background: var(--bg-raised);
    border: 1px solid var(--border-strong);
    box-shadow: var(--shadow);
    overflow: hidden;
    align-self: flex-start;
  }
  .field {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 0 14px;
    height: 52px;
    border-bottom: 1px solid var(--border);
    color: var(--text-faint);
  }
  .field input {
    flex: 1;
    border: none;
    outline: none;
    background: none;
    font-size: 15px;
    color: var(--text);
  }
  .error {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 8px 16px;
    font-size: 12.5px;
    color: var(--danger);
    border-bottom: 1px solid var(--border);
  }
  .list {
    overflow-y: auto;
    padding: 6px;
  }
  .group {
    padding: 8px 10px 4px;
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    color: var(--text-faint);
  }
  .item {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    height: 36px;
    padding: 0 10px;
    border-radius: 8px;
    text-align: left;
  }
  .item.on {
    background: var(--sel-strong);
  }
  .icon {
    display: grid;
    place-items: center;
    color: var(--text-muted);
  }
  .label {
    flex: none;
    max-width: 60%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 13.5px;
  }
  .hint {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 12px;
    color: var(--text-faint);
  }
  .item kbd {
    margin-left: auto;
  }
  .empty {
    padding: 18px 12px;
    color: var(--text-faint);
    font-size: 13px;
  }
</style>
