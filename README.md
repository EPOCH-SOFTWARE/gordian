<p align="center">
  <img src="docs/icon.png" width="128" height="128" alt="Gordian JSON Viewer icon">
</p>

<h1 align="center">Gordian JSON Viewer</h1>

<p align="center">
  <b>Cut through any JSON.</b><br>
  A fast, native Mac app for exploring JSON files of any size,<br>
  from a few kilobytes to tens of gigabytes.
</p>

<p align="center">
  <a href="https://github.com/EPOCH-SOFTWARE/gordian/releases/latest/download/Gordian-JSON-Viewer-arm64.dmg"><img alt="Download for macOS" src="https://img.shields.io/badge/Download_for_macOS-2f8cff?style=for-the-badge&logo=apple&logoColor=white"></a>
</p>

<p align="center">
  <a href="https://github.com/EPOCH-SOFTWARE/gordian/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/EPOCH-SOFTWARE/gordian?label=release&color=2f8cff"></a>
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-2f8cff"></a>
  <img alt="Platform: macOS on Apple Silicon" src="https://img.shields.io/badge/platform-macOS%20·%20Apple%20Silicon-555">
  <img alt="Engine: Rust" src="https://img.shields.io/badge/engine-Rust-b7410e?logo=rust&logoColor=white">
  <img alt="App: Tauri 2" src="https://img.shields.io/badge/app-Tauri%202-24c8db?logo=tauri&logoColor=white">
</p>

<p align="center">
  <sub>Signed and notarized by Apple · for Apple Silicon Macs · <a href="https://github.com/EPOCH-SOFTWARE/gordian/releases">all releases</a></sub>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/hero-light.png">
    <img alt="Gordian showing a 500 MB file of 1.1 million records, with one record expanded and the inspector open" src="docs/screenshots/hero-dark.png" width="900">
  </picture>
  <br>
  <sub>A 500 MB file of 1.1 million records, indexed in 0.7 seconds.</sub>
</p>

Named for the Gordian Knot, the tangle nobody could undo until Alexander cut
through it in one stroke.

A desktop viewer for JSON files of any size. It opens a 500 MB file in
0.9–2.5 seconds, app launch included, using 30–62 MB of memory. It has opened
a 32 GB file in 15 seconds on 135 MB, and a file of 4.6 billion records. It
searches whole files at several GB/s. It exists because the usual tools
(editors, browsers, Dadroit) either choke on big files or make them
unpleasant to explore.

## How it compares

All numbers below come from this repository's tools, measured on an Apple M1 Pro
(16 GB RAM, macOS) on 2026-12-08, with the file already in the OS page cache.
1 MB = 2^20 bytes.

