//! Table view: an array (or an object of records) shown as rows and columns.
//!
//! Most large JSON files are arrays of similar records (API dumps, exports,
//! logs). A tree shows them one record at a time; a table shows hundreds at
//! once and lets people sort and export them.
//!
//! Columns come from sampling the array, so opening a table on a
//! 100-million-element array costs the same as on a small one. Rows are
//! read lazily like tree rows. Only sorting must visit every element, so it
//! is explicit, cancellable and capped (see [`MAX_SORT_ROWS`]).

use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use crate::doc::{Child, Cont, Document, Kind};
use crate::text::{container_preview, decode_quoted, minify, value_preview, Controls};

/// Elements sampled to discover columns: the first half from the start of
/// the array, the second half spread evenly over the rest.
pub const COLUMN_SAMPLE: u64 = 2000;
/// Wide, sparse objects could produce thousands of keys; beyond this many
/// the table becomes unusable, so later keys are left out.
pub const MAX_COLUMNS: usize = 200;
/// Sorting holds one key per row in memory (~40 bytes each), so it is capped.
pub const MAX_SORT_ROWS: u64 = 10_000_000;

/// What a column shows for each row.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "t", content = "v", rename_all = "lowercase")]
pub enum ColumnId {
    /// A member of object rows.
    Key(String),
    /// A position in array rows.
    Index(u64),
    /// Rows that are plain values (strings, numbers, …).
    Value,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Column {
    pub id: ColumnId,
    pub label: String,
    /// In how many sampled rows this column has a value.
    pub seen: u64,
    /// Display length, in characters, that 90% of the sampled cells fit
    /// in. The UI sizes columns from it, so one long outlier (or the short
    /// values at the top of a file) does not decide the width.
    pub typical_chars: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct Cell {
    pub kind: Kind,
    pub text: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct TableRow {
    /// Position of the element in the array.
    pub idx: u64,
    /// Node id of the element, to select it in the tree.
    pub id: u64,
    /// The member's key, when the table is an object of records
    /// (`{"user1": {...}, "user2": {...}}`).
    pub key: Option<String>,
    /// One entry per requested column; `None` where the row has no value.
    pub cells: Vec<Option<Cell>>,
}

/// Characters shown per cell.
const CELL_CHARS: usize = 160;

/// Discover the columns of an array by sampling its elements.
pub fn columns(doc: &Document, cont: Cont) -> (Vec<Column>, u64) {
    let len = doc.len_of(cont);
    let mut order: Vec<Column> = Vec::new();
    let mut pos: HashMap<ColumnId, usize> = HashMap::new();
    // Rendered cell lengths per column, for `typical_chars`.
    let mut lengths: Vec<Vec<u32>> = Vec::new();
    let mut sampled = 0u64;
    let mut note = |id: ColumnId, value: &Child, order: &mut Vec<Column>| {
        let chars = cell(doc, value).text.chars().count() as u32;
        if let Some(&i) = pos.get(&id) {
            order[i].seen += 1;
            lengths[i].push(chars);
        } else if order.len() < MAX_COLUMNS {
            lengths.push(vec![chars]);
            pos.insert(id.clone(), order.len());
            let label = match &id {
                ColumnId::Key(k) => k.clone(),
                ColumnId::Index(i) => format!("[{i}]"),
                ColumnId::Value => "value".to_string(),
            };
            order.push(Column {
                id,
                label,
                seen: 1,
                typical_chars: 0,
            });
        }
    };
    let mut visit = |child: &Child, order: &mut Vec<Column>| {
        sampled += 1;
        match child.cont {
            Some(inner) if child.kind == Kind::Object => {
                for m in doc.children(inner) {
                    let (s, e) = m.key.expect("object members have keys");
                    note(
                        ColumnId::Key(decode_quoted(doc.slice(s, e), 10_000, Controls::Raw).0),
                        &m,
                        order,
                    );
                }
            }
            Some(inner) => {
                for m in doc.children(inner).take(MAX_COLUMNS) {
                    note(ColumnId::Index(m.idx), &m, order);
                }
            }
            None => note(ColumnId::Value, child, order),
        }
    };

    let head = (COLUMN_SAMPLE / 2).min(len);
    for child in doc.children(cont).take(head as usize) {
        visit(&child, &mut order);
    }
    let rest = len - head;
    let spread = (COLUMN_SAMPLE / 2).min(rest);
    for i in 0..spread {
        if let Some(child) = doc.child_at(cont, head + i * rest / spread) {
            visit(&child, &mut order);
        }
    }
    for (col, mut lens) in order.iter_mut().zip(lengths) {
        lens.sort_unstable();
        // Nearest-rank 90th percentile.
        col.typical_chars = lens[(lens.len() * 9).div_ceil(10) - 1];
    }
    (order, sampled)
}

/// Render one cell.
fn cell(doc: &Document, value: &Child) -> Cell {
    let text = match value.cont {
        Some(c) => container_preview(doc, c, CELL_CHARS),
        None => value_preview(doc, value, CELL_CHARS),
    };
    Cell {
        kind: value.kind,
        text,
    }
}

/// Fill the requested columns from one array element.
fn fill(
    doc: &Document,
    element: &Child,
    cols: &[ColumnId],
    index: &HashMap<&ColumnId, usize>,
    out: &mut [Option<Cell>],
) {
    match element.cont {
        Some(inner) if element.kind == Kind::Object => {
            for m in doc.children(inner) {
                let (s, e) = m.key.expect("object members have keys");
                let key = ColumnId::Key(decode_quoted(doc.slice(s, e), 10_000, Controls::Raw).0);
                if let Some(&i) = index.get(&key) {
                    out[i] = Some(cell(doc, &m));
                }
            }
        }
        Some(inner) => {
            for (i, col) in cols.iter().enumerate() {
                if let ColumnId::Index(k) = col {
                    if let Some(m) = doc.child_at(inner, *k) {
                        out[i] = Some(cell(doc, &m));
                    }
                }
            }
        }
        None => {
            if let Some(&i) = index.get(&ColumnId::Value) {
                out[i] = Some(cell(doc, element));
            }
        }
    }
}

/// Rows `start .. start + count`, in array order or in `order` (from [`sort_order`]).
pub fn rows(
    doc: &Document,
    cont: Cont,
    start: u64,
    count: u64,
    cols: &[ColumnId],
    order: Option<&[u64]>,
) -> Vec<TableRow> {
    let index: HashMap<&ColumnId, usize> = cols.iter().enumerate().map(|(i, c)| (c, i)).collect();
    let make = |element: Child| {
        let mut cells = vec![None; cols.len()];
        fill(doc, &element, cols, &index, &mut cells);
        let key = element
            .key
            .map(|(s, e)| decode_quoted(doc.slice(s, e), CELL_CHARS, Controls::Escaped).0);
        TableRow {
            idx: element.idx,
            id: element.start,
            key,
            cells,
        }
    };
    match order {
        // Unsorted rows are consecutive elements: one sequential walk.
        None => doc
            .children_from(cont, start)
            .take(count as usize)
            .map(make)
            .collect(),
        Some(order) => {
            let end = (start + count).min(order.len() as u64);
            (start..end)
                .filter_map(|r| doc.child_at(cont, order[r as usize]))
                .map(make)
                .collect()
        }
    }
}

/// A value as a sort key. Missing values always sort last.
#[derive(Debug, PartialEq, PartialOrd)]
enum SortKey {
    Num(f64),
    Str(String),
    Bool(bool),
    Null,
    Container,
}

fn sort_key(doc: &Document, v: &Child) -> SortKey {
    let raw = doc.slice(v.value, v.value_end);
    match v.kind {
        Kind::Number => std::str::from_utf8(raw)
            .ok()
            .and_then(|s| s.parse().ok())
            .map_or(SortKey::Null, SortKey::Num),
        // Case-insensitive, and only a prefix: enough to order, bounded memory.
        Kind::String => SortKey::Str(decode_quoted(raw, 64, Controls::Raw).0.to_lowercase()),
        Kind::Bool => SortKey::Bool(raw == b"true"),
        Kind::Null => SortKey::Null,
        Kind::Object | Kind::Array => SortKey::Container,
    }
}

fn rank(k: &SortKey) -> u8 {
    match k {
        SortKey::Num(_) => 0,
        SortKey::Str(_) => 1,
        SortKey::Bool(_) => 2,
        SortKey::Null => 3,
        SortKey::Container => 4,
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SortError {
    #[error("this array has {0} rows; sorting is limited to 10 million")]
    TooLarge(u64),
    #[error("sorting was cancelled")]
    Cancelled,
}

/// The element order for sorting by `col`. Stable: equal values keep their
/// array order. Rows without the column go last in both directions.
pub fn sort_order(
    doc: &Document,
    cont: Cont,
    col: &ColumnId,
    descending: bool,
    cancel: &AtomicBool,
) -> Result<Vec<u64>, SortError> {
    let len = doc.len_of(cont);
    if len > MAX_SORT_ROWS {
        return Err(SortError::TooLarge(len));
    }
    let mut keys: Vec<(Option<SortKey>, u64)> = Vec::with_capacity(len as usize);
    for (n, element) in doc.children(cont).enumerate() {
        if n % 65_536 == 0 && cancel.load(Ordering::Relaxed) {
            return Err(SortError::Cancelled);
        }
        let key = match (element.cont, col) {
            (Some(inner), ColumnId::Key(k)) if element.kind == Kind::Object => doc
                .children(inner)
                .find(|m| {
                    m.key.is_some_and(|(s, e)| {
                        decode_quoted(doc.slice(s, e), 10_000, Controls::Raw).0 == *k
                    })
                })
                .map(|m| sort_key(doc, &m)),
            (Some(inner), ColumnId::Index(i)) if element.kind == Kind::Array => {
                doc.child_at(inner, *i).map(|m| sort_key(doc, &m))
            }
            (None, ColumnId::Value) => Some(sort_key(doc, &element)),
            _ => None,
        };
        keys.push((key, element.idx));
    }
    keys.sort_by(|(a, _), (b, _)| match (a, b) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, _) => std::cmp::Ordering::Greater,
        (_, None) => std::cmp::Ordering::Less,
        (Some(a), Some(b)) => {
            let ord = rank(a).cmp(&rank(b)).then_with(|| match (a, b) {
                (SortKey::Num(x), SortKey::Num(y)) => x.total_cmp(y),
                _ => a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal),
            });
            if descending {
                ord.reverse()
            } else {
                ord
            }
        }
    });
    Ok(keys.into_iter().map(|(_, i)| i).collect())
}

/// Write the table as CSV (RFC 4180). Strings are written decoded and in
/// full; objects and arrays as minified JSON; missing values and null as
/// empty fields. Returns the number of data rows written.
pub fn write_csv(
    doc: &Document,
    cont: Cont,
    cols: &[Column],
    order: Option<&[u64]>,
    out: &mut dyn Write,
) -> io::Result<u64> {
    let ids: Vec<ColumnId> = cols.iter().map(|c| c.id.clone()).collect();
    let index: HashMap<&ColumnId, usize> = ids.iter().enumerate().map(|(i, c)| (c, i)).collect();
    write_record(out, cols.iter().map(|c| c.label.clone()))?;

    let mut fields: Vec<Option<String>> = vec![None; ids.len()];
    let mut rows = 0u64;
    let mut emit = |element: Child, out: &mut dyn Write| -> io::Result<()> {
        fields.iter_mut().for_each(|f| *f = None);
        let mut put = |i: usize, v: &Child| fields[i] = Some(csv_text(doc, v));
        match element.cont {
            Some(inner) if element.kind == Kind::Object => {
                for m in doc.children(inner) {
                    let (s, e) = m.key.expect("object members have keys");
                    if let Some(&i) = index.get(&ColumnId::Key(
                        decode_quoted(doc.slice(s, e), 10_000, Controls::Raw).0,
                    )) {
                        put(i, &m);
                    }
                }
            }
            Some(inner) => {
                for (i, id) in ids.iter().enumerate() {
                    if let ColumnId::Index(k) = id {
                        if let Some(m) = doc.child_at(inner, *k) {
                            put(i, &m);
                        }
                    }
                }
            }
            None => {
                if let Some(&i) = index.get(&ColumnId::Value) {
                    put(i, &element);
                }
            }
        }
        rows += 1;
        write_record(out, fields.iter().map(|f| f.clone().unwrap_or_default()))
    };
    match order {
        None => {
            for element in doc.children(cont) {
                emit(element, out)?;
            }
        }
        Some(order) => {
            // Rows come out of order. One sequential pass to learn where each
            // element starts makes every later lookup direct (measured on
            // 1.1 M rows: 16.5 s with per-row lookups).
            let starts: Vec<u64> = doc.children(cont).map(|c| c.start).collect();
            for &k in order {
                if let Some(element) = starts
                    .get(k as usize)
                    .and_then(|&s| doc.child_at_start(cont, k, s))
                {
                    emit(element, out)?;
                }
            }
        }
    }
    Ok(rows)
}

fn csv_text(doc: &Document, v: &Child) -> String {
    let raw = doc.slice(v.value, v.value_end);
    match v.kind {
        Kind::String => decode_quoted(raw, usize::MAX, Controls::Raw).0,
        Kind::Null => String::new(),
        Kind::Object | Kind::Array => {
            let mut s = Vec::with_capacity(raw.len());
            minify(raw, &mut |chunk| {
                s.extend_from_slice(chunk);
                true
            });
            String::from_utf8_lossy(&s).into_owned()
        }
        _ => String::from_utf8_lossy(raw).into_owned(),
    }
}

fn write_record(out: &mut dyn Write, fields: impl Iterator<Item = String>) -> io::Result<()> {
    for (i, f) in fields.enumerate() {
        if i > 0 {
            out.write_all(b",")?;
        }
        if f.contains([',', '"', '\n', '\r']) {
            out.write_all(b"\"")?;
            out.write_all(f.replace('"', "\"\"").as_bytes())?;
            out.write_all(b"\"")?;
        } else {
            out.write_all(f.as_bytes())?;
        }
    }
    out.write_all(b"\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::IndexOptions;

    fn doc(s: &str) -> (Document, Cont) {
        let d = Document::from_bytes(s.as_bytes().to_vec(), IndexOptions::default()).unwrap();
        let c = d.child_at(d.root(), 0).unwrap().cont.unwrap();
        (d, c)
    }

    const PEOPLE: &str = r#"[
        {"name": "Ada", "age": 36, "langs": ["en", "fr"]},
        {"name": "grace", "age": 85, "city": "NYC, NY"},
        {"name": "Alan", "age": 41.5, "quote": "say \"hi\""},
        {"name": "Edsger"}
    ]"#;

    fn key(k: &str) -> ColumnId {
        ColumnId::Key(k.into())
    }

    #[test]
    fn columns_are_the_union_of_keys_in_first_seen_order() {
        let (d, c) = doc(PEOPLE);
        let (cols, sampled) = columns(&d, c);
        let labels: Vec<&str> = cols.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["name", "age", "langs", "city", "quote"]);
        assert_eq!(cols[0].seen, 4);
        assert_eq!(cols[2].seen, 1);
        assert_eq!(sampled, 4);
        let typical: Vec<u32> = cols.iter().map(|c| c.typical_chars).collect();
        // name: Ada, grace, Alan, Edsger -> nearest-rank p90 of [3,4,5,6] is 6;
        // age: 36, 85, 41.5 -> [2,2,4] gives 4; quote renders as `say "hi"`.
        assert_eq!(typical, [6, 4, 12, 7, 8]);
    }

    #[test]
    fn rows_fill_cells_and_leave_gaps_for_missing_values() {
        let (d, c) = doc(PEOPLE);
        let cols = [key("name"), key("age"), key("city")];
        let rows = rows(&d, c, 1, 3, &cols, None);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].idx, 1);
        let text = |r: &TableRow, i: usize| r.cells[i].as_ref().map(|c| c.text.clone());
        assert_eq!(text(&rows[0], 0).as_deref(), Some("grace"));
        assert_eq!(text(&rows[0], 2).as_deref(), Some("NYC, NY"));
        assert_eq!(text(&rows[2], 1), None, "Edsger has no age");
    }

    #[test]
    fn sorting_handles_numbers_case_and_missing_values() {
        let (d, c) = doc(PEOPLE);
        let never = AtomicBool::new(false);
        assert_eq!(
            sort_order(&d, c, &key("age"), false, &never).unwrap(),
            [0, 2, 1, 3],
            "missing age last"
        );
        assert_eq!(
            sort_order(&d, c, &key("age"), true, &never).unwrap(),
            [1, 2, 0, 3],
            "still last when descending"
        );
        assert_eq!(
            sort_order(&d, c, &key("name"), false, &never).unwrap(),
            [0, 2, 3, 1],
            "case-insensitive"
        );
        let sorted = rows(&d, c, 0, 2, &[key("name")], Some(&[1, 0]));
        assert_eq!(sorted[0].cells[0].as_ref().unwrap().text, "grace");
    }

    #[test]
    fn arrays_of_arrays_and_of_scalars_get_positional_and_value_columns() {
        let (d, c) = doc("[[1, \"a\"], [2, \"b\", true]]");
        let labels: Vec<String> = columns(&d, c).0.into_iter().map(|c| c.label).collect();
        assert_eq!(labels, ["[0]", "[1]", "[2]"]);
        let (d, c) = doc("[3, 1, 2]");
        let (cols, _) = columns(&d, c);
        assert_eq!(cols[0].id, ColumnId::Value);
        let never = AtomicBool::new(false);
        assert_eq!(
            sort_order(&d, c, &ColumnId::Value, false, &never).unwrap(),
            [1, 2, 0]
        );
    }

    #[test]
    fn objects_of_records_become_rows_labelled_by_key() {
        let (d, c) = doc(r#"{"u1": {"name": "Ada"}, "u2": {"name": "Alan", "admin": true}}"#);
        let (cols, _) = columns(&d, c);
        let labels: Vec<&str> = cols.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["name", "admin"]);
        let r = rows(&d, c, 0, 2, &[key("name"), key("admin")], None);
        assert_eq!(r[1].key.as_deref(), Some("u2"));
        assert_eq!(r[1].cells[1].as_ref().unwrap().text, "true");
    }

    #[test]
    fn csv_quotes_and_decodes_properly() {
        let (d, c) = doc(PEOPLE);
        let (cols, _) = columns(&d, c);
        let mut out = Vec::new();
        let n = write_csv(&d, c, &cols, None, &mut out).unwrap();
        assert_eq!(n, 4);
        let csv = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = csv.split("\r\n").collect();
        assert_eq!(lines[0], "name,age,langs,city,quote");
        assert_eq!(lines[1], r#"Ada,36,"[""en"",""fr""]",,"#);
        assert_eq!(lines[2], r#"grace,85,,"NYC, NY","#);
        assert_eq!(lines[3], r#"Alan,41.5,,,"say ""hi""""#);
        assert_eq!(lines[4], "Edsger,,,,");
    }

    #[test]
    fn sampling_reaches_keys_that_only_appear_late_in_big_arrays() {
        let mut items: Vec<String> = (0..20_000).map(|i| format!(r#"{{"id":{i}}}"#)).collect();
        items[15_000] = r#"{"id":15000,"rare":true}"#.into();
        for k in (15_001..20_000).step_by(3) {
            items[k] = format!(r#"{{"id":{k},"late":1}}"#);
        }
        let (d, c) = doc(&format!("[{}]", items.join(",")));
        let labels: Vec<String> = columns(&d, c).0.into_iter().map(|c| c.label).collect();
        assert!(
            labels.contains(&"late".to_string()),
            "keys common late in the array are found: {labels:?}"
        );
    }
}
