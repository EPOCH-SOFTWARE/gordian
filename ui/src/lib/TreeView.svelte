<script lang="ts">
  // Virtualised tree with its own scrolling.
  //
  // A native scroll container cannot be made 10 million rows tall: WebKit
  // caps element heights far below that. So scrolling is a number
  // (`scrollTop`) we own. Wheel and trackpad deltas move it, a custom
  // scrollbar drags it, and only the rows inside the viewport exist in the
  // DOM. Rendering cost depends on window height, never on file size.

  import { untrack } from "svelte";
  import type { Row } from "./api";
  import { countBadge, formatCount } from "./format";
  import Icon from "./Icon.svelte";
  import type { Tab } from "./store.svelte";

  // The parent keys this component by tab, so `tab` never changes for the
  // lifetime of an instance.
  let { tab, oncontext }: { tab: Tab; oncontext: (row: Row, x: number, y: number) => void } = $props();

  const ROW_H = 24;
  const INDENT = 16;

  let viewport = $state<HTMLDivElement>();
  let height = $state(0);
  let scrollTop = $state(untrack(() => tab.scrollTop));
  let scrolling = $state(false);
  let dragging = $state(false);
  let hoverBar = $state(false);
  let scrollTimer: ReturnType<typeof setTimeout> | undefined;

  const contentH = $derived(tab.total * ROW_H);
  const maxScroll = $derived(Math.max(0, contentH - height));
  const first = $derived(Math.floor(scrollTop / ROW_H));
  const count = $derived(Math.ceil(height / ROW_H) + 1);
  const offset = $derived(first * ROW_H - scrollTop);
  const pageRows = $derived(Math.max(1, Math.floor(height / ROW_H) - 1));

  const visible = $derived.by(() => {
    void tab.rowsVersion;
    void tab.generation;
    const end = Math.min(first + count, tab.total);
    const out: { r: number; row: Row | undefined }[] = [];
    for (let r = first; r < end; r++) out.push({ r, row: tab.peek(r) });
    return out;
  });

  // Put keyboard focus on the tree when a tab appears and when search
  // closes, so arrow keys work immediately without a click.
  $effect(() => {
    if (!tab.search.open) queueMicrotask(() => viewport?.focus({ preventScroll: true }));
  });

  $effect(() => {
    tab.scrollTop = scrollTop;
  });

  // Keep the scroll position valid when the tree shrinks.
  $effect(() => {
    if (scrollTop > maxScroll) scrollTop = maxScroll;
  });

  // Fetch what is on screen plus a margin in each direction.
  $effect(() => {
    void tab.generation;
    tab.prefetch(first - 64, first + count + 64);
  });

  // Scroll requests from elsewhere (selection, search, reveal).
  $effect(() => {
    const req = tab.scrollRequest;
    if (!req) return;
    untrack(() => {
      const top = req.row * ROW_H;
      const inView = top >= scrollTop && top + ROW_H <= scrollTop + height;
      if (req.mode === "top") setScroll(top);
      else if (req.mode === "center" && !inView) setScroll(top - height / 2 + ROW_H / 2);
      else if (top < scrollTop) setScroll(top);
      else if (top + ROW_H > scrollTop + height) setScroll(top + ROW_H - height);
    });
  });

  function setScroll(v: number) {
    scrollTop = Math.max(0, Math.min(maxScroll, v));
  }

  function flash() {
    scrolling = true;
    clearTimeout(scrollTimer);
    scrollTimer = setTimeout(() => (scrolling = false), 900);
  }

  // Non-passive so the page itself never rubber-bands.
  $effect(() => {
    const el = viewport;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const unit = e.deltaMode === 1 ? ROW_H : e.deltaMode === 2 ? height : 1;
      setScroll(scrollTop + e.deltaY * unit);
      flash();
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  });

  // ------------------------------------------------------- scrollbar --

  const thumbH = $derived(maxScroll > 0 ? Math.max(32, (height * height) / contentH) : 0);
  const thumbTop = $derived(maxScroll > 0 ? (scrollTop / maxScroll) * (height - thumbH) : 0);
  let dragFrom = { y: 0, top: 0 };

  function thumbDown(e: PointerEvent) {
    e.stopPropagation();
    dragging = true;
    dragFrom = { y: e.clientY, top: thumbTop };
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }

  function thumbMove(e: PointerEvent) {
    if (!dragging) return;
    const top = Math.max(0, Math.min(height - thumbH, dragFrom.top + e.clientY - dragFrom.y));
    setScroll((top / Math.max(1, height - thumbH)) * maxScroll);
  }

  function trackDown(e: PointerEvent) {
    const y = e.offsetY - thumbH / 2;
    setScroll((y / Math.max(1, height - thumbH)) * maxScroll);
    flash();
  }

  // -------------------------------------------------------- keyboard --

  const KEYS = new Set(["ArrowDown", "ArrowUp", "PageDown", "PageUp", "Home", "End", "ArrowRight", "ArrowLeft", "Enter", " "]);

  // Key actions run strictly one after another. Expanding is a round trip
  // to the engine; without the queue, a Down pressed right after Right would
  // act on the tree as it was before the expansion landed.
  let queue: Promise<void> = Promise.resolve();

  function onKey(e: KeyboardEvent) {
    if (tab.total === 0 || !KEYS.has(e.key) || e.metaKey || e.ctrlKey) return;
    e.preventDefault();
    const key = e.key;
    queue = queue.then(() => handleKey(key)).catch(() => {});
  }

  async function handleKey(key: string) {
    const sel = tab.selected;
    switch (key) {
      case "ArrowDown":
        return tab.select(sel + 1);
      case "ArrowUp":
        return tab.select(sel - 1);
      case "PageDown":
        return tab.select(sel + pageRows);
      case "PageUp":
        return tab.select(sel - pageRows);
      case "Home":
        return tab.select(0);
      case "End":
        return tab.select(tab.total - 1);
      case "ArrowRight": {
        const row = await tab.rowAt(sel);
        if (!row || row.len === null) return;
        if (!row.expanded) await tab.toggle(row, true);
        else if (row.len > 0) tab.select(sel + 1);
        return;
      }
      case "ArrowLeft": {
        const row = await tab.rowAt(sel);
        if (!row) return;
        if (row.expanded) await tab.toggle(row, false);
        else await tab.goParent(row);
        return;
      }
      default: {
        const row = await tab.rowAt(sel);
        if (row) await tab.toggle(row);
      }
    }
  }

  function rowDown(e: MouseEvent, r: number) {
    if (e.button !== 0) return;
    viewport?.focus();
    tab.select(r);
  }

  function twisty(e: MouseEvent, row: Row) {
    e.stopPropagation();
    viewport?.focus();
    tab.select(row.row);
    if (e.altKey) void tab.expandAll(row);
    else void tab.toggle(row);
  }

  function context(e: MouseEvent, row: Row) {
    e.preventDefault();
    tab.select(row.row);
    oncontext(row, e.clientX, e.clientY);
  }

  function label(row: Row): { cls: string; text: string } {
    if (row.key !== null) return { cls: "key", text: row.key };
    if (row.depth === 0 && !tab.doc.multi) return { cls: "root", text: "root" };
    return { cls: "index", text: tab.doc.multi && row.depth === 0 ? `line ${formatCount(row.idx + 1)}` : String(row.idx) };
  }
