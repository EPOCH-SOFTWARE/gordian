//! A memory-mapped document plus its index, and the lazy reader on top.
//!
//! The reader answers "what is child `k` of this container?" and "which node
//! contains byte `off`?" by combining the index with short re-parses of the
//! raw bytes. It never materialises more than it is asked for.

use std::fs::File;
use std::path::Path;

use memmap2::Mmap;
use serde::Serialize;

use crate::index::{
    self, Container, ContainerKind, Index, IndexError, IndexOptions, DOCUMENT, NONE,
};
use crate::scan::{container_end, scalar_end, skip_ws, string_end};

/// The JSON type of a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Object,
    Array,
    String,
    Number,
    Bool,
    Null,
}

/// A container the reader can iterate: either indexed, or small enough
/// that we just re-parse its bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cont {
    /// An indexed container id (including [`DOCUMENT`]).
    Big(u32),
    /// An unindexed container spanning `start..end` (brackets included).
    Small { start: u64, end: u64, object: bool },
}

/// One child (object member or array element) of a container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Child {
    /// Position among its siblings.
    pub idx: u64,
    /// Offset of the child: its key for members, otherwise its value. This
    /// is unique per node and serves as the node's stable identity.
    pub start: u64,
    /// Key span including quotes, for object members.
    pub key: Option<(u64, u64)>,
    /// Offset of the first byte of the value.
    pub value: u64,
    /// Offset one past the last byte of the value.
    pub value_end: u64,
    pub kind: Kind,
    /// Set when the value is an object or array.
    pub cont: Option<Cont>,
}

impl Child {
    pub fn is_container(&self) -> bool {
        self.cont.is_some()
    }
}

/// Files larger than this are scanned with plain block reads rather than
/// through the memory map, both when indexing in parallel and when
/// searching. Measured on an M1 Pro with 16 GB: a cached 500 MB file is
/// fastest straight from the map (search 8.1 GB/s mapped vs 3.4 GB/s copied),
/// while a 9–32 GB file that cannot stay cached crawls through the map
/// (search 0.43 GB/s, indexing 0.49 GB/s) but runs at 2.2–2.6 GB/s in
/// blocks. 2 GB fits in the page cache of any machine this targets.
pub const BLOCK_READS_ABOVE: u64 = 2 << 30;

/// Bytes backing a document.
enum Source {
    /// The file is kept open too, for bulk reads (see [`Document::read_into`]).
    Mapped(Mmap, File),
    Owned(Vec<u8>),
}

#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error("could not read the file: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Index(#[from] IndexError),
}

pub struct Document {
    src: Source,
    pub index: Index,
}

impl Document {
    /// Memory-map and index a file.
    ///
    /// # Safety of the mapping
    /// The mapping assumes nobody truncates the file while it is open. That
    /// is the usual assumption for read-only viewers (`less`, editors with
    /// mmap). The reader uses checked access everywhere, so a file that
    /// *changes* only shows inconsistent content and does not crash.
    pub fn open(
        path: &Path,
        opts: IndexOptions,
        progress: &mut dyn FnMut(u64) -> bool,
    ) -> Result<Self, OpenError> {
        let file = File::open(path)?;
        if file.metadata()?.len() == 0 {
            return Err(IndexError::Empty.into());
        }
        // SAFETY: see the doc comment above. The mapping is read-only.
        let map = unsafe { Mmap::map(&file)? };
        // The indexer reads front to back; tell the kernel to read ahead.
        let _ = map.advise(memmap2::Advice::Sequential);
        let read = |offset: usize, out: &mut [u8]| read_exact_at(&file, out, offset as u64);
        let reader: Option<index::PieceReader<'_>> =
            (map.len() as u64 > BLOCK_READS_ABOVE).then_some(&read);
        let index = index::build_with_reader(&map, opts, reader, progress)?;
        let _ = map.advise(memmap2::Advice::Normal);
        Ok(Self {
            src: Source::Mapped(map, file),
            index,
        })
    }

    /// Index an in-memory buffer (tests, pasted text).
    pub fn from_bytes(bytes: Vec<u8>, opts: IndexOptions) -> Result<Self, IndexError> {
        let index = index::build(&bytes, opts, &mut |_| true)?;
        Ok(Self {
            src: Source::Owned(bytes),
            index,
        })
    }

