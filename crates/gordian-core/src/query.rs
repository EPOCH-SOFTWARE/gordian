//! JSONPath queries: `$.users[*].email`, `$..id`, `$[?(@.age > 60)].name`.
//!
//! A practical subset of RFC 9535, evaluated lazily against the index:
//!
//! | Syntax | Meaning |
//! |---|---|
//! | `$` | the root (for JSON Lines, the list of records) |
//! | `.name`, `['name']`, `["name"]` | a member |
//! | `[3]`, `[-1]` | an element (negative counts from the end) |
//! | `.*`, `[*]` | every member or element |
//! | `[1:5]`, `[:3]`, `[-2:]` | a slice |
//! | `..name`, `..*`, `..[0]` | at any depth below |
//! | `[?(@.price < 10)]`, `[?@.tags]` | children matching a test |
//!
//! Filter tests compare `@`, `@.a.b` or `@['a']` with a number, string,
//! `true`, `false` or `null` using `==  !=  <  <=  >  >=`, may test for
//! existence, and may be joined with `&&` or `||` (`&&` binds tighter).
//!
//! Evaluation is depth-first and stops at the result limit, so a query on a
//! huge file returns its first matches without materialising everything.
//! Only `..` must visit a whole subtree.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::doc::{Child, Cont, Document, Kind};
use crate::text::{decode_quoted, Controls};

#[derive(Clone, Debug, PartialEq)]
enum Selector {
    Name(String),
    Index(i64),
    Wildcard,
    Slice(Option<i64>, Option<i64>),
    Filter(Box<Expr>),
}

#[derive(Clone, Debug, PartialEq)]
struct Segment {
    descendants: bool,
    selector: Selector,
}

#[derive(Clone, Debug, PartialEq)]
enum Literal {
    Num(f64),
    Str(String),
    Bool(bool),
    Null,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Debug, PartialEq)]
enum Expr {
    /// A relative path (`@`, `@.a.b`, `@[0]`) exists.
    Exists(Vec<Selector>),
    Compare(Vec<Selector>, Op, Literal),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
}

