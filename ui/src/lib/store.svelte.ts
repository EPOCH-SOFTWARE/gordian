// Application state.
//
// The backend owns each document's tree model. The UI keeps, per open file
// (a `Tab`), a cache of recently fetched rows, the selection, the search,
// and back/forward history. App-wide state (tabs, recents, search history,
// remembered positions, preferences) lives in `Store`.

import { listen } from "@tauri-apps/api/event";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import {
  api,
  asError,
  type CmdError,
  type Detail,
  type DocInfo,
  type Format,
  type Hit,
  type HitOut,
  type NodeRef,
  type Paths,
  type Row,
  type SearchEvent,
} from "./api";
import { formatBytes } from "./format";

const PAGE = 128;
/** Pages kept per tab; older pages are refetched on demand (~0.2 ms each). */
const MAX_PAGES = 96;
const MAX_HISTORY = 100;

const RECENT_KEY = "gordian.recent";
const THEME_KEY = "gordian.theme.v2";
const AUTO_RELOAD_KEY = "gordian.autoReload";
/** How often open files are checked for changes on disk. */
const WATCH_MS = 2000;

const PLACES_KEY = "gordian.places";
const SEARCHES_KEY = "gordian.searches";

function load<T>(key: string, fallback: T): T {
  try {
    // The app was called Arbor before; carry its saved settings over once.
    const raw = localStorage.getItem(key) ?? localStorage.getItem(key.replace(/^gordian\./, "arbor."));
    return raw ? (JSON.parse(raw) as T) : fallback;
  } catch {
    return fallback;
  }
}

function save(key: string, value: unknown): void {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    /* storage unavailable: preferences just won't persist */
  }
}

export interface Recent {
  path: string;
  name: string;
  size: number;
  openedAt: number;
}

/** Where the user was in a file, keyed by path. `size` guards against the
 *  file having changed, which would make the stored node id meaningless. */
interface Place {
  size: number;
  node: number;
  at: number;
}

export type ScrollMode = "nearest" | "center" | "top";

export interface SearchState {
  open: boolean;
  query: string;
  caseSensitive: boolean;
  regex: boolean;
  scope: "all" | "keys" | "values";
  inSelection: boolean;
  running: boolean;
  scanned: number;
  totalBytes: number;
  done: boolean;
  ms: number;
  truncated: boolean;
  error: string;
  current: number;
}

function freshSearch(): SearchState {
  return {
    open: false,
    query: "",
    caseSensitive: false,
    regex: false,
    scope: "all",
    inSelection: false,
    running: false,
    scanned: 0,
    totalBytes: 0,
    done: false,
    ms: 0,
    truncated: false,
    error: "",
    current: -1,
  };
}

function nodeOf(row: Row): NodeRef {
  return { parent: row.parent, idx: row.idx };
}

let tabSeq = 0;

/** One open file. */
export class Tab {
  readonly key = ++tabSeq;
  readonly doc: DocInfo;
  total = $state(0);
  /** Bumped whenever cached rows may be stale. */
  generation = $state(0);
  /** Bumped whenever a page arrives, so the tree re-reads the cache. */
  rowsVersion = $state(0);
  selected = $state(0);
  detail = $state<Detail | null>(null);
  scrollRequest = $state<{ row: number; mode: ScrollMode; seq: number } | null>(null);
  /** Tree scroll offset, kept here so switching tabs restores it exactly. */
  scrollTop = 0;

  search = $state<SearchState>(freshSearch());
  hits = $state.raw<Hit[]>([]);
  hitViewsVersion = $state(0);

  /** Set when the file changed on disk since it was opened; `size` lets the
   *  watcher wait until a write has finished before reloading. */
  changed = $state<{ size: number | null } | null>(null);
  /** File size the user chose to ignore with "Dismiss". */
  ignoredSize: number | null = null;

  /** What the main area shows: the tree, or one array/object as a table. */
  view = $state<{ kind: "tree" } | { kind: "table"; node: number; label: string }>({ kind: "tree" });

  /** Node ids to go back and forward to (like a browser's history). */
  back = $state<number[]>([]);
  forward = $state<number[]>([]);

  private pages = new Map<number, Row[]>();
  private inflight = new Set<number>();
  private hitViews = new Map<number, HitOut>();
  private hitInflight = new Set<number>();
  searchId = 0;
  private scrollSeq = 0;
  private detailTimer: ReturnType<typeof setTimeout> | undefined;
  private searchTimer: ReturnType<typeof setTimeout> | undefined;
  private placeTimer: ReturnType<typeof setTimeout> | undefined;

