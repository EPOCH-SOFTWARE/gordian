//! Tauri commands: a thin, serialisable shell around `gordian_core::Session`.
//!
//! All commands are `async`, so Tauri runs them on its worker pool instead
//! of the main thread. Anything that can take longer than a frame (opening,
//! exporting, copying a large value, recursive expansion) additionally moves
//! to a blocking thread, so the UI never stalls.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use gordian_core::index::IndexError;
use gordian_core::search::{search, SearchOptions, SearchSummary};
use gordian_core::session::{Detail, HitView, RowsPage};
use gordian_core::table::{self, Column, ColumnId, TableRow};
use gordian_core::text::{decode_quoted, minify, pretty, Controls};
use gordian_core::{
    format_path, Document, IndexOptions, Kind, NodeRef, OpenError, PathStyle, Session,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_clipboard_manager::ClipboardExt;

/// Values larger than this are not put on the clipboard; Export handles them.
const CLIPBOARD_LIMIT: u64 = 256 << 20;
/// "Expand all" stops after this many containers (see `TreeView::expand_recursive`).
const EXPAND_ALL_BUDGET: usize = 50_000;
/// Bytes of a value sent to the detail panel. Highlighting 256 KB takes a
/// few milliseconds; much more makes selection changes feel sticky.
const DETAIL_TEXT_LIMIT: usize = 256 << 10;

pub struct AppState {
    docs: Mutex<HashMap<u32, Arc<Mutex<Session>>>>,
    next_doc: AtomicU32,
    next_paste: AtomicU32,
    opening: Mutex<Option<Arc<AtomicBool>>>,
    search: Mutex<Option<(u32, Arc<AtomicBool>)>>,
    next_search: AtomicU32,
    /// Files passed on the command line or via Finder "Open With", waiting
    /// for the UI to ask for them.
    pending: Mutex<Vec<String>>,
    /// The UI's recent-files list, mirrored into File › Open Recent.
    recent: Mutex<Vec<String>>,
    /// Recently computed table sort orders (a 10-million-row order is 80 MB,
    /// so only a few are kept).
    sorts: Mutex<Vec<(SortCacheKey, Arc<Vec<u64>>)>>,
    sorting: Mutex<Option<Arc<AtomicBool>>>,
    /// For documents opened from files: the path and the size and
    /// modification time when opened, to notice changes on disk.
    stamps: Mutex<HashMap<u32, (PathBuf, FileStamp)>>,
}

type SortCacheKey = (u32, u64, ColumnId, bool);
/// Size and modification time of a file, or `None` if it no longer exists.
type FileStamp = Option<(u64, std::time::SystemTime)>;
const KEPT_SORTS: usize = 4;

impl AppState {
    pub fn new(initial: Vec<String>) -> Self {
        Self {
            docs: Mutex::default(),
            next_doc: AtomicU32::new(1),
            next_paste: AtomicU32::new(1),
            opening: Mutex::default(),
            search: Mutex::default(),
            next_search: AtomicU32::new(1),
            pending: Mutex::new(initial),
            recent: Mutex::default(),
            sorts: Mutex::default(),
            sorting: Mutex::default(),
            stamps: Mutex::default(),
        }
    }

    pub fn recent_path(&self, i: usize) -> Option<String> {
        lock(&self.recent).get(i).cloned()
    }

    pub fn push_pending(&self, paths: impl IntoIterator<Item = String>) {
        lock(&self.pending).extend(paths);
    }

    fn session(&self, id: u32) -> CmdResult<Arc<Mutex<Session>>> {
        lock(&self.docs)
            .get(&id)
            .cloned()
            .ok_or_else(|| CmdError::msg("not_found", "this document is no longer open"))
    }
}

/// A poisoned lock means a panic mid-update. With `panic = "abort"` in
/// release that cannot happen, so recovering the guard is safe.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------- errors --

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnippetLine {
    pub number: u64,
    pub text: String,
    /// Character position of the error within `text`, on the failing line.
    pub caret: Option<usize>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CmdError {
    pub kind: &'static str,
    pub message: String,
    pub line: Option<u64>,
    pub column: Option<u64>,
    /// The lines around a syntax error, so the user sees *what* is wrong.
    pub snippet: Vec<SnippetLine>,
}

impl CmdError {
    fn msg(kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            line: None,
            column: None,
            snippet: Vec::new(),
        }
    }
}

type CmdResult<T> = Result<T, CmdError>;

impl From<std::io::Error> for CmdError {
    fn from(e: std::io::Error) -> Self {
        Self::msg("io", e.to_string())
    }
}

/// Where the bytes of a document that failed to open can be re-read for
/// the error snippet.
enum Source<'a> {
    File(&'a Path),
    Text(&'a [u8]),
}

fn open_error(src: Source<'_>, e: OpenError) -> CmdError {
    match e {
        OpenError::Io(e) => e.into(),
        OpenError::Index(IndexError::Cancelled) => {
            CmdError::msg("cancelled", "opening was cancelled")
        }
        OpenError::Index(IndexError::Empty) => {
            CmdError::msg("empty", "the file contains no JSON value")
        }
        OpenError::Index(IndexError::Syntax {
            message,
            offset,
            line,
            column,
        }) => CmdError {
            kind: "syntax",
            message,
            line: Some(line),
            column: Some(column),
            snippet: match src {
                Source::File(path) => snippet(path, offset, line).unwrap_or_default(),
                Source::Text(bytes) => snippet_in(bytes, offset as usize, line, true),
            },
        },
    }
}

/// Up to three lines before the error and the failing line itself, each cut
/// to a readable width around the error (minified files are one huge line).
fn snippet(path: &Path, offset: u64, line: u64) -> std::io::Result<Vec<SnippetLine>> {
    const BEFORE: u64 = 4096;
    let mut f = File::open(path)?;
    let start = offset.saturating_sub(BEFORE);
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::with_capacity(BEFORE as usize + 1024);
    f.take(BEFORE + 1024).read_to_end(&mut buf)?;
    Ok(snippet_in(
        &buf,
        (offset - start) as usize,
        line,
        start == 0,
    ))
}

/// The snippet lines from `buf`, where the error is at `p`. `whole_start`
/// says `buf` begins at the start of the document, so its first line is
/// complete.
fn snippet_in(buf: &[u8], p: usize, line: u64, whole_start: bool) -> Vec<SnippetLine> {
    const WIDTH: usize = 120;
    let p = p.min(buf.len());

    let line_start = buf[..p]
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |i| i + 1);
    let line_end = buf[p..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(buf.len(), |i| p + i);
    let mut out = Vec::new();

    // Up to three preceding lines, oldest first. A line that may begin
    // before our read window is skipped rather than shown truncated.
    let mut prev: Vec<String> = Vec::new();
    let mut cursor = line_start;
    while prev.len() < 3 && cursor > 0 {
        let end = cursor - 1;
        let s = buf[..end]
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |i| i + 1);
        if s == 0 && !whole_start {
            break;
        }
        prev.push(String::from_utf8_lossy(&buf[s..end]).trim_end().to_string());
        cursor = s;
    }
    prev.reverse();
    let n_prev = prev.len() as u64;
    for (i, text) in prev.into_iter().enumerate() {
        let text = if text.chars().count() > WIDTH {
            text.chars().take(WIDTH).collect::<String>() + "…"
        } else {
            text
        };
        out.push(SnippetLine {
            number: line - n_prev + i as u64,
            text,
            caret: None,
        });
    }

    // The failing line, windowed around the error.
    let before: Vec<char> = String::from_utf8_lossy(&buf[line_start..p])
        .chars()
        .collect();
    let after: Vec<char> = String::from_utf8_lossy(&buf[p..line_end]).chars().collect();
    let keep_before = before.len().min(WIDTH / 2);
    let cut_front = before.len() > keep_before;
    let mut text: String = if cut_front {
        "…".into()
    } else {
        String::new()
    };
    text.extend(&before[before.len() - keep_before..]);
    let caret = text.chars().count();
    text.extend(after.iter().take(WIDTH / 2));
    if after.len() > WIDTH / 2 {
        text.push('…');
    }
    out.push(SnippetLine {
        number: line,
        text,
        caret: Some(caret),
    });
    out
}

// ------------------------------------------------------------ open/close --

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocInfo {
    pub id: u32,
    pub path: String,
    pub name: String,
    pub size: u64,
    pub values: u64,
    pub indexed_containers: usize,
    pub index_bytes: usize,
    pub multi: bool,
    pub index_ms: u64,
    pub total: u64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenProgress {
    path: String,
    done: u64,
    total: u64,
}

#[tauri::command]
pub async fn open_file(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> CmdResult<DocInfo> {
    let file = PathBuf::from(&path);
    let size = std::fs::metadata(&file)?.len();
    let cancel = Arc::new(AtomicBool::new(false));
    if let Some(prev) = lock(&state.opening).replace(cancel.clone()) {
        prev.store(true, Ordering::Relaxed);
    }

    let started = Instant::now();
    let (p, a, c) = (file.clone(), app.clone(), cancel.clone());
    let result = tauri::async_runtime::spawn_blocking(move || {
        Document::open(&p, IndexOptions::for_file_size(size), &mut |done| {
            let _ = a.emit(
                "open-progress",
                OpenProgress {
                    path: p.to_string_lossy().into_owned(),
                    done,
                    total: size,
                },
            );
            !c.load(Ordering::Relaxed)
        })
    })
    .await
    .map_err(|e| CmdError::msg("internal", e.to_string()))?;
    let doc = result.map_err(|e| open_error(Source::File(&file), e))?;
    let name = file
        .file_name()
        .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
    let info = register(&state, doc, path, name, started);
    lock(&state.stamps).insert(info.id, (file.clone(), stamp(&file)));
    Ok(info)
}

fn stamp(path: &Path) -> FileStamp {
    let m = std::fs::metadata(path).ok()?;
    Some((m.len(), m.modified().ok()?))
}

#[derive(Serialize)]
pub struct FileState {
    /// The file differs from what was opened (size or modification time).
    changed: bool,
    /// Current size, so the UI can wait until a write has finished.
    size: Option<u64>,
    /// The file no longer exists.
    missing: bool,
}

/// Has the file behind a document changed on disk since it was opened?
#[tauri::command]
pub async fn file_state(state: State<'_, AppState>, doc_id: u32) -> CmdResult<FileState> {
    let stamps = lock(&state.stamps);
    let Some((path, opened)) = stamps.get(&doc_id) else {
        return Ok(FileState {
            changed: false,
            size: None,
            missing: false,
        });
    };
    let now = stamp(path);
    Ok(FileState {
        changed: now.is_some() && now != *opened,
        size: now.map(|(n, _)| n),
        missing: now.is_none(),
    })
}

/// Keep an opened document and describe it to the UI.
fn register(
    state: &AppState,
    doc: Document,
    path: String,
    name: String,
    started: Instant,
) -> DocInfo {
    let index_ms = started.elapsed().as_millis() as u64;
    let size = doc.len();
    let info_doc = &doc.index;
    let (values, indexed_containers, index_bytes, multi) = (
        info_doc.values,
        info_doc.containers.len(),
        info_doc.heap_bytes(),
        info_doc.is_multi_document(),
    );
    let session = Session::new(Arc::new(doc));
    let total = session.total();
    let id = state.next_doc.fetch_add(1, Ordering::Relaxed);
    lock(&state.docs).insert(id, Arc::new(Mutex::new(session)));
    log::info!("opened {name} ({size} bytes) in {index_ms} ms: {values} values, {indexed_containers} indexed containers");
    DocInfo {
        id,
        name,
        path,
        size,
        values,
        indexed_containers,
        index_bytes,
        multi,
        index_ms,
        total,
    }
}

/// A readable name for a downloaded document: the URL's last path segment,
/// or its host.
fn url_name(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let path = rest.split(['?', '#']).next().unwrap_or(rest);
    let last = path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path);
    if last.is_empty() {
        "download".into()
    } else {
        last.chars().take(80).collect()
    }
}

/// Download a URL to the cache, then open it like a file. The cache copy is
/// deleted as soon as it is open: the memory map keeps it readable until
/// the tab closes, so downloads never pile up on disk.
#[tauri::command]
pub async fn open_url(
    app: AppHandle,
    state: State<'_, AppState>,
    url: String,
) -> CmdResult<DocInfo> {
    let url = url.trim().to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(CmdError::msg(
            "url",
            "only http:// and https:// addresses can be opened",
        ));
    }
    let dir = app
        .path()
        .app_cache_dir()
        .map_err(|e| CmdError::msg("io", e.to_string()))?
        .join("downloads");
    std::fs::create_dir_all(&dir)?;
    let name = url_name(&url);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let safe: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || ".-_".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let dest = dir.join(format!("{stamp}-{safe}"));

    let cancel = Arc::new(AtomicBool::new(false));
    if let Some(prev) = lock(&state.opening).replace(cancel.clone()) {
        prev.store(true, Ordering::Relaxed);
    }
    let started = Instant::now();
    let (a, c, u, d) = (app.clone(), cancel.clone(), url.clone(), dest.clone());
    let fetched = tauri::async_runtime::spawn_blocking(move || -> CmdResult<()> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(std::time::Duration::from_secs(20)))
            .build()
            .into();
        let resp = agent
            .get(&u)
            .header("Accept", "application/json, */*")
            .call()
            .map_err(|e| match e {
                ureq::Error::StatusCode(code) => {
                    CmdError::msg("url", format!("the server answered with status {code}"))
                }
                other => CmdError::msg("url", format!("could not download: {other}")),
            })?;
        let total = resp.body().content_length().unwrap_or(0);
        let mut reader = resp.into_body().into_reader();
        let mut w = BufWriter::with_capacity(1 << 20, File::create(&d)?);
        let mut buf = vec![0u8; 1 << 20];
        let (mut done, mut shown) = (0u64, Instant::now());
        loop {
            if c.load(Ordering::Relaxed) {
                return Err(CmdError::msg("cancelled", "opening was cancelled"));
            }
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            w.write_all(&buf[..n])?;
            done += n as u64;
            if shown.elapsed().as_millis() >= 100 {
                let _ = a.emit(
                    "open-progress",
                    OpenProgress {
                        path: u.clone(),
                        done,
                        total,
                    },
                );
                shown = Instant::now();
            }
        }
        w.flush()?;
        Ok(())
    })
    .await
    .map_err(|e| CmdError::msg("internal", e.to_string()))?;
    if let Err(e) = fetched {
        let _ = std::fs::remove_file(&dest);
        return Err(e);
    }

    let size = std::fs::metadata(&dest)?.len();
    let (p, a, c, u) = (dest.clone(), app.clone(), cancel.clone(), url.clone());
    let opened = tauri::async_runtime::spawn_blocking(move || {
        Document::open(&p, IndexOptions::for_file_size(size), &mut |done| {
            let _ = a.emit(
                "open-progress",
                OpenProgress {
                    path: u.clone(),
                    done,
                    total: size,
                },
            );
            !c.load(Ordering::Relaxed)
        })
    })
    .await
    .map_err(|e| CmdError::msg("internal", e.to_string()))?
    .map_err(|e| open_error(Source::File(&dest), e));
    #[cfg(unix)]
    let _ = std::fs::remove_file(&dest);
    // A URL is not a file the user can reopen from disk: empty path, so it
    // stays out of recent files and change watching.
    Ok(register(&state, opened?, String::new(), name, started))
}

