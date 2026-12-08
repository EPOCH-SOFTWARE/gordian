//! Turning raw JSON bytes into text for people: string decoding, one-line
//! previews, and a streaming pretty-printer.

use crate::doc::{Child, Cont, Document, Kind};
use crate::scan::{scalar_end, skip_ws, string_end};

/// How control characters are rendered when decoding a string.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Controls {
    /// Keep them as real characters (detail view, clipboard).
    Raw,
    /// Show `\n`, `\t`, … as visible escapes so the text stays on one line.
    Escaped,
}

/// Decode the body of a JSON string (without the surrounding quotes) into at
/// most `max_chars` characters. Returns the text and whether it was cut.
///
/// Invalid UTF-8 and lone surrogates become U+FFFD instead of failing,
/// because a viewer should show what is there rather than refuse.
pub fn decode_string(raw: &[u8], max_chars: usize, controls: Controls) -> (String, bool) {
    let mut out = String::with_capacity(raw.len().min(max_chars.saturating_mul(2)));
    let mut chars = 0usize;
    let mut i = 0usize;
    while i < raw.len() {
        if chars >= max_chars {
            return (out, true);
        }
        if raw[i] == b'\\' {
            let esc = raw.get(i + 1).copied().unwrap_or(b'\\');
            i += 2;
            let ch = match esc {
                b'n' => '\n',
                b't' => '\t',
                b'r' => '\r',
                b'b' => '\u{8}',
                b'f' => '\u{c}',
                b'u' => {
                    let (ch, used) = decode_unicode_escape(raw, i);
                    i += used;
                    ch
                }
                other => other as char,
            };
            push_char(&mut out, ch, controls);
            chars += 1;
            continue;
        }
        // Copy a run of plain bytes up to the next escape. The run is capped
        // so a 100 MB base64 string costs the same as a short one.
        let run_end = memchr::memchr(b'\\', &raw[i..]).map_or(raw.len(), |p| i + p);
        let mut cap = run_end.min(i.saturating_add((max_chars - chars).saturating_mul(4)));
        while cap < run_end && cap > i && (raw[cap] & 0xC0) == 0x80 {
            cap -= 1; // never split a UTF-8 sequence
        }
        for ch in String::from_utf8_lossy(&raw[i..cap]).chars() {
            if chars >= max_chars {
                return (out, true);
            }
            push_char(&mut out, ch, controls);
            chars += 1;
        }
        i = cap;
    }
    (out, false)
}

fn push_char(out: &mut String, ch: char, controls: Controls) {
    if controls == Controls::Escaped && (ch as u32) < 0x20 {
        match ch {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c => out.push_str(&format!("\\u{:04x}", c as u32)),
        }
    } else {
        out.push(ch);
    }
}

/// Decode the hex digits after `\u` at `raw[i..]`, joining surrogate pairs.
/// Returns the character and how many bytes after `\u` were consumed.
fn decode_unicode_escape(raw: &[u8], i: usize) -> (char, usize) {
    let hex = |at: usize| -> Option<u32> {
        let s = std::str::from_utf8(raw.get(at..at + 4)?).ok()?;
        u32::from_str_radix(s, 16).ok()
    };
    let Some(hi) = hex(i) else {
        return ('\u{fffd}', 0);
    };
    if (0xD800..0xDC00).contains(&hi)
        && raw.get(i + 4) == Some(&b'\\')
        && raw.get(i + 5) == Some(&b'u')
    {
        if let Some(lo) = hex(i + 6).filter(|lo| (0xDC00..0xE000).contains(lo)) {
            let cp = 0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00);
            return (char::from_u32(cp).unwrap_or('\u{fffd}'), 10);
        }
    }
    (char::from_u32(hi).unwrap_or('\u{fffd}'), 4)
}

/// Decode a key or string value span *including* its quotes.
pub fn decode_quoted(raw: &[u8], max_chars: usize, controls: Controls) -> (String, bool) {
    let inner = if raw.len() >= 2 {
        &raw[1..raw.len() - 1]
    } else {
        raw
    };
    decode_string(inner, max_chars, controls)
}