  // Declared explicitly: Svelte strips TypeScript types only, so parameter
  // properties (which generate code) are not available in .svelte.ts files.
  private app: Store;

  constructor(app: Store, doc: DocInfo) {
    this.app = app;
    this.doc = doc;
    this.total = doc.total;
  }

  // ----------------------------------------------------------- rows --

  invalidate(): void {
    this.pages.clear();
    this.inflight.clear();
    this.generation++;
  }

  /** Cached row without side effects (safe inside `$derived`). */
  peek(i: number): Row | undefined {
    const page = Math.floor(i / PAGE);
    return this.pages.get(page)?.[i - page * PAGE];
  }

  /** Make sure rows [start, end) are cached or on their way. */
  prefetch(start: number, end: number): void {
    for (let p = Math.floor(Math.max(0, start) / PAGE); p * PAGE < Math.min(end, this.total); p++) {
      if (!this.pages.has(p)) this.fetchPage(p);
    }
  }

  async rowAt(i: number): Promise<Row | undefined> {
    const cached = this.peek(i);
    if (cached) return cached;
    const page = await api.rows(this.doc.id, i, 1);
    return page.rows[0];
  }

  private fetchPage(page: number): void {
    if (this.inflight.has(page) || page * PAGE >= this.total) return;
    this.inflight.add(page);
    const gen = this.generation;
    api
      .rows(this.doc.id, page * PAGE, PAGE)
      .then((res) => {
        if (gen !== this.generation) return;
        this.inflight.delete(page);
        this.pages.set(page, res.rows);
        if (this.pages.size > MAX_PAGES) {
          const keep = Math.floor(this.selected / PAGE);
          for (const k of this.pages.keys()) {
            if (Math.abs(k - keep) > 2) {
              this.pages.delete(k);
              break;
            }
          }
        }
        this.rowsVersion++;
      })
      .catch(() => this.inflight.delete(page));
  }

  // ------------------------------------------------------ selection --

  select(i: number, mode: ScrollMode = "nearest"): void {
    if (this.total === 0) return;
    const clamped = Math.max(0, Math.min(this.total - 1, i));
    this.selected = clamped;
    this.scrollTo(clamped, mode);
    clearTimeout(this.detailTimer);
    // A short delay so holding an arrow key does not fetch every row's value.
    this.detailTimer = setTimeout(() => void this.loadDetail(), 40);
  }

  scrollTo(row: number, mode: ScrollMode): void {
    this.scrollRequest = { row, mode, seq: ++this.scrollSeq };
  }

  private async loadDetail(): Promise<void> {
    const want = this.selected;
    const row = await this.rowAt(want);
    if (!row || want !== this.selected) return;
    const detail = await api.detail(this.doc.id, nodeOf(row));
    if (want !== this.selected) return;
    this.detail = detail;
    clearTimeout(this.placeTimer);
    this.placeTimer = setTimeout(() => detail && this.app.rememberPlace(this.doc, detail.id), 400);
  }

  /** The node currently selected, for history bookkeeping. */
  private currentNode(): number | null {
    return this.detail?.id ?? this.peek(this.selected)?.id ?? null;
  }

  // ------------------------------------------------------ structure --

  /** Apply a structural change at `row` that moved the total, keeping the
   *  selection on the same node where possible. */
  private restructured(row: number, newTotal: number): void {
    const delta = newTotal - this.total;
    this.total = newTotal;
    if (this.selected > row) {
      if (delta < 0 && this.selected <= row - delta) this.selected = row;
      else this.selected += delta;
    }
    this.invalidate();
  }

  async toggle(row: Row, expand: boolean | null = null): Promise<void> {
    if (row.len === null) return;
    const total = await api.toggle(this.doc.id, nodeOf(row), expand);
    this.restructured(row.row, total);
  }

  async expandAll(row: Row): Promise<void> {
    if (row.len === null) return;
    const total = await api.expandAll(this.doc.id, nodeOf(row));
    this.restructured(row.row, total);
    this.app.notify("Expanded everything below (up to 50,000 containers)");
  }

  async collapseAll(): Promise<void> {
    this.total = await api.collapseAll(this.doc.id);
    this.invalidate();
    this.select(0, "top");
  }