/// Open the text on the clipboard as a document (for JSON copied from a
/// browser, a terminal or an API client). Its `path` is empty: it is not a
/// file, so it is not added to recent files.
#[tauri::command]
pub async fn open_clipboard(app: AppHandle, state: State<'_, AppState>) -> CmdResult<DocInfo> {
    let text = app
        .clipboard()
        .read_text()
        .map_err(|_| CmdError::msg("clipboard", "the clipboard has no text"))?;
    if text.trim().is_empty() {
        return Err(CmdError::msg("clipboard", "the clipboard has no text"));
    }
    let started = Instant::now();
    let bytes = text.into_bytes();
    let n = state.next_paste.fetch_add(1, Ordering::Relaxed);
    let doc = tauri::async_runtime::spawn_blocking(move || {
        let opts = IndexOptions::for_file_size(bytes.len() as u64);
        let snippet_source = bytes.clone();
        Document::from_bytes(bytes, opts)
            .map_err(|e| open_error(Source::Text(&snippet_source), e.into()))
    })
    .await
    .map_err(|e| CmdError::msg("internal", e.to_string()))??;
    let name = if n == 1 {
        "Clipboard".to_string()
    } else {
        format!("Clipboard {n}")
    };
    Ok(register(&state, doc, String::new(), name, started))
}

