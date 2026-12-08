<script lang="ts">
  import { formatBytes, formatCount, formatDuration } from "./format";
  import { escape as escapeHtml, markMatches } from "./highlight";
  import Icon from "./Icon.svelte";
  import { store, type Tab } from "./store.svelte";

  let { tab }: { tab: Tab } = $props();

  const ITEM_H = 48;
  let input = $state<HTMLInputElement>();
  let list = $state<HTMLDivElement>();
  let listH = $state(0);
  let listTop = $state(0);

  const s = $derived(tab.search);
  const hits = $derived(tab.hits);
  const first = $derived(Math.max(0, Math.floor(listTop / ITEM_H) - 4));
  const last = $derived(Math.min(hits.length, Math.ceil((listTop + listH) / ITEM_H) + 4));
  const shown = $derived(hits.slice(first, last));
  const isQuery = $derived(!s.regex && s.query.trim().startsWith("$"));
  const progress = $derived(s.totalBytes > 0 ? Math.min(1, s.scanned / s.totalBytes) : 0);

  $effect(() => {
    tab.loadHitViews(shown.map((h) => h.node));
  });

  // Keep the current result visible in the list.
  $effect(() => {
    const i = s.current;
    if (!list || i < 0) return;
    const top = i * ITEM_H;
    if (top < list.scrollTop) list.scrollTop = top;
    else if (top + ITEM_H > list.scrollTop + listH) list.scrollTop = top + ITEM_H - listH;
  });

  export function focus() {
    input?.focus();
    input?.select();
  }

  $effect(() => {
    if (s.open) queueMicrotask(focus);
  });

  function onKey(e: KeyboardEvent) {
    if (e.key === "Enter") {
      e.preventDefault();
      if (!s.done && !s.running && hits.length === 0) void tab.runSearch();
      else tab.gotoHit(s.current + (e.shiftKey ? -1 : 1));
    } else if (e.key === "Escape") {
      e.preventDefault();
      tab.closeSearch();
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      tab.gotoHit(s.current + 1);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      tab.gotoHit(s.current - 1);
    }
  }

  function changed() {
    tab.queueSearch();
  }

  function toggle(key: "caseSensitive" | "regex" | "inSelection") {
    s[key] = !s[key];
    void tab.runSearch();
  }

  function useRecent(q: string) {
    s.query = q;
    void tab.runSearch();
    input?.focus();
  }

  function scope(v: "all" | "keys" | "values") {
    s.scope = v;
    void tab.runSearch();
  }
</script>

