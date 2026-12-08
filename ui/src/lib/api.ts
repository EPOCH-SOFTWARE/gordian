// Typed wrappers around the Rust commands in src-tauri/src/commands.rs.
// Every shape here mirrors a serde struct there; keep them in step.

import { invoke } from "@tauri-apps/api/core";

export type Kind = "object" | "array" | "string" | "number" | "bool" | "null";

/** Child `idx` of node `parent` (`null` = the file itself). */
export interface NodeRef {
  parent: number | null;
  idx: number;
}

export interface Row {
  row: number;
  depth: number;
  parent: number | null;
  idx: number;
  /** Stable node id: the node's byte offset in the file. */
  id: number;
  key: string | null;
  kind: Kind;
  text: string;
  len: number | null;
  expanded: boolean;
}

export interface RowsPage {
  total: number;
  start: number;
  rows: Row[];
}

export type Segment = { t: "key"; v: string } | { t: "index"; v: number };

export interface Paths {
  js: string;
  python: string;
  jsonpath: string;
  jq: string;
  pointer: string;
}

export interface Detail {
  id: number;
  node: NodeRef;
  kind: Kind;
  path: Segment[];
  crumbs: { id: number; label: string }[];
  key: string | null;
  len: number | null;
  offset: number;
  bytes: number;
  text: string;
  truncated: boolean;
  paths: Paths;
}

export interface DocInfo {
  id: number;
  path: string;
  name: string;
  size: number;
  values: number;
  indexedContainers: number;
  indexBytes: number;
  multi: boolean;
  indexMs: number;
  total: number;
}

export interface SnippetLine {
  number: number;
  text: string;
  caret: number | null;
}

export interface CmdError {
  kind: string;
  message: string;
  line: number | null;
  column: number | null;
  snippet: SnippetLine[];
}

export interface Hit {
  node: number;
  inKey: boolean;
  offset: number;
  len: number;
}

export interface HitOut {
  node: number;
  path: Segment[];
  kind: Kind;
  text: string;
  label: string;
}

export interface SearchOptions {
  query: string;
  caseSensitive: boolean;
  regex: boolean;
  keys: boolean;
  values: boolean;
  limit: number;
  range: [number, number] | null;
}

export type SearchEvent =
  | { type: "batch"; searchId: number; hits: Hit[]; scanned: number; total: number }
  | { type: "done"; searchId: number; summary: { hits: number; truncated: boolean; cancelled: boolean }; ms: number }
  | { type: "failed"; searchId: number; message: string };

export type Format = "raw" | "pretty" | "minified" | "text";

export type ColumnId = { t: "key"; v: string } | { t: "index"; v: number } | { t: "value" };

export interface TableColumn {
  id: ColumnId;
  label: string;
  /** In how many sampled rows the column has a value. */
  seen: number;
  /** Characters that 90% of sampled cells fit in; sizes the column. */
  typicalChars: number;
}

export interface TableInfo {
  columns: TableColumn[];
  rows: number;
  sampled: number;
  /** Rows are object members (labelled by key) rather than array elements. */
  object: boolean;
}

export interface TableRow {
  idx: number;
  id: number;
  key: string | null;
  cells: ({ kind: Kind; text: string } | null)[];
}

export interface SortSpec {
  column: ColumnId;
  desc: boolean;
}

/** Normalise anything thrown by `invoke` into a `CmdError`. */
export function asError(e: unknown): CmdError {
  if (e && typeof e === "object" && "message" in e && "kind" in e) return e as CmdError;
  return { kind: "internal", message: String(e), line: null, column: null, snippet: [] };
}

export const api = {
  openFile: (path: string) => invoke<DocInfo>("open_file", { path }),
  openClipboard: () => invoke<DocInfo>("open_clipboard"),
  openUrl: (url: string) => invoke<DocInfo>("open_url", { url }),
  fileState: (docId: number) => invoke<{ changed: boolean; size: number | null; missing: boolean }>("file_state", { docId }),
  cancelOpen: () => invoke<void>("cancel_open"),
  closeDoc: (docId: number) => invoke<void>("close_doc", { docId }),
  setRecent: (paths: string[]) => invoke<void>("set_recent", { paths }),
  takePendingPaths: () => invoke<string[]>("take_pending_paths"),
  rows: (docId: number, start: number, count: number) => invoke<RowsPage>("get_rows", { docId, start, count }),
  toggle: (docId: number, node: NodeRef, expand: boolean | null = null) => invoke<number>("toggle", { docId, node, expand }),
  expandAll: (docId: number, node: NodeRef) => invoke<number>("expand_all", { docId, node }),
  collapseAll: (docId: number) => invoke<number>("collapse_all", { docId }),
  reveal: (docId: number, node: number) => invoke<{ row: number; total: number } | null>("reveal", { docId, node }),
  findPath: (docId: number, path: string) => invoke<number | null>("find_path", { docId, path }),
  parentRow: (docId: number, node: NodeRef) => invoke<number | null>("parent_row", { docId, node }),
  detail: (docId: number, node: NodeRef) => invoke<Detail | null>("node_detail", { docId, node }),
  nodeSpan: (docId: number, node: NodeRef) => invoke<[number, number] | null>("node_span", { docId, node }),
  copyNode: (docId: number, node: NodeRef, format: Format) => invoke<number>("copy_node", { docId, node, format }),
  copyText: (text: string) => invoke<void>("copy_text", { text }),
  exportNode: (docId: number, node: NodeRef, dest: string, format: Format) =>
    invoke<number>("export_node", { docId, node, dest, format }),
  searchStart: (docId: number, opts: SearchOptions) => invoke<number>("search_start", { docId, opts }),
  searchCancel: () => invoke<void>("search_cancel"),
  tableInfo: (docId: number, node: number) => invoke<TableInfo>("table_info", { docId, node }),
  tableSort: (docId: number, node: number, sort: SortSpec) => invoke<number>("table_sort", { docId, node, sort }),
  tableRows: (docId: number, node: number, start: number, count: number, columns: ColumnId[], sort: SortSpec | null) =>
    invoke<TableRow[]>("table_rows", { docId, node, start, count, columns, sort }),
  tableExport: (docId: number, node: number, columns: ColumnId[], sort: SortSpec | null, dest: string) =>
    invoke<number>("table_export", { docId, node, columns, sort, dest }),
  runQuery: (docId: number, query: string, limit: number) =>
    invoke<{ nodes: number[]; truncated: boolean; ms: number }>("run_query", { docId, query, limit }),
  hitViews: (docId: number, nodes: number[]) => invoke<(HitOut | null)[]>("hit_views", { docId, nodes }),
};