/// A one-line rendering of a value for a tree row: decoded strings (without
/// quotes), raw numbers and literals, and `{a: 1, b: "x", …}` for containers.
pub fn value_preview(doc: &Document, child: &Child, max_chars: usize) -> String {
    let raw = doc.slice(child.value, child.value_end);
    match child.kind {
        Kind::String => {
            let (s, cut) = decode_quoted(raw, max_chars, Controls::Escaped);
            if cut {
                s + "…"
            } else {
                s
            }
        }
        Kind::Object | Kind::Array => {
            container_preview(doc, child.cont.expect("container"), max_chars)
        }
        _ => truncate_ascii(raw, max_chars),
    }
}

fn truncate_ascii(raw: &[u8], max_chars: usize) -> String {
    let s = String::from_utf8_lossy(&raw[..raw.len().min(max_chars)]).into_owned();
    if raw.len() > max_chars {
        s + "…"
    } else {
        s
    }
}

/// `{id: 1, name: "ada", tags: […]}`, shortened to roughly `max_chars`.
pub fn container_preview(doc: &Document, cont: Cont, max_chars: usize) -> String {
    let object = doc.is_object(cont);
    let (open, close) = if object { ('{', '}') } else { ('[', ']') };
    let mut out = String::new();
    out.push(open);
    for (n, child) in doc.children(cont).enumerate() {
        if out.len() >= max_chars {
            out.push_str(", …");
            break;
        }
        if n > 0 {
            out.push_str(", ");
        }
        if let Some((ks, ke)) = child.key {
            let (k, _) = decode_quoted(doc.slice(ks, ke), 24, Controls::Escaped);
            out.push_str(&k);
            out.push_str(": ");
        }
        match child.kind {
            Kind::Object => out.push_str(if doc.len_of(child.cont.expect("container")) == 0 {
                "{}"
            } else {
                "{…}"
            }),
            Kind::Array => out.push_str(if doc.len_of(child.cont.expect("container")) == 0 {
                "[]"
            } else {
                "[…]"
            }),
            Kind::String => {
                let (s, cut) = decode_quoted(
                    doc.slice(child.value, child.value_end),
                    24,
                    Controls::Escaped,
                );
                out.push('"');
                out.push_str(&s);
                if cut {
                    out.push('…');
                }
                out.push('"');
            }
            _ => out.push_str(&truncate_ascii(doc.slice(child.value, child.value_end), 24)),
        }
    }
    out.push(close);
    out
}

/// Layout options for [`pretty_with`].
#[derive(Clone, Copy, Debug)]
pub struct PrettyStyle {
    pub indent: usize,
    /// Arrays of plain values whose source text is at most this many bytes
    /// stay on one line (`[13.4, 52.5]`). 0 puts every value on its own line,
    /// the conventional layout used for exported files.
    pub inline_width: usize,
}

impl PrettyStyle {
    /// For reading on screen: GeoJSON coordinate pairs and short tag lists
    /// stay readable instead of taking four lines each.
    pub const DISPLAY: PrettyStyle = PrettyStyle {
        indent: 2,
        inline_width: 72,
    };
}

/// Re-indent a JSON fragment with every value on its own line.
pub fn pretty(input: &[u8], indent: usize, emit: &mut dyn FnMut(&[u8]) -> bool) -> bool {
    pretty_with(
        input,
        PrettyStyle {
            indent,
            inline_width: 0,
        },
        emit,
    )
}

/// If the array opening at `i` holds only plain values and fits in `width`
/// source bytes, return the offset one past its closing bracket.
fn inline_array_end(input: &[u8], i: usize, width: usize) -> Option<usize> {
    let mut j = i + 1;
    loop {
        j = skip_ws(input, j);
        match *input.get(j)? {
            b']' => return Some(j + 1),
            b'{' | b'[' => return None,
            b'"' => j = string_end(input, j)?,
            b',' => j += 1,
            _ => j = scalar_end(input, j).max(j + 1),
        }
        if j - i > width {
            return None;
        }
    }
}

