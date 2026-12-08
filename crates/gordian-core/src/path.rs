//! Node paths and the syntaxes people paste them into.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "t", content = "v", rename_all = "lowercase")]
pub enum Segment {
    Key(String),
    Index(u64),
}

/// Target syntax for a copied path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PathStyle {
    /// `data.users[3]["first name"]`
    Js,
    /// `data["users"][3]["first name"]`
    Python,
    /// `$.users[3]['first name']`
    JsonPath,
    /// `.users[3]."first name"`
    Jq,
    /// `/users/3/first name` (RFC 6901)
    Pointer,
}

fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

/// A double-quoted string literal valid in JSON, JS, Python and jq.
fn quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Render a path. `root` names the top-level variable for Js and Python.
pub fn format_path(segments: &[Segment], style: PathStyle, root: &str) -> String {
    let mut out = match style {
        PathStyle::Js | PathStyle::Python => root.to_string(),
        PathStyle::JsonPath => "$".to_string(),
        PathStyle::Jq | PathStyle::Pointer => String::new(),
    };
    for seg in segments {
        match (style, seg) {
            (PathStyle::Pointer, Segment::Key(k)) => {
                out.push('/');
                out.push_str(&k.replace('~', "~0").replace('/', "~1"));
            }
            (PathStyle::Pointer, Segment::Index(i)) => out.push_str(&format!("/{i}")),
            (_, Segment::Index(i)) => out.push_str(&format!("[{i}]")),
            (PathStyle::Js | PathStyle::Jq, Segment::Key(k)) if is_identifier(k) => {
                out.push('.');
                out.push_str(k);
            }
            (PathStyle::JsonPath, Segment::Key(k)) if is_identifier(k) => {
                out.push('.');
                out.push_str(k);
            }
            (PathStyle::Jq, Segment::Key(k)) => {
                out.push('.');
                out.push_str(&quoted(k));
            }
            (PathStyle::JsonPath, Segment::Key(k)) => {
                out.push_str("['");
                out.push_str(&k.replace('\\', "\\\\").replace('\'', "\\'"));
                out.push_str("']");
            }
            (PathStyle::Js | PathStyle::Python, Segment::Key(k)) => {
                out.push('[');
                out.push_str(&quoted(k));
                out.push(']');
            }
        }
    }
    if style == PathStyle::Jq && out.is_empty() {
        out.push('.');
    }
    out
}

/// Parse a path typed or pasted by a person, in any syntax [`format_path`]
/// produces: `users[3]["first name"]`, `$.users[3]['first name']`,
/// `.users[3]."first name"`, `/users/3/first name`, or the same with a
/// leading `data` variable. Whether a number means an array index or an
/// object key is decided later, against the actual container.
pub fn parse_path(input: &str) -> Result<Vec<Segment>, String> {
    let s = input.trim();
    if s.is_empty() || s == "$" || s == "." {
        return Ok(Vec::new());
    }
    if let Some(pointer) = s.strip_prefix('/') {
        return Ok(pointer
            .split('/')
            .map(|p| Segment::Key(p.replace("~1", "/").replace("~0", "~")))
            .collect());
    }
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    if chars[0] == '$' {
        i = 1;
    }
    let ident_end = |mut j: usize| {
        while j < chars.len() && !matches!(chars[j], '.' | '[') {
            j += 1;
        }
        j
    };
    while i < chars.len() {
        match chars[i] {
            '.' => {
                i += 1;
                match chars.get(i) {
                    Some('"') => {
                        let (k, next) = parse_quoted(&chars, i)?;
                        out.push(Segment::Key(k));
                        i = next;
                    }
                    Some('[') => {} // jq's `.[3]`
                    Some(_) => {
                        let e = ident_end(i);
                        out.push(Segment::Key(chars[i..e].iter().collect()));
                        i = e;
                    }
                    None => return Err("the path ends with '.'".into()),
                }
            }
            '[' => {
                i += 1;
                match chars.get(i) {
                    Some('"' | '\'') => {
                        let (k, next) = parse_quoted(&chars, i)?;
                        out.push(Segment::Key(k));
                        i = next;
                    }
                    Some(_) => {
                        let e = chars[i..]
                            .iter()
                            .position(|&c| c == ']')
                            .map(|p| i + p)
                            .ok_or("missing ']'")?;
                        let body: String = chars[i..e].iter().collect();
                        let n = body.trim().parse::<u64>().map_err(|_| {
                            format!("'{body}' is not an index; quote keys like [\"{body}\"]")
                        })?;
                        out.push(Segment::Index(n));
                        i = e;
                    }
                    None => return Err("missing ']'".into()),
                }
                if chars.get(i) != Some(&']') {
                    return Err("missing ']'".into());
                }
                i += 1;
            }
            _ if i == 0 => {
                let e = ident_end(0);
                out.push(Segment::Key(chars[..e].iter().collect()));
                i = e;
            }
            c => return Err(format!("unexpected '{c}' in path")),
        }
    }
    Ok(out)
}