**Against Dadroit JSON Viewer 3.0** (`make compare`: launch the app with the
file and time until it stops using CPU; memory is the physical footprint,
Activity Monitor's "Memory" column):

| File (500 MB)                  | Dadroit           | Gordian             |
|--------------------------------|-------------------|-------------------|
| API records (1.1 M objects)    | 4.33 s · 749 MB   | 1.58 s · 30 MB    |
| Logs (JSON Lines, 2.0 M lines) | 3.67 s · 859 MB   | 0.93 s · 31 MB    |
| GeoJSON (66.6 M values)        | 7.68 s · 610 MB   | 2.52 s · 62 MB    |

Each figure is the best of three launches; the Mac was busy (load average
4–7), so absolute times vary between runs while the gap does not. Both apps'
times include app startup. Gordian's own share is the indexing time below;
the rest is launching the window. Dadroit's site advertises a 1:1 memory
ratio ("1 GB file : 1 GB memory"). Measured here it was 1.2–1.7:1, and
Gordian was 1:8–1:17. Dadroit's free tier is limited to 50 MB files and
its paid tiers to 2 GB ($98/yr) and 1 TB ($198/yr); Gordian has no limit.
Not measured head-to-head: search speed.

**Against parsing into memory** (`make bench`; serde_json building a DOM,
which is what a typical viewer does):

| File                      | Gordian index | Index memory | Peak heap | serde_json DOM      |
|---------------------------|-------------|--------------|-----------|---------------------|
| records.json, 500 MB      | 0.666 s     | 0.4 MB       | 0.8 MB    | 2.974 s · 5,052 MB  |
| records-pretty.json, 728 MB | 0.834 s   | 0.4 MB       | 0.8 MB    | not run             |
| geo.json, 500 MB          | 1.471 s     | 26.3 MB      | 34.6 MB   | 2.515 s · 8,938 MB  |
| logs.ndjson, 500 MB       | 0.138 s     | 0.7 MB       | 1.1 MB    | 2.462 s · 3,922 MB  |

**Table view** on records.json (1,121,340 rows, 11 columns; `bench table`):
columns found and sized from a 2,000-row sample in 19 ms, a screen of 60
rows in 0.21 ms, sorting by a column in 0.72–0.87 s, a screen of sorted rows
in 0.9 ms, and a full CSV export in 3.9 s (4.6 s sorted). JSONPath queries on
the same file: `$[*].name` returns its first 10,000 results in 4 ms,
`$..email` in 14 ms, and a filter that must check all 1.1 M records
(`$[?(@.age > 200)]`) finishes in 0.53 s.

Gordian figures are the best of three runs. JSON Lines files are indexed on
all 8 cores (3.6 GB/s here); single documents use one core. Fetching a screen
of 60 rows anywhere in a 1.1-million-row tree takes about 0.17 ms (median). A
full-file literal search of a 500 MB file takes 0.060 s, about 8.1 GB/s.

**Very large files** (`make bench` on generated files; measured once each):

| File | Open | Memory | Screen of rows | Jump to last | Full search |
|---|---|---|---|---|---|
| Logs, JSON Lines, 32 GB (132 M records) | 14.9 s | 135 MB peak while opening | 0.47 ms | 0.17 ms | 13.2 s (2.6 GB/s) |
| One JSON document, 32 GB (72.9 M records) | 49.0 s | 32 MB | 0.80 ms | 0.31 ms | 13.2 s (2.4 GB/s) |
| 4.6 billion one-number lines, 9.2 GB | 18.1 s | 670 MB | 0.13 ms | 0.14 ms | 3.6 s (2.6 GB/s) |

These files are bigger than the Mac's free memory, so they are read from
disk (3.5 GB/s raw on this machine) as they are indexed and searched.

**What 1 TB would take** is projected from those rates, not measured: about
8 minutes for JSON Lines and about 26 minutes for a single document, which is
limited to one core. Memory stays small because the index settings scale
with the file (see "How it works").

## What you can do

- **Open anything big:** JSON, JSON Lines / NDJSON (one record per line), and
  GeoJSON, with no size limit. Open files by drag and drop, ⌘O, File › Open
  Recent, or Finder's **Open With › Gordian** for any file type.
- **Open without a file:** press ⌘V anywhere to open JSON copied from a
  browser, terminal or API client; or open a URL (⇧⌘O) and it streams to disk
  with a progress bar, then opens like any file.
- **Follow files that change:** when an open file changes on disk, a bar
  offers to reload it (or always reload), and you stay on the same node. It
  waits until the file stops growing, so a log being written is not read
  half-finished.
- **Browse a tree that never lags.** Only the rows on screen exist, so a
  10-million-element array scrolls like a 10-element one. Collapsed objects
  preview their contents inline (`{id: 7, name: "Ada", …}`).
- **See records as a table** (⌘T): any array of records, or object of
  records, becomes a spreadsheet with one column per field. Sort by any
  column (1.1 million rows in under a second), resize columns, and export the
  table to CSV in the order shown.
- **Search keys and values** as you type, with case and regex options, keys-
  or values-only, and "search inside the selected node". Recent searches are
  remembered.
- **Query with JSONPath:** start a search with `$` to run a query instead,
  such as `$..email`, `$.store.book[*].author` or
  `$[?(@.level == 'error' && @.ms > 500)]`. Wildcards, slices, recursive
  descent and filters are supported; results list like search hits.
- **Jump anywhere:** ⌘L takes a path in any common syntax (`users[3].name`,
  `$.users[3].name`, `.users[3].name`, `/users/3/name`).
- **Navigate like a browser:** Back and Forward (⌘[ ⌘], or the mouse side
  buttons) after every jump. Tabs for several files. Reopening a file returns
  you to where you were.
- **⌘K command palette:** every action, open tabs, and recent files.
- **Inspect and copy:** the inspector shows the selected value highlighted,
  its size and byte offset, and its path in JS, Python, JSONPath, jq and JSON
  Pointer form. You can copy a value as text, formatted or minified, and
  export any subtree to a file (a 2 GB subtree exports with constant memory).
- **Clear errors:** invalid JSON shows the line, the column, and the
  surrounding lines with a caret under the problem.

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/screenshots/table.png" alt="Table view of 1.1 million records sorted by balance">
      <p align="center"><b>Table view.</b> 1.1 million records as a spreadsheet, sorted by balance.</p>
    </td>
    <td width="50%" valign="top">
      <img src="docs/screenshots/jsonpath.png" alt="A JSONPath filter over two million log lines, with matches listed beside the tree">
      <p align="center"><b>JSONPath.</b> A filter over 2 million log lines: 1,541 matches in 0.7 s.</p>
    </td>
  </tr>
</table>

<p align="center">
  <img src="docs/screenshots/error.png" width="560" alt="An invalid JSON file, showing the exact line and column of the problem">
  <br>
  <sub><b>Clear errors.</b> The exact line and column, with the surrounding lines.</sub>
</p>

### Shortcuts

| Action | Keys | Action | Keys |
|---|---|---|---|
| Command palette | ⌘K | Go to path | ⌘L |
| Search in file | ⌘F | Next / previous match | ⌘G / ⇧⌘G |
| Back / Forward | ⌘[ / ⌘] | Next / previous tab | ⇧⌘] / ⇧⌘[ |
| Copy value | ⌘C | Copy path | ⇧⌘C |
| Expand all below | ⌘E (or ⌥-click arrow) | Collapse everything | ⇧⌘E |
| Toggle inspector | ⌘I | Export selection | ⇧⌘S |
| Table view | ⌘T | Back to the tree | Esc |
| Open from clipboard | ⌘V or ⇧⌘V | Open URL | ⇧⌘O |
| Move / open / close | ↑ ↓ → ← | Switch to tab n | ⌘1…⌘9 |

## How it works

The design rests on one observation: **a viewer only ever shows a few dozen
rows**, so it should never pay for the millions it is not showing.

1. **Memory-map, don't load.** The file stays on disk and is mapped into
   memory. The OS pages in what is touched and can drop it again at any time.
2. **One validating pass, a sparse index** (`crates/gordian-core/src/index.rs`).
   The indexer checks the grammar and records only *large* containers (≥ 1 KB
   of text), 32 bytes each, in pre-order. Anything smaller is re-parsed when
   it is shown, which costs microseconds because it is small by definition.
   This keeps the index at 0.08–5% of the file whatever the JSON looks like.
   For every 64th child of a large container it stores where that child
   starts, so reaching element 9,000,000 of an array means one jump plus at
   most 63 small steps.
3. **Scaled to the file.** Up to about 16 GB the settings above apply. Past
   that, the small-container threshold and checkpoint spacing grow with the
   file (64 KB and every 4,096th child at 1 TB), so the index stays small and
   a screen of rows still re-parses at most a few MB. Child counts are 64-bit,
   so a log file can hold more than 4 billion records.
4. **Every core for JSON Lines.** Each line is an independent value, so the
   file is cut at newlines and the pieces are indexed in parallel, then
   joined. If a cut lands inside a value (records spanning lines) or a piece
   has an error, the file is indexed single-threaded instead, so both paths
   always produce the same index and the same error messages.
5. **Plain reads for files bigger than memory.** When a file cannot stay in
   the page cache, reading it through the memory map stalls on page faults
   (0.43 GB/s measured on a 9 GB file). Above 2 GB, parallel pieces and search
   use large block reads instead (2.2–2.6 GB/s), and a helper thread reads
   ahead of the single-threaded parser (32 GB document: 121 s → 49 s).
6. **A row model sized by what you expand, not what you see**
   (`tree.rs`). Each expanded node keeps prefix sums over its expanded
   children. Finding row *r* is one binary search per nesting level, and
   expanding a 10-million-element array adds one entry, not 10 million.
7. **Search the bytes** (`search.rs`). The regex engine scans raw bytes at
   memory speed, and only matches are mapped back to nodes.
8. **Custom scrolling in the UI.** Browsers cannot make an element tall
   enough for millions of rows, so the tree owns its scroll position and
   renders only the visible rows (`ui/src/lib/TreeView.svelte`).

Why these choices:

- **Rust** for the engine: native speed with no garbage collector, and memory
  safety for a program whose whole job is reading untrusted files.
- **Tauri** over Electron: the app is 11.8 MB, and the engine runs natively
  rather than inside JavaScript's memory limits.
- **The 1 KB threshold**: measured on the GeoJSON file. Going down to 256 B
  saves nothing; going up to 4 KB saves 8 MB but makes paging 8x slower.

| Threshold | Index (geo.json) | 60-row page, median |
|---|---|---|
| 256 B | 26.3 MB | 45 µs |
| **1 KB** | **26.3 MB** | **45 µs** |
| 4 KB | 18.1 MB | 346 µs |
| 16 KB | 0.0 MB | 1,334 µs |

## Download

Download [Gordian-JSON-Viewer-arm64.dmg](https://github.com/EPOCH-SOFTWARE/gordian/releases/latest/download/Gordian-JSON-Viewer-arm64.dmg),
open it, and drag Gordian into Applications. The app is signed with a
Developer ID and notarized by Apple, so it opens without security warnings.
It runs on Apple Silicon Macs. Release notes for every version are on the
[Releases](https://github.com/EPOCH-SOFTWARE/gordian/releases) page.

## Build and run

Requirements: Rust 1.87+, Node 22+, pnpm, and Xcode command-line tools.

```sh
make install       # JavaScript dependencies
make dev           # run the app with hot reload
make test          # engine tests, UI tests, type checks
make lint          # rustfmt, clippy (warnings are errors), svelte-check
make app           # build "Gordian JSON Viewer.app"
make install-app   # build and copy to /Applications (enables Finder's Open With)
make bench-data    # generate 500 MB test files into bench-data/
make bench         # engine vs. serde_json on those files
make compare       # Gordian vs. Dadroit on those files (needs Dadroit installed)
```

`make dev-browser` runs the app with a development-only HTTP bridge, so the
UI can be driven from a normal browser tab at http://localhost:1420 against
the real engine. The bridge binds to 127.0.0.1 only and is not compiled into
release builds.

### Releasing (maintainers)

Signed, notarized builds open without macOS security warnings. You need an
Apple Developer account and its **Developer ID Application** certificate in
your Keychain (`security find-identity -v -p codesigning` lists it).

1. Once, in your own Terminal, save notarization credentials to the Keychain.
   The tool prompts for an app-specific password created at
   [account.apple.com](https://account.apple.com) → Sign-In and Security:

   ```sh
   xcrun notarytool store-credentials gordian-notary --apple-id YOU@EXAMPLE.COM --team-id YOURTEAMID
   ```

2. Build, sign, notarize and staple:

   ```sh
   make release-mac SIGN_ID="Developer ID Application: Your Name (YOURTEAMID)" NOTARY_PROFILE=gordian-notary
   ```

3. Publish. The README's download links point at
   `releases/latest/download/Gordian-JSON-Viewer-arm64.dmg`, so upload the DMG
   under that name:

   ```sh
   cp target.noindex/release/bundle/dmg/*.dmg Gordian-JSON-Viewer-arm64.dmg
   gh release create vX.Y.Z Gordian-JSON-Viewer-arm64.dmg --title "Gordian X.Y.Z" --notes-file NOTES.md
   ```

Unsigned builds work too. On first launch, macOS asks the user to allow the
app once in System Settings → Privacy & Security → Open Anyway.

### Layout

```
crates/gordian-core/   engine: indexer, lazy reader, row model, search, paths
  examples/bench.rs  benchmark harness and test-file generator
  tests/oracle.rs    differential tests against serde_json
src-tauri/           desktop shell: commands, native menu, file associations
ui/                  Svelte 5 interface
scripts/             head-to-head app comparison
```

### Tests

- 59 engine tests. One property test checks the row model against a naive
  model under random expand and collapse operations. Differential tests
  rebuild 400 random documents per run through the lazy reader and compare
  them with serde_json, in five index configurations (one forcing the
  parallel JSON Lines path), pretty and compact, including JSON Lines and
  damaged input. Further tests check that parallel indexing produces exactly
  the single-threaded index wherever the cuts land, and that block-read search
  finds exactly what memory-mapped search finds.
- Unit tests for the UI's formatting and highlighting, including a check that
  file content can never become HTML.

## Limitations

- **Search matches text as written in the file.** A value stored as
  `"caf\u00e9"` is not found by searching `café`. Escapes are rare outside
  non-ASCII text, and decoding every string first would give up the
  raw-bytes speed. The fix is to decode strings that contain `\u` during the
  scan.
- **Until a changed file is reloaded**, the view can show inconsistent
  data, but it does not crash: all reads are bounds-checked.
- **Validation is structural.** Invalid escapes and raw control characters
  inside strings are accepted rather than rejected.
- **Viewing only:** no editing yet. Export writes JSON, and tables write CSV;
  there is no XML export. Dadroit can merge several files into one view;
  Gordian cannot. JSONPath covers the common subset (no unions like
  `[0,2]`, no functions like `length()`), and `..` cannot be used inside
  filters.
- **Reloading re-reads the whole file.** For a log that grows constantly,
  only reading the new tail would be cheaper.
- **Table view limits.** Columns come from a 2,000-row sample, so a field
  that appears only in rare rows can be missed. Sorting is capped at 10
  million rows (it keeps one key per row in memory).
- **Tested up to 32 GB.** 1 TB is projected from measured rates, not tested:
  that needs a 1 TB+ disk.
- **Single documents use one core** (about 0.67 GB/s). Only JSON Lines files
  are split across cores, because a giant single array has no safe place to
  cut without first parsing it.
- **Tested on macOS (Apple Silicon) only.** Tauri also targets Windows and
  Linux, but neither has been built or tested.
- **The app icon is a placeholder** while the final logo is chosen.

## Next

1. Filter rows in the table view, and faster sorted export.
2. Tailing for growing log files (read only what was appended).
3. Parallel indexing for single huge documents.
4. Escape-aware search.
5. Windows and Linux builds.

## License

[MIT](LICENSE) © 2026 EPOCH SOFTWARE
