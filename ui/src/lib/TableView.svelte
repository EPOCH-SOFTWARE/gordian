<script lang="ts">
  // One array (or object of records) as a spreadsheet: virtual rows like the
  // tree, sortable columns, resizable widths, CSV export.
  //
  // Vertical scrolling is our own (millions of rows exceed what a browser
  // element can hold, same as the tree); horizontal scrolling is native.

  import { save as saveDialog } from "@tauri-apps/plugin-dialog";
  import { onMount, untrack } from "svelte";
  import { api, asError, type SortSpec, type TableInfo, type TableRow } from "./api";
  import { formatCount, formatDuration } from "./format";
  import Icon from "./Icon.svelte";
  import { store, type Tab } from "./store.svelte";

  let { tab, node, label }: { tab: Tab; node: number; label: string } = $props();

  const ROW_H = 28;
  const PAGE = 100;
  const INDEX_W = 96;
  // Column fitting: wide enough for 90% of sampled values (the engine
  // samples rows across the whole table), but a long outlier such as a bio
  // or a nested object never makes one column eat the view.
  const MIN_COL_W = 64;
  const MAX_COL_W = 360;
  const CELL_PAD = 24; // .cell horizontal padding plus a little air
  const HEAD_PAD = 44; // padding plus room for the sort arrow

  let info = $state<TableInfo | null>(null);
  let failed = $state("");
  let widths = $state<number[]>([]);
  let sort = $state<{ col: number; desc: boolean } | null>(null);
  let sorting = $state<{ started: number } | null>(null);
  let generation = $state(0);
  let version = $state(0);
  let selected = $state(-1);

  let grid = $state<HTMLDivElement>();
  let height = $state(0);
  let scrollTop = $state(0);

  const pages = new Map<number, TableRow[]>();
  const inflight = new Set<number>();

  const total = $derived(info?.rows ?? 0);
  const ids = $derived(info?.columns.map((c) => c.id) ?? []);
  const spec = $derived<SortSpec | null>(sort && info ? { column: info.columns[sort.col].id, desc: sort.desc } : null);
  const fullWidth = $derived(INDEX_W + widths.reduce((a, b) => a + b, 0));
  const maxScroll = $derived(Math.max(0, total * ROW_H - height));
  const first = $derived(Math.floor(scrollTop / ROW_H));
  const count = $derived(Math.ceil(height / ROW_H) + 1);
  const offset = $derived(first * ROW_H - scrollTop);

  onMount(() => {
    api
      .tableInfo(tab.doc.id, node)
      .then((i) => {
        info = i;
        widths = fitWidths(i);
      })
      .catch((e) => (failed = asError(e).message));
  });

  const visible = $derived.by(() => {
    void version;
    void generation;
    const out: { r: number; row: TableRow | undefined }[] = [];
    for (let r = first; r < Math.min(first + count, total); r++) {
      const p = Math.floor(r / PAGE);
      out.push({ r, row: pages.get(p)?.[r - p * PAGE] });
    }
    return out;
  });

  $effect(() => {
    void generation;
    const from = Math.floor(Math.max(0, first - 50) / PAGE);
    const to = Math.floor((first + count + 50) / PAGE);
    untrack(() => {
      for (let p = from; p <= to && p * PAGE < total; p++) fetchPage(p);
    });
  });

  function fetchPage(p: number) {
    if (!info || pages.has(p) || inflight.has(p) || sorting) return;
    inflight.add(p);
    const gen = generation;
    api
      .tableRows(tab.doc.id, node, p * PAGE, PAGE, ids, spec)
      .then((rows) => {
        if (gen !== generation) return;
        pages.set(p, rows);
        if (pages.size > 60) pages.delete(pages.keys().next().value!);
        version++;
      })
      .catch((e) => store.notify(asError(e).message, "warn"))
      .finally(() => inflight.delete(p));
  }

  function reset() {
    pages.clear();
    inflight.clear();
    generation++;
  }

  async function toggleSort(col: number) {
    if (sorting) return;
    const next = sort?.col !== col ? { col, desc: false } : sort.desc ? null : { col, desc: true };
    const prev = sort;
    sort = next;
    if (next && info) {
      sorting = { started: performance.now() };
      try {
        await api.tableSort(tab.doc.id, node, { column: info.columns[next.col].id, desc: next.desc });
      } catch (e) {
        sort = prev;
        store.notify(asError(e).message, "warn");
      } finally {
        sorting = null;
      }
    }
    selected = -1;
    reset();
  }

  async function exportCsv() {
    if (!info) return;
    const dest = await saveDialog({ defaultPath: `${label.replace(/[^\w.-]+/g, "_") || "table"}.csv`, filters: [{ name: "CSV", extensions: ["csv"] }] });
    if (!dest) return;
    try {
      const started = performance.now();
      const n = await api.tableExport(tab.doc.id, node, ids, spec, dest);
      store.notify(`Exported ${formatCount(n)} rows in ${formatDuration(performance.now() - started)}`);
    } catch (e) {
      store.notify(asError(e).message, "warn");
    }
  }

  function setScroll(v: number) {
    scrollTop = Math.max(0, Math.min(maxScroll, v));
  }

  $effect(() => {
    const el = grid;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const unit = e.deltaMode === 1 ? ROW_H : e.deltaMode === 2 ? height : 1;
      setScroll(scrollTop + e.deltaY * unit);
      el.scrollLeft += e.deltaX * unit;
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  });

  function select(r: number, row: TableRow | undefined) {
    selected = r;
    const top = r * ROW_H;
    if (top < scrollTop) setScroll(top);
    else if (top + ROW_H > scrollTop + height) setScroll(top + ROW_H - height);
    // Load the row into the inspector and breadcrumbs (and, quietly, the tree).
    if (row) void tab.reveal(row.id, "center");
  }

  function onKey(e: KeyboardEvent) {
    const step = e.key === "ArrowDown" ? 1 : e.key === "ArrowUp" ? -1 : e.key === "PageDown" ? Math.floor(height / ROW_H) : e.key === "PageUp" ? -Math.floor(height / ROW_H) : 0;
    if (step !== 0) {
      e.preventDefault();
      const r = Math.max(0, Math.min(total - 1, (selected < 0 ? first : selected) + step));
      const p = Math.floor(r / PAGE);
      select(r, pages.get(p)?.[r - p * PAGE]);
    } else if (e.key === "Escape") {
      e.preventDefault();
      tab.closeTable();
    } else if (e.key === "Enter" && selected >= 0) {
      const p = Math.floor(selected / PAGE);
      const row = pages.get(p)?.[selected - p * PAGE];
      if (row) openInTree(row);
    }
  }

  function openInTree(row: TableRow) {
    tab.closeTable();
    void tab.jump(row.id);
  }

  function textWidth(font: string): (text: string) => number {
    const ctx = document.createElement("canvas").getContext("2d");
    if (!ctx) return (t) => t.length * 7.5;
    const css = getComputedStyle(document.documentElement);
    ctx.font = font.replace(/var\((--[\w-]+)\)/, (_, v: string) => css.getPropertyValue(v));
    return (t) => ctx.measureText(t).width;
  }

  function fitWidths(table: TableInfo): number[] {
    const charW = textWidth("12.5px var(--font-mono)")("0"); // cells are monospaced
    const head = textWidth("600 12px var(--font-ui)");
    return table.columns.map((col) => {
      const want = Math.max(col.typicalChars * charW + CELL_PAD, head(col.label) + HEAD_PAD);
      return Math.round(Math.min(MAX_COL_W, Math.max(MIN_COL_W, want)));
    });
  }

  function startResize(e: PointerEvent, i: number) {
    e.stopPropagation();
    const x0 = e.clientX;
    const w0 = widths[i];
    const move = (ev: PointerEvent) => (widths[i] = Math.max(60, w0 + ev.clientX - x0));
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  }

  // Custom vertical scrollbar, as in the tree.
  const thumbH = $derived(maxScroll > 0 ? Math.max(32, (height * height) / (total * ROW_H)) : 0);
  const thumbTop = $derived(maxScroll > 0 ? (scrollTop / maxScroll) * (height - thumbH) : 0);
  let drag = { y: 0, top: 0, on: false };
  function thumbDown(e: PointerEvent) {
    drag = { y: e.clientY, top: thumbTop, on: true };
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }
  function thumbMove(e: PointerEvent) {
    if (!drag.on) return;
    const t = Math.max(0, Math.min(height - thumbH, drag.top + e.clientY - drag.y));
    setScroll((t / Math.max(1, height - thumbH)) * maxScroll);
  }