<aside class="search">
  <div class="box">
    <Icon name="search" size={15} />
    <input
      bind:this={input}
      bind:value={s.query}
      oninput={changed}
      onkeydown={onKey}
      placeholder="Search, or a JSONPath like $..email"
      spellcheck="false"
      autocomplete="off"
    />
    <button class="opt" class:on={s.caseSensitive} title="Match case" onclick={() => toggle("caseSensitive")}>Aa</button>
    <button class="opt" class:on={s.regex} title="Regular expression" onclick={() => toggle("regex")}>.*</button>
  </div>

  <div class="filters">
    <div class="seg" role="radiogroup" aria-label="Search in">
      {#each ["all", "keys", "values"] as const as v (v)}
        <button role="radio" aria-checked={s.scope === v} class:on={s.scope === v} onclick={() => scope(v)}>
          {v === "all" ? "All" : v === "keys" ? "Keys" : "Values"}
        </button>
      {/each}
    </div>
    <button class="chip" class:on={s.inSelection} title="Only search inside the selected node" onclick={() => toggle("inSelection")}>
      <Icon name="target" size={12} /> In selection
    </button>
  </div>

  <div class="status">
    {#if s.error}
      <span class="err"><Icon name="alert" size={13} /> {s.error}</span>
    {:else if s.running}
      <span>Searching… {formatBytes(s.scanned)} of {formatBytes(s.totalBytes)}</span>
    {:else if s.done}
      <span>
        {#if hits.length === 0}No matches{:else}{formatCount(hits.length)}{s.truncated ? "+" : ""}
          {hits.length === 1 ? "match" : "matches"}{/if}
        <span class="faint">· {formatDuration(s.ms)}</span>
      </span>
      {#if hits.length > 0}
        <span class="nav">
          <span class="faint">{s.current + 1}/{formatCount(hits.length)}</span>
          <button class="icon-btn" title="Previous (⇧↵)" onclick={() => tab.gotoHit(s.current - 1)}><Icon name="up" size={14} /></button>
          <button class="icon-btn" title="Next (↵)" onclick={() => tab.gotoHit(s.current + 1)}><Icon name="down" size={14} /></button>
        </span>
      {/if}
    {:else}
      <span class="faint">Type to search, or start with <kbd>$</kbd> for JSONPath</span>
    {/if}
    <div class="bar" style:transform="scaleX({s.running ? progress : 0})"></div>
  </div>

  {#if s.truncated}
    <div class="note">Showing the first 10,000 matches. Narrow the search to see the rest.</div>
  {/if}

  {#if !s.query && store.searches.length > 0}
    <div class="recent">
      <div class="recent-head">
        <span>Recent searches</span>
        <button onclick={() => store.forgetSearches()}>Clear</button>
      </div>
      {#each store.searches as q (q)}
        <button class="recent-item" onclick={() => useRecent(q)}>
          <Icon name="search" size={12} />
          <span>{q}</span>
        </button>
      {/each}
    </div>
  {/if}

  <div class="list" bind:this={list} bind:clientHeight={listH} onscroll={() => (listTop = list?.scrollTop ?? 0)}>
    <div style:height="{hits.length * ITEM_H}px" style:position="relative">
      {#each shown as hit, i (hit.node)}
        {@const view = (void tab.hitViewsVersion, tab.hitView(hit.node))}
        {@const idx = first + i}
        <button
          class="hit"
          class:current={idx === s.current}
          style:top="{idx * ITEM_H}px"
          onclick={() => tab.gotoHit(idx)}
        >
          {#if view}
            <span class="where">{view.label}</span>
            <span class="what tk-{view.kind === 'string' ? 'str' : view.kind}">
              {#if hit.inKey}<span class="in-key">key</span>{/if}
              {@html isQuery ? escapeHtml(view.text) : markMatches(hit.inKey ? (view.path.at(-1)?.v.toString() ?? "") : view.text, s.query, s.caseSensitive, s.regex)}
            </span>
          {:else}
            <span class="where skeleton"></span>
          {/if}
        </button>
      {/each}
    </div>
  </div>
</aside>

<style>
  .search {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-width: 0;
    background: var(--panel);
    border-right: 1px solid var(--border);
  }

  .box {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 12px 12px 8px;
    padding: 0 6px 0 10px;
    height: 34px;
    border-radius: var(--radius);
    background: var(--bg-sunken);
    border: 1px solid var(--border-strong);
    color: var(--text-faint);
    transition: border-color 0.12s, box-shadow 0.12s;
  }
  .box:focus-within {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .box input {
    flex: 1;
    min-width: 0;
    border: none;
    outline: none;
    background: none;
    font-size: 13px;
    color: var(--text);
  }
  .opt {
    font-family: var(--font-mono);
    font-size: 11.5px;
    width: 26px;
    height: 22px;
    border-radius: 5px;
    color: var(--text-faint);
  }
  .opt:hover {
    color: var(--text);
    background: var(--hover);
  }
  .opt.on {
    color: var(--accent);
    background: var(--accent-soft);
  }

  .filters {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    margin: 0 12px 8px;
  }
  .seg {
    display: flex;
    padding: 2px;
    border-radius: 7px;
    background: var(--bg-sunken);
    border: 1px solid var(--border);
  }
  .seg button {
    font-size: 11.5px;
    padding: 2px 10px;
    border-radius: 5px;
    color: var(--text-muted);
  }
  .seg button.on {
    background: var(--bg-raised);
    color: var(--text);
    box-shadow: 0 1px 2px rgba(0, 0, 0, 0.2), inset 0 0 0 1px var(--border-strong);
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: 11.5px;
    padding: 3px 9px;
    border-radius: 12px;
    border: 1px solid var(--border);
    color: var(--text-muted);
  }
  .chip.on {
    color: var(--accent);
    border-color: var(--accent);
    background: var(--accent-soft);
  }

  .status {
    position: relative;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    min-height: 32px;
    padding: 0 8px 0 14px;
    font-size: 12px;
    color: var(--text-muted);
    border-bottom: 1px solid var(--border);
  }
  .status .faint {
    color: var(--text-faint);
  }
  .err {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    color: var(--danger);
  }
  .nav {
    display: inline-flex;
    align-items: center;
    gap: 2px;
  }
  .nav .faint {
    margin-right: 4px;
    font-variant-numeric: tabular-nums;
  }
  .bar {
    position: absolute;
    left: 0;
    right: 0;
    bottom: -1px;
    height: 2px;
    background: var(--accent);
    transform-origin: left;
    transition: transform 0.15s;
  }
  .note {
    padding: 8px 14px;
    font-size: 11.5px;
    color: var(--warn);
    border-bottom: 1px solid var(--border);
  }

  .list {
    flex: 1;
    overflow-y: auto;
    min-height: 0;
  }
  .hit {
    position: absolute;
    left: 6px;
    right: 6px;
    height: 44px;
    display: flex;
    flex-direction: column;
    justify-content: center;
    gap: 2px;
    padding: 0 10px;
    border-radius: var(--radius-sm);
    text-align: left;
  }
  .hit:hover {
    background: var(--hover);
  }
  .hit.current {
    background: var(--sel-strong);
  }
  .where {
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--text-faint);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    width: 100%;
  }
  .what {
    font-family: var(--font-mono);
    font-size: 12px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    width: 100%;
  }
  .in-key {
    font-family: var(--font-ui);
    font-size: 10px;
    font-weight: 600;
    text-transform: uppercase;
    padding: 0 4px;
    margin-right: 6px;
    border-radius: 3px;
    color: var(--tk-key);
    border: 1px solid currentColor;
  }
  .recent {
    padding: 8px 6px;
    border-bottom: 1px solid var(--border);
  }
  .recent-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 2px 8px 6px;
    font-size: 11px;
    font-weight: 600;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    color: var(--text-faint);
  }
  .recent-head button {
    font-size: 11px;
    font-weight: 500;
    letter-spacing: 0;
    text-transform: none;
    color: var(--text-faint);
  }
  .recent-head button:hover {
    color: var(--text);
  }
  .recent-item {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    padding: 5px 8px;
    border-radius: var(--radius-sm);
    font-family: var(--font-mono);
    font-size: 12px;
    color: var(--text-muted);
    text-align: left;
  }
  .recent-item:hover {
    background: var(--hover);
    color: var(--text);
  }
  .recent-item span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .skeleton {
    height: 9px;
    width: 60%;
    border-radius: 5px;
    background: var(--hover);
  }
</style>
