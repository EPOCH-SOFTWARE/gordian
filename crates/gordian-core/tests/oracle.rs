//! Differential tests: everything the lazy reader reports must agree with
//! serde_json parsing the same bytes into a DOM.
//!
//! Random documents are generated, serialised compactly and pretty, indexed
//! under several thresholds (so both the indexed path and the re-parse path
//! are exercised), then rebuilt node by node from the reader.

use gordian_core::doc::{Child, Cont, Document, Kind};
use gordian_core::index::IndexOptions;
use gordian_core::text::{decode_quoted, Controls};
use proptest::prelude::*;
use serde_json::{Map, Value};

fn arb_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(Value::from),
        (-1e12f64..1e12f64).prop_map(Value::from),
        // Quotes, backslashes, control characters, non-BMP characters.
        "(\\PC|[\"\\\\\n\t\u{1}]|😀){0,12}".prop_map(Value::String),
    ];
    leaf.prop_recursive(5, 200, 12, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..12).prop_map(Value::Array),
            prop::collection::vec(("[a-z \"\\\\é]{0,6}", inner), 0..10)
                .prop_map(|kv| Value::Object(kv.into_iter().collect::<Map<_, _>>())),
        ]
    })
}

fn rebuild(doc: &Document, child: &Child) -> Value {
    let raw = doc.slice(child.value, child.value_end);
    match child.kind {
        Kind::Object => {
            let cont = child.cont.unwrap();
            Value::Object(
                doc.children(cont)
                    .map(|c| {
                        let (ks, ke) = c.key.unwrap();
                        (
                            decode_quoted(doc.slice(ks, ke), usize::MAX, Controls::Raw).0,
                            rebuild(doc, &c),
                        )
                    })
                    .collect(),
            )
        }
        Kind::Array => Value::Array(
            doc.children(child.cont.unwrap())
                .map(|c| rebuild(doc, &c))
                .collect(),
        ),
        Kind::String => Value::String(decode_quoted(raw, usize::MAX, Controls::Raw).0),
        Kind::Number | Kind::Bool | Kind::Null => serde_json::from_slice(raw).unwrap(),
    }
}

/// Check random access agrees with sequential access, and that every byte
/// of every scalar maps back to its node.
fn check_access(doc: &Document, cont: Cont) {
    let kids: Vec<Child> = doc.children(cont).collect();
    assert_eq!(doc.len_of(cont) as usize, kids.len());
    for c in &kids {
        assert_eq!(doc.child_at(cont, c.idx).as_ref(), Some(c));
        match c.cont {
            Some(inner) => check_access(doc, inner),
            None => {
                for off in [c.value, c.value_end - 1] {
                    assert_eq!(doc.path_to(off).last().map(|s| s.1), Some(*c));
                }
            }
        }
        if let Some((ks, _)) = c.key {
            assert_eq!(doc.path_to(ks).last().map(|s| s.1), Some(*c));
        }
    }
}

fn options() -> [IndexOptions; 5] {
    let base = IndexOptions::default();
    [
        IndexOptions {
            small_container_bytes: 0,
            checkpoint_every: 1,
            ..base
        },
        IndexOptions {
            small_container_bytes: 0,
            checkpoint_every: 4,
            ..base
        },
        IndexOptions {
            small_container_bytes: 48,
            checkpoint_every: 2,
            ..base
        },
        // Forces the parallel JSON Lines path, with tiny pieces, on any input.
        IndexOptions {
            small_container_bytes: 16,
            checkpoint_every: 2,
            parallel_min_bytes: 1,
            chunk_bytes: 24,
        },
        base,
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 400, ..ProptestConfig::default() })]

    #[test]
    fn reader_agrees_with_serde_json(v in arb_json()) {
        for text in [serde_json::to_string(&v).unwrap(), serde_json::to_string_pretty(&v).unwrap()] {
            for opts in options() {
                let doc = Document::from_bytes(text.clone().into_bytes(), opts).unwrap();
                let root = doc.child_at(doc.root(), 0).unwrap();
                let expected: Value = serde_json::from_str(&text).unwrap();
                prop_assert_eq!(&rebuild(&doc, &root), &expected);
                check_access(&doc, doc.root());
            }
        }
    }

    #[test]
    fn json_lines_agree_with_serde_json(vs in prop::collection::vec(arb_json(), 2..8)) {
        let text: String = vs.iter().map(|v| serde_json::to_string(v).unwrap() + "\n").collect();
        for opts in options() {
            let doc = Document::from_bytes(text.clone().into_bytes(), opts).unwrap();
            let got: Vec<Value> = doc.children(doc.root()).map(|c| rebuild(&doc, &c)).collect();
            let expected: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
            prop_assert_eq!(got.len(), vs.len());
            prop_assert_eq!(&got, &expected);
        }
    }

    /// Whenever serde_json accepts a damaged document, so must we, and we
    /// must read the same values. The converse is deliberately not required:
    /// the indexer validates structure, not every lexical rule (such as
    /// invalid escapes or raw control characters inside strings).
    #[test]
    fn never_rejects_what_serde_accepts(v in arb_json(), cut in any::<prop::sample::Index>()) {
        let text = serde_json::to_string(&v).unwrap();
        let mut bytes = text.into_bytes();
        let at = cut.index(bytes.len());
        bytes.remove(at);
        if let Ok(expected) = serde_json::from_slice::<Value>(&bytes) {
            let doc = Document::from_bytes(bytes, IndexOptions::default()).unwrap();
            let root = doc.child_at(doc.root(), 0).unwrap();
            prop_assert_eq!(rebuild(&doc, &root), expected);
        }
    }
}

#[test]
fn rejects_structural_damage() {
    for bad in [
        r#"{"a":1"#,
        r#"{"a" 1}"#,
        r#"[1,,2]"#,
        r#"{"a":1,}"#,
        r#"[1 2]"#,
        r#"{1:2}"#,
        r#"[nul]"#,
        r#"[-]"#,
    ] {
        assert!(
            Document::from_bytes(bad.as_bytes().to_vec(), IndexOptions::default()).is_err(),
            "{bad} must be rejected"
        );
        assert!(
            serde_json::from_str::<Value>(bad).is_err(),
            "sanity: serde agrees {bad} is invalid"
        );
    }
}
