//! Full-text search over keys and values.
//!
//! The search runs on the raw bytes, not on a parsed tree. The regex engine
//! scans at memory bandwidth (literal patterns use SIMD prefilters), and each
//! match is mapped back to its node through the index only when it is found.
//! That is why searching a 2 GB file takes about a second and no extra
//! memory.
//!
//! Known limitation: matching happens on the text *as written in the file*.
//! A value stored as `"café"` is not found by searching `café`. Escapes
//! are rare outside non-ASCII text, and decoding every string first would
//! give up the raw-scan speed.

use regex::bytes::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use crate::doc::Document;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchOptions {
    pub query: String,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub regex: bool,
    #[serde(default = "yes")]
    pub keys: bool,
    #[serde(default = "yes")]
    pub values: bool,
    /// Stop after this many matching nodes.
    #[serde(default = "default_limit")]
    pub limit: usize,
    /// Restrict to a byte range (to search within one subtree).
    #[serde(default)]
    pub range: Option<(u64, u64)>,
}

fn yes() -> bool {
    true
}

fn default_limit() -> usize {
    10_000
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hit {
    /// The matching node (see [`crate::doc::Child::start`]).
    pub node: u64,
    /// Whether the match is in the member's key rather than its value.
    pub in_key: bool,
    /// Byte offset and length of the match.
    pub offset: u64,
    pub len: u32,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchSummary {
    pub hits: usize,
    /// True if the search stopped at `limit` before reaching the end.
    pub truncated: bool,
    pub cancelled: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error("invalid regular expression: {0}")]
    Regex(#[from] regex::Error),
    #[error("could not read the file: {0}")]
    Io(#[from] std::io::Error),
}

/// Bytes searched between progress callbacks.
const WINDOW: usize = 32 << 20;
/// A match must start inside a window but may extend this far past it.
const OVERLAP: usize = 1 << 20;

pub fn compile(opts: &SearchOptions) -> Result<Regex, SearchError> {
    let pattern = if opts.regex {
        opts.query.clone()
    } else {
        regex::escape(&opts.query)
    };
    Ok(RegexBuilder::new(&pattern)
        .case_insensitive(!opts.case_sensitive)
        .size_limit(64 << 20)
        .build()?)
}

/// Run a search, delivering hits in batches. `on_batch` receives new hits
/// and the number of bytes scanned so far, and returns `false` to cancel.
/// At most one hit is reported per node, so a long string with a thousand
/// matches shows up once.
pub fn search(
    doc: &Document,
    opts: &SearchOptions,
    on_batch: &mut dyn FnMut(&[Hit], u64) -> bool,
) -> Result<SearchSummary, SearchError> {
    if opts.query.is_empty() || !(opts.keys || opts.values) {
        on_batch(&[], doc.len());
        return Ok(SearchSummary::default());
    }
    let re = compile(opts)?;
    scan(
        doc,
        opts,
        &re,
        doc.len() > crate::doc::BLOCK_READS_ABOVE,
        on_batch,
    )
}

fn scan(
    doc: &Document,
    opts: &SearchOptions,
    re: &Regex,
    use_blocks: bool,
    on_batch: &mut dyn FnMut(&[Hit], u64) -> bool,
) -> Result<SearchSummary, SearchError> {
    let mut summary = SearchSummary::default();
    let len = doc.len() as usize;
    let (start, end) = opts
        .range
        .map_or((0, len), |(s, e)| (s as usize, (e as usize).min(len)));

    // Each block (a slice of the map, or a copy read from disk) starts a
    // little before the search position so look-behind
    // assertions such as `\b` see real context, and runs `OVERLAP` past the
    // window so a match that starts inside the window is never cut off.
    const CONTEXT: usize = 64;
    let mut block = Vec::new();
    let mut batch: Vec<Hit> = Vec::with_capacity(256);
    let mut pos = start;
    while pos < end {
        let win_end = (pos + WINDOW).min(end);
        let block_start = pos.saturating_sub(CONTEXT).max(start);
        let hay_end = (win_end + OVERLAP).min(end);
        let hay = if use_blocks {
            doc.read_into(block_start, hay_end, &mut block)?
        } else {
            &doc.bytes()[block_start..hay_end]
        };
        while pos - block_start <= hay.len() {
            let Some(m) = re.find_at(hay, pos - block_start) else {
                break;
            };
            let (m_start, m_end) = (block_start + m.start(), block_start + m.end());
            if m_start >= win_end {
                break;
            }
            let off = m_start as u64;
            let mut next = m_end.max(m_start + 1);
            if let Some((_, child)) = doc.path_to(off).last() {
                let in_key = child.key.is_some_and(|(ks, ke)| ks <= off && off < ke);
                let in_scalar =
                    !child.is_container() && child.value <= off && off < child.value_end;
                // Skip the rest of the key or scalar: one hit per node.
                if in_key {
                    next = next.max(child.key.expect("in key").1 as usize);
                } else if in_scalar {
                    next = next.max(child.value_end as usize);
                }
                if (in_key && opts.keys) || (in_scalar && opts.values) {
                    if batch.last().map(|h| h.node) != Some(child.start) {
                        batch.push(Hit {
                            node: child.start,
                            in_key,
                            offset: off,
                            len: (m_end - m_start) as u32,
                        });
                        summary.hits += 1;
                    }
                    if summary.hits >= opts.limit {
                        summary.truncated = true;
                        on_batch(&batch, m_end as u64);
                        return Ok(summary);
                    }
                }
            }
            pos = next;
        }
        pos = pos.max(win_end);
        if !on_batch(&batch, pos as u64) {
            summary.cancelled = true;
            return Ok(summary);
        }
        batch.clear();
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::IndexOptions;

    /// Run a search and return, per hit, the text of the matched field.
    fn run(json: &str, opts: SearchOptions) -> Vec<(String, bool)> {
        let doc = Document::from_bytes(json.as_bytes().to_vec(), IndexOptions::default()).unwrap();
        let mut hits = Vec::new();
        search(&doc, &opts, &mut |b, _| {
            hits.extend_from_slice(b);
            true
        })
        .unwrap();
        hits.iter()
            .map(|h| {
                let c = doc.node_at(h.node).unwrap().last().unwrap().1;
                let (s, e) = if h.in_key {
                    c.key.unwrap()
                } else {
                    (c.value, c.value_end)
                };
                (
                    String::from_utf8_lossy(doc.slice(s, e)).into_owned(),
                    h.in_key,
                )
            })
            .collect()
    }

    fn opts(q: &str) -> SearchOptions {
        SearchOptions {
            query: q.into(),
            case_sensitive: false,
            regex: false,
            keys: true,
            values: true,
            limit: 100,
            range: None,
        }
    }

    const JSON: &str = r#"{"name": "Ada", "names": ["ada lovelace", "ADA ada ada"], "nested": {"Ada": 1}, "n": 12345}"#;

    #[test]
    fn finds_keys_and_values_once_per_node() {
        let got = run(JSON, opts("ada"));
        let want: Vec<(String, bool)> = vec![
            ("\"Ada\"".into(), false),
            ("\"ada lovelace\"".into(), false),
            ("\"ADA ada ada\"".into(), false),
            ("\"Ada\"".into(), true),
        ];
        assert_eq!(got, want);
    }

    #[test]
    fn respects_case_regex_and_field_filters() {
        assert_eq!(
            run(
                JSON,
                SearchOptions {
                    case_sensitive: true,
                    ..opts("ADA")
                }
            )
            .len(),
            1
        );
        assert_eq!(
            run(
                JSON,
                SearchOptions {
                    regex: true,
                    ..opts(r"\d{5}")
                }
            )
            .len(),
            1
        );
        assert_eq!(
            run(
                JSON,
                SearchOptions {
                    keys: false,
                    ..opts("name")
                }
            )
            .len(),
            0
        );
        let keys_only = run(
            JSON,
            SearchOptions {
                values: false,
                ..opts("name")
            },
        );
        assert_eq!(
            keys_only,
            vec![
                ("\"name\"".to_string(), true),
                ("\"names\"".to_string(), true)
            ]
        );
        assert_eq!(
            run(
                JSON,
                SearchOptions {
                    limit: 2,
                    ..opts("a")
                }
            )
            .len(),
            2
        );
    }

    #[test]
    fn block_reads_find_exactly_what_the_memory_map_finds() {
        let json: String = format!(
            "[{}]",
            (0..3000)
                .map(|i| format!(r#"{{"id":{i},"name":"user{i} ada"}}"#))
                .collect::<Vec<_>>()
                .join(",")
        );
        let doc = Document::from_bytes(json.into_bytes(), IndexOptions::default()).unwrap();
        for (q, regex) in [
            ("ada", false),
            (r"\bada\b", true),
            ("user29", false),
            ("id", false),
        ] {
            let o = SearchOptions {
                regex,
                limit: 1_000_000,
                ..opts(q)
            };
            let re = compile(&o).unwrap();
            let collect = |blocks: bool| {
                let mut hits = Vec::new();
                scan(&doc, &o, &re, blocks, &mut |b, _| {
                    hits.extend_from_slice(b);
                    true
                })
                .unwrap();
                hits
            };
            let mapped = collect(false);
            assert!(!mapped.is_empty(), "{q}");
            assert_eq!(collect(true), mapped, "{q}");
        }
    }

    #[test]
    fn invalid_regex_is_an_error_not_a_panic() {
        let doc = Document::from_bytes(b"[1]".to_vec(), IndexOptions::default()).unwrap();
        let r = search(
            &doc,
            &SearchOptions {
                regex: true,
                ..opts("(")
            },
            &mut |_, _| true,
        );
        assert!(matches!(r, Err(SearchError::Regex(_))));
    }

    #[test]
    fn range_restricts_to_a_subtree() {
        let json = r#"{"a": ["x1", "x2"], "b": ["x3"]}"#;
        let s = json.find('[').unwrap() as u64;
        let e = json.find(']').unwrap() as u64 + 1;
        assert_eq!(
            run(
                json,
                SearchOptions {
                    range: Some((s, e)),
                    ..opts("x")
                }
            )
            .len(),
            2
        );
    }
}