  /** Select a node by id, expanding its ancestors. Not recorded in history. */
  async reveal(nodeId: number, mode: ScrollMode = "center"): Promise<boolean> {
    const res = await api.reveal(this.doc.id, nodeId);
    if (!res) return false;
    if (res.total !== this.total) {
      this.total = res.total;
      this.invalidate();
    }
    this.select(res.row, mode);
    return true;
  }

  /** A deliberate jump (search result, breadcrumb, path, bookmark): the
   *  place we leave goes on the back stack. */
  async jump(nodeId: number): Promise<void> {
    // Search results, breadcrumbs and paths all land in the tree.
    if (this.view.kind === "table") this.view = { kind: "tree" };
    const here = this.currentNode();
    if (here === nodeId) return;
    if (here !== null) {
      this.back = [...this.back, here].slice(-MAX_HISTORY);
      this.forward = [];
    }
    await this.reveal(nodeId);
  }

  async goBack(): Promise<void> {
    if (this.view.kind === "table") this.view = { kind: "tree" };
    const to = this.back.at(-1);
    if (to === undefined) return;
    const here = this.currentNode();
    this.back = this.back.slice(0, -1);
    if (here !== null) this.forward = [...this.forward, here];
    await this.reveal(to);
  }

  async goForward(): Promise<void> {
    if (this.view.kind === "table") this.view = { kind: "tree" };
    const to = this.forward.at(-1);
    if (to === undefined) return;
    const here = this.currentNode();
    this.forward = this.forward.slice(0, -1);
    if (here !== null) this.back = [...this.back, here];
    await this.reveal(to);
  }

  async goParent(row: Row): Promise<void> {
    const p = await api.parentRow(this.doc.id, nodeOf(row));
    if (p !== null) this.select(p);
  }

  /** Jump to a typed path. Returns an error message, or null on success. */
  async goToPath(path: string): Promise<string | null> {
    try {
      const node = await api.findPath(this.doc.id, path);
      if (node === null) return `Nothing at ${path}`;
      await this.jump(node);
      return null;
    } catch (e) {
      return asError(e).message;
    }
  }

  // ------------------------------------------------------------ table --

  /** Show a container as a table. Returns false if `row` is not one. */
  openTable(row: Row): boolean {
    if (row.len === null || row.len === 0) return false;
    const label = row.key ?? (row.depth === 0 ? (this.doc.multi ? `line ${row.idx + 1}` : "root") : `[${row.idx}]`);
    this.view = { kind: "table", node: row.id, label };
    return true;
  }

  closeTable(): void {
    this.view = { kind: "tree" };
    this.scrollTo(this.selected, "center");
  }

  // ------------------------------------------------ copy and export --

  async copyValue(row: Row, format: Format): Promise<void> {
    try {
      const n = await api.copyNode(this.doc.id, nodeOf(row), format);
      this.app.notify(`Copied ${formatBytes(n)}`);
    } catch (e) {
      this.app.notify(asError(e).message, "warn");
    }
  }

  async copyPath(row: Row, style: keyof Paths): Promise<void> {
    const d = await api.detail(this.doc.id, nodeOf(row));
    if (d) await this.app.copyText(d.paths[style], "path");
  }

  async exportValue(row: Row, format: Format): Promise<void> {
    const stem = row.key ?? (row.depth === 0 ? this.doc.name.replace(/\.[^.]+$/, "") : `item-${row.idx}`);
    const dest = await saveDialog({
      defaultPath: `${stem.replace(/[^\w.-]+/g, "_") || "export"}.json`,
      filters: [{ name: "JSON", extensions: ["json"] }],
    });
    if (!dest) return;
    try {
      const n = await api.exportNode(this.doc.id, nodeOf(row), dest, format);
      this.app.notify(`Exported ${formatBytes(n)}`);
    } catch (e) {
      this.app.notify(asError(e).message, "warn");
    }
  }

  // --------------------------------------------------------- search --

  openSearch(): void {
    this.search.open = true;
  }

  closeSearch(): void {
    this.search.open = false;
    this.cancelSearch();
  }

  private resetSearchStatus(): void {
    Object.assign(this.search, { running: false, scanned: 0, done: false, ms: 0, truncated: false, error: "", current: -1 });
  }