    /// Copy `start..end` into `scratch` and return it.
    ///
    /// For scanning a whole file, plain reads in large blocks beat the memory
    /// map: when the file does not fit in the page cache, macOS fills a
    /// mapping 16 KB at a time and a full scan crawls (measured 0.43 GB/s on
    /// a 9 GB file, against 3.5 GB/s with 64 MB reads on the same disk).
    pub fn read_into<'s>(
        &self,
        start: usize,
        end: usize,
        scratch: &'s mut Vec<u8>,
    ) -> std::io::Result<&'s [u8]> {
        let end = end.min(self.bytes().len());
        let start = start.min(end);
        scratch.resize(end - start, 0);
        match &self.src {
            Source::Mapped(_, file) => read_exact_at(file, scratch, start as u64)?,
            Source::Owned(v) => scratch.copy_from_slice(&v[start..end]),
        }
        Ok(scratch)
    }

    #[inline]
    pub fn bytes(&self) -> &[u8] {
        match &self.src {
            Source::Mapped(m, _) => m,
            Source::Owned(v) => v,
        }
    }

    pub fn len(&self) -> u64 {
        self.bytes().len() as u64
    }

    pub fn is_empty(&self) -> bool {
        self.bytes().is_empty()
    }

    pub fn containers(&self) -> &[Container] {
        &self.index.containers
    }

    /// The document container, whose children are the top-level values.
    pub fn root(&self) -> Cont {
        Cont::Big(DOCUMENT)
    }

    /// Raw bytes of `start..end`, clamped to the file.
    pub fn slice(&self, start: u64, end: u64) -> &[u8] {
        let b = self.bytes();
        let s = (start as usize).min(b.len());
        let e = (end as usize).clamp(s, b.len());
        &b[s..e]
    }

    pub fn is_object(&self, cont: Cont) -> bool {
        match cont {
            Cont::Big(id) => self.index.containers[id as usize].kind == ContainerKind::Object,
            Cont::Small { object, .. } => object,
        }
    }

    /// Number of direct children: O(1) when indexed, otherwise a short re-parse.
    pub fn len_of(&self, cont: Cont) -> u64 {
        match cont {
            Cont::Big(id) => self.index.containers[id as usize].len,
            Cont::Small { .. } => self.children(cont).count() as u64,
        }
    }

    /// Byte span of the container, brackets included.
    pub fn span_of(&self, cont: Cont) -> (u64, u64) {
        match cont {
            Cont::Big(id) => {
                let c = &self.index.containers[id as usize];
                (c.start, c.end)
            }
            Cont::Small { start, end, .. } => (start, end),
        }
    }

    /// Iterate all children of `cont` in order.
    pub fn children(&self, cont: Cont) -> ChildIter<'_> {
        let n = self.index.containers.len() as u32;
        let (pos, end, cursor, object) = match cont {
            Cont::Big(id) => {
                let c = &self.index.containers[id as usize];
                match c.kind {
                    ContainerKind::Document => (c.start, c.end, id + 1, false),
                    k => (c.start + 1, c.end - 1, id + 1, k == ContainerKind::Object),
                }
            }
            Cont::Small { start, end, object } => (start + 1, end.saturating_sub(1), n, object),
        };
        ChildIter {
            buf: self.bytes(),
            containers: &self.index.containers,
            pos: pos as usize,
            end: end as usize,
            idx: 0,
            cursor,
            object,
        }
    }

    /// Iterate children of `cont` starting at child `k`, jumping to the
    /// nearest checkpoint first so this is O(checkpoint_every), not O(k).
    pub fn children_from(&self, cont: Cont, k: u64) -> ChildIter<'_> {
        let mut it = self.children(cont);
        if let Cont::Big(id) = cont {
            if let Some(cps) = self.index.checkpoints.get(&id) {
                let j = cps.partition_point(|cp| cp.idx <= k);
                if j > 0 {
                    it.seek(&cps[j - 1]);
                }
            }
        }
        while it.idx < k {
            if it.next().is_none() {
                break;
            }
        }
        it
    }

    pub fn child_at(&self, cont: Cont, k: u64) -> Option<Child> {
        let mut it = self.children_from(cont, k);
        if it.idx != k {
            return None;
        }
        it.next()
    }

    /// Child `k` of `cont`, given where it starts (from an earlier walk), in
    /// O(log n) instead of a walk from the nearest checkpoint.
    pub fn child_at_start(&self, cont: Cont, k: u64, start: u64) -> Option<Child> {
        let mut it = self.children(cont);
        if let Cont::Big(_) = cont {
            it.cursor = self.index.containers.partition_point(|c| c.start < start) as u32;
        }
        it.pos = start as usize;
        it.idx = k;
        it.next()
    }

    /// The child of `cont` whose span (key through end of value) contains `off`.
    pub fn child_containing(&self, cont: Cont, off: u64) -> Option<Child> {
        let mut it = self.children(cont);
        if let Cont::Big(id) = cont {
            if let Some(cps) = self.index.checkpoints.get(&id) {
                let j = cps.partition_point(|cp| cp.pos <= off);
                if j > 0 {
                    it.seek(&cps[j - 1]);
                }
            }
        }
        for child in it {
            if child.start > off {
                return None;
            }
            if off < child.value_end {
                return Some(child);
            }
        }
        None
    }

    /// The chain of (container, child) steps from the document down to the
    /// deepest node whose span contains `off`. Empty if `off` falls between
    /// top-level values.
    pub fn path_to(&self, off: u64) -> Vec<(Cont, Child)> {
        let cs = &self.index.containers;
        let strictly_inside =
            |c: &Container| c.kind == ContainerKind::Document || (c.start < off && off + 1 < c.end);

        // Innermost indexed container strictly containing `off`: the last one
        // starting at or before `off`, or failing that, one of its ancestors.
        let mut id = (cs.partition_point(|c| c.start <= off).saturating_sub(1)) as u32;
        while !strictly_inside(&cs[id as usize]) {
            id = cs[id as usize].parent;
        }
        let mut chain = Vec::new();
        let mut x = id;
        while x != NONE {
            chain.push(x);
            x = cs[x as usize].parent;
        }
        chain.reverse();

        let mut steps = Vec::with_capacity(chain.len() + 4);
        for pair in chain.windows(2) {
            let parent = Cont::Big(pair[0]);
            match self.child_containing(parent, cs[pair[1] as usize].start) {
                Some(child) => steps.push((parent, child)),
                None => return steps,
            }
        }
        // Below the innermost indexed container, descend through small ones.
        let mut cur = Cont::Big(id);
        while let Some(child) = self.child_containing(cur, off) {
            steps.push((cur, child));
            match child.cont {
                Some(next) if child.value < off && off + 1 < child.value_end => cur = next,
                _ => break,
            }
        }
        steps
    }

    /// Resolve a node by its id (see [`Child::start`]).
    pub fn node_at(&self, id: u64) -> Option<Vec<(Cont, Child)>> {
        let steps = self.path_to(id);
        (steps.last()?.1.start == id).then_some(steps)
    }
}