/// A parsed JSONPath query.
#[derive(Clone, Debug)]
pub struct Query {
    segments: Vec<Segment>,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum QueryError {
    #[error("{0}")]
    Syntax(String),
    #[error("the query was cancelled")]
    Cancelled,
}

fn err<T>(msg: impl Into<String>) -> Result<T, QueryError> {
    Err(QueryError::Syntax(msg.into()))
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }
    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.i += 1;
        }
    }
    fn name(&mut self) -> Result<String, QueryError> {
        let start = self.i;
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80 || c == b'-' {
                self.i += 1;
            } else {
                break;
            }
        }
        if self.i == start {
            return err(format!("expected a name at position {}", self.i + 1));
        }
        Ok(String::from_utf8_lossy(&self.s[start..self.i]).into_owned())
    }
    fn quoted(&mut self) -> Result<String, QueryError> {
        let q = self.peek().expect("caller checked");
        self.i += 1;
        let mut out = String::new();
        loop {
            match self.peek() {
                None => return err("unterminated quote"),
                Some(b'\\') => {
                    let e = *self
                        .s
                        .get(self.i + 1)
                        .ok_or(QueryError::Syntax("unterminated quote".into()))?;
                    out.push(match e {
                        b'n' => '\n',
                        b't' => '\t',
                        other => other as char,
                    });
                    self.i += 2;
                }
                Some(c) if c == q => {
                    self.i += 1;
                    return Ok(out);
                }
                Some(_) => {
                    // Copy a whole UTF-8 character.
                    let rest = std::str::from_utf8(&self.s[self.i..])
                        .map_err(|_| QueryError::Syntax("invalid text".into()))?;
                    let ch = rest.chars().next().expect("non-empty");
                    out.push(ch);
                    self.i += ch.len_utf8();
                }
            }
        }
    }
    fn int(&mut self) -> Result<Option<i64>, QueryError> {
        let start = self.i;
        self.eat(b'-');
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        if self.i == start {
            return Ok(None);
        }
        std::str::from_utf8(&self.s[start..self.i])
            .ok()
            .and_then(|t| t.parse().ok())
            .map(Some)
            .ok_or(QueryError::Syntax("invalid number".into()))
    }

    /// `[ ... ]` after the opening bracket.
    fn bracket(&mut self) -> Result<Selector, QueryError> {
        self.ws();
        if self.peek().is_none() {
            return err("missing ']'");
        }
        let sel = match self.peek() {
            Some(b'*') => {
                self.i += 1;
                Selector::Wildcard
            }
            Some(b'\'' | b'"') => Selector::Name(self.quoted()?),
            Some(b'?') => {
                self.i += 1;
                self.ws();
                let paren = self.eat(b'(');
                let e = self.or_expr()?;
                self.ws();
                if paren && !self.eat(b')') {
                    return err("missing ')' in filter");
                }
                Selector::Filter(Box::new(e))
            }
            _ => {
                let a = self.int()?;
                self.ws();
                if self.eat(b':') {
                    self.ws();
                    let b = self.int()?;
                    Selector::Slice(a, b)
                } else {
                    match a {
                        Some(n) => Selector::Index(n),
                        None => {
                            return err(format!("unexpected character at position {}", self.i + 1))
                        }
                    }
                }
            }
        };
        self.ws();
        if !self.eat(b']') {
            return err("missing ']'");
        }
        Ok(sel)
    }

    fn segments(&mut self, relative: bool) -> Result<Vec<Segment>, QueryError> {
        let mut out = Vec::new();
        loop {
            match self.peek() {
                Some(b'.') => {
                    self.i += 1;
                    let descendants = self.eat(b'.');
                    let selector = match self.peek() {
                        Some(b'*') => {
                            self.i += 1;
                            Selector::Wildcard
                        }
                        Some(b'[') if descendants => {
                            self.i += 1;
                            self.bracket()?
                        }
                        _ => Selector::Name(self.name()?),
                    };
                    out.push(Segment {
                        descendants,
                        selector,
                    });
                }
                Some(b'[') => {
                    self.i += 1;
                    out.push(Segment {
                        descendants: false,
                        selector: self.bracket()?,
                    });
                }
                _ => break,
            }
            if relative && out.last().is_some_and(|s| s.descendants) {
                return err("'..' is not supported inside filters");
            }
        }
        Ok(out)
    }

    fn or_expr(&mut self) -> Result<Expr, QueryError> {
        let mut e = self.and_expr()?;
        loop {
            self.ws();
            if self.s[self.i..].starts_with(b"||") {
                self.i += 2;
                e = Expr::Or(Box::new(e), Box::new(self.and_expr()?));
            } else {
                return Ok(e);
            }
        }
    }
    fn and_expr(&mut self) -> Result<Expr, QueryError> {
        let mut e = self.test()?;
        loop {
            self.ws();
            if self.s[self.i..].starts_with(b"&&") {
                self.i += 2;
                e = Expr::And(Box::new(e), Box::new(self.test()?));
            } else {
                return Ok(e);
            }
        }
    }
    fn test(&mut self) -> Result<Expr, QueryError> {
        self.ws();
        if self.eat(b'(') {
            let e = self.or_expr()?;
            self.ws();
            if !self.eat(b')') {
                return err("missing ')'");
            }
            return Ok(e);
        }
        if !self.eat(b'@') {
            return err("filters must start with '@', as in [?(@.price < 10)]");
        }
        let path: Vec<Selector> = self
            .segments(true)?
            .into_iter()
            .map(|s| s.selector)
            .collect();
        self.ws();
        let op = [
            ("==", Op::Eq),
            ("!=", Op::Ne),
            ("<=", Op::Le),
            (">=", Op::Ge),
            ("<", Op::Lt),
            (">", Op::Gt),
        ]
        .into_iter()
        .find(|(t, _)| self.s[self.i..].starts_with(t.as_bytes()));
        let Some((tok, op)) = op else {
            return Ok(Expr::Exists(path));
        };
        self.i += tok.len();
        self.ws();
        let lit = match self.peek() {
            Some(b'\'' | b'"') => Literal::Str(self.quoted()?),
            _ if self.s[self.i..].starts_with(b"true") => {
                self.i += 4;
                Literal::Bool(true)
            }
            _ if self.s[self.i..].starts_with(b"false") => {
                self.i += 5;
                Literal::Bool(false)
            }
            _ if self.s[self.i..].starts_with(b"null") => {
                self.i += 4;
                Literal::Null
            }
            _ => {
                let start = self.i;
                while self.peek().is_some_and(|c| {
                    c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.' | b'e' | b'E')
                }) {
                    self.i += 1;
                }
                let t = std::str::from_utf8(&self.s[start..self.i]).unwrap_or("");
                Literal::Num(t.parse().map_err(|_| {
                    QueryError::Syntax(format!(
                        "expected a value after the comparison at position {}",
                        start + 1
                    ))
                })?)
            }
        };
        Ok(Expr::Compare(path, op, lit))
    }
}