</script>

<div
  class="viewport"
  bind:this={viewport}
  bind:clientHeight={height}
  tabindex="0"
  role="tree"
  aria-label="JSON tree"
  onkeydown={onKey}
>
  <div class="rows" style:transform="translateY({offset}px)">
    {#each visible as { r, row } (r)}
      {#if row}
        {@const l = label(row)}
        <div
          class="row"
          class:sel={r === tab.selected}
          style:padding-left="{10 + row.depth * INDENT}px"
          role="treeitem"
          aria-selected={r === tab.selected}
          aria-expanded={row.len !== null ? row.expanded : undefined}
          tabindex="-1"
          onmousedown={(e) => rowDown(e, r)}
          ondblclick={() => row.len !== null && tab.toggle(row)}
          oncontextmenu={(e) => context(e, row)}
        >
          {#if row.depth > 0}
            <span class="guides" style:width="{row.depth * INDENT}px" style:left="10px"></span>
          {/if}
          <button
            class="twisty"
            class:open={row.expanded}
            class:hidden={row.len === null || row.len === 0}
            tabindex="-1"
            aria-label={row.expanded ? "Collapse" : "Expand"}
            onmousedown={(e) => e.stopPropagation()}
            onclick={(e) => twisty(e, row)}
          >
            <Icon name="chevron" size={12} stroke={2.4} />
          </button>
          <span class={l.cls}>{l.text}</span>
          {#if row.key !== null}<span class="colon">:</span>{/if}
          {#if row.len !== null}
            <span class="badge {row.kind}">{countBadge(row.kind, row.len)}</span>
            {#if !row.expanded && row.len > 0}<span class="preview">{row.text}</span>{/if}
          {:else if row.kind === "string"}
            <span class="val tk-str">"{row.text}"</span>
          {:else}
            <span class="val tk-{row.kind}">{row.text}</span>
          {/if}
        </div>
      {:else}
        <div class="row placeholder"><span class="skeleton" style:width="{90 + ((r * 37) % 140)}px"></span></div>
      {/if}
    {/each}
  </div>

  {#if maxScroll > 0}
    <div
      class="track"
      class:show={scrolling || dragging || hoverBar}
      role="presentation"
      onpointerdown={trackDown}
      onpointerenter={() => (hoverBar = true)}
      onpointerleave={() => (hoverBar = false)}
    >
      <div
        class="thumb"
        class:active={dragging}
        style:height="{thumbH}px"
        style:transform="translateY({thumbTop}px)"
        role="presentation"
        onpointerdown={thumbDown}
        onpointermove={thumbMove}
        onpointerup={() => (dragging = false)}
      ></div>
    </div>
  {/if}
</div>

<style>
  .viewport {
    position: relative;
    height: 100%;
    overflow: hidden;
    outline: none;
    font-family: var(--font-mono);
    font-size: 12.5px;
    contain: strict;
  }

  .rows {
    will-change: transform;
  }

  .row {
    position: relative;
    display: flex;
    align-items: center;
    height: var(--row-h);
    padding-right: 18px;
    white-space: nowrap;
    overflow: hidden;
    gap: 6px;
  }
  .row:hover {
    background: var(--hover);
  }
  .row.sel {
    background: var(--sel);
  }
  .viewport:focus .row.sel {
    background: var(--sel-strong);
    box-shadow: inset 2px 0 0 var(--accent);
  }

  .guides {
    position: absolute;
    top: 0;
    bottom: 0;
    pointer-events: none;
    background: repeating-linear-gradient(to right, transparent 0 7px, var(--guide) 7px 8px, transparent 8px 16px);
  }

  .twisty {
    flex: none;
    display: grid;
    place-items: center;
    width: 16px;
    height: 16px;
    margin-left: -2px;
    border-radius: 4px;
    color: var(--text-faint);
    transition: transform 0.12s ease;
  }
  .twisty:hover {
    color: var(--text);
    background: var(--hover);
  }
  .twisty.open {
    transform: rotate(90deg);
  }
  .twisty.hidden {
    visibility: hidden;
  }

  .key {
    color: var(--tk-key);
    flex: none;
    max-width: 45%;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .index {
    color: var(--tk-index);
    flex: none;
  }
  .root {
    color: var(--text-muted);
    font-style: italic;
    flex: none;
  }
  .colon {
    color: var(--tk-punct);
    margin-left: -5px;
    flex: none;
  }

  .badge {
    flex: none;
    font-size: 11px;
    padding: 0 6px;
    line-height: 17px;
    border-radius: 9px;
    color: var(--text-muted);
    background: var(--bg-sunken);
    border: 1px solid var(--border);
  }

  .preview {
    color: var(--text-faint);
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
  }

  .val {
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
  }

  .placeholder .skeleton {
    height: 9px;
    margin-left: 34px;
    border-radius: 5px;
    background: var(--hover);
  }

  .track {
    position: absolute;
    top: 0;
    right: 0;
    width: 12px;
    height: 100%;
    opacity: 0;
    transition: opacity 0.25s, background 0.15s;
  }
  .track.show,
  .track:hover {
    opacity: 1;
  }
  .track:hover {
    background: var(--hover);
  }
  .thumb {
    position: absolute;
    left: 3px;
    right: 3px;
    border-radius: 6px;
    background: var(--border-strong);
  }
  .thumb:hover,
  .thumb.active {
    background: var(--text-faint);
  }
</style>