/// Re-indent a JSON fragment, streaming output chunks to `emit`.
///
/// Works directly on raw bytes, so pretty-printing a 2 GB subtree to disk
/// uses O(1) memory. It stops early (returning `false`) as soon as `emit`
/// returns `false`, which is how bounded previews are produced. Input cut
/// off mid-value is handled gracefully: the output simply ends.
pub fn pretty_with(input: &[u8], style: PrettyStyle, emit: &mut dyn FnMut(&[u8]) -> bool) -> bool {
    let indent = style.indent;
    const SPACES: &[u8] = &[b' '; 256];
    let newline = |depth: usize, emit: &mut dyn FnMut(&[u8]) -> bool| -> bool {
        if !emit(b"\n") {
            return false;
        }
        let mut pad = depth * indent;
        while pad > 0 {
            let n = pad.min(SPACES.len());
            if !emit(&SPACES[..n]) {
                return false;
            }
            pad -= n;
        }
        true
    };

    let n = input.len();
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < n {
        let c = input[i];
        let ok = match c {
            b' ' | b'\n' | b'\r' | b'\t' => {
                i += 1;
                true
            }
            b'"' => {
                let e = string_end(input, i).unwrap_or(n);
                let ok = emit(&input[i..e]);
                i = e;
                ok
            }
            b'{' | b'[' => {
                let close = if c == b'{' { b'}' } else { b']' };
                let j = skip_ws(input, i + 1);
                let inline = if c == b'[' && style.inline_width > 0 {
                    inline_array_end(input, i, style.inline_width)
                } else {
                    None
                };
                if j < n && input[j] == close {
                    i = j + 1;
                    emit(if c == b'{' { b"{}" } else { b"[]" })
                } else if let Some(end) = inline {
                    let ok = emit_inline(&input[i..end], emit);
                    i = end;
                    ok
                } else {
                    i += 1;
                    depth += 1;
                    emit(&[c]) && newline(depth, emit)
                }
            }
            b'}' | b']' => {
                i += 1;
                depth = depth.saturating_sub(1);
                newline(depth, emit) && emit(&[c])
            }
            b',' => {
                i += 1;
                emit(b",") && newline(depth, emit)
            }
            b':' => {
                i += 1;
                emit(b": ")
            }
            _ => {
                let e = scalar_end(input, i).max(i + 1);
                let ok = emit(&input[i..e]);
                i = e;
                ok
            }
        };
        if !ok {
            return false;
        }
    }
    true
}

/// Strip insignificant whitespace, streaming maximal runs to `emit`.
/// Returns `false` if `emit` asked to stop.
pub fn minify(input: &[u8], emit: &mut dyn FnMut(&[u8]) -> bool) -> bool {
    let n = input.len();
    let mut i = 0;
    let mut run = 0;
    while i < n {
        match input[i] {
            b'"' => i = string_end(input, i).unwrap_or(n),
            b' ' | b'\n' | b'\r' | b'\t' => {
                if run < i && !emit(&input[run..i]) {
                    return false;
                }
                i = skip_ws(input, i);
                run = i;
            }
            _ => i += 1,
        }
    }
    run >= n || emit(&input[run..n])
}

/// Emit a short flat array on one line: `[1, "a", null]`.
fn emit_inline(arr: &[u8], emit: &mut dyn FnMut(&[u8]) -> bool) -> bool {
    let mut i = 0;
    while i < arr.len() {
        let ok = match arr[i] {
            b' ' | b'\n' | b'\r' | b'\t' => {
                i += 1;
                true
            }
            b',' => {
                i += 1;
                emit(b", ")
            }
            b'[' | b']' => {
                i += 1;
                emit(&arr[i - 1..i])
            }
            b'"' => {
                let e = string_end(arr, i).unwrap_or(arr.len());
                let ok = emit(&arr[i..e]);
                i = e;
                ok
            }
            _ => {
                let e = scalar_end(arr, i).max(i + 1);
                let ok = emit(&arr[i..e]);
                i = e;
                ok
            }
        };
        if !ok {
            return false;
        }
    }
    true
}

