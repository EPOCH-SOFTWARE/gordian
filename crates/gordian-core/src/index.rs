//! Single-pass structural indexer.
//!
//! # Why the index looks like this
//!
//! A naive viewer parses the file into a DOM. For JSON that costs 5–10x the
//! file size in RAM, which is why multi-GB files kill editors and browsers.
//!
//! We do something cheaper. The file stays memory-mapped and we record only
//! what is needed to navigate it lazily:
//!
//! * **Large containers only.** An object or array becomes an index entry
//!   only if its raw text is at least [`IndexOptions::small_container_bytes`]
//!   long. Anything smaller is re-parsed on demand, which costs microseconds
//!   because it is small by definition. A container can only be "large" if
//!   it holds that many bytes, so the number of entries is bounded by roughly
//!   `file_size / threshold` times the nesting depth of large containers,
//!   whatever the JSON looks like. Even GeoJSON, with millions of tiny
//!   `[lon, lat]` arrays, produces a tiny index.
//!
//! * **Pre-order layout.** Entries are stored in the order their opening
//!   bracket appears, so a container's descendants are the contiguous range
//!   `id+1 .. id+sub`. Skipping a whole subtree, or a large child while
//!   walking siblings, is O(1).
//!
//! * **Sparse child checkpoints.** About every `checkpoint_every`-th child of
//!   a large container we store where that child starts. Reaching child `k`
//!   of a 10-billion-element array means a binary search to the nearest
//!   checkpoint and walking at most `checkpoint_every - 1` siblings. There is
//!   no per-child memory.
//!
//! * **JSON Lines on every core.** In a JSON Lines file each line is an
//!   independent value, so the file can be cut at newlines and the pieces
//!   indexed in parallel, then stitched together. Anything that does not
//!   split cleanly (a record spanning lines, or an error) falls back to the
//!   single-threaded pass, so both paths always produce the same index.
//!
//! The pass also validates the grammar, so the lazy reader can trust the
//! bytes it is pointed at.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use crate::scan::{is_valid_number, line_col, scalar_end, skip_ws, string_end};

/// Sentinel for "no container" (the parent of the document root).
pub const NONE: u32 = u32::MAX;

/// Index of the synthetic container that wraps all top-level values.
pub const DOCUMENT: u32 = 0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainerKind {
    Object,
    Array,
    /// The whole file. It holds one child for ordinary JSON and one child
    /// per record for JSON Lines / NDJSON. One code path handles both.
    Document,
}

/// One large container (40 bytes with padding).
#[derive(Clone, Copy, Debug)]
pub struct Container {
    /// Offset of the opening bracket (start of content for the document).
    pub start: u64,
    /// Offset one past the closing bracket (file length for the document).
    pub end: u64,
    /// Number of direct children (members or elements). 64-bit: a 1 TB log
    /// file of short lines has more than 4 billion records.
    pub len: u64,
    /// Parent container id, or [`NONE`].
    pub parent: u32,
    /// Number of indexed containers in this subtree, including itself.
    pub sub: u32,
    pub kind: ContainerKind,
}