</script>

<div class="table-view">
  <div class="bar">
    <button class="back" onclick={() => tab.closeTable()} title="Back to the tree (Esc)">
      <Icon name="back" size={14} /> Tree
    </button>
    <div class="what">
      <Icon name="table" size={14} />
      <b>{label}</b>
      {#if info}
        <span>{formatCount(info.rows)} {info.rows === 1 ? "row" : "rows"} · {info.columns.length} columns</span>
        {#if info.rows > info.sampled}<span class="faint" title="Columns come from a sample of the rows">columns from {formatCount(info.sampled)} sampled rows</span>{/if}
      {/if}
    </div>
    {#if sorting}<span class="sorting">Sorting {formatCount(total)} rows…</span>{/if}
    <button class="btn" onclick={exportCsv} disabled={!info}><Icon name="download" size={14} /> Export CSV</button>
  </div>

  {#if failed}
    <div class="empty"><Icon name="alert" size={18} /> {failed}</div>
  {:else if info}
    <div class="grid-wrap">
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div class="grid" bind:this={grid} tabindex="0" role="grid" aria-rowcount={total} onkeydown={onKey}>
      <div class="inner" style:width="{fullWidth}px">
        <div class="head" role="row">
          <div class="cell idx" style:width="{INDEX_W}px">{info.object ? "key" : "#"}</div>
          {#each info.columns as col, i (i)}
            <button
              class="cell hcell"
              class:sorted={sort?.col === i}
              style:width="{widths[i]}px"
              role="columnheader"
              aria-sort={sort?.col === i ? (sort.desc ? "descending" : "ascending") : "none"}
              title="{col.label}: in {formatCount(col.seen)} of {formatCount(info.sampled)} sampled rows. Click to sort."
              onclick={() => toggleSort(i)}
            >
              <span class="hlabel">{col.label}</span>
              {#if sort?.col === i}<Icon name={sort.desc ? "down" : "up"} size={12} />{/if}
              <span class="resize" role="separator" aria-orientation="vertical" onpointerdown={(e) => startResize(e, i)}></span>
            </button>
          {/each}
        </div>
        <div class="body" bind:clientHeight={height}>
          <div class="rows" style:transform="translateY({offset}px)">
            {#each visible as { r, row } (r)}
              <div
                class="row"
                class:sel={r === selected}
                role="row"
                tabindex="-1"
                aria-rowindex={r + 1}
                onmousedown={() => select(r, row)}
                ondblclick={() => row && openInTree(row)}
              >
                <div class="cell idx" style:width="{INDEX_W}px">{row ? (row.key ?? formatCount(row.idx)) : ""}</div>
                {#if row}
                  {#each row.cells as c, i (i)}
                    <div class="cell tk-{c ? (c.kind === 'string' ? 'str' : c.kind) : 'none'}" style:width="{widths[i]}px" title={c?.text}>
                      {c ? c.text : ""}
                    </div>
                  {/each}
                {:else}
                  <div class="cell skeleton-cell"><span></span></div>
                {/if}
              </div>
            {/each}
          </div>
        </div>
      </div>
    </div>
      {#if maxScroll > 0}
        <div class="track">
          <div
            class="thumb"
            style:height="{thumbH}px"
            style:transform="translateY({thumbTop}px)"
            role="presentation"
            onpointerdown={thumbDown}
            onpointermove={thumbMove}
            onpointerup={() => (drag.on = false)}
          ></div>
        </div>
      {/if}
    </div>
  {:else}
    <div class="empty faint">Reading columns…</div>
  {/if}
</div>

<style>
  .table-view {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-width: 0;
  }
  .bar {
    flex: none;
    display: flex;
    align-items: center;
    gap: 12px;
    height: 40px;
    padding: 0 10px;
    border-bottom: 1px solid var(--border);
    background: var(--bg-raised);
  }
  .back {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 4px 8px;
    border-radius: 6px;
    color: var(--text-muted);
    font-size: 12.5px;
  }
  .back:hover {
    background: var(--hover);
    color: var(--text);
  }
  .what {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 12.5px;
    color: var(--text-muted);
    white-space: nowrap;
    overflow: hidden;
  }
  .what b {
    color: var(--text);
    font-family: var(--font-mono);
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .faint {
    color: var(--text-faint);
  }
  .sorting {
    font-size: 12px;
    color: var(--accent);
  }

  .grid {
    position: relative;
    flex: 1;
    min-width: 0;
    min-height: 0;
    overflow-x: auto;
    overflow-y: hidden;
    outline: none;
    font-family: var(--font-mono);
    font-size: 12.5px;
  }
  .inner {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-width: 100%;
  }
  .head {
    flex: none;
    display: flex;
    height: 32px;
    background: var(--bg-raised);
    border-bottom: 1px solid var(--border-strong);
    position: sticky;
    top: 0;
    z-index: 1;
  }
  .body {
    flex: 1;
    min-height: 0;
    overflow: hidden;
    position: relative;
  }
  .row {
    display: flex;
    height: 28px;
    border-bottom: 1px solid var(--border);
  }
  .row:hover {
    background: var(--hover);
  }
  .row.sel {
    background: var(--sel-strong);
  }
  .cell {
    flex: none;
    display: flex;
    align-items: center;
    padding: 0 10px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    border-right: 1px solid var(--border);
    min-width: 0;
  }
  .cell.idx {
    color: var(--tk-index);
    justify-content: flex-end;
    font-variant-numeric: tabular-nums;
    position: sticky;
    left: 0;
    background: var(--bg);
    z-index: 1;
  }
  .head .cell.idx {
    background: var(--bg-raised);
    color: var(--text-faint);
    font-family: var(--font-ui);
    font-size: 11px;
  }
  .row.sel .cell.idx {
    background: var(--sel-strong);
  }
  .hcell {
    position: relative;
    gap: 6px;
    font-family: var(--font-ui);
    font-size: 12px;
    font-weight: 600;
    color: var(--text-muted);
    text-align: left;
    cursor: pointer;
  }
  .hcell:hover {
    color: var(--text);
    background: var(--hover);
  }
  .hcell.sorted {
    color: var(--accent);
  }
  .hlabel {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .resize {
    position: absolute;
    top: 0;
    right: -3px;
    width: 7px;
    height: 100%;
    cursor: col-resize;
    z-index: 2;
  }
  .resize:hover {
    background: var(--accent-soft);
  }
  .cell.tk-number {
    justify-content: flex-end;
    color: var(--tk-num);
    font-variant-numeric: tabular-nums;
  }
  .cell.tk-object,
  .cell.tk-array {
    color: var(--text-faint);
  }
  .skeleton-cell span {
    display: block;
    width: 160px;
    height: 9px;
    border-radius: 5px;
    background: var(--hover);
  }
  .grid-wrap {
    position: relative;
    flex: 1;
    min-height: 0;
    display: flex;
  }
  .track {
    position: absolute;
    top: 32px;
    right: 0;
    width: 12px;
    bottom: 0;
  }
  .thumb {
    position: absolute;
    left: 3px;
    right: 3px;
    border-radius: 6px;
    background: var(--border-strong);
  }
  .thumb:hover {
    background: var(--text-faint);
  }
  .empty {
    flex: 1;
    display: grid;
    place-content: center;
    gap: 8px;
    color: var(--text-muted);
  }
</style>
