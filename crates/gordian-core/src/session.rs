//! The interface the UI talks to: one open document plus its view state,
//! with everything returned in serialisable, display-ready form.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::doc::{Child, Cont, Document, Kind};
use crate::path::{format_path, parse_path, PathStyle, Segment};
use crate::text::{
    decode_quoted, decode_string, pretty_string, value_preview, Controls, PrettyStyle,
};
use crate::tree::{NodeId, TreeView, DOC_NODE};

/// Characters of a key or value shown on a tree row.
const ROW_TEXT_CHARS: usize = 240;

/// How the UI addresses a node: child `idx` of `parent` (`None` = the file).
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct NodeRef {
    pub parent: Option<u64>,
    pub idx: u64,
}

impl NodeRef {
    fn parent_id(&self) -> NodeId {
        self.parent.unwrap_or(DOC_NODE)
    }
}

fn to_ref(parent: NodeId) -> Option<u64> {
    (parent != DOC_NODE).then_some(parent)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub row: u64,
    pub depth: u32,
    pub parent: Option<u64>,
    pub idx: u64,
    /// Node id (stable byte offset).
    pub id: u64,
    pub key: Option<String>,
    pub kind: Kind,
    /// Display text: the value, or a one-line preview for containers.
    pub text: String,
    /// Child count for containers.
    pub len: Option<u64>,
    pub expanded: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RowsPage {
    pub total: u64,
    pub start: u64,
    pub rows: Vec<Row>,
}

/// One clickable step of the breadcrumb trail.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Crumb {
    pub id: u64,
    pub label: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Detail {
    pub id: u64,
    pub node: NodeRef,
    pub kind: Kind,
    pub path: Vec<Segment>,
    /// From the top-level value down to this node.
    pub crumbs: Vec<Crumb>,
    pub key: Option<String>,
    pub len: Option<u64>,
    /// Byte offset and size of the value in the file.
    pub offset: u64,
    pub bytes: u64,
    /// Full value as text: decoded for strings, pretty-printed for containers.
    pub text: String,
    pub truncated: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HitView {
    pub node: u64,
    pub path: Vec<Segment>,
    pub kind: Kind,
    pub text: String,
}

pub struct Session {
    pub doc: Arc<Document>,
    tree: TreeView,
}

impl Session {
    pub fn new(doc: Arc<Document>) -> Self {
        let tree = TreeView::new(&doc);
        Self { doc, tree }
    }

    pub fn total(&self) -> u64 {
        self.tree.total()
    }

    pub fn expanded_count(&self) -> usize {
        self.tree.expanded_count()
    }

    /// Visible rows `start .. start + count`.
    pub fn rows(&self, start: u64, count: u64) -> RowsPage {
        let doc = &*self.doc;
        let total = self.tree.total();
        let end = start.saturating_add(count).min(total);
        let mut rows = Vec::with_capacity((end.saturating_sub(start)) as usize);
        // Consecutive rows are usually consecutive siblings; keep the child
        // iterator alive across them instead of re-seeking for each row.
        let mut cursor: Option<(NodeId, crate::doc::ChildIter<'_>)> = None;
        for r in start..end {
            let Some(at) = self.tree.locate(r) else { break };
            let reuse =
                matches!(&cursor, Some((p, it)) if *p == at.parent && it.next_idx() == at.idx);
            if !reuse {
                let Some(cont) = self.tree.cont_of(at.parent) else {
                    break;
                };
                cursor = Some((at.parent, doc.children_from(cont, at.idx)));
            }
            let Some(child) = cursor.as_mut().and_then(|(_, it)| it.next()) else {
                break;
            };
            rows.push(Row {
                row: r,
                depth: at.depth,
                parent: to_ref(at.parent),
                idx: at.idx,
                id: child.start,
                key: child.key.map(|(s, e)| {
                    decode_quoted(doc.slice(s, e), ROW_TEXT_CHARS, Controls::Escaped).0
                }),
                kind: child.kind,
                text: value_preview(doc, &child, ROW_TEXT_CHARS),
                len: child.cont.map(|c| doc.len_of(c)),
                expanded: self.tree.is_expanded(child.start),
            });
        }
        RowsPage { total, start, rows }
    }

    /// The child a [`NodeRef`] points at, if its parent is still expanded.
    pub fn resolve(&self, r: NodeRef) -> Option<Child> {
        let cont = self.tree.cont_of(r.parent_id())?;
        self.doc.child_at(cont, r.idx)
    }

    /// Expand (`Some(true)`), collapse (`Some(false)`) or flip a node.
    pub fn toggle(&mut self, r: NodeRef, expand: Option<bool>) -> bool {
        let Some(child) = self.resolve(r) else {
            return false;
        };
        let open = self.tree.is_expanded(child.start);
        match (open, expand) {
            (true, Some(true)) | (false, Some(false)) => false,
            (true, _) => self.tree.collapse(child.start),
            (false, _) => self.tree.expand(&self.doc, r.parent_id(), &child),
        }
    }

    pub fn expand_all(&mut self, r: NodeRef, budget: usize) -> usize {
        let Some(child) = self.resolve(r) else {
            return 0;
        };
        self.tree
            .expand_recursive(&self.doc, r.parent_id(), &child, budget)
    }

    pub fn collapse_all(&mut self) {
        self.tree.reset(&self.doc);
    }

    /// Expand the ancestors of `node` and return its visible row.
    pub fn reveal(&mut self, node: u64) -> Option<u64> {
        let steps = self.doc.node_at(node)?;
        self.tree.reveal(&self.doc, &steps)
    }

    /// Visible row of the parent of `r`, for "go to parent".
    pub fn parent_row(&self, r: NodeRef) -> Option<u64> {
        let parent = r.parent?;
        let (grand, idx) = self.tree.parent_of(parent)?;
        self.tree.row_of(grand, idx)
    }

    /// The selected node, including its full value up to `text_limit` bytes.
    pub fn detail(&self, r: NodeRef, text_limit: usize) -> Option<Detail> {
        let doc = &*self.doc;
        let child = self.resolve(r)?;
        let steps = doc.node_at(child.start)?;
        let raw = doc.slice(child.value, child.value_end);
        let (text, truncated) = match child.kind {
            Kind::String => decode_quoted(raw, text_limit, Controls::Raw),
            Kind::Object | Kind::Array => pretty_string(raw, PrettyStyle::DISPLAY, text_limit),
            _ => (
                String::from_utf8_lossy(&raw[..raw.len().min(text_limit)]).into_owned(),
                raw.len() > text_limit,
            ),
        };
        Some(Detail {
            id: child.start,
            node: r,
            kind: child.kind,
            path: segments(doc, &steps),
            crumbs: crumbs(doc, &steps),
            key: child
                .key
                .map(|(s, e)| decode_quoted(doc.slice(s, e), 10_000, Controls::Raw).0),
            len: child.cont.map(|c| doc.len_of(c)),
            offset: child.value,
            bytes: child.value_end - child.value,
            text,
            truncated,
        })
    }

    /// Short display label for a node path, matching how the tree and
    /// breadcrumbs name things: `users[3].name`, `line 1,514 › req.path`
    /// for a JSON Lines record, or `(root)`.
    pub fn path_label(&self, path: &[Segment]) -> String {
        let js = |segs: &[Segment]| {
            let s = format_path(segs, PathStyle::Js, "");
            s.strip_prefix('.').map(str::to_owned).unwrap_or(s)
        };
        match path.split_first() {
            Some((Segment::Index(i), rest)) if self.doc.index.is_multi_document() => {
                let line = format!("line {}", group_digits(i + 1));
                if rest.is_empty() {
                    line
                } else {
                    format!("{line} › {}", js(rest))
                }
            }
            _ if path.is_empty() => "(root)".into(),
            _ => js(path),
        }
    }

    /// Display data for one search hit.
    pub fn hit_view(&self, node: u64) -> Option<HitView> {
        let doc = &*self.doc;
        let steps = doc.node_at(node)?;
        let child = steps.last()?.1;
        Some(HitView {
            node,
            path: segments(doc, &steps),
            kind: child.kind,
            text: value_preview(doc, &child, 160),
        })
    }

    /// Resolve a typed path (any syntax [`parse_path`] accepts) to a node id.
    /// A leading `data`/`root` variable, as in copied JS or Python paths, is
    /// skipped when it is not a real key in the file.
    pub fn find_path(&self, input: &str) -> Result<Option<u64>, String> {
        let segs = parse_path(input)?;
        let found = self.resolve_segments(&segs);
        if found.is_none() {
            if let Some(Segment::Key(k)) = segs.first() {
                if matches!(k.as_str(), "data" | "root" | "json" | "obj") {
                    return Ok(self.resolve_segments(&segs[1..]));
                }
            }
        }
        Ok(found)
    }

    fn resolve_segments(&self, segs: &[Segment]) -> Option<u64> {
        let doc = &*self.doc;
        let as_index = |seg: &Segment| match seg {
            Segment::Index(i) => Some(*i),
            Segment::Key(k) => k.parse().ok(),
        };
        let mut rest = segs;
        let mut cur = if doc.index.is_multi_document() {
            let (first, tail) = rest.split_first()?;
            rest = tail;
            doc.child_at(doc.root(), as_index(first)?)?
        } else {
            doc.child_at(doc.root(), 0)?
        };
        for seg in rest {
            let cont = cur.cont?;
            cur = if doc.is_object(cont) {
                let key = match seg {
                    Segment::Key(k) => k.clone(),
                    Segment::Index(i) => i.to_string(),
                };
                find_key(doc, cont, &key)?
            } else {
                doc.child_at(cont, as_index(seg)?)?
            };
        }
        Some(cur.start)
    }

    /// The object or array behind a node, for the table view.
    pub fn container_of(&self, node: u64) -> Option<Cont> {
        self.doc.node_at(node)?.last()?.1.cont
    }

    /// Byte span of a node's value.
    pub fn value_span(&self, r: NodeRef) -> Option<(u64, u64, Kind)> {
        self.resolve(r).map(|c| (c.value, c.value_end, c.kind))
    }
}

/// The member of an object whose key equals `key`. Compares raw bytes when
/// the key has no escapes (the common case) and decodes only otherwise.
fn find_key(doc: &Document, cont: Cont, key: &str) -> Option<Child> {
    doc.children(cont).find(|c| {
        let Some((s, e)) = c.key else { return false };
        let raw = doc.slice(s + 1, e.saturating_sub(1));
        if raw.contains(&b'\\') {
            decode_string(raw, usize::MAX, Controls::Raw).0 == key
        } else {
            raw == key.as_bytes()
        }
    })
}

/// Path segments for a chain of steps from [`Document::path_to`]. The single
/// top-level value is the root and contributes no segment. In a JSON Lines
/// file each record is addressed by its line index.
pub fn segments(doc: &Document, steps: &[(Cont, Child)]) -> Vec<Segment> {
    let multi = doc.index.is_multi_document();
    steps
        .iter()
        .enumerate()
        .filter_map(|(i, (_, child))| match child.key {
            Some((s, e)) => Some(Segment::Key(
                decode_quoted(doc.slice(s, e), 10_000, Controls::Raw).0,
            )),
            None if i == 0 && !multi => None,
            None => Some(Segment::Index(child.idx)),
        })
        .collect()
}

/// `1514` → `1,514`, the way the UI prints counts everywhere else.
fn group_digits(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Breadcrumb labels: keys, `[i]` for elements, `root` for the single
/// top-level value and `line i` for JSON Lines records.
pub fn crumbs(doc: &Document, steps: &[(Cont, Child)]) -> Vec<Crumb> {
    let multi = doc.index.is_multi_document();
    steps
        .iter()
        .enumerate()
        .map(|(i, (_, child))| {
            let label = match child.key {
                Some((s, e)) => decode_quoted(doc.slice(s, e), 60, Controls::Escaped).0,
                None if i == 0 && multi => format!("line {}", group_digits(child.idx + 1)),
                None if i == 0 => "root".to_string(),
                None => format!("[{}]", child.idx),
            };
            Crumb {
                id: child.start,
                label,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::IndexOptions;
    use crate::path::{format_path, PathStyle};

    fn session(json: &str) -> Session {
        Session::new(Arc::new(
            Document::from_bytes(json.as_bytes().to_vec(), IndexOptions::default()).unwrap(),
        ))
    }

    #[test]
    fn rows_show_keys_values_and_previews() {
        let s = session(r#"{"user": {"name": "Ada", "langs": ["en", "fr"]}, "n": 1.5}"#);
        let page = s.rows(0, 100);
        assert_eq!(page.total, 3);
        let r: Vec<(u32, Option<&str>, &str)> = page
            .rows
            .iter()
            .map(|r| (r.depth, r.key.as_deref(), r.text.as_str()))
            .collect();
        assert_eq!(
            r,
            [
                (0, None, r#"{user: {…}, n: 1.5}"#),
                (1, Some("user"), r#"{name: "Ada", langs: […]}"#),
                (1, Some("n"), "1.5")
            ]
        );
        assert!(page.rows[0].expanded);
        assert_eq!(page.rows[1].len, Some(2));
    }

    #[test]
    fn toggle_reveal_and_detail_round_trip() {
        let json = r#"{"a": [10, {"deep key": "x\ny"}], "b": true}"#;
        let mut s = session(json);
        let a = NodeRef {
            parent: Some(s.rows(1, 1).rows[0].parent.unwrap()),
            idx: 0,
        };
        assert!(s.toggle(a, None));
        assert_eq!(s.total(), 5);
        assert!(s.toggle(a, Some(false)));
        assert_eq!(s.total(), 3);

        let target = json.find("x\\ny").unwrap() as u64;
        let node = s.doc.path_to(target).last().unwrap().1.start;
        let row = s.reveal(node).unwrap();
        let hit = &s.rows(row, 1).rows[0];
        assert_eq!(hit.key.as_deref(), Some("deep key"));
        assert_eq!(hit.text, "x\\ny", "rows keep strings on one line");

        let d = s
            .detail(
                NodeRef {
                    parent: hit.parent,
                    idx: hit.idx,
                },
                1000,
            )
            .unwrap();
        assert_eq!(d.text, "x\ny", "the detail view shows the real string");
        assert_eq!(
            format_path(&d.path, PathStyle::Js, "data"),
            r#"data.a[1]["deep key"]"#
        );
        let labels: Vec<&str> = d.crumbs.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["root", "a", "[1]", "deep key"]);
        assert_eq!(d.crumbs.last().unwrap().id, d.id);
        assert_eq!(
            s.parent_row(NodeRef {
                parent: hit.parent,
                idx: hit.idx
            }),
            Some(row - 1)
        );
    }

    #[test]
    fn find_path_accepts_every_copied_style() {
        let json = r#"{"users": [{"name": "Ada"}, {"first name": "Grace", "tags": {"7": "seven"}}], "data": 1}"#;
        let mut s = session(json);
        let target = s
            .doc
            .path_to(json.find("Grace").unwrap() as u64)
            .last()
            .unwrap()
            .1
            .start;
        for p in [
            r#"users[1]["first name"]"#,
            r#"data.users[1]["first name"]"#,
            "$.users[1]['first name']",
            r#".users[1]."first name""#,
            "/users/1/first name",
        ] {
            assert_eq!(s.find_path(p), Ok(Some(target)), "{p}");
        }
        assert_eq!(
            s.find_path("data"),
            Ok(Some(
                s.doc
                    .path_to(json.rfind("1}").unwrap() as u64)
                    .last()
                    .unwrap()
                    .1
                    .start
            )),
            "a real key named data wins"
        );
        assert!(
            s.find_path("users[1].tags[7]").unwrap().is_some(),
            "numeric keys resolve on objects"
        );
        assert_eq!(s.find_path("users[9]"), Ok(None));
        assert_eq!(s.find_path("users.name"), Ok(None));
        assert!(s.find_path("users[").is_err());
        let row = s.reveal(target).unwrap();
        assert_eq!(s.rows(row, 1).rows[0].key.as_deref(), Some("first name"));

        let lines = session("{\"a\":1}\n{\"a\":2}\n");
        assert!(lines.find_path("[1].a").unwrap().is_some());
        assert_eq!(lines.find_path("[5].a"), Ok(None));
    }

    #[test]
    fn json_lines_paths_start_with_the_record_index() {
        let s = session("{\"a\":1}\n{\"a\":2}\n");
        assert_eq!(s.total(), 2, "records start collapsed");
        let hit = s
            .hit_view(s.doc.path_to(13).last().unwrap().1.start)
            .unwrap();
        assert_eq!(hit.path, vec![Segment::Index(1), Segment::Key("a".into())]);
        assert_eq!(
            s.path_label(&hit.path),
            "line 2 › a",
            "records are named like the tree names them"
        );
        assert_eq!(s.path_label(&hit.path[..1]), "line 2");
    }

    #[test]
    fn path_labels_for_single_documents() {
        let s = session(r#"{"users":[{"name":"a"}]}"#);
        let path = [
            Segment::Key("users".into()),
            Segment::Index(0),
            Segment::Key("name".into()),
        ];
        assert_eq!(s.path_label(&path), "users[0].name");
        assert_eq!(s.path_label(&[]), "(root)");
        assert_eq!(group_digits(1_121_340), "1,121,340");
        assert_eq!(group_digits(999), "999");
    }
}