impl Query {
    pub fn parse(text: &str) -> Result<Query, QueryError> {
        let mut p = Parser {
            s: text.trim().as_bytes(),
            i: 0,
        };
        if !p.eat(b'$') {
            return err("a query starts with '$', as in $.users[*].email");
        }
        let segments = p.segments(false)?;
        if p.i < p.s.len() {
            return err(format!("unexpected text at position {}", p.i + 1));
        }
        Ok(Query { segments })
    }

    /// Run the query; returns node ids (see [`Child::start`]) of up to
    /// `limit` matches in document order, and whether more were cut off.
    pub fn run(
        &self,
        doc: &Document,
        limit: usize,
        cancel: &AtomicBool,
    ) -> Result<(Vec<u64>, bool), QueryError> {
        let mut out = Vec::new();
        let mut ev = Eval {
            doc,
            limit,
            cancel,
            out: &mut out,
            steps: 0,
            truncated: false,
        };
        // `$` is the single top-level value, or the list of JSON Lines records.
        if doc.index.is_multi_document() {
            ev.apply_to_container(doc.root(), &self.segments)?;
        } else if let Some(root) = doc.child_at(doc.root(), 0) {
            ev.visit(&root, &self.segments)?;
        }
        let truncated = ev.truncated;
        Ok((out, truncated))
    }
}

struct Eval<'a> {
    doc: &'a Document,
    limit: usize,
    cancel: &'a AtomicBool,
    out: &'a mut Vec<u64>,
    steps: u64,
    truncated: bool,
}

/// Signals "stop: the limit is reached" through `?`.
struct Full;

impl Eval<'_> {
    fn tick(&mut self) -> Result<(), QueryError> {
        self.steps += 1;
        if self.steps % 65_536 == 0 && self.cancel.load(Ordering::Relaxed) {
            return Err(QueryError::Cancelled);
        }
        Ok(())
    }

    fn emit(&mut self, node: &Child) -> Result<(), Full> {
        if self.out.len() >= self.limit {
            self.truncated = true;
            return Err(Full);
        }
        self.out.push(node.start);
        Ok(())
    }

    /// Apply `segs` starting from `node`.
    fn visit(&mut self, node: &Child, segs: &[Segment]) -> Result<(), QueryError> {
        self.tick()?;
        let Some((seg, rest)) = segs.split_first() else {
            return match self.emit(node) {
                Ok(()) | Err(Full) => Ok(()),
            };
        };
        if self.truncated {
            return Ok(());
        }
        if seg.descendants {
            // `..sel`: the selector applied to this node and every node below,
            // in document order. A stack of iterators keeps memory at one
            // iterator per nesting level, however wide the arrays are.
            let Some(top) = node.cont else { return Ok(()) };
            self.select(top, &seg.selector, rest)?;
            let mut stack = vec![self.doc.children(top)];
            while let Some(it) = stack.last_mut() {
                if self.truncated {
                    return Ok(());
                }
                match it.next() {
                    Some(child) => {
                        self.tick()?;
                        if let Some(c) = child.cont {
                            self.select(c, &seg.selector, rest)?;
                            stack.push(self.doc.children(c));
                        }
                    }
                    None => {
                        stack.pop();
                    }
                }
            }
            return Ok(());
        }
        match node.cont {
            Some(c) => self.select(c, &seg.selector, rest),
            None => Ok(()),
        }
    }

    fn apply_to_container(&mut self, cont: Cont, segs: &[Segment]) -> Result<(), QueryError> {
        match segs.split_first() {
            None => Ok(()),
            Some((seg, rest)) if !seg.descendants => self.select(cont, &seg.selector, rest),
            Some(_) => {
                for child in self.doc.children(cont) {
                    if self.truncated {
                        break;
                    }
                    if child.cont.is_some() {
                        self.visit(&child, segs)?;
                    }
                }
                Ok(())
            }
        }
    }

    /// Children of `cont` picked by `sel`, each continued with `rest`.
    fn select(&mut self, cont: Cont, sel: &Selector, rest: &[Segment]) -> Result<(), QueryError> {
        let doc = self.doc;
        match sel {
            Selector::Name(name) => {
                if doc.is_object(cont) {
                    if let Some(m) = doc.children(cont).find(|m| key_is(doc, m, name)) {
                        self.visit(&m, rest)?;
                    }
                }
            }
            Selector::Index(i) => {
                if !doc.is_object(cont) {
                    let len = doc.len_of(cont) as i64;
                    let k = if *i < 0 { len + i } else { *i };
                    if (0..len).contains(&k) {
                        if let Some(c) = doc.child_at(cont, k as u64) {
                            self.visit(&c, rest)?;
                        }
                    }
                }
            }
            Selector::Wildcard => {
                for c in doc.children(cont) {
                    if self.truncated {
                        break;
                    }
                    self.visit(&c, rest)?;
                }
            }
            Selector::Slice(a, b) => {
                if !doc.is_object(cont) {
                    let len = doc.len_of(cont) as i64;
                    let norm = |v: i64| if v < 0 { (len + v).max(0) } else { v.min(len) };
                    let (from, to) = (a.map_or(0, norm), b.map_or(len, norm));
                    if from < to {
                        for c in doc
                            .children_from(cont, from as u64)
                            .take((to - from) as usize)
                        {
                            if self.truncated {
                                break;
                            }
                            self.visit(&c, rest)?;
                        }
                    }
                }
            }
            Selector::Filter(e) => {
                for c in doc.children(cont) {
                    if self.truncated {
                        break;
                    }
                    self.tick()?;
                    if test(doc, &c, e) {
                        self.visit(&c, rest)?;
                    }
                }
            }
        }
        Ok(())
    }
}