  /** Debounced: typing in the box re-runs the search 150 ms after the last key. */
  queueSearch(): void {
    clearTimeout(this.searchTimer);
    this.searchTimer = setTimeout(() => void this.runSearch(), 150);
  }

  async runSearch(): Promise<void> {
    clearTimeout(this.searchTimer);
    const s = this.search;
    this.hits = [];
    this.hitViews.clear();
    this.resetSearchStatus();
    if (!s.query) {
      this.cancelSearch();
      return;
    }
    // A query starting with `$` is JSONPath, unless regex mode is on.
    if (!s.regex && s.query.trim().startsWith("$")) {
      s.running = true;
      const doc = this.doc.id;
      try {
        const res = await api.runQuery(doc, s.query.trim(), 10_000);
        this.hits = res.nodes.map((node) => ({ node, inKey: false, offset: 0, len: 0 }));
        Object.assign(s, { running: false, done: true, ms: res.ms, truncated: res.truncated });
        if (this.hits.length > 0) {
          this.app.rememberSearch(s.query);
          this.gotoHit(0);
        }
      } catch (e) {
        s.running = false;
        s.error = asError(e).message;
      }
      return;
    }
    let range: [number, number] | null = null;
    if (s.inSelection) {
      const row = await this.rowAt(this.selected);
      if (row) range = await api.nodeSpan(this.doc.id, nodeOf(row));
    }
    try {
      s.running = true;
      this.searchId = await api.searchStart(this.doc.id, {
        query: s.query,
        caseSensitive: s.caseSensitive,
        regex: s.regex,
        keys: s.scope !== "values",
        values: s.scope !== "keys",
        limit: 10_000,
        range,
      });
    } catch (e) {
      s.running = false;
      s.error = asError(e).message;
    }
  }

  cancelSearch(): void {
    if (this.search.running) void api.searchCancel();
    this.searchId = -1;
    this.search.running = false;
  }

  onSearchEvent(ev: SearchEvent): void {
    const s = this.search;
    if (ev.type === "batch") {
      if (ev.hits.length) this.hits = this.hits.concat(ev.hits);
      s.scanned = ev.scanned;
      s.totalBytes = ev.total;
      if (s.current < 0 && this.hits.length > 0) this.gotoHit(0);
    } else if (ev.type === "done") {
      s.running = false;
      s.done = true;
      s.ms = ev.ms;
      s.truncated = ev.summary.truncated;
      s.scanned = s.totalBytes;
      if (this.hits.length > 0) this.app.rememberSearch(s.query);
    } else {
      s.running = false;
      s.error = ev.message;
    }
  }

  gotoHit(i: number): void {
    if (this.hits.length === 0) return;
    const n = this.hits.length;
    const idx = ((i % n) + n) % n;
    // The first hit of a new search is a jump; stepping through results is not.
    const first = this.search.current < 0;
    this.search.current = idx;
    if (this.view.kind === "table") this.view = { kind: "tree" };
    if (first) void this.jump(this.hits[idx].node);
    else void this.reveal(this.hits[idx].node);
  }

  hitView(node: number): HitOut | undefined {
    return this.hitViews.get(node);
  }

  /** Fetch display data for search results that are about to be shown. */
  loadHitViews(nodes: number[]): void {
    const missing = nodes.filter((n) => !this.hitViews.has(n) && !this.hitInflight.has(n));
    if (missing.length === 0) return;
    missing.forEach((n) => this.hitInflight.add(n));
    void api.hitViews(this.doc.id, missing).then((views) => {
      views.forEach((v, i) => {
        this.hitInflight.delete(missing[i]);
        if (v) this.hitViews.set(missing[i], v);
      });
      this.hitViewsVersion++;
    });
  }
}

export class Store {
  tabs = $state<Tab[]>([]);
  tab = $state<Tab | null>(null);

