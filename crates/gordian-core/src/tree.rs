//! The visible-rows model: which nodes are expanded, and what is on row `r`.
//!
//! # Why not a flat list of visible rows
//!
//! The obvious model stores one entry per visible row. Expanding a
//! 10-million-element array then allocates 10 million entries and shifts
//! everything below it, so memory grows with what the user *looks at*.
//!
//! Here memory is proportional to the number of *expanded containers*.
//! Each expanded node keeps the sorted list of its expanded children
//! ("kids") with prefix sums of how many rows each one adds. Finding row `r`
//! is a binary search per nesting level, so 10 million rows cost as little
//! as 10.

use std::collections::HashMap;

use crate::doc::{Child, Cont, Document};

/// A node's identity: the offset where it starts in the file (see
/// [`Child::start`]). Stable for the lifetime of the document.
pub type NodeId = u64;

/// The synthetic node standing for the whole file.
pub const DOC_NODE: NodeId = u64::MAX;

/// What sits on a visible row: child `idx` of the expanded node `parent`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowRef {
    pub parent: NodeId,
    pub idx: u64,
    /// Indentation level; top-level values are 0.
    pub depth: u32,
}

#[derive(Clone, Copy, Debug)]
struct Kid {
    idx: u64,
    id: NodeId,
    /// Rows this kid adds below itself (a copy of its `Exp::desc`).
    desc: u64,
}

#[derive(Debug)]
struct Exp {
    cont: Cont,
    parent: NodeId,
    /// Position of this node among its parent's children.
    idx: u64,
    /// Visible rows below this node, excluding the node itself.
    desc: u64,
    /// Expanded children, sorted by `idx`.
    kids: Vec<Kid>,
    /// `pre[j]` is the sum of `kids[..j].desc`, with `kids.len() + 1` entries.
    pre: Vec<u64>,
}

impl Exp {
    fn new(cont: Cont, parent: NodeId, idx: u64, len: u64) -> Self {
        Self {
            cont,
            parent,
            idx,
            desc: len,
            kids: Vec::new(),
            pre: vec![0],
        }
    }

    fn recompute_from(&mut self, j: usize) {
        self.pre.resize(self.kids.len() + 1, 0);
        for t in j..self.kids.len() {
            self.pre[t + 1] = self.pre[t] + self.kids[t].desc;
        }
    }

    /// Row of child `idx` relative to the first row below this node.
    fn offset_of(&self, idx: u64) -> u64 {
        let j = self.kids.partition_point(|k| k.idx < idx);
        idx + self.pre[j]
    }
}

pub struct TreeView {
    nodes: HashMap<NodeId, Exp>,
}

impl TreeView {
    /// A fresh view. A single top-level container starts expanded, since
    /// a lone collapsed root row is never what anyone wants to see first.
    pub fn new(doc: &Document) -> Self {
        let mut view = Self {
            nodes: HashMap::new(),
        };
        view.reset(doc);
        view
    }

    /// Collapse everything back to the initial state.
    pub fn reset(&mut self, doc: &Document) {
        self.nodes.clear();
        self.nodes.insert(
            DOC_NODE,
            Exp::new(doc.root(), DOC_NODE, 0, doc.len_of(doc.root())),
        );
        if !doc.index.is_multi_document() {
            if let Some(root) = doc.child_at(doc.root(), 0) {
                self.expand(doc, DOC_NODE, &root);
            }
        }
    }

    /// Total number of visible rows.
    pub fn total(&self) -> u64 {
        self.nodes[&DOC_NODE].desc
    }

    pub fn is_expanded(&self, id: NodeId) -> bool {
        id != DOC_NODE && self.nodes.contains_key(&id)
    }

    /// Number of expanded nodes, excluding the document.
    pub fn expanded_count(&self) -> usize {
        self.nodes.len() - 1
    }

    /// Parent and sibling position of an expanded node.
    pub fn parent_of(&self, id: NodeId) -> Option<(NodeId, u64)> {
        if id == DOC_NODE {
            return None;
        }
        self.nodes.get(&id).map(|e| (e.parent, e.idx))
    }

    /// The container behind an expanded node.
    pub fn cont_of(&self, id: NodeId) -> Option<Cont> {
        self.nodes.get(&id).map(|e| e.cont)
    }