#[tauri::command]
pub async fn cancel_open(state: State<'_, AppState>) -> CmdResult<()> {
    if let Some(c) = lock(&state.opening).take() {
        c.store(true, Ordering::Relaxed);
    }
    Ok(())
}

#[tauri::command]
pub async fn close_doc(state: State<'_, AppState>, doc_id: u32) -> CmdResult<()> {
    lock(&state.docs).remove(&doc_id);
    lock(&state.stamps).remove(&doc_id);
    Ok(())
}

/// Mirror the UI's recent files into the native File › Open Recent menu.
#[tauri::command]
pub async fn set_recent(
    app: AppHandle,
    state: State<'_, AppState>,
    paths: Vec<String>,
) -> CmdResult<()> {
    *lock(&state.recent) = paths.clone();
    let menu =
        crate::menu::build(&app, &paths).map_err(|e| CmdError::msg("menu", e.to_string()))?;
    app.set_menu(menu)
        .map_err(|e| CmdError::msg("menu", e.to_string()))?;
    Ok(())
}

#[tauri::command]
pub async fn take_pending_paths(state: State<'_, AppState>) -> CmdResult<Vec<String>> {
    Ok(std::mem::take(&mut *lock(&state.pending)))
}

// ------------------------------------------------------------ navigation --