/// Where child `idx` of a container starts. Checkpoints are sorted by
/// `idx` and spaced at most `checkpoint_every` children apart.
#[derive(Clone, Copy, Debug)]
pub struct Checkpoint {
    /// Which child this is.
    pub idx: u64,
    /// Offset of the child: its key for object members, otherwise its value.
    pub pos: u64,
    /// Id of the first indexed container at or after `pos`. Walking siblings
    /// from here can recognise and skip large children without searching.
    pub cursor: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct IndexOptions {
    /// Containers shorter than this (in raw bytes) are not indexed.
    pub small_container_bytes: u64,
    /// Keep a checkpoint about every this many children. A power of two.
    pub checkpoint_every: u64,
    /// JSON Lines files at least this large are indexed on all cores; 0
    /// disables parallel indexing.
    pub parallel_min_bytes: u64,
    /// Size of one parallel work unit.
    pub chunk_bytes: u64,
}

impl Default for IndexOptions {
    fn default() -> Self {
        // 1 KiB keeps the index around 0.08–5% of the file on the benchmark
        // corpus, and re-parsing at most 1 KiB per row stays far below one
        // frame even for a full page of rows. 64 children per checkpoint caps
        // the sibling walk to random-access a child. See `examples/bench.rs`
        // for the measurements behind both numbers.
        Self {
            small_container_bytes: 1024,
            checkpoint_every: 64,
            parallel_min_bytes: 256 << 20,
            // One piece per core is held in memory while it is parsed, so
            // 16 MB keeps the extra memory during opening to ~128 MB on 8 cores.
            chunk_bytes: 16 << 20,
        }
    }
}

impl IndexOptions {
    /// Settings scaled to the file, so the index stays small at any size.
    ///
    /// Up to about 16 GB nothing changes. Beyond that the small-container
    /// threshold grows with the file (1 KiB per 16 GB, capped at 1 MiB) and
    /// so does checkpoint spacing (capped at 4096). At 1 TB that is 64 KiB
    /// and 4096: the index of a GeoJSON-like file shrinks from ~5% of the
    /// file to well under 1%, and a 60-row page re-parses at most ~4 MB, a
    /// few milliseconds. The bench measured 1.3 ms per page even at 16 KiB.
    pub fn for_file_size(len: u64) -> Self {
        Self {
            small_container_bytes: (len >> 24).next_power_of_two().clamp(1 << 10, 1 << 20),
            checkpoint_every: (len >> 26).next_power_of_two().clamp(64, 4096),
            ..Self::default()
        }
    }
}

#[derive(Debug)]
pub struct Index {
    pub containers: Vec<Container>,
    pub checkpoints: HashMap<u32, Vec<Checkpoint>>,
    /// Total number of JSON values in the file (every scalar and container).
    pub values: u64,
    /// Offset where JSON content starts, which is 3 if the file has a UTF-8 BOM.
    pub body_start: u64,
    pub opts: IndexOptions,
    /// How many pieces were indexed in parallel (0 when single-threaded).
    pub parallel_chunks: usize,
}

impl Index {
    /// Approximate heap memory held by the index itself.
    pub fn heap_bytes(&self) -> usize {
        let cps: usize = self
            .checkpoints
            .values()
            .map(|v| v.capacity() * size_of::<Checkpoint>())
            .sum();
        self.containers.capacity() * size_of::<Container>()
            + cps
            + self.checkpoints.capacity() * (size_of::<u32>() + size_of::<Vec<Checkpoint>>())
    }

    /// True when the file holds several top-level values (JSON Lines).
    pub fn is_multi_document(&self) -> bool {
        self.containers[DOCUMENT as usize].len > 1
    }
}

#[derive(Debug, thiserror::Error)]
pub enum IndexError {
    #[error("{message} (line {line}, column {column})")]
    Syntax {
        message: String,
        offset: u64,
        line: u64,
        column: u64,
    },
    #[error("the file contains no JSON value")]
    Empty,
    #[error("indexing was cancelled")]
    Cancelled,
}

/// Parser state: what the grammar allows at the next significant byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Between top-level values: another value, or end of input.
    Top,
    /// Just after `[`: a value or `]`.
    ArrStart,
    /// After `,` in an array: a value.
    ArrNext,
    /// Just after `{`: a key or `}`.
    ObjStart,
    /// After `,` in an object: a key.
    ObjNext,
    /// After a key: `:`.
    Colon,
    /// After `:`: a value.
    MemberValue,
    /// After a value inside a container: `,` or the closing bracket.
    AfterValue,
}

/// How often (in bytes) the progress callback is invoked.
const PROGRESS_STEP: usize = 32 << 20;

/// Build the index for `buf`.
///
/// `progress` receives the number of bytes consumed so far and returns
/// `false` to cancel.
/// Reads `buf.len()` bytes of the file at an offset, bypassing the memory
/// map. Used for parallel pieces: when a file is larger than the page cache,
/// macOS fills a mapping 16 KB at a time and indexing stalls on page faults
/// (measured 490 MB/s on a 32 GB file), while plain reads run at disk speed.
pub type PieceReader<'r> = &'r (dyn Fn(usize, &mut [u8]) -> std::io::Result<()> + Sync);