/// Iterator over the children of one container.
pub struct ChildIter<'a> {
    buf: &'a [u8],
    containers: &'a [Container],
    pos: usize,
    /// Offset of the closing bracket (file length for the document).
    end: usize,
    idx: u64,
    /// Next indexed container id at or after `pos`. Out of range for small
    /// containers, which have no indexed descendants.
    cursor: u32,
    object: bool,
}

impl ChildIter<'_> {
    /// Index of the child the next call to `next` returns.
    pub fn next_idx(&self) -> u64 {
        self.idx
    }

    /// Continue from a checkpoint instead of the first child.
    fn seek(&mut self, cp: &crate::index::Checkpoint) {
        self.pos = cp.pos as usize;
        self.idx = cp.idx;
        self.cursor = cp.cursor;
    }
}

impl Iterator for ChildIter<'_> {
    type Item = Child;

    fn next(&mut self) -> Option<Child> {
        let buf = self.buf;
        let mut p = skip_ws(buf, self.pos);
        if p < self.end && buf[p] == b',' {
            p = skip_ws(buf, p + 1);
        }
        if p >= self.end {
            return None;
        }
        let start = p;
        let key = if self.object {
            if buf[p] != b'"' {
                return None;
            }
            let key_end = string_end(buf, p)?;
            let colon = skip_ws(buf, key_end);
            if buf.get(colon) != Some(&b':') {
                return None;
            }
            p = skip_ws(buf, colon + 1);
            Some((start as u64, key_end as u64))
        } else {
            None
        };

        let v = p;
        let (kind, value_end, cont) = match *buf.get(v)? {
            c @ (b'{' | b'[') => {
                let object = c == b'{';
                let kind = if object { Kind::Object } else { Kind::Array };
                // Indexed children are recognised by the cursor and skipped in
                // O(1); anything else is small and cheap to bracket-match.
                let (e, cont) = match self.containers.get(self.cursor as usize) {
                    Some(big) if big.start == v as u64 => {
                        let id = self.cursor;
                        self.cursor += big.sub.max(1);
                        (big.end as usize, Cont::Big(id))
                    }
                    _ => {
                        let e = container_end(buf, v)?;
                        (
                            e,
                            Cont::Small {
                                start: v as u64,
                                end: e as u64,
                                object,
                            },
                        )
                    }
                };
                (kind, e, Some(cont))
            }
            b'"' => (Kind::String, string_end(buf, v)?, None),
            b't' | b'f' => (Kind::Bool, scalar_end(buf, v), None),
            b'n' => (Kind::Null, scalar_end(buf, v), None),
            _ => (Kind::Number, scalar_end(buf, v), None),
        };
        if value_end <= v {
            // Only reachable if the bytes changed after indexing.
            return None;
        }
        self.pos = value_end;
        let idx = self.idx;
        self.idx += 1;
        Some(Child {
            idx,
            start: start as u64,
            key,
            value: v as u64,
            value_end: value_end as u64,
            kind,
            cont,
        })
    }
}