#[tauri::command]
pub async fn get_rows(
    state: State<'_, AppState>,
    doc_id: u32,
    start: u64,
    count: u64,
) -> CmdResult<RowsPage> {
    let s = state.session(doc_id)?;
    let page = lock(&s).rows(start, count.min(2000));
    Ok(page)
}

#[tauri::command]
pub async fn toggle(
    state: State<'_, AppState>,
    doc_id: u32,
    node: NodeRef,
    expand: Option<bool>,
) -> CmdResult<u64> {
    let s = state.session(doc_id)?;
    let mut s = lock(&s);
    s.toggle(node, expand);
    Ok(s.total())
}

#[tauri::command]
pub async fn expand_all(state: State<'_, AppState>, doc_id: u32, node: NodeRef) -> CmdResult<u64> {
    let s = state.session(doc_id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut s = lock(&s);
        s.expand_all(node, EXPAND_ALL_BUDGET);
        s.total()
    })
    .await
    .map_err(|e| CmdError::msg("internal", e.to_string()))
}

#[tauri::command]
pub async fn collapse_all(state: State<'_, AppState>, doc_id: u32) -> CmdResult<u64> {
    let s = state.session(doc_id)?;
    let mut s = lock(&s);
    s.collapse_all();
    Ok(s.total())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Revealed {
    row: u64,
    total: u64,
}

#[tauri::command]
pub async fn reveal(
    state: State<'_, AppState>,
    doc_id: u32,
    node: u64,
) -> CmdResult<Option<Revealed>> {
    let s = state.session(doc_id)?;
    let mut s = lock(&s);
    Ok(s.reveal(node).map(|row| Revealed {
        row,
        total: s.total(),
    }))
}

/// Resolve a typed path ("users[3].name", "$.a.b", "/a/0", …) to a node id.
#[tauri::command]
pub async fn find_path(
    state: State<'_, AppState>,
    doc_id: u32,
    path: String,
) -> CmdResult<Option<u64>> {
    let s = state.session(doc_id)?;
    let found = lock(&s)
        .find_path(&path)
        .map_err(|e| CmdError::msg("path", e))?;
    Ok(found)
}

#[tauri::command]
pub async fn parent_row(
    state: State<'_, AppState>,
    doc_id: u32,
    node: NodeRef,
) -> CmdResult<Option<u64>> {
    let s = state.session(doc_id)?;
    let row = lock(&s).parent_row(node);
    Ok(row)
}

#[derive(Serialize)]
pub struct Paths {
    js: String,
    python: String,
    jsonpath: String,
    jq: String,
    pointer: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetailOut {
    #[serde(flatten)]
    detail: Detail,
    paths: Paths,
}

#[tauri::command]
pub async fn node_detail(
    state: State<'_, AppState>,
    doc_id: u32,
    node: NodeRef,
) -> CmdResult<Option<DetailOut>> {
    let s = state.session(doc_id)?;
    let detail = lock(&s).detail(node, DETAIL_TEXT_LIMIT);
    Ok(detail.map(|d| {
        let p = |style| format_path(&d.path, style, "data");
        let paths = Paths {
            js: p(PathStyle::Js),
            python: p(PathStyle::Python),
            jsonpath: p(PathStyle::JsonPath),
            jq: p(PathStyle::Jq),
            pointer: p(PathStyle::Pointer),
        };
        DetailOut { detail: d, paths }
    }))
}

// -------------------------------------------------------- copy & export --

/// How a value is written out.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    /// Exactly the bytes in the file.
    Raw,
    /// Re-indented with two spaces.
    Pretty,
    /// All insignificant whitespace removed.
    Minified,
    /// Strings as their decoded text; other values as pretty JSON.
    Text,
}

fn render(bytes: &[u8], kind: Kind, format: Format, emit: &mut dyn FnMut(&[u8]) -> bool) {
    match (format, kind) {
        (Format::Text, Kind::String) => {
            let (s, _) = decode_quoted(bytes, usize::MAX, Controls::Raw);
            emit(s.as_bytes());
        }
        (Format::Raw, _) => {
            emit(bytes);
        }
        (Format::Minified, _) => {
            minify(bytes, emit);
        }
        (Format::Pretty | Format::Text, _) => {
            pretty(bytes, 2, emit);
        }
    }
}

#[tauri::command]
pub async fn copy_node(
    app: AppHandle,
    state: State<'_, AppState>,
    doc_id: u32,
    node: NodeRef,
    format: Format,
) -> CmdResult<u64> {
    let s = state.session(doc_id)?;
    let text = tauri::async_runtime::spawn_blocking(move || -> CmdResult<String> {
        let s = lock(&s);
        let (start, end, kind) = s
            .value_span(node)
            .ok_or_else(|| CmdError::msg("not_found", "node not found"))?;
        if end - start > CLIPBOARD_LIMIT {
            return Err(CmdError::msg(
                "too_large",
                format!(
                    "this value is {} MB, too large for the clipboard; use Export instead",
                    (end - start) >> 20
                ),
            ));
        }
        let mut out = Vec::with_capacity((end - start) as usize);
        render(s.doc.slice(start, end), kind, format, &mut |chunk| {
            out.extend_from_slice(chunk);
            true
        });
        Ok(String::from_utf8_lossy(&out).into_owned())
    })
    .await
    .map_err(|e| CmdError::msg("internal", e.to_string()))??;
    let n = text.len() as u64;
    app.clipboard()
        .write_text(text)
        .map_err(|e| CmdError::msg("clipboard", e.to_string()))?;
    Ok(n)
}

#[tauri::command]
pub async fn copy_text(app: AppHandle, text: String) -> CmdResult<()> {
    app.clipboard()
        .write_text(text)
        .map_err(|e| CmdError::msg("clipboard", e.to_string()))
}

#[tauri::command]
pub async fn export_node(
    state: State<'_, AppState>,
    doc_id: u32,
    node: NodeRef,
    dest: String,
    format: Format,
) -> CmdResult<u64> {
    let s = state.session(doc_id)?;
    tauri::async_runtime::spawn_blocking(move || -> CmdResult<u64> {
        let s = lock(&s);
        let (start, end, kind) = s
            .value_span(node)
            .ok_or_else(|| CmdError::msg("not_found", "node not found"))?;
        let mut w = BufWriter::with_capacity(1 << 20, File::create(&dest)?);
        let mut written = 0u64;
        let mut failure = None;
        render(
            s.doc.slice(start, end),
            kind,
            format,
            &mut |chunk| match w.write_all(chunk) {
                Ok(()) => {
                    written += chunk.len() as u64;
                    true
                }
                Err(e) => {
                    failure = Some(e);
                    false
                }
            },
        );
        if let Some(e) = failure {
            return Err(e.into());
        }
        w.flush()?;
        Ok(written)
    })
    .await
    .map_err(|e| CmdError::msg("internal", e.to_string()))?
}

// ---------------------------------------------------------------- search --

#[derive(Clone, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum SearchEvent {
    Batch {
        search_id: u32,
        hits: Vec<gordian_core::Hit>,
        scanned: u64,
        total: u64,
    },
    Done {
        search_id: u32,
        summary: SearchSummary,
        ms: u64,
    },
    Failed {
        search_id: u32,
        message: String,
    },
}