pub fn build(
    buf: &[u8],
    opts: IndexOptions,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<Index, IndexError> {
    build_with_reader(buf, opts, None, progress)
}

/// [`build`], reading parallel pieces with `reader` instead of the map.
pub fn build_with_reader(
    buf: &[u8],
    opts: IndexOptions,
    reader: Option<PieceReader<'_>>,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<Index, IndexError> {
    assert!(
        opts.checkpoint_every.is_power_of_two(),
        "checkpoint_every must be a power of two"
    );

    if buf.starts_with(&[0xFF, 0xFE]) || buf.starts_with(&[0xFE, 0xFF]) {
        return Err(syntax(
            buf,
            0,
            "the file is UTF-16 encoded; only UTF-8 JSON is supported".into(),
        ));
    }
    let body_start = if buf.starts_with(&[0xEF, 0xBB, 0xBF]) {
        3
    } else {
        0
    };
    let len = buf.len();

    let mut b = Builder::new(buf, &opts, body_start, len);
    // Read the first value alone: if a newline follows it, this may be JSON
    // Lines, and the rest can be indexed in parallel.
    let split = opts.parallel_min_bytes > 0 && len as u64 >= opts.parallel_min_bytes;
    let mut parallel_chunks = 0;
    if let Some(rest) = run_with_readahead(&mut b, body_start, len, split, reader, progress)? {
        match index_lines_in_parallel(buf, rest, &opts, reader, progress)? {
            Some(chunks) => {
                parallel_chunks = chunks.len();
                for chunk in chunks {
                    b.absorb(chunk);
                }
            }
            None => {
                run_with_readahead(&mut b, rest, len, false, reader, progress)?;
            }
        }
    }
    b.finish()?;
    progress(len as u64);

    let mut containers = b.containers;
    containers.shrink_to_fit();
    let mut checkpoints = b.checkpoints;
    for v in checkpoints.values_mut() {
        v.shrink_to_fit();
    }
    Ok(Index {
        containers,
        checkpoints,
        values: b.values,
        body_start: body_start as u64,
        opts,
        parallel_chunks,
    })
}

/// How far ahead of the single-threaded parser the read-ahead thread stays,
/// and how much it reads at a time.
const READAHEAD_LEAD: u64 = 256 << 20;
const READAHEAD_BLOCK: usize = 8 << 20;

/// Run the single-threaded parser while a helper thread reads the file a
/// little ahead of it with plain reads. Those reads fill the page cache at
/// disk speed, so the parser's memory-map accesses find data already loaded
/// instead of stalling on page faults. Without a `reader` (small files,
/// already cached) this is just `run`.
fn run_with_readahead(
    b: &mut Builder<'_>,
    start: usize,
    end: usize,
    split: bool,
    reader: Option<PieceReader<'_>>,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<Option<usize>, IndexError> {
    let Some(read) = reader else {
        return b.run(start, end, split, progress);
    };
    let parsed = AtomicU64::new(start as u64);
    let stop = AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| {
            let mut scratch = vec![0u8; READAHEAD_BLOCK];
            let mut off = start;
            while off < end && !stop.load(Ordering::Relaxed) {
                if off as u64 > parsed.load(Ordering::Relaxed) + READAHEAD_LEAD {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }
                let n = READAHEAD_BLOCK.min(end - off);
                if read(off, &mut scratch[..n]).is_err() {
                    break;
                }
                off += n;
            }
        });
        let mut track = |pos: u64| {
            parsed.store(pos, Ordering::Relaxed);
            progress(pos)
        };
        let result = b.run(start, end, split, &mut track);
        stop.store(true, Ordering::Relaxed);
        result
    })
}

/// Index everything from `start` to the end as independent JSON Lines
/// pieces on all cores. Returns `None` if the input does not split cleanly
/// (a value spans a cut, or a piece has an error); the caller then indexes
/// the rest single-threaded, which also produces the exact error message.
fn index_lines_in_parallel(
    buf: &[u8],
    start: usize,
    opts: &IndexOptions,
    reader: Option<PieceReader<'_>>,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<Option<Vec<Chunk>>, IndexError> {
    let len = buf.len();
    let mut cuts = vec![start];
    loop {
        let target = *cuts.last().expect("cuts") + opts.chunk_bytes as usize;
        if target >= len {
            break;
        }
        match memchr::memchr(b'\n', &buf[target..]) {
            Some(k) if target + k + 1 < len => cuts.push(target + k + 1),
            _ => break,
        }
    }
    cuts.push(len);
    let pieces = cuts.len() - 1;
    if pieces < 2 {
        return Ok(None);
    }

    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(pieces);
    let results: Vec<Mutex<Option<Chunk>>> = (0..pieces).map(|_| Mutex::new(None)).collect();
    let next = AtomicUsize::new(0);
    let running = AtomicUsize::new(threads);
    let done = AtomicU64::new(0);
    let cancel = AtomicBool::new(false);
    let failed = AtomicBool::new(false);

    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                let mut piece = Vec::new();
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    if k >= pieces
                        || cancel.load(Ordering::Relaxed)
                        || failed.load(Ordering::Relaxed)
                    {
                        break;
                    }
                    match index_piece(buf, cuts[k], cuts[k + 1], opts, reader, &mut piece, &cancel)
                    {
                        Some(chunk) => {
                            *results[k].lock().unwrap_or_else(|e| e.into_inner()) = Some(chunk)
                        }
                        None => failed.store(true, Ordering::Relaxed),
                    }
                    done.fetch_add((cuts[k + 1] - cuts[k]) as u64, Ordering::Relaxed);
                }
                running.fetch_sub(1, Ordering::Release);
            });
        }
        while running.load(Ordering::Acquire) > 0 {
            if !cancel.load(Ordering::Relaxed)
                && !progress(start as u64 + done.load(Ordering::Relaxed))
            {
                cancel.store(true, Ordering::Relaxed);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    });

    if cancel.load(Ordering::Relaxed) {
        return Err(IndexError::Cancelled);
    }
    if failed.load(Ordering::Relaxed) {
        return Ok(None);
    }
    Ok(Some(
        results
            .into_iter()
            .map(|m| {
                m.into_inner()
                    .unwrap_or_else(|e| e.into_inner())
                    .expect("every piece indexed")
            })
            .collect(),
    ))
}

