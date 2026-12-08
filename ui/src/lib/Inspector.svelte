<script lang="ts">
  import type { Paths } from "./api";
  import { formatBytes, formatCount } from "./format";
  import { highlightJson } from "./highlight";
  import Icon from "./Icon.svelte";
  import { store, type Tab } from "./store.svelte";

  let { tab }: { tab: Tab } = $props();

  const styles: { id: keyof Paths; label: string }[] = [
    { id: "js", label: "JS" },
    { id: "python", label: "Python" },
    { id: "jsonpath", label: "JSONPath" },
    { id: "jq", label: "jq" },
    { id: "pointer", label: "Pointer" },
  ];

  const d = $derived(tab.detail);
  const title = $derived.by(() => {
    if (!d) return "";
    if (d.key !== null) return d.key;
    const last = d.crumbs[d.crumbs.length - 1];
    return last?.label ?? "root";
  });
  const html = $derived(d && d.kind !== "string" ? highlightJson(d.text) : "");
  const kindLabel: Record<string, string> = {
    object: "Object",
    array: "Array",
    string: "String",
    number: "Number",
    bool: "Boolean",
    null: "Null",
  };

  async function selectedRow() {
    return tab.rowAt(tab.selected);
  }

  async function copy(format: "text" | "minified") {
    const row = await selectedRow();
    if (row) await tab.copyValue(row, format);
  }

  async function openTable() {
    const row = await selectedRow();
    if (row) tab.openTable(row);
  }

  async function exportIt() {
    const row = await selectedRow();
    if (row) await tab.exportValue(row, "pretty");
  }
</script>

<aside class="inspector">
  {#if d}
    <header>
      <div class="title" title={title}>{title}</div>
      <div class="meta">
        <span class="pill {d.kind}">{kindLabel[d.kind]}</span>
        {#if d.len !== null}
          <span>{formatCount(d.len)} {d.kind === "object" ? (d.len === 1 ? "key" : "keys") : d.len === 1 ? "item" : "items"}</span>
        {/if}
        <span>{formatBytes(d.bytes)}</span>
        <span class="faint" title="Byte offset of this value in the file">@ {formatCount(d.offset)}</span>
      </div>
    </header>

    <section class="path">
      <div class="tabs" role="tablist">
        {#each styles as s (s.id)}
          <button
            role="tab"
            aria-selected={store.pathStyle === s.id}
            class:on={store.pathStyle === s.id}
            onclick={() => (store.pathStyle = s.id)}>{s.label}</button
          >
        {/each}
      </div>
      <div class="path-line">
        <code title={d.paths[store.pathStyle]}>{d.paths[store.pathStyle] || "(root)"}</code>
        <button class="icon-btn" title="Copy path" onclick={() => store.copyText(d.paths[store.pathStyle], "path")}>
          <Icon name="copy" size={14} />
        </button>
      </div>
    </section>

    <section class="value">
      <div class="value-head">
        <span>Value</span>
        <div class="actions">
          <button class="icon-btn" title="Copy value (⌘C)" onclick={() => copy("text")}><Icon name="copy" size={14} /></button>
          {#if d.kind === "object" || d.kind === "array"}
            <button class="icon-btn" title="Copy minified" onclick={() => copy("minified")}><Icon name="lines" size={14} /></button>
            {#if (d.len ?? 0) > 0}
              <button class="icon-btn" title="Open as table (⌘T)" onclick={openTable}><Icon name="table" size={14} /></button>
            {/if}
          {/if}
          <button class="icon-btn" title="Export to file…" onclick={exportIt}><Icon name="download" size={14} /></button>
        </div>
      </div>
      {#if d.kind === "string"}
        <pre class="code string">{d.text}</pre>
      {:else}
        <pre class="code">{@html html}</pre>
      {/if}
      {#if d.truncated}
        <div class="truncated">
          Showing the first {formatBytes(d.text.length)} of {formatBytes(d.bytes)}.
          <button onclick={exportIt}>Export</button> to get all of it.
        </div>
      {/if}
    </section>
  {:else}
    <div class="empty">
      <Icon name="target" size={22} />
      <p>Select a node to inspect it</p>
    </div>
  {/if}
</aside>

<style>
  .inspector {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-width: 0;
    background: var(--panel);
    border-left: 1px solid var(--border);
  }

  header {
    padding: 14px 16px 12px;
    border-bottom: 1px solid var(--border);
  }
  .title {
    font-family: var(--font-mono);
    font-size: 14px;
    font-weight: 600;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    margin-bottom: 6px;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px;
    color: var(--text-muted);
    font-size: 12px;
  }
  .faint {
    color: var(--text-faint);
  }
  .pill {
    font-size: 11px;
    font-weight: 600;
    padding: 1px 8px;
    border-radius: 10px;
    background: var(--bg-sunken);
    border: 1px solid var(--border);
  }
  .pill.object,
  .pill.array {
    color: var(--accent);
  }
  .pill.string {
    color: var(--tk-str);
  }
  .pill.number {
    color: var(--tk-num);
  }
  .pill.bool {
    color: var(--tk-bool);
  }
  .pill.null {
    color: var(--tk-null);
  }

  .path {
    padding: 10px 16px 12px;
    border-bottom: 1px solid var(--border);
  }
  .tabs {
    display: flex;
    gap: 2px;
    margin-bottom: 8px;
  }
  .tabs button {
    font-size: 11.5px;
    padding: 3px 8px;
    border-radius: 5px;
    color: var(--text-muted);
  }
  .tabs button:hover {
    color: var(--text);
    background: var(--hover);
  }
  .tabs button.on {
    color: var(--text);
    background: var(--bg-sunken);
    box-shadow: inset 0 0 0 1px var(--border-strong);
  }
  .path-line {
    display: flex;
    align-items: center;
    gap: 6px;
    background: var(--bg-sunken);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    padding: 2px 2px 2px 10px;
  }
  .path-line code::-webkit-scrollbar {
    display: none;
  }
  .path-line code {
    flex: 1;
    font-family: var(--font-mono);
    font-size: 12px;
    white-space: nowrap;
    overflow-x: auto;
    scrollbar-width: none;
    padding: 5px 0;
    user-select: text;
    -webkit-user-select: text;
  }

  .value {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  .value-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 8px 10px 6px 16px;
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    color: var(--text-faint);
  }
  .actions {
    display: flex;
    gap: 2px;
  }
  .code {
    flex: 1;
    margin: 0 10px 10px;
    padding: 12px 14px;
    overflow: auto;
    font-family: var(--font-mono);
    font-size: 12px;
    line-height: 1.55;
    background: var(--bg-sunken);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    user-select: text;
    -webkit-user-select: text;
    cursor: text;
    tab-size: 2;
  }
  .code.string {
    white-space: pre-wrap;
    word-break: break-word;
    color: var(--tk-str);
  }
  .truncated {
    margin: -2px 10px 12px;
    padding: 8px 12px;
    font-size: 12px;
    color: var(--text-muted);
    background: var(--accent-soft);
    border-radius: var(--radius-sm);
  }
  .truncated button {
    color: var(--accent);
    text-decoration: underline;
    cursor: pointer;
  }

  .empty {
    flex: 1;
    display: grid;
    place-content: center;
    justify-items: center;
    gap: 8px;
    color: var(--text-faint);
  }
  .empty p {
    margin: 0;
  }
</style>