#[tauri::command]
pub async fn search_start(
    app: AppHandle,
    state: State<'_, AppState>,
    doc_id: u32,
    opts: SearchOptions,
) -> CmdResult<u32> {
    let session = state.session(doc_id)?;
    let doc = lock(&session).doc.clone();
    // Validate up front so a bad regex is an immediate, inline error.
    gordian_core::search::compile(&opts).map_err(|e| CmdError::msg("regex", e.to_string()))?;

    let id = state.next_search.fetch_add(1, Ordering::Relaxed);
    let cancel = Arc::new(AtomicBool::new(false));
    if let Some((_, prev)) = lock(&state.search).replace((id, cancel.clone())) {
        prev.store(true, Ordering::Relaxed);
    }
    std::thread::Builder::new()
        .name(format!("search-{id}"))
        .spawn(move || {
            let started = Instant::now();
            let total = opts.range.map_or(doc.len(), |(s, e)| e - s);
            let result = search(&doc, &opts, &mut |hits, scanned| {
                if cancel.load(Ordering::Relaxed) {
                    return false;
                }
                let scanned = opts
                    .range
                    .map_or(scanned, |(s, _)| scanned.saturating_sub(s));
                let _ = app.emit(
                    "search",
                    SearchEvent::Batch {
                        search_id: id,
                        hits: hits.to_vec(),
                        scanned,
                        total,
                    },
                );
                true
            });
            let event = match result {
                Ok(summary) => SearchEvent::Done {
                    search_id: id,
                    summary,
                    ms: started.elapsed().as_millis() as u64,
                },
                Err(e) => SearchEvent::Failed {
                    search_id: id,
                    message: e.to_string(),
                },
            };
            let _ = app.emit("search", event);
        })?;
    Ok(id)
}