/// The index of one JSON Lines piece, with ids local to the piece.
struct Chunk {
    start: usize,
    containers: Vec<Container>,
    checkpoints: HashMap<u32, Vec<Checkpoint>>,
    values: u64,
}

/// Index `start..end` as a sequence of top-level values. `None` if it has an
/// error or if a value runs past the end of the piece (the cut was not
/// between values).
fn index_piece(
    buf: &[u8],
    start: usize,
    end: usize,
    opts: &IndexOptions,
    reader: Option<PieceReader<'_>>,
    piece: &mut Vec<u8>,
    cancel: &AtomicBool,
) -> Option<Chunk> {
    // Exact capacity: growing by doubling would let each core's buffer creep
    // to twice the piece size (measured: 263 MB peak instead of ~130 MB).
    // Files small enough to stay cached are parsed in place, straight from
    // the map; only large files are read into the per-core buffer.
    let data: &[u8] = match reader {
        Some(read) => {
            piece.clear();
            piece.reserve_exact(end - start);
            piece.resize(end - start, 0);
            read(start, piece).ok()?;
            piece
        }
        None => &buf[start..end],
    };
    let mut b = Builder::new(data, opts, 0, data.len());
    let mut keep_going = |_: u64| !cancel.load(Ordering::Relaxed);
    b.run(0, data.len(), false, &mut keep_going).ok()?;
    if b.stack.len() != 1 {
        return None;
    }
    // Positions were relative to the piece; make them file offsets.
    let shift = start as u64;
    let mut containers = b.containers;
    for c in containers.iter_mut().skip(1) {
        c.start += shift;
        c.end += shift;
    }
    let mut checkpoints = b.checkpoints;
    for cps in checkpoints.values_mut() {
        for cp in cps {
            cp.pos += shift;
        }
    }
    Some(Chunk {
        start,
        containers,
        checkpoints,
        values: b.values,
    })
}

struct Builder<'a> {
    buf: &'a [u8],
    small: u64,
    every_mask: u64,
    containers: Vec<Container>,
    checkpoints: HashMap<u32, Vec<Checkpoint>>,
    /// Ids of the containers currently open, innermost last.
    stack: Vec<u32>,
    values: u64,
    state: State,
}

impl<'a> Builder<'a> {
    fn new(buf: &'a [u8], opts: &IndexOptions, start: usize, end: usize) -> Self {
        let document = Container {
            start: start as u64,
            end: end as u64,
            len: 0,
            parent: NONE,
            sub: 0,
            kind: ContainerKind::Document,
        };
        Builder {
            buf,
            small: opts.small_container_bytes,
            every_mask: opts.checkpoint_every - 1,
            containers: vec![document],
            checkpoints: HashMap::new(),
            stack: vec![DOCUMENT],
            values: 0,
            state: State::Top,
        }
    }