/// A quoted key starting at `chars[i]` (either quote style, with escapes).
/// Returns the key and the index just past the closing quote.
fn parse_quoted(chars: &[char], i: usize) -> Result<(String, usize), String> {
    let q = chars[i];
    let mut out = String::new();
    let mut j = i + 1;
    while j < chars.len() {
        match chars[j] {
            '\\' => {
                let e = *chars.get(j + 1).ok_or("unterminated quote")?;
                out.push(match e {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    'u' => {
                        let hex: String = chars
                            .get(j + 2..j + 6)
                            .ok_or("bad \\u escape")?
                            .iter()
                            .collect();
                        j += 4;
                        u32::from_str_radix(&hex, 16)
                            .ok()
                            .and_then(char::from_u32)
                            .ok_or("bad \\u escape")?
                    }
                    other => other,
                });
                j += 2;
            }
            c if c == q => return Ok((out, j + 1)),
            c => {
                out.push(c);
                j += 1;
            }
        }
    }
    Err("unterminated quote".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segs() -> Vec<Segment> {
        vec![
            Segment::Key("users".into()),
            Segment::Index(3),
            Segment::Key("first name".into()),
            Segment::Key("a/b~c".into()),
        ]
    }

    #[test]
    fn formats_every_style() {
        let s = segs();
        assert_eq!(
            format_path(&s, PathStyle::Js, "data"),
            r#"data.users[3]["first name"]["a/b~c"]"#
        );
        assert_eq!(
            format_path(&s, PathStyle::Python, "data"),
            r#"data["users"][3]["first name"]["a/b~c"]"#
        );
        assert_eq!(
            format_path(&s, PathStyle::JsonPath, ""),
            "$.users[3]['first name']['a/b~c']"
        );
        assert_eq!(
            format_path(&s, PathStyle::Jq, ""),
            r#".users[3]."first name"."a/b~c""#
        );
        assert_eq!(
            format_path(&s, PathStyle::Pointer, ""),
            "/users/3/first name/a~1b~0c"
        );
    }

    #[test]
    fn root_and_awkward_keys() {
        assert_eq!(format_path(&[], PathStyle::Jq, ""), ".");
        assert_eq!(format_path(&[], PathStyle::JsonPath, ""), "$");
        assert_eq!(format_path(&[], PathStyle::Pointer, ""), "");
        let k = vec![
            Segment::Key("it's \"q\"".into()),
            Segment::Key("9lives".into()),
        ];
        assert_eq!(
            format_path(&k, PathStyle::Js, "d"),
            r#"d["it's \"q\""]["9lives"]"#
        );
        assert_eq!(
            format_path(&k, PathStyle::JsonPath, ""),
            r#"$['it\'s "q"']['9lives']"#
        );
    }

    #[test]
    fn parses_every_style_it_formats() {
        let s = segs();
        for style in [
            PathStyle::Js,
            PathStyle::Python,
            PathStyle::JsonPath,
            PathStyle::Jq,
        ] {
            let text = format_path(&s, style, "");
            assert_eq!(parse_path(&text).unwrap(), s, "{style:?}: {text}");
        }
        // Pointers cannot tell indices from keys; resolution decides later.
        let p = parse_path(&format_path(&s, PathStyle::Pointer, "")).unwrap();
        assert_eq!(p[1], Segment::Key("3".into()));
        assert_eq!(p[3], Segment::Key("a/b~c".into()));
    }

    #[test]
    fn parses_hand_typed_paths() {
        assert_eq!(
            parse_path("users[3].name").unwrap(),
            vec![
                Segment::Key("users".into()),
                Segment::Index(3),
                Segment::Key("name".into())
            ]
        );
        assert_eq!(parse_path("  $  ").unwrap(), vec![]);
        assert_eq!(
            parse_path(".[0].a").unwrap(),
            vec![Segment::Index(0), Segment::Key("a".into())]
        );
        assert_eq!(
            parse_path(r#"["it's \"q\""]"#).unwrap(),
            vec![Segment::Key("it's \"q\"".into())]
        );
        assert!(parse_path("users[abc]")
            .unwrap_err()
            .contains("not an index"));
        assert!(parse_path("users[3").is_err());
        assert!(parse_path("a.").is_err());
        assert!(parse_path(r#"a["open"#).is_err());
    }
}