#[cfg(unix)]
fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buf, offset)
}

#[cfg(windows)]
fn read_exact_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> std::io::Result<()> {
    while !buf.is_empty() {
        match std::os::windows::fs::FileExt::seek_read(file, buf, offset)? {
            0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            n => {
                buf = &mut buf[n..];
                offset += n as u64;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(s: &str, small: u64, every: u64) -> Document {
        Document::from_bytes(
            s.as_bytes().to_vec(),
            IndexOptions {
                small_container_bytes: small,
                checkpoint_every: every,
                ..IndexOptions::default()
            },
        )
        .unwrap()
    }

    fn top(d: &Document) -> Cont {
        d.child_at(d.root(), 0).unwrap().cont.unwrap()
    }

    #[test]
    fn child_at_matches_sequential_iteration_for_indexed_and_small_containers() {
        let items: Vec<String> = (0..300)
            .map(|i| {
                if i % 7 == 0 {
                    format!("{{\"n\":{i}}}")
                } else {
                    i.to_string()
                }
            })
            .collect();
        let json = format!("[{}]", items.join(", "));
        for (small, every) in [(0, 2), (0, 64), (1 << 20, 64), (8, 4)] {
            let d = doc(&json, small, every);
            let arr = top(&d);
            let all: Vec<Child> = d.children(arr).collect();
            assert_eq!(all.len(), 300);
            assert_eq!(d.len_of(arr), 300);
            for k in [0u64, 1, 3, 63, 64, 65, 128, 199, 299] {
                assert_eq!(
                    d.child_at(arr, k),
                    Some(all[k as usize]),
                    "k={k} small={small} every={every}"
                );
            }
            assert_eq!(d.child_at(arr, 300), None);
        }
    }

    #[test]
    fn object_members_expose_key_and_value_spans() {
        let d = doc(r#"{ "a" : 1 , "b":"x\"y", "c": [true, null] }"#, 0, 64);
        let obj = top(&d);
        let kids: Vec<Child> = d.children(obj).collect();
        assert_eq!(kids.len(), 3);
        let key = |c: &Child| {
            String::from_utf8_lossy(d.slice(c.key.unwrap().0, c.key.unwrap().1)).into_owned()
        };
        let val = |c: &Child| String::from_utf8_lossy(d.slice(c.value, c.value_end)).into_owned();
        assert_eq!(
            (key(&kids[0]).as_str(), val(&kids[0]).as_str(), kids[0].kind),
            ("\"a\"", "1", Kind::Number)
        );
        assert_eq!(
            (val(&kids[1]).as_str(), kids[1].kind),
            (r#""x\"y""#, Kind::String)
        );
        assert_eq!(
            (val(&kids[2]).as_str(), kids[2].kind),
            ("[true, null]", Kind::Array)
        );
        let inner: Vec<Kind> = d.children(kids[2].cont.unwrap()).map(|c| c.kind).collect();
        assert_eq!(inner, [Kind::Bool, Kind::Null]);
    }

    #[test]
    fn path_to_descends_through_indexed_and_small_containers() {
        let json = r#"{"list": [{"name": "ada", "tags": ["x", "needle"]}, 2]}"#;
        for small in [0, 1 << 20] {
            let d = doc(json, small, 64);
            let off = json.find("needle").unwrap() as u64;
            let steps = d.path_to(off);
            let last = steps.last().unwrap().1;
            assert_eq!(last.kind, Kind::String);
            assert_eq!(last.idx, 1);
            assert_eq!(
                steps.len(),
                5,
                "document > root > list > [0] > tags > [1] minus the document = 5 steps"
            );
            let key_off = json.find("\"tags\"").unwrap() as u64 + 1;
            let last = d.path_to(key_off).last().unwrap().1;
            assert_eq!(
                last.kind,
                Kind::Array,
                "an offset inside a key resolves to that member"
            );
            assert_eq!(d.node_at(last.start).unwrap().last().unwrap().1, last);
        }
    }

    #[test]
    fn json_lines_are_children_of_the_document() {
        let d = doc("{\"a\":1}\n[2]\n\"three\"\n", 0, 64);
        let kinds: Vec<Kind> = d.children(d.root()).map(|c| c.kind).collect();
        assert_eq!(kinds, [Kind::Object, Kind::Array, Kind::String]);
    }
}