    /// Parse from `i` until `end`. With `split`, stop right after the first
    /// top-level value if a newline separates it from the next one, and
    /// return where the next value starts.
    fn run(
        &mut self,
        mut i: usize,
        end: usize,
        mut split: bool,
        progress: &mut dyn FnMut(u64) -> bool,
    ) -> Result<Option<usize>, IndexError> {
        let buf = self.buf;
        let mut next_report = i + PROGRESS_STEP;
        // The state lives in a local for the hot loop: kept in a register it
        // is measurably faster than reading and writing `self.state` per token.
        let mut state = self.state;
        loop {
            let j = skip_ws(buf, i);
            if split && state == State::Top && self.containers[DOCUMENT as usize].len == 1 {
                split = false;
                if j < end && memchr::memchr(b'\n', &buf[i..j]).is_some() {
                    self.state = state;
                    return Ok(Some(j));
                }
            }
            i = j;
            if i >= end {
                self.state = state;
                return Ok(None);
            }
            if i >= next_report {
                if !progress(i as u64) {
                    return Err(IndexError::Cancelled);
                }
                next_report = i + PROGRESS_STEP;
            }
            let c = buf[i];
            match state {
                State::Top | State::ArrNext => {
                    self.child_begins(i);
                    (i, state) = self.value(i)?;
                }
                State::ArrStart => {
                    if c == b']' {
                        (i, state) = self.close(i, c)?;
                    } else {
                        self.child_begins(i);
                        (i, state) = self.value(i)?;
                    }
                }
                State::ObjStart | State::ObjNext => {
                    if c == b'"' {
                        self.child_begins(i);
                        i = string_end(buf, i)
                            .ok_or_else(|| syntax(buf, i, "unterminated string".into()))?;
                        state = State::Colon;
                    } else if c == b'}' && state == State::ObjStart {
                        (i, state) = self.close(i, c)?;
                    } else {
                        let msg = if state == State::ObjStart {
                            "expected a string key or '}'"
                        } else {
                            "expected a string key"
                        };
                        return Err(syntax(buf, i, format!("{msg}, found {}", describe(c))));
                    }
                }
                State::Colon => {
                    if c != b':' {
                        return Err(syntax(
                            buf,
                            i,
                            format!("expected ':', found {}", describe(c)),
                        ));
                    }
                    i += 1;
                    state = State::MemberValue;
                }
                State::MemberValue => (i, state) = self.value(i)?,
                State::AfterValue => match c {
                    b',' => {
                        i += 1;
                        state = if self.top_kind() == ContainerKind::Object {
                            State::ObjNext
                        } else {
                            State::ArrNext
                        };
                    }
                    b'}' | b']' => (i, state) = self.close(i, c)?,
                    _ => {
                        let close = if self.top_kind() == ContainerKind::Object {
                            '}'
                        } else {
                            ']'
                        };
                        return Err(syntax(
                            buf,
                            i,
                            format!("expected ',' or '{close}', found {}", describe(c)),
                        ));
                    }
                },
            }
        }
    }

    /// Check the whole input was consumed and seal the document container.
    fn finish(&mut self) -> Result<(), IndexError> {
        if self.stack.len() > 1 {
            let open = &self.containers[*self.stack.last().expect("stack") as usize];
            let (line, column) = line_col(self.buf, open.start as usize);
            let what = if open.kind == ContainerKind::Object {
                "object"
            } else {
                "array"
            };
            return Err(syntax(
                self.buf,
                self.buf.len(),
                format!("unexpected end of file: {what} opened at line {line}, column {column} is never closed"),
            ));
        }
        if self.values == 0 {
            return Err(IndexError::Empty);
        }
        let n = self.containers.len() as u32;
        self.containers[DOCUMENT as usize].sub = n;
        Ok(())
    }

    /// Append a piece indexed in parallel, translating its local ids.
    fn absorb(&mut self, chunk: Chunk) {
        let base = self.containers.len() as u32;
        let global = |local: u32| {
            if local == DOCUMENT {
                DOCUMENT
            } else {
                local - 1 + base
            }
        };
        let idx_base = self.containers[DOCUMENT as usize].len;
        let piece_len = chunk.containers[DOCUMENT as usize].len;
        let doc_cps = self.checkpoints.entry(DOCUMENT).or_default();
        if idx_base > 0 && piece_len > 0 {
            // Each piece starts with a checkpoint, so spacing never exceeds
            // `checkpoint_every` across the seams.
            doc_cps.push(Checkpoint {
                idx: idx_base,
                pos: skip_ws(self.buf, chunk.start) as u64,
                cursor: base,
            });
        }
        for (key, cps) in chunk.checkpoints {
            let adjust = |cp: Checkpoint| Checkpoint {
                idx: if key == DOCUMENT {
                    cp.idx + idx_base
                } else {
                    cp.idx
                },
                pos: cp.pos,
                cursor: cp.cursor - 1 + base,
            };
            if key == DOCUMENT {
                self.checkpoints
                    .entry(DOCUMENT)
                    .or_default()
                    .extend(cps.into_iter().map(adjust));
            } else {
                self.checkpoints
                    .insert(global(key), cps.into_iter().map(adjust).collect());
            }
        }
        for c in chunk.containers.into_iter().skip(1) {
            self.containers.push(Container {
                parent: global(c.parent),
                ..c
            });
        }
        self.containers[DOCUMENT as usize].len += piece_len;
        self.values += chunk.values;
    }

    #[inline]
    fn top_kind(&self) -> ContainerKind {
        self.containers[*self.stack.last().expect("stack") as usize].kind
    }

    /// Record that a new child of the innermost open container starts at `i`.
    #[inline]
    fn child_begins(&mut self, i: usize) {
        let top = *self.stack.last().expect("stack");
        let cursor = self.containers.len() as u32;
        let c = &mut self.containers[top as usize];
        let idx = c.len;
        c.len += 1;
        if idx != 0 && idx & self.every_mask == 0 {
            self.checkpoints.entry(top).or_default().push(Checkpoint {
                idx,
                pos: i as u64,
                cursor,
            });
        }
    }