fn key_is(doc: &Document, m: &Child, name: &str) -> bool {
    m.key.is_some_and(|(s, e)| {
        let raw = doc.slice(s + 1, e.saturating_sub(1));
        if raw.contains(&b'\\') {
            decode_quoted(doc.slice(s, e), usize::MAX, Controls::Raw).0 == name
        } else {
            raw == name.as_bytes()
        }
    })
}

/// Follow a relative path (inside a filter) from `node`.
fn resolve(doc: &Document, node: &Child, path: &[Selector]) -> Option<Child> {
    let mut cur = *node;
    for sel in path {
        let c = cur.cont?;
        cur = match sel {
            Selector::Name(n) if doc.is_object(c) => doc.children(c).find(|m| key_is(doc, m, n))?,
            Selector::Index(i) if !doc.is_object(c) => {
                let len = doc.len_of(c) as i64;
                let k = if *i < 0 { len + i } else { *i };
                if !(0..len).contains(&k) {
                    return None;
                }
                doc.child_at(c, k as u64)?
            }
            _ => return None,
        };
    }
    Some(cur)
}

fn test(doc: &Document, node: &Child, e: &Expr) -> bool {
    match e {
        Expr::And(a, b) => test(doc, node, a) && test(doc, node, b),
        Expr::Or(a, b) => test(doc, node, a) || test(doc, node, b),
        Expr::Exists(path) => resolve(doc, node, path).is_some(),
        Expr::Compare(path, op, lit) => {
            let Some(v) = resolve(doc, node, path) else {
                return false;
            };
            let raw = doc.slice(v.value, v.value_end);
            let ord = match (v.kind, lit) {
                (Kind::Number, Literal::Num(n)) => std::str::from_utf8(raw)
                    .ok()
                    .and_then(|t| t.parse::<f64>().ok())
                    .and_then(|x| x.partial_cmp(n)),
                (Kind::String, Literal::Str(s)) => Some(
                    decode_quoted(raw, usize::MAX, Controls::Raw)
                        .0
                        .as_str()
                        .cmp(s.as_str()),
                ),
                (Kind::Bool, Literal::Bool(b)) => Some((raw == b"true").cmp(b)),
                (Kind::Null, Literal::Null) => Some(std::cmp::Ordering::Equal),
                // Different types are never equal and never ordered.
                _ => return *op == Op::Ne,
            };
            let Some(ord) = ord else { return false };
            match op {
                Op::Eq => ord.is_eq(),
                Op::Ne => ord.is_ne(),
                Op::Lt => ord.is_lt(),
                Op::Le => ord.is_le(),
                Op::Gt => ord.is_gt(),
                Op::Ge => ord.is_ge(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::IndexOptions;

    const STORE: &str = r#"{"store": {
        "book": [
            {"category": "reference", "author": "Nigel Rees", "title": "Sayings", "price": 8.95},
            {"category": "fiction", "author": "Evelyn Waugh", "title": "Sword", "price": 12.99},
            {"category": "fiction", "author": "Herman Melville", "title": "Moby Dick", "isbn": "0-553", "price": 8.99},
            {"category": "fiction", "author": "J. R. R. Tolkien", "title": "The Lord", "isbn": "0-395", "price": 22.99}
        ],
        "bicycle": {"color": "red", "price": 399}
    }}"#;

    /// Run a query and return the matched values' raw text.
    fn q(json: &str, query: &str) -> Vec<String> {
        let doc = Document::from_bytes(json.as_bytes().to_vec(), IndexOptions::default()).unwrap();
        let (ids, _) = Query::parse(query)
            .unwrap()
            .run(&doc, 1000, &AtomicBool::new(false))
            .unwrap();
        ids.iter()
            .map(|&id| {
                let c = doc.node_at(id).unwrap().last().unwrap().1;
                String::from_utf8_lossy(doc.slice(c.value, c.value_end)).into_owned()
            })
            .collect()
    }

    #[test]
    fn the_classic_jsonpath_examples() {
        assert_eq!(
            q(STORE, "$.store.book[*].author"),
            [
                r#""Nigel Rees""#,
                r#""Evelyn Waugh""#,
                r#""Herman Melville""#,
                r#""J. R. R. Tolkien""#
            ]
        );
        assert_eq!(q(STORE, "$..author").len(), 4);
        assert_eq!(q(STORE, "$.store.*").len(), 2);
        assert_eq!(
            q(STORE, "$.store..price"),
            ["8.95", "12.99", "8.99", "22.99", "399"]
        );
        assert_eq!(q(STORE, "$..book[2].title"), [r#""Moby Dick""#]);
        assert_eq!(q(STORE, "$..book[-1].title"), [r#""The Lord""#]);
        assert_eq!(q(STORE, "$..book[:2].price"), ["8.95", "12.99"]);
        assert_eq!(q(STORE, "$..book[-2:].price"), ["8.99", "22.99"]);
        assert_eq!(
            q(STORE, "$..book[?(@.isbn)].title"),
            [r#""Moby Dick""#, r#""The Lord""#]
        );
        assert_eq!(
            q(STORE, "$..book[?(@.price < 10)].title"),
            [r#""Sayings""#, r#""Moby Dick""#]
        );
        assert_eq!(
            q(
                STORE,
                "$..book[?@.category == 'fiction' && @.price > 20].author"
            ),
            [r#""J. R. R. Tolkien""#]
        );
        assert_eq!(q(STORE, r#"$.store['bicycle']["color"]"#), [r#""red""#]);
        assert_eq!(q(STORE, "$..*").len(), 27, "every value below the root");
    }

    #[test]
    fn filters_compare_types_strictly() {
        let j = r#"[{"v": 1}, {"v": "1"}, {"v": true}, {"v": null}, {}]"#;
        assert_eq!(q(j, "$[?(@.v == 1)].v"), ["1"]);
        assert_eq!(q(j, "$[?(@.v == '1')].v"), [r#""1""#]);
        assert_eq!(q(j, "$[?(@.v == true)].v"), ["true"]);
        assert_eq!(q(j, "$[?(@.v == null)].v"), ["null"]);
        assert_eq!(
            q(j, "$[?(@.v != 1)].v").len(),
            3,
            "missing values are not 'not equal'"
        );
        assert_eq!(q(j, "$[?(@.v || @.w)]").len(), 4);
    }

    #[test]
    fn json_lines_root_is_the_list_of_records() {
        let lines = "{\"level\":\"info\",\"ms\":3}\n{\"level\":\"error\",\"ms\":900}\n{\"level\":\"error\",\"ms\":12}\n";
        assert_eq!(q(lines, "$[?(@.level == 'error')].ms"), ["900", "12"]);
        assert_eq!(q(lines, "$[1].level"), [r#""error""#]);
        assert_eq!(q(lines, "$..ms").len(), 3);
    }

    #[test]
    fn stops_at_the_limit_and_reports_it() {
        let big = format!(
            "[{}]",
            (0..5000)
                .map(|i| format!(r#"{{"i":{i}}}"#))
                .collect::<Vec<_>>()
                .join(",")
        );
        let doc = Document::from_bytes(big.into_bytes(), IndexOptions::default()).unwrap();
        let (ids, truncated) = Query::parse("$[*].i")
            .unwrap()
            .run(&doc, 100, &AtomicBool::new(false))
            .unwrap();
        assert_eq!((ids.len(), truncated), (100, true));
    }

    #[test]
    fn explains_syntax_errors() {
        let e = |s: &str| Query::parse(s).unwrap_err().to_string();
        assert!(e("store.book").contains("starts with '$'"));
        assert!(e("$.store[").contains("missing ']'"));
        assert!(e("$[?(price < 3)]").contains("must start with '@'"));
        assert!(e("$[?(@.a < )]").contains("expected a value"));
        assert!(e("$.a b").contains("unexpected text"));
    }
}