#[tauri::command]
pub async fn search_cancel(state: State<'_, AppState>) -> CmdResult<()> {
    if let Some((_, c)) = lock(&state.search).take() {
        c.store(true, Ordering::Relaxed);
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HitOut {
    #[serde(flatten)]
    view: HitView,
    /// Path for display, e.g. `users[3].name`.
    label: String,
}

#[tauri::command]
pub async fn hit_views(
    state: State<'_, AppState>,
    doc_id: u32,
    nodes: Vec<u64>,
) -> CmdResult<Vec<Option<HitOut>>> {
    let s = state.session(doc_id)?;
    let s = lock(&s);
    Ok(nodes
        .into_iter()
        .map(|n| {
            s.hit_view(n).map(|view| {
                let label = format_path(&view.path, PathStyle::Js, "");
                let label = label.strip_prefix('.').map(str::to_owned).unwrap_or(label);
                HitOut {
                    view,
                    label: if label.is_empty() {
                        "(root)".into()
                    } else {
                        label
                    },
                }
            })
        })
        .collect())
}

/// Bytes of the selected value, for "search within this node".
#[tauri::command]
pub async fn node_span(
    state: State<'_, AppState>,
    doc_id: u32,
    node: NodeRef,
) -> CmdResult<Option<(u64, u64)>> {
    let s = state.session(doc_id)?;
    let span = lock(&s).value_span(node).map(|(a, b, _)| (a, b));
    Ok(span)
}

// ----------------------------------------------------------------- table --

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableInfo {
    columns: Vec<Column>,
    rows: u64,
    sampled: u64,
    /// Rows are members of an object (labelled by key), not array elements.
    object: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SortSpec {
    column: ColumnId,
    desc: bool,
}

/// The document and the container a table is built from, without holding
/// the session lock while the (possibly long) table work runs.
fn table_source(
    state: &AppState,
    doc_id: u32,
    node: u64,
) -> CmdResult<(Arc<Document>, gordian_core::Cont)> {
    let s = state.session(doc_id)?;
    let s = lock(&s);
    let cont = s
        .container_of(node)
        .ok_or_else(|| CmdError::msg("not_found", "this node is not an object or array"))?;
    Ok((s.doc.clone(), cont))
}

#[tauri::command]
pub async fn table_info(
    state: State<'_, AppState>,
    doc_id: u32,
    node: u64,
) -> CmdResult<TableInfo> {
    let (doc, cont) = table_source(&state, doc_id, node)?;
    tauri::async_runtime::spawn_blocking(move || {
        let (columns, sampled) = table::columns(&doc, cont);
        TableInfo {
            columns,
            rows: doc.len_of(cont),
            sampled,
            object: doc.is_object(cont),
        }
    })
    .await
    .map_err(|e| CmdError::msg("internal", e.to_string()))
}

/// The sort order for a table, from the cache or computed now.
async fn sort_order(
    state: &AppState,
    doc_id: u32,
    node: u64,
    sort: SortSpec,
) -> CmdResult<Arc<Vec<u64>>> {
    let key: SortCacheKey = (doc_id, node, sort.column.clone(), sort.desc);
    if let Some((_, order)) = lock(&state.sorts).iter().find(|(k, _)| *k == key) {
        return Ok(order.clone());
    }
    let (doc, cont) = table_source(state, doc_id, node)?;
    let cancel = Arc::new(AtomicBool::new(false));
    if let Some(prev) = lock(&state.sorting).replace(cancel.clone()) {
        prev.store(true, Ordering::Relaxed);
    }
    let order = tauri::async_runtime::spawn_blocking(move || {
        table::sort_order(&doc, cont, &sort.column, sort.desc, &cancel)
    })
    .await
    .map_err(|e| CmdError::msg("internal", e.to_string()))?
    .map_err(|e| CmdError::msg("sort", e.to_string()))?;
    let order = Arc::new(order);
    let mut sorts = lock(&state.sorts);
    sorts.push((key, order.clone()));
    if sorts.len() > KEPT_SORTS {
        sorts.remove(0);
    }
    Ok(order)
}

/// Sort a table by a column; returns once the order is ready to page through.
#[tauri::command]
pub async fn table_sort(
    state: State<'_, AppState>,
    doc_id: u32,
    node: u64,
    sort: SortSpec,
) -> CmdResult<u64> {
    Ok(sort_order(&state, doc_id, node, sort).await?.len() as u64)
}

#[tauri::command]
pub async fn table_rows(
    state: State<'_, AppState>,
    doc_id: u32,
    node: u64,
    start: u64,
    count: u64,
    columns: Vec<ColumnId>,
    sort: Option<SortSpec>,
) -> CmdResult<Vec<TableRow>> {
    let order = match sort {
        Some(sort) => Some(sort_order(&state, doc_id, node, sort).await?),
        None => None,
    };
    let (doc, cont) = table_source(&state, doc_id, node)?;
    Ok(table::rows(
        &doc,
        cont,
        start,
        count.min(1000),
        &columns,
        order.as_deref().map(|v| v.as_slice()),
    ))
}

/// Export a table as CSV, in the order shown.
#[tauri::command]
pub async fn table_export(
    state: State<'_, AppState>,
    doc_id: u32,
    node: u64,
    columns: Vec<ColumnId>,
    sort: Option<SortSpec>,
    dest: String,
) -> CmdResult<u64> {
    let order = match sort {
        Some(sort) => Some(sort_order(&state, doc_id, node, sort).await?),
        None => None,
    };
    let (doc, cont) = table_source(&state, doc_id, node)?;
    tauri::async_runtime::spawn_blocking(move || -> CmdResult<u64> {
        let cols: Vec<Column> = columns
            .into_iter()
            .map(|id| {
                let label = match &id {
                    ColumnId::Key(k) => k.clone(),
                    ColumnId::Index(i) => format!("[{i}]"),
                    ColumnId::Value => "value".into(),
                };
                Column { id, label, seen: 0 }
            })
            .collect();
        let mut w = BufWriter::with_capacity(1 << 20, File::create(&dest)?);
        let rows = table::write_csv(
            &doc,
            cont,
            &cols,
            order.as_deref().map(|v| v.as_slice()),
            &mut w,
        )?;
        w.flush()?;
        Ok(rows)
    })
    .await
    .map_err(|e| CmdError::msg("internal", e.to_string()))?
}

// ----------------------------------------------------------------- query --

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryResult {
    nodes: Vec<u64>,
    /// More matches exist beyond `limit`.
    truncated: bool,
    ms: u64,
}

/// Run a JSONPath query (`$.users[*].email`, `$..id`, `$[?(@.age > 60)]`).
/// Shares cancellation with text search: starting either stops the other.
#[tauri::command]
pub async fn run_query(
    state: State<'_, AppState>,
    doc_id: u32,
    query: String,
    limit: usize,
) -> CmdResult<QueryResult> {
    let parsed = gordian_core::query::Query::parse(&query)
        .map_err(|e| CmdError::msg("query", e.to_string()))?;
    let session = state.session(doc_id)?;
    let doc = lock(&session).doc.clone();
    let cancel = Arc::new(AtomicBool::new(false));
    let id = state.next_search.fetch_add(1, Ordering::Relaxed);
    if let Some((_, prev)) = lock(&state.search).replace((id, cancel.clone())) {
        prev.store(true, Ordering::Relaxed);
    }
    let started = Instant::now();
    let (nodes, truncated) =
        tauri::async_runtime::spawn_blocking(move || parsed.run(&doc, limit, &cancel))
            .await
            .map_err(|e| CmdError::msg("internal", e.to_string()))?
            .map_err(|e| CmdError::msg("query", e.to_string()))?;
    Ok(QueryResult {
        nodes,
        truncated,
        ms: started.elapsed().as_millis() as u64,
    })
}