    /// Consume the value starting at `i`; return the offset after it and
    /// the parser state that follows.
    #[inline]
    fn value(&mut self, i: usize) -> Result<(usize, State), IndexError> {
        let buf = self.buf;
        self.values += 1;
        let c = buf[i];
        let end = match c {
            b'{' | b'[' => {
                self.open(i, c)?;
                return Ok((
                    i + 1,
                    if c == b'{' {
                        State::ObjStart
                    } else {
                        State::ArrStart
                    },
                ));
            }
            b'"' => {
                string_end(buf, i).ok_or_else(|| syntax(buf, i, "unterminated string".into()))?
            }
            b'-' | b'0'..=b'9' => {
                let j = scalar_end(buf, i);
                if !is_valid_number(&buf[i..j]) {
                    return Err(syntax(
                        buf,
                        i,
                        format!(
                            "invalid number '{}'",
                            String::from_utf8_lossy(&buf[i..j.min(i + 40)])
                        ),
                    ));
                }
                j
            }
            b't' | b'f' | b'n' => {
                let j = scalar_end(buf, i);
                if !matches!(&buf[i..j], b"true" | b"false" | b"null") {
                    return Err(syntax(
                        buf,
                        i,
                        format!(
                            "invalid literal '{}'",
                            String::from_utf8_lossy(&buf[i..j.min(i + 40)])
                        ),
                    ));
                }
                j
            }
            _ => {
                return Err(syntax(
                    buf,
                    i,
                    format!("expected a value, found {}", describe(c)),
                ))
            }
        };
        Ok((end, self.after_value()))
    }

    fn open(&mut self, i: usize, c: u8) -> Result<(), IndexError> {
        let id = self.containers.len();
        if id >= NONE as usize {
            return Err(syntax(
                self.buf,
                i,
                "more than 4 billion large containers".into(),
            ));
        }
        self.containers.push(Container {
            start: i as u64,
            end: 0,
            len: 0,
            parent: *self.stack.last().expect("stack"),
            sub: 0,
            kind: if c == b'{' {
                ContainerKind::Object
            } else {
                ContainerKind::Array
            },
        });
        self.stack.push(id as u32);
        Ok(())
    }

    fn close(&mut self, i: usize, c: u8) -> Result<(usize, State), IndexError> {
        let id = *self.stack.last().expect("stack");
        let cont = self.containers[id as usize];
        let expected = if cont.kind == ContainerKind::Object {
            b'}'
        } else {
            b']'
        };
        if c != expected || id == DOCUMENT {
            return Err(syntax(
                self.buf,
                i,
                format!("expected '{}', found {}", expected as char, describe(c)),
            ));
        }
        self.stack.pop();
        let end = i + 1;
        if end as u64 - cont.start < self.small {
            // Every descendant is shorter still, so all of them were already
            // dropped and this container is the last entry.
            debug_assert_eq!(self.containers.len() - 1, id as usize);
            self.containers.pop();
            if cont.len > self.every_mask + 1 {
                self.checkpoints.remove(&id);
            }
        } else {
            let n = self.containers.len();
            let c = &mut self.containers[id as usize];
            c.end = end as u64;
            c.sub = (n - id as usize) as u32;
        }
        Ok((end, self.after_value()))
    }

    #[inline]
    fn after_value(&self) -> State {
        if self.stack.len() == 1 {
            State::Top
        } else {
            State::AfterValue
        }
    }
}

fn syntax(buf: &[u8], offset: usize, message: String) -> IndexError {
    let (line, column) = line_col(buf, offset);
    IndexError::Syntax {
        message,
        offset: offset as u64,
        line,
        column,
    }
}

