<script lang="ts">
  import type { Paths, Row } from "./api";
  import Icon from "./Icon.svelte";
  import { store, type Tab } from "./store.svelte";

  let { tab, row, x, y, onclose }: { tab: Tab; row: Row; x: number; y: number; onclose: () => void } = $props();

  let menu = $state<HTMLDivElement>();
  let pos = $state({ left: 0, top: 0 });
  const container = $derived(row.len !== null);

  // Open where the user clicked, flipped to stay inside the window.
  $effect(() => {
    if (!menu) return;
    const r = menu.getBoundingClientRect();
    pos = {
      left: Math.min(x, window.innerWidth - r.width - 8),
      top: Math.min(y, window.innerHeight - r.height - 8),
    };
  });

  $effect(() => {
    const close = (e: Event) => {
      if (menu && e.target instanceof Node && menu.contains(e.target)) return;
      onclose();
    };
    // Escape closes only the menu, not whatever is underneath it.
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopImmediatePropagation();
      onclose();
    };
    window.addEventListener("mousedown", close, true);
    window.addEventListener("keydown", key, true);
    window.addEventListener("blur", onclose);
    return () => {
      window.removeEventListener("mousedown", close, true);
      window.removeEventListener("keydown", key, true);
      window.removeEventListener("blur", onclose);
    };
  });

  function run(fn: () => unknown) {
    onclose();
    void fn();
  }

  const pathStyles: { id: keyof Paths; label: string }[] = [
    { id: "js", label: "JavaScript" },
    { id: "python", label: "Python" },
    { id: "jsonpath", label: "JSONPath" },
    { id: "jq", label: "jq" },
    { id: "pointer", label: "JSON Pointer" },
  ];
</script>

<div class="menu" bind:this={menu} style:left="{pos.left}px" style:top="{pos.top}px" role="menu">
  <button role="menuitem" onclick={() => run(() => tab.copyValue(row, "text"))}>
    <Icon name="copy" size={14} /> Copy value <kbd>⌘C</kbd>
  </button>
  {#if container}
    <button role="menuitem" onclick={() => run(() => tab.copyValue(row, "minified"))}>
      <span class="sp"></span> Copy as minified JSON
    </button>
  {/if}
  {#if row.key !== null}
    <button role="menuitem" onclick={() => run(() => store.copyText(row.key ?? "", "key"))}>
      <span class="sp"></span> Copy key
    </button>
  {/if}
  <div class="sep"></div>
  <div class="label">Copy path as</div>
  {#each pathStyles as p (p.id)}
    <button role="menuitem" onclick={() => run(() => tab.copyPath(row, p.id))}>
      <span class="sp"></span> {p.label}
      {#if p.id === "js"}<kbd>⇧⌘C</kbd>{/if}
    </button>
  {/each}
  <div class="sep"></div>
  {#if container && (row.len ?? 0) > 0}
    <button role="menuitem" onclick={() => run(() => tab.openTable(row))}>
      <Icon name="table" size={14} /> Open as table <kbd>⌘T</kbd>
    </button>
  {/if}
  {#if container}
    <button role="menuitem" onclick={() => run(() => tab.expandAll(row))}>
      <Icon name="expand" size={14} /> Expand all below <kbd>⌘E</kbd>
    </button>
  {/if}
  <button role="menuitem" onclick={() => run(() => tab.collapseAll())}>
    <Icon name="collapse" size={14} /> Collapse everything <kbd>⇧⌘E</kbd>
  </button>
  {#if container}
    <button
      role="menuitem"
      onclick={() =>
        run(() => {
          tab.search.inSelection = true;
          tab.openSearch();
        })}
    >
      <Icon name="search" size={14} /> Search in this node
    </button>
  {/if}
  <div class="sep"></div>
  <button role="menuitem" onclick={() => run(() => tab.exportValue(row, "pretty"))}>
    <Icon name="download" size={14} /> Export as formatted JSON…
  </button>
  <button role="menuitem" onclick={() => run(() => tab.exportValue(row, "minified"))}>
    <span class="sp"></span> Export as minified JSON…
  </button>
</div>

<style>
  .menu {
    position: fixed;
    z-index: 60;
    min-width: 240px;
    padding: 5px;
    border-radius: 10px;
    background: var(--bg-raised);
    border: 1px solid var(--border-strong);
    box-shadow: var(--shadow);
    font-size: 12.5px;
  }
  button {
    display: flex;
    align-items: center;
    gap: 9px;
    width: 100%;
    padding: 5px 9px;
    border-radius: 6px;
    text-align: left;
    color: var(--text);
  }
  button:hover {
    background: var(--accent);
    color: var(--accent-ink);
  }
  button:hover kbd {
    color: inherit;
    border-color: transparent;
    background: transparent;
  }
  button :global(svg) {
    color: var(--text-muted);
  }
  button:hover :global(svg) {
    color: inherit;
  }
  kbd {
    margin-left: auto;
    border: none;
    background: none;
    padding: 0;
    color: var(--text-faint);
  }
  .sp {
    width: 14px;
    flex: none;
  }
  .sep {
    height: 1px;
    margin: 5px 4px;
    background: var(--border);
  }
  .label {
    padding: 3px 9px 2px;
    font-size: 11px;
    color: var(--text-faint);
  }
</style>