/// Pretty-print into a string of at most `limit` bytes. Returns the text and
/// whether it was cut short.
pub fn pretty_string(input: &[u8], style: PrettyStyle, limit: usize) -> (String, bool) {
    let mut out: Vec<u8> = Vec::with_capacity(limit.min(input.len() * 2));
    let complete = pretty_with(input, style, &mut |chunk| {
        let room = limit - out.len();
        if chunk.len() > room {
            out.extend_from_slice(&chunk[..room]);
            return false;
        }
        out.extend_from_slice(chunk);
        true
    });
    (String::from_utf8_lossy(&out).into_owned(), !complete)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::IndexOptions;

    #[test]
    fn decodes_escapes_and_surrogate_pairs() {
        let (s, cut) = decode_string(br#"a\"b\\c\/\u00e9\ud83d\ude00\n"#, 100, Controls::Raw);
        assert_eq!(s, "a\"b\\c/é😀\n");
        assert!(!cut);
        let (s, _) = decode_string(br#"x\ny\u0001"#, 100, Controls::Escaped);
        assert_eq!(s, "x\\ny\\u0001");
        let (s, _) = decode_string(br#"\ud83d alone"#, 100, Controls::Raw);
        assert_eq!(s, "\u{fffd} alone");
    }

    #[test]
    fn truncates_by_characters_without_splitting_utf8() {
        let (s, cut) = decode_string("héllo wörld".as_bytes(), 4, Controls::Raw);
        assert_eq!(s, "héll");
        assert!(cut);
        let long = "é".repeat(1000);
        let (s, cut) = decode_string(long.as_bytes(), 3, Controls::Raw);
        assert_eq!((s.as_str(), cut), ("ééé", true));
    }

    #[test]
    fn pretty_prints_and_keeps_empty_containers_compact() {
        let plain = PrettyStyle {
            indent: 2,
            inline_width: 0,
        };
        let (s, cut) = pretty_string(
            br#"{"a":[1,2,{}],"b":{"c":"x,y:{"},"d":[ ]}"#,
            plain,
            1 << 20,
        );
        assert!(!cut);
        let expected = "{\n  \"a\": [\n    1,\n    2,\n    {}\n  ],\n  \"b\": {\n    \"c\": \"x,y:{\"\n  },\n  \"d\": []\n}";
        assert_eq!(s, expected);
        let (s, cut) = pretty_string(br#"[1,2,3]"#, plain, 5);
        assert_eq!((s.as_str(), cut), ("[\n  1", true));
    }

    #[test]
    fn display_style_keeps_short_flat_arrays_on_one_line() {
        let input = br#"{"coords":[[13.4,52.5],[ 2.35 , 48.85 ]],"tags":["a","b,]"],"long":[1111111111,2222222222,3333333333,4444444444,5555555555,6666666666,7777777777]}"#;
        let (s, _) = pretty_string(input, PrettyStyle::DISPLAY, 1 << 20);
        let expected = "{\n  \"coords\": [\n    [13.4, 52.5],\n    [2.35, 48.85]\n  ],\n  \"tags\": [\"a\", \"b,]\"],\n  \"long\": [\n    1111111111,";
        assert!(s.starts_with(expected), "{s}");
    }

    #[test]
    fn minify_keeps_whitespace_inside_strings() {
        let mut out = Vec::new();
        minify(b"{ \"a\" : [1,\n  2], \"b c\": \" x \" }\n", &mut |c| {
            out.extend_from_slice(c);
            true
        });
        assert_eq!(
            String::from_utf8(out).unwrap(),
            r#"{"a":[1,2],"b c":" x "}"#
        );
    }

    #[test]
    fn previews_containers_on_one_line() {
        let d = Document::from_bytes(
            br#"{"id":7,"name":"Ada\nL","tags":["x"],"e":{},"n":null}"#.to_vec(),
            IndexOptions::default(),
        )
        .unwrap();
        let root = d.child_at(d.root(), 0).unwrap();
        assert_eq!(
            value_preview(&d, &root, 200),
            r#"{id: 7, name: "Ada\nL", tags: […], e: {}, n: null}"#
        );
        assert_eq!(
            value_preview(&d, &root, 10),
            r#"{id: 7, name: "Ada\nL", …}"#
        );
    }
}