fn describe(c: u8) -> String {
    match c {
        b'\n' => "a newline".into(),
        0x20..=0x7e => format!("'{}'", c as char),
        _ => format!("byte 0x{c:02x}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(small: u64, every: u64) -> IndexOptions {
        IndexOptions {
            small_container_bytes: small,
            checkpoint_every: every,
            ..IndexOptions::default()
        }
    }

    fn idx(s: &str) -> Index {
        build(s.as_bytes(), opts(0, 2), &mut |_| true).unwrap()
    }

    fn err(s: &str) -> String {
        match build(s.as_bytes(), IndexOptions::default(), &mut |_| true) {
            Err(e) => e.to_string(),
            Ok(_) => panic!("expected an error for {s:?}"),
        }
    }

    #[test]
    fn records_containers_in_pre_order_with_subtree_sizes() {
        let ix = idx(r#"{"a":[1,{"b":2}],"c":{}}"#);
        let kinds: Vec<_> = ix.containers.iter().map(|c| c.kind).collect();
        use ContainerKind::*;
        assert_eq!(kinds, [Document, Object, Array, Object, Object]);
        let subs: Vec<_> = ix.containers.iter().map(|c| c.sub).collect();
        assert_eq!(subs, [5, 4, 2, 1, 1]);
        let lens: Vec<_> = ix.containers.iter().map(|c| c.len).collect();
        assert_eq!(lens, [1, 2, 2, 1, 0]);
        assert_eq!(ix.values, 6);
        let parents: Vec<_> = ix.containers.iter().map(|c| c.parent).collect();
        assert_eq!(parents, [NONE, DOCUMENT, 1, 2, 1]);
    }

    #[test]
    fn small_containers_are_left_out_but_still_counted_as_children() {
        let json = format!(r#"[{{"x":1}}, {{"big":"{}"}}, [2]]"#, "z".repeat(100));
        let ix = build(json.as_bytes(), opts(50, 64), &mut |_| true).unwrap();
        // Document, the outer array, and the one object whose text exceeds 50 bytes.
        assert_eq!(ix.containers.len(), 3);
        assert_eq!(ix.containers[1].len, 3);
        assert_eq!(ix.containers[1].sub, 2);
        assert!(ix.containers[2].end - ix.containers[2].start >= 50);
    }

    #[test]
    fn checkpoints_mark_every_nth_child_and_vanish_with_small_containers() {
        let ix = idx("[10,20,30,40,50]");
        let cps = &ix.checkpoints[&1];
        assert_eq!(
            cps.iter().map(|c| (c.idx, c.pos)).collect::<Vec<_>>(),
            [(2, 7), (4, 13)]
        );

        let ix = build(b"[[1,2,3,4,5]]", opts(8, 2), &mut |_| true).unwrap();
        assert_eq!(ix.containers.len(), 3, "inner array is 11 bytes and kept");
        assert_eq!(ix.checkpoints[&2].len(), 2);
        let ix = build(b"[[1,2,3,4,5]]", opts(14, 2), &mut |_| true).unwrap();
        assert_eq!(
            ix.containers.len(),
            1,
            "both arrays are small; only the document remains"
        );
        assert!(
            ix.checkpoints.is_empty(),
            "checkpoints of dropped containers must not leak onto reused ids"
        );
    }

    #[test]
    fn json_lines_become_children_of_the_document() {
        let ix = idx("{\"a\":1}\n{\"a\":2}\n\n[3]\n");
        assert_eq!(ix.containers[0].len, 3);
        assert!(ix.is_multi_document());
        assert!(!idx("  42  ").is_multi_document());
    }

    #[test]
    fn handles_bom_and_scalars_at_top_level() {
        let ix = build(
            "\u{feff}\"hi\"".as_bytes(),
            IndexOptions::default(),
            &mut |_| true,
        )
        .unwrap();
        assert_eq!(ix.body_start, 3);
        assert_eq!(ix.values, 1);
    }

    #[test]
    fn reports_syntax_errors_with_position() {
        assert!(err("{\"a\" 1}").contains("expected ':'"));
        assert!(err("[1,]").contains("expected a value, found ']'"));
        assert!(err("{\"a\":1,}").contains("expected a string key, found '}'"));
        assert!(err("[1 2]").contains("expected ',' or ']'"));
        assert!(err("[1}").contains("expected ']'"));
        assert!(
            err("{\n  \"a\": [1, 2\n").contains("array opened at line 2, column 8 is never closed")
        );
        assert!(err("[01]").contains("invalid number"));
        assert!(err("[tru]").contains("invalid literal"));
        assert!(err("\"abc").contains("unterminated string"));
        assert!(err("]").contains("expected a value"));
        assert!(err("{\"a\":1}\n}").contains("expected a value"));
        assert_eq!(err("  \n "), "the file contains no JSON value");
        let e = err("[\n  1,\n  x\n]");
        assert!(e.contains("line 3, column 3"), "{e}");
    }

    #[test]
    fn progress_can_cancel() {
        let big = format!("[{}0]", "0,".repeat(PROGRESS_STEP));
        let r = build(big.as_bytes(), IndexOptions::default(), &mut |_| false);
        assert!(matches!(r, Err(IndexError::Cancelled)));
    }

    #[test]
    fn settings_scale_with_file_size() {
        let at = |gb: u64| IndexOptions::for_file_size(gb << 30);
        assert_eq!(
            (at(0).small_container_bytes, at(0).checkpoint_every),
            (1024, 64)
        );
        assert_eq!(
            (at(16).small_container_bytes, at(16).checkpoint_every),
            (1024, 256)
        );
        assert_eq!(
            (at(1024).small_container_bytes, at(1024).checkpoint_every),
            (64 << 10, 4096)
        );
    }

    // ---- parallel JSON Lines ------------------------------------------------

    /// Options that force the parallel path on tiny inputs.
    fn parallel(chunk: u64, every: u64) -> IndexOptions {
        IndexOptions {
            small_container_bytes: 24,
            checkpoint_every: every,
            parallel_min_bytes: 1,
            chunk_bytes: chunk,
        }
    }

    fn sequential(every: u64) -> IndexOptions {
        IndexOptions {
            parallel_min_bytes: 0,
            ..parallel(1, every)
        }
    }

    fn lines(n: usize) -> String {
        (0..n)
            .map(|i| {
                if i % 5 == 0 {
                    format!("{{\"id\":{i},\"tags\":[\"a\",\"b\",\"c\"],\"nested\":{{\"deep\":[1,2,3,4,5,6,7,8]}}}}\n")
                } else {
                    format!("{{\"id\":{i}}}\n")
                }
            })
            .collect()
    }

    #[test]
    fn parallel_json_lines_index_matches_the_single_threaded_one() {
        let text = lines(500);
        for (chunk, every) in [(64, 2), (200, 4), (1000, 64), (7, 8)] {
            let p = build(text.as_bytes(), parallel(chunk, every), &mut |_| true).unwrap();
            let s = build(text.as_bytes(), sequential(every), &mut |_| true).unwrap();
            assert!(
                p.parallel_chunks > 1,
                "chunk {chunk}: the parallel path must actually run"
            );
            assert_eq!(p.values, s.values);
            let shape = |ix: &Index| {
                ix.containers
                    .iter()
                    .map(|c| (c.start, c.end, c.len, c.parent, c.sub))
                    .collect::<Vec<_>>()
            };
            assert_eq!(shape(&p), shape(&s), "chunk {chunk}");
            // Every checkpoint must name the right child; spacing may differ at seams.
            let doc = &p.checkpoints[&DOCUMENT];
            assert!(
                doc.windows(2)
                    .all(|w| w[0].idx < w[1].idx && w[1].idx - w[0].idx <= every),
                "sorted and dense"
            );
            let starts: Vec<u64> = text
                .match_indices('{')
                .filter(|(i, _)| *i == 0 || text.as_bytes()[i - 1] == b'\n')
                .map(|(i, _)| i as u64)
                .collect();
            for cp in doc {
                assert_eq!(
                    cp.pos, starts[cp.idx as usize],
                    "checkpoint for line {}",
                    cp.idx
                );
                let next = p
                    .containers
                    .iter()
                    .position(|c| c.start >= cp.pos)
                    .unwrap_or(p.containers.len());
                assert_eq!(cp.cursor as usize, next, "cursor for line {}", cp.idx);
            }
        }
    }

    #[test]
    fn records_spanning_lines_give_the_same_index_wherever_the_cuts_land() {
        // Pretty-printed records: newlines inside values. Cuts that land
        // mid-record must fall back; cuts that happen to land between records
        // may stay parallel. Either way the index must equal the sequential one.
        let text: String = (0..60)
            .map(|i| format!("{{\n  \"id\": {i},\n  \"v\": [\n    1,\n    2\n  ]\n}}\n"))
            .collect();
        let s = build(text.as_bytes(), sequential(4), &mut |_| true).unwrap();
        let shape = |ix: &Index| {
            ix.containers
                .iter()
                .map(|c| (c.start, c.end, c.len, c.parent, c.sub))
                .collect::<Vec<_>>()
        };
        let mut fell_back = false;
        for chunk in [5, 17, 29, 40, 41, 100, 333] {
            let p = build(text.as_bytes(), parallel(chunk, 4), &mut |_| true).unwrap();
            assert_eq!(shape(&p), shape(&s), "chunk {chunk}");
            assert_eq!(p.containers[0].len, 60);
            fell_back |= p.parallel_chunks == 0;
        }
        assert!(
            fell_back,
            "at least one cut size must land mid-record and exercise the fallback"
        );
    }

    #[test]
    fn errors_in_a_late_piece_report_the_true_position() {
        let mut text = lines(300);
        text.push_str("{\"id\": 300, \"broken\" 1}\n");
        let e = build(text.as_bytes(), parallel(64, 4), &mut |_| true)
            .unwrap_err()
            .to_string();
        assert!(e.contains("expected ':'") && e.contains("line 301"), "{e}");
    }
}