    /// What is on visible row `row`.
    pub fn locate(&self, row: u64) -> Option<RowRef> {
        let mut cur = DOC_NODE;
        let mut r = row;
        let mut depth = 0;
        if r >= self.total() {
            return None;
        }
        loop {
            let e = &self.nodes[&cur];
            // `lo` = number of kids whose own row is at or before `r`. A kid's
            // own row is `kid.idx + pre[j]`, which grows with `j`.
            let (mut lo, mut hi) = (0, e.kids.len());
            while lo < hi {
                let mid = (lo + hi) / 2;
                if e.kids[mid].idx + e.pre[mid] <= r {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            if lo == 0 {
                return Some(RowRef {
                    parent: cur,
                    idx: r,
                    depth,
                });
            }
            let j = lo - 1;
            let kid = e.kids[j];
            let kid_row = kid.idx + e.pre[j];
            if r == kid_row {
                return Some(RowRef {
                    parent: cur,
                    idx: kid.idx,
                    depth,
                });
            }
            if r - kid_row <= kid.desc {
                cur = kid.id;
                r -= kid_row + 1;
                depth += 1;
                continue;
            }
            return Some(RowRef {
                parent: cur,
                idx: r - e.pre[j + 1],
                depth,
            });
        }
    }

    /// Visible row of child `idx` of the expanded node `parent`.
    pub fn row_of(&self, parent: NodeId, idx: u64) -> Option<u64> {
        let mut row = self.nodes.get(&parent)?.offset_of(idx);
        let mut id = parent;
        while id != DOC_NODE {
            let e = &self.nodes[&id];
            let pe = &self.nodes[&e.parent];
            row += pe.offset_of(e.idx) + 1;
            id = e.parent;
        }
        Some(row)
    }

    /// Expand `child`, a child of the expanded node `parent`. Returns
    /// whether anything changed.
    pub fn expand(&mut self, doc: &Document, parent: NodeId, child: &Child) -> bool {
        let Some(cont) = child.cont else { return false };
        if self.nodes.contains_key(&child.start) || !self.nodes.contains_key(&parent) {
            return false;
        }
        let exp = Exp::new(cont, parent, child.idx, doc.len_of(cont));
        let desc = exp.desc;
        self.nodes.insert(child.start, exp);
        self.attach(
            parent,
            Kid {
                idx: child.idx,
                id: child.start,
                desc,
            },
        );
        true
    }

    /// Collapse an expanded node, forgetting the expansion state below it.
    pub fn collapse(&mut self, id: NodeId) -> bool {
        if id == DOC_NODE {
            return false;
        }
        let Some(e) = self.nodes.remove(&id) else {
            return false;
        };
        let mut stack: Vec<NodeId> = e.kids.iter().map(|k| k.id).collect();
        while let Some(x) = stack.pop() {
            if let Some(xe) = self.nodes.remove(&x) {
                stack.extend(xe.kids.iter().map(|k| k.id));
            }
        }
        let pe = self
            .nodes
            .get_mut(&e.parent)
            .expect("parent of an expanded node is expanded");
        let j = pe
            .kids
            .binary_search_by_key(&e.idx, |k| k.idx)
            .expect("kid registered with parent");
        pe.kids.remove(j);
        pe.recompute_from(j);
        self.bump(e.parent, -(e.desc as i64));
        true
    }

    /// Expand `child` and its descendants depth-first until `budget`
    /// containers are expanded. The budget keeps "expand all" on a
    /// million-record array from allocating a million entries. Returns how
    /// many containers were expanded.
    pub fn expand_recursive(
        &mut self,
        doc: &Document,
        parent: NodeId,
        child: &Child,
        budget: usize,
    ) -> usize {
        let Some(cont) = child.cont else { return 0 };
        if !self.nodes.contains_key(&parent) || budget == 0 {
            return 0;
        }
        self.collapse(child.start);

        // Phase 1: create entries in depth-first order with `desc` holding
        // only the node's own child count. Kids are appended in index order
        // because siblings are pushed in reverse and popped in order.
        let mut stack: Vec<(NodeId, u64, NodeId, Cont)> =
            vec![(parent, child.idx, child.start, cont)];
        let mut built: Vec<NodeId> = Vec::new();
        while let Some((p, idx, id, cont)) = stack.pop() {
            if built.len() >= budget {
                break;
            }
            let room = budget - built.len() - 1;
            let mut sub = Vec::new();
            let mut len = 0u64;
            let mut it = doc.children(cont);
            for c in it.by_ref() {
                len += 1;
                if let Some(cc) = c.cont {
                    sub.push((id, c.idx, c.start, cc));
                    if sub.len() >= room {
                        break;
                    }
                }
            }
            // Out of budget: indexed containers know their length; small ones
            // are cheap to finish counting.
            len = match cont {
                Cont::Big(_) if sub.len() >= room => doc.len_of(cont),
                _ => len + it.count() as u64,
            };
            self.nodes.insert(id, Exp::new(cont, p, idx, len));
            if id != child.start {
                self.nodes
                    .get_mut(&p)
                    .expect("parent built first")
                    .kids
                    .push(Kid { idx, id, desc: 0 });
            }
            built.push(id);
            stack.extend(sub.into_iter().rev());
        }

        // Phase 2: children appear after their parents in `built`, so a
        // reverse sweep sees every subtree finished before its root.
        for &id in built.iter().rev() {
            let e = &self.nodes[&id];
            let kid_desc: Vec<u64> = e.kids.iter().map(|k| self.nodes[&k.id].desc).collect();
            let e = self.nodes.get_mut(&id).expect("built");
            for (k, d) in e.kids.iter_mut().zip(&kid_desc) {
                k.desc = *d;
            }
            e.desc += kid_desc.iter().sum::<u64>();
            e.recompute_from(0);
        }
        let desc = self.nodes[&child.start].desc;
        self.attach(
            parent,
            Kid {
                idx: child.idx,
                id: child.start,
                desc,
            },
        );
        built.len()
    }

    /// Expand every ancestor on a path from [`Document::path_to`] and return
    /// the visible row of its last node.
    pub fn reveal(&mut self, doc: &Document, steps: &[(Cont, Child)]) -> Option<u64> {
        let mut parent = DOC_NODE;
        for (i, (_, child)) in steps.iter().enumerate() {
            if i + 1 < steps.len() {
                self.expand(doc, parent, child);
                parent = child.start;
            }
        }
        self.row_of(parent, steps.last()?.1.idx)
    }

    fn attach(&mut self, parent: NodeId, kid: Kid) {
        let pe = self.nodes.get_mut(&parent).expect("parent expanded");
        let j = pe.kids.partition_point(|k| k.idx < kid.idx);
        pe.kids.insert(j, kid);
        pe.recompute_from(j);
        self.bump(parent, kid.desc as i64);
    }

    /// Add `delta` rows to `id` and every ancestor, keeping prefix sums in step.
    fn bump(&mut self, mut id: NodeId, delta: i64) {
        loop {
            let e = self.nodes.get_mut(&id).expect("bumped node exists");
            e.desc = (e.desc as i64 + delta) as u64;
            if id == DOC_NODE {
                return;
            }
            let (p, idx) = (e.parent, e.idx);
            let pe = self.nodes.get_mut(&p).expect("parent expanded");
            let j = pe
                .kids
                .binary_search_by_key(&idx, |k| k.idx)
                .expect("kid registered");
            pe.kids[j].desc = (pe.kids[j].desc as i64 + delta) as u64;
            pe.recompute_from(j);
            id = p;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::IndexOptions;

    /// The obvious model the clever one must agree with: walk the whole
    /// tree and list every visible row.
    fn naive(doc: &Document, view: &TreeView) -> Vec<RowRef> {
        fn walk(
            doc: &Document,
            view: &TreeView,
            parent: NodeId,
            cont: Cont,
            depth: u32,
            out: &mut Vec<RowRef>,
        ) {
            for c in doc.children(cont) {
                out.push(RowRef {
                    parent,
                    idx: c.idx,
                    depth,
                });
                if view.is_expanded(c.start) {
                    walk(
                        doc,
                        view,
                        c.start,
                        c.cont.expect("expanded nodes are containers"),
                        depth + 1,
                        out,
                    );
                }
            }
        }
        let mut out = Vec::new();
        walk(doc, view, DOC_NODE, doc.root(), 0, &mut out);
        out
    }

    fn check(doc: &Document, view: &TreeView) {
        let rows = naive(doc, view);
        assert_eq!(view.total(), rows.len() as u64);
        for (r, want) in rows.iter().enumerate() {
            assert_eq!(view.locate(r as u64), Some(*want), "row {r}");
            assert_eq!(
                view.row_of(want.parent, want.idx),
                Some(r as u64),
                "row_of for row {r}"
            );
        }
        assert_eq!(view.locate(rows.len() as u64), None);
    }

    /// Deterministic generator: nested arrays/objects with some large ones.
    fn gen(seed: u64) -> String {
        let mut s = seed.wrapping_mul(0x9E3779B97F4A7C15) | 1;
        let mut rnd = move |n: u64| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s % n
        };
        fn value(rnd: &mut dyn FnMut(u64) -> u64, depth: u32, out: &mut String) {
            match if depth > 4 { 2 + rnd(2) } else { rnd(4) } {
                0 => {
                    out.push('[');
                    let n = if rnd(5) == 0 { 40 + rnd(100) } else { rnd(6) };
                    for i in 0..n {
                        if i > 0 {
                            out.push(',');
                        }
                        value(rnd, depth + 1, out);
                    }
                    out.push(']');
                }
                1 => {
                    out.push('{');
                    for i in 0..rnd(6) {
                        if i > 0 {
                            out.push(',');
                        }
                        out.push_str(&format!("\"k{i}\":"));
                        value(rnd, depth + 1, out);
                    }
                    out.push('}');
                }
                2 => out.push_str(&rnd(1000).to_string()),
                _ => out.push_str("\"s\""),
            }
        }
        let mut out = String::new();
        out.push('[');
        for i in 0..(3 + rnd(20)) {
            if i > 0 {
                out.push(',');
            }
            value(&mut rnd, 0, &mut out);
        }
        out.push(']');
        out
    }

    #[test]
    fn agrees_with_naive_model_under_random_expand_and_collapse() {
        for seed in 0..60u64 {
            let json = gen(seed);
            // Index nothing on even seeds, everything on odd ones, so both
            // the indexed and the re-parse paths are exercised.
            let small = if seed % 2 == 0 { 1 << 30 } else { 0 };
            let doc = Document::from_bytes(
                json.into_bytes(),
                IndexOptions {
                    small_container_bytes: small,
                    checkpoint_every: 4,
                    ..IndexOptions::default()
                },
            )
            .unwrap();
            let mut view = TreeView::new(&doc);
            check(&doc, &view);
            let mut s = seed + 1;
            for step in 0..40 {
                s = s
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let total = view.total();
                if total == 0 {
                    break;
                }
                let r = view.locate((s >> 33) % total).unwrap();
                let child = doc
                    .child_at(view.cont_of(r.parent).unwrap(), r.idx)
                    .unwrap();
                match (s >> 20) % 7 {
                    0 => {
                        view.expand_recursive(&doc, r.parent, &child, 1 + (s % 9) as usize);
                    }
                    1 | 2 => {
                        view.collapse(child.start);
                    }
                    _ => {
                        view.expand(&doc, r.parent, &child);
                    }
                }
                check(&doc, &view);
                if step == 30 {
                    view.reset(&doc);
                    check(&doc, &view);
                }
            }
        }
    }

    #[test]
    fn huge_array_expansion_is_constant_memory() {
        let json = format!("[{}0]", "0,".repeat(200_000));
        let doc = Document::from_bytes(json.into_bytes(), IndexOptions::default()).unwrap();
        let view = TreeView::new(&doc);
        // The root row plus its 200,001 elements, held by one expanded entry.
        assert_eq!(view.total(), 200_002);
        assert_eq!(view.expanded_count(), 1);
        let last = view.locate(200_001).unwrap();
        assert_eq!((last.idx, last.depth), (200_000, 1));
    }

    #[test]
    fn reveal_expands_ancestors_and_returns_the_row() {
        let json = r#"{"a": {"b": [1, 2, {"c": "target"}]}, "z": 0}"#;
        let doc = Document::from_bytes(json.as_bytes().to_vec(), IndexOptions::default()).unwrap();
        let mut view = TreeView::new(&doc);
        let steps = doc.path_to(json.find("target").unwrap() as u64);
        let row = view.reveal(&doc, &steps).unwrap();
        let r = view.locate(row).unwrap();
        let child = doc
            .child_at(view.cont_of(r.parent).unwrap(), r.idx)
            .unwrap();
        assert_eq!(child, steps.last().unwrap().1);
        assert_eq!(r.depth, 4);
        check(&doc, &view);
    }
}