  opening = $state<{ path: string; done: number; total: number; startedAt: number } | null>(null);
  error = $state<{ path: string; error: CmdError } | null>(null);
  toast = $state<{ text: string; tone: "ok" | "warn"; seq: number } | null>(null);
  dragging = $state(false);
  recent = $state<Recent[]>(load<Recent[]>(RECENT_KEY, []));
  searches = $state<string[]>(load<string[]>(SEARCHES_KEY, []));
  inspectorOpen = $state(true);
  pathStyle = $state<keyof Paths>("js");
  theme = $state<"dark" | "light">(load(THEME_KEY, window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light"));
  palette = $state<{ mode: "all" | "path" | "url"; seq: number } | null>(null);
  autoReload = $state<boolean>(load(AUTO_RELOAD_KEY, false));

  private places: Record<string, Place> = load<Record<string, Place>>(PLACES_KEY, {});
  private toastSeq = 0;
  private paletteSeq = 0;

  async init(): Promise<void> {
    await listen<{ path: string; done: number; total: number }>("open-progress", (e) => {
      if (this.opening && this.opening.path === e.payload.path) {
        this.opening = { ...this.opening, done: e.payload.done, total: e.payload.total };
      }
    });
    await listen<SearchEvent>("search", (e) => this.tabs.find((t) => t.searchId === e.payload.searchId)?.onSearchEvent(e.payload));
    await listen("open-paths-available", () => this.drainPending());
    void api.setRecent(this.recent.map((r) => r.path));
    setInterval(() => void this.watch(), WATCH_MS);
    await this.drainPending();
  }

  private async drainPending(): Promise<void> {
    for (const p of await api.takePendingPaths()) await this.open(p);
  }

  // ---------------------------------------------------------- files --

  async pickAndOpen(): Promise<void> {
    const picked = await openDialog({
      multiple: true,
      directory: false,
      filters: [
        { name: "JSON", extensions: ["json", "jsonl", "ndjson", "geojson", "txt", "log"] },
        { name: "All files", extensions: ["*"] },
      ],
    });
    const paths = Array.isArray(picked) ? picked : picked ? [picked] : [];
    for (const p of paths) await this.open(p);
  }

  /** Open a file in a new tab, or switch to it if it is already open. */
  async open(path: string): Promise<void> {
    const existing = this.tabs.find((t) => t.doc.path === path);
    if (existing) {
      this.activate(existing);
      return;
    }
    this.error = null;
    this.opening = { path, done: 0, total: 0, startedAt: performance.now() };
    try {
      const info = await api.openFile(path);
      const tab = new Tab(this, info);
      this.tabs = [...this.tabs, tab];
      this.tab = tab;
      this.rememberRecent(info);
      tab.scrollTo(0, "top");
      const place = this.places[path];
      if (place && place.size === info.size && place.node > 0 && (await tab.reveal(place.node))) {
        this.notify("Back where you left off");
      } else {
        tab.select(0, "top");
      }
    } catch (e) {
      const err = asError(e);
      if (err.kind !== "cancelled") this.error = { path, error: err };
    } finally {
      this.opening = null;
    }
  }

  /** Download a URL and open it in a new tab. */
  async openUrl(url: string): Promise<void> {
    await this.openFrom(url.trim(), () => api.openUrl(url.trim()));
  }

  /** Open the text on the clipboard in a new tab. */
  async openClipboard(): Promise<void> {
    await this.openFrom("Clipboard", () => api.openClipboard());
  }

  private async openFrom(label: string, load: () => Promise<DocInfo>): Promise<void> {
    this.error = null;
    this.opening = { path: label, done: 0, total: 0, startedAt: performance.now() };
    try {
      const info = await load();
      const tab = new Tab(this, info);
      this.tabs = [...this.tabs, tab];
      this.tab = tab;
      tab.select(0, "top");
    } catch (e) {
      const err = asError(e);
      if (err.kind === "clipboard") this.notify("The clipboard has no text to open", "warn");
      else if (err.kind === "url") this.notify(err.message.charAt(0).toUpperCase() + err.message.slice(1), "warn");
      else if (err.kind !== "cancelled") this.error = { path: label, error: err };
    } finally {
      this.opening = null;
    }
  }

  /** Check open files for changes on disk (see `WATCH_MS`). */
  private async watch(): Promise<void> {
    for (const tab of this.tabs) {
      if (!tab.doc.path || this.opening) continue;
      const st = await api.fileState(tab.doc.id).catch(() => null);
      if (!st || !st.changed || st.size === tab.ignoredSize) {
        if (st && !st.changed) tab.changed = null;
        continue;
      }
      // Reload only once the size has held still for one check, so a file
      // that is still being written is not read half-finished.
      const stable = tab.changed !== null && tab.changed.size === st.size;
      if (this.autoReload && stable) await this.reload(tab);
      else tab.changed = { size: st.size };
    }
  }

  /** Re-open a tab's file and return to the same node, by path. */
  async reload(tab: Tab): Promise<void> {
    const i = this.tabs.indexOf(tab);
    if (i < 0) return;
    const where = tab.detail?.paths.jsonpath ?? null;
    this.opening = { path: tab.doc.path, done: 0, total: 0, startedAt: performance.now() };
    try {
      const info = await api.openFile(tab.doc.path);
      const fresh = new Tab(this, info);
      fresh.search.query = tab.search.query;
      fresh.search.open = tab.search.open;
      this.tabs = this.tabs.map((t) => (t === tab ? fresh : t));
      if (this.tab === tab) this.tab = fresh;
      tab.cancelSearch();
      void api.closeDoc(tab.doc.id);
      const node = where ? await api.findPath(info.id, where).catch(() => null) : null;
      if (node === null || !(await fresh.reveal(node))) fresh.select(0, "top");
      this.notify("Reloaded: the file changed on disk");
    } catch (e) {
      this.notify(`Could not reload: ${asError(e).message}`, "warn");
    } finally {
      this.opening = null;
    }
  }

  dismissChange(tab: Tab): void {
    tab.ignoredSize = tab.changed?.size ?? null;
    tab.changed = null;
  }

  toggleAutoReload(): void {
    this.autoReload = !this.autoReload;
    save(AUTO_RELOAD_KEY, this.autoReload);
    this.notify(this.autoReload ? "Changed files now reload automatically" : "Auto-reload is off");
  }

  activate(tab: Tab): void {
    this.tab = tab;
    this.error = null;
  }

  /** Switch tabs relative to the current one (wrapping around). */
  cycle(step: number): void {
    if (!this.tab || this.tabs.length < 2) return;
    const i = this.tabs.indexOf(this.tab);
    this.activate(this.tabs[(i + step + this.tabs.length) % this.tabs.length]);
  }

  close(tab: Tab | null = this.tab): void {
    if (!tab) return;
    tab.cancelSearch();
    void api.closeDoc(tab.doc.id);
    const i = this.tabs.indexOf(tab);
    this.tabs = this.tabs.filter((t) => t !== tab);
    if (this.tab === tab) this.tab = this.tabs[Math.min(i, this.tabs.length - 1)] ?? null;
  }

  cancelOpen(): void {
    void api.cancelOpen();
  }

  private rememberRecent(info: DocInfo): void {
    this.recent = [
      { path: info.path, name: info.name, size: info.size, openedAt: Date.now() },
      ...this.recent.filter((r) => r.path !== info.path),
    ].slice(0, 12);
    save(RECENT_KEY, this.recent);
    void api.setRecent(this.recent.map((r) => r.path));
  }

  forgetRecent(path: string): void {
    this.recent = this.recent.filter((r) => r.path !== path);
    save(RECENT_KEY, this.recent);
    void api.setRecent(this.recent.map((r) => r.path));
  }

  rememberPlace(doc: DocInfo, node: number): void {
    if (!doc.path) return; // pasted text has no file to come back to
    this.places[doc.path] = { size: doc.size, node, at: Date.now() };
    // Keep the 200 most recent files' positions.
    const entries = Object.entries(this.places).sort((a, b) => b[1].at - a[1].at).slice(0, 200);
    this.places = Object.fromEntries(entries);
    save(PLACES_KEY, this.places);
  }

  rememberSearch(query: string): void {
    const q = query.trim();
    if (!q) return;
    this.searches = [q, ...this.searches.filter((s) => s !== q)].slice(0, 15);
    save(SEARCHES_KEY, this.searches);
  }

  forgetSearches(): void {
    this.searches = [];
    save(SEARCHES_KEY, []);
  }

  // ------------------------------------------------------------- ui --

  notify(text: string, tone: "ok" | "warn" = "ok"): void {
    this.toast = { text, tone, seq: ++this.toastSeq };
  }

  async copyText(text: string, what: string): Promise<void> {
    await api.copyText(text);
    this.notify(`Copied ${what}`);
  }

  toggleTheme(): void {
    this.theme = this.theme === "dark" ? "light" : "dark";
    save(THEME_KEY, this.theme);
  }

  openPalette(mode: "all" | "path" | "url" = "all"): void {
    this.palette = { mode, seq: ++this.paletteSeq };
  }

  closePalette(): void {
    this.palette = null;
  }
}

export const store = new Store();
