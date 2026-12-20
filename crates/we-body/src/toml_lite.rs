//! \[NEW\] s06 8.11: a small, dependency-free TOML reader and writer for the hand-edited body data files
//! (BodyParams, the illness table). The workspace has no toml/ron dependency (requests/we-body.md item 9),
//! so this covers the TOML subset those files need, mapped onto serde_json::Value:
//! comments, `[table]`, `[a.b]`, `[[array.of.tables]]`, bare / quoted / dotted keys, basic and literal
//! strings (single line), integers (with _, hex/oct/bin), floats, booleans, arrays (multi-line, trailing
//! comma) and inline tables. Dates, multi-line strings, inf and nan are refused (JSON cannot hold them).
//! Output order is the BTreeMap order of serde_json::Map, so writing is deterministic.

use serde_json::{Map, Number, Value};

/// A TOML syntax error: 1-based line and a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TomlError {
    pub line: usize,
    pub msg: String,
}

impl std::fmt::Display for TomlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "toml line {}: {}", self.line, self.msg)
    }
}

impl std::error::Error for TomlError {}

struct P<'a> {
    s: &'a [u8],
    i: usize,
    line: usize,
}

type R<T> = Result<T, TomlError>;

impl P<'_> {
    fn err<T>(&self, m: impl Into<String>) -> R<T> {
        Err(TomlError { line: self.line, msg: m.into() })
    }
    fn e(&self, m: &str) -> TomlError {
        TomlError { line: self.line, msg: m.into() }
    }
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }
    fn bump(&mut self) -> Option<u8> {
        let c = self.peek()?;
        self.i += 1;
        if c == b'\n' {
            self.line += 1;
        }
        Some(c)
    }
    /// Spaces and tabs only.
    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.i += 1;
        }
    }
    fn comment(&mut self) {
        if self.peek() == Some(b'#') {
            while !matches!(self.peek(), None | Some(b'\n')) {
                self.i += 1;
            }
        }
    }
    /// Whitespace, newlines and comments (between lines, inside arrays).
    fn ws_nl(&mut self) {
        loop {
            self.ws();
            self.comment();
            match self.peek() {
                Some(b'\n') | Some(b'\r') => {
                    self.bump();
                }
                _ => return,
            }
        }
    }
    /// End of a line: optional comment then newline or EOF.
    fn eol(&mut self) -> R<()> {
        self.ws();
        self.comment();
        if self.peek() == Some(b'\r') {
            self.i += 1;
        }
        match self.peek() {
            None => Ok(()),
            Some(b'\n') => {
                self.bump();
                Ok(())
            }
            Some(c) => self.err(format!("unexpected '{}' at end of line", c as char)),
        }
    }
    fn key_part(&mut self) -> R<String> {
        self.ws();
        match self.peek() {
            Some(b'"') => self.basic_str(),
            Some(b'\'') => self.literal_str(),
            _ => {
                let st = self.i;
                while matches!(self.peek(), Some(c) if c.is_ascii_alphanumeric() || c == b'_' || c == b'-') {
                    self.i += 1;
                }
                if st == self.i {
                    return self.err("expected a key");
                }
                Ok(String::from_utf8_lossy(&self.s[st..self.i]).into_owned())
            }
        }
    }
    fn key(&mut self) -> R<Vec<String>> {
        let mut k = vec![self.key_part()?];
        loop {
            self.ws();
            if self.peek() == Some(b'.') {
                self.i += 1;
                k.push(self.key_part()?);
            } else {
                return Ok(k);
            }
        }
    }
    fn basic_str(&mut self) -> R<String> {
        self.i += 1;
        let mut out = Vec::new();
        loop {
            match self.bump() {
                None | Some(b'\n') => return self.err("unterminated string"),
                Some(b'"') => break,
                Some(b'\\') => match self.bump() {
                    Some(b'n') => out.push(b'\n'),
                    Some(b't') => out.push(b'\t'),
                    Some(b'r') => out.push(b'\r'),
                    Some(b'b') => out.push(8),
                    Some(b'f') => out.push(12),
                    Some(b'"') => out.push(b'"'),
                    Some(b'\\') => out.push(b'\\'),
                    Some(c @ (b'u' | b'U')) => {
                        let n = if c == b'u' { 4 } else { 8 };
                        let h = self.s.get(self.i..self.i + n).ok_or_else(|| self.e("short unicode escape"))?;
                        let cp = u32::from_str_radix(&String::from_utf8_lossy(h), 16).map_err(|_| self.e("bad unicode escape"))?;
                        let ch = char::from_u32(cp).ok_or_else(|| self.e("bad code point"))?;
                        self.i += n;
                        let mut b = [0u8; 4];
                        out.extend_from_slice(ch.encode_utf8(&mut b).as_bytes());
                    }
                    _ => return self.err("bad escape"),
                },
                Some(c) => out.push(c),
            }
        }
        String::from_utf8(out).or_else(|_| self.err("string is not UTF-8"))
    }
    fn literal_str(&mut self) -> R<String> {
        self.i += 1;
        let st = self.i;
        loop {
            match self.peek() {
                None | Some(b'\n') => return self.err("unterminated literal string"),
                Some(b'\'') => break,
                _ => self.i += 1,
            }
        }
        let s = String::from_utf8(self.s[st..self.i].to_vec()).or_else(|_| self.err("string is not UTF-8"))?;
        self.i += 1;
        Ok(s)
    }
    fn value(&mut self) -> R<Value> {
        self.ws();
        match self.peek() {
            None => self.err("expected a value"),
            Some(b'"') => {
                if self.s[self.i..].starts_with(b"\"\"\"") {
                    return self.err("multi-line strings are not supported");
                }
                Ok(Value::String(self.basic_str()?))
            }
            Some(b'\'') => {
                if self.s[self.i..].starts_with(b"'''") {
                    return self.err("multi-line strings are not supported");
                }
                Ok(Value::String(self.literal_str()?))
            }
            Some(b'[') => {
                self.i += 1;
                let mut a = Vec::new();
                loop {
                    self.ws_nl();
                    if self.peek() == Some(b']') {
                        self.i += 1;
                        return Ok(Value::Array(a));
                    }
                    a.push(self.value()?);
                    self.ws_nl();
                    match self.peek() {
                        Some(b',') => self.i += 1,
                        Some(b']') => {}
                        _ => return self.err("expected ',' or ']' in array"),
                    }
                }
            }
            Some(b'{') => {
                self.i += 1;
                let mut m = Map::new();
                self.ws();
                if self.peek() == Some(b'}') {
                    self.i += 1;
                    return Ok(Value::Object(m));
                }
                loop {
                    let k = self.key()?;
                    self.ws();
                    if self.peek() != Some(b'=') {
                        return self.err("expected '=' in inline table");
                    }
                    self.i += 1;
                    let v = self.value()?;
                    insert_path(&mut m, &k, v).map_err(|msg| self.e(&msg))?;
                    self.ws();
                    match self.bump() {
                        Some(b',') => continue,
                        Some(b'}') => return Ok(Value::Object(m)),
                        _ => return self.err("expected ',' or '}' in inline table"),
                    }
                }
            }
            Some(_) => {
                let st = self.i;
                while matches!(self.peek(), Some(c) if !matches!(c, b',' | b']' | b'}' | b' ' | b'\t' | b'\n' | b'\r' | b'#')) {
                    self.i += 1;
                }
                let w = String::from_utf8_lossy(&self.s[st..self.i]).into_owned();
                match scalar(&w) {
                    Some(v) => Ok(v),
                    None => self.err(format!("bad value '{w}'")),
                }
            }
        }
    }
}

fn scalar(w: &str) -> Option<Value> {
    match w {
        "true" => return Some(Value::Bool(true)),
        "false" => return Some(Value::Bool(false)),
        _ => {}
    }
    let c: String = w.chars().filter(|&ch| ch != '_').collect();
    for (pre, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(r) = c.strip_prefix(pre) {
            return i64::from_str_radix(r, radix).ok().map(|n| Value::Number(n.into()));
        }
    }
    let body = c.trim_start_matches(['+', '-']);
    if body.is_empty() || !body.as_bytes()[0].is_ascii_digit() {
        return None; // inf, nan and words
    }
    if let Ok(n) = c.parse::<i64>() {
        return Some(Value::Number(n.into()));
    }
    // dates and times: a ':' or 'T', or a '-' that is neither a sign nor an exponent sign
    let bytes = body.as_bytes();
    let dateish = body.contains([':', 'T', 't']) || bytes.iter().enumerate().any(|(i, &b)| b == b'-' && !(i > 0 && matches!(bytes[i - 1], b'e' | b'E')));
    if dateish {
        return None;
    }
    c.parse::<f64>().ok().filter(|f| f.is_finite()).and_then(Number::from_f64).map(Value::Number)
}

/// Inserts a value at a dotted path, creating tables; refuses redefinition.
fn insert_path(m: &mut Map<String, Value>, k: &[String], v: Value) -> Result<(), String> {
    let (last, head) = k.split_last().ok_or("empty key")?;
    let mut cur = m;
    for part in head {
        let e = cur.entry(part.clone()).or_insert_with(|| Value::Object(Map::new()));
        cur = match e {
            Value::Object(o) => o,
            _ => return Err(format!("key '{part}' is not a table")),
        };
    }
    if cur.contains_key(last) {
        return Err(format!("duplicate key '{last}'"));
    }
    cur.insert(last.clone(), v);
    Ok(())
}

/// The table a header path points at; for an array of tables, its last element.
fn table_at<'m>(m: &'m mut Map<String, Value>, k: &[String]) -> Result<&'m mut Map<String, Value>, String> {
    let mut cur = m;
    for part in k {
        let e = cur.entry(part.clone()).or_insert_with(|| Value::Object(Map::new()));
        cur = match e {
            Value::Object(o) => o,
            Value::Array(a) => match a.last_mut() {
                Some(Value::Object(o)) => o,
                _ => return Err(format!("'{part}' is not a table")),
            },
            _ => return Err(format!("'{part}' is not a table")),
        };
    }
    Ok(cur)
}

/// Parses a TOML document into a JSON object.
pub fn parse(src: &str) -> Result<Value, TomlError> {
    let mut p = P { s: src.as_bytes(), i: 0, line: 1 };
    let mut root = Map::new();
    let mut path: Vec<String> = Vec::new();
    loop {
        p.ws_nl();
        match p.peek() {
            None => break,
            Some(b'[') => {
                p.i += 1;
                let arr = p.peek() == Some(b'[');
                if arr {
                    p.i += 1;
                }
                let k = p.key()?;
                p.ws();
                let close: &[u8] = if arr { b"]]" } else { b"]" };
                if !p.s[p.i..].starts_with(close) {
                    return p.err("unclosed table header");
                }
                p.i += close.len();
                let line = p.line;
                p.eol()?;
                let e = |msg| TomlError { line, msg };
                if arr {
                    let (last, head) = k.split_last().ok_or_else(|| e("empty key".into()))?;
                    let parent = table_at(&mut root, head).map_err(e)?;
                    let slot = parent.entry(last.clone()).or_insert_with(|| Value::Array(Vec::new()));
                    match slot {
                        Value::Array(a) => a.push(Value::Object(Map::new())),
                        _ => return Err(e(format!("'{last}' is not an array of tables"))),
                    }
                } else {
                    table_at(&mut root, &k).map_err(e)?;
                }
                path = k;
            }
            Some(_) => {
                let k = p.key()?;
                p.ws();
                if p.peek() != Some(b'=') {
                    return p.err("expected '='");
                }
                p.i += 1;
                let v = p.value()?;
                let line = p.line;
                let t = table_at(&mut root, &path).map_err(|msg| TomlError { line, msg })?;
                insert_path(t, &k, v).map_err(|msg| TomlError { line, msg })?;
                p.eol()?;
            }
        }
    }
    Ok(Value::Object(root))
}

fn key_str(k: &str) -> String {
    if !k.is_empty() && k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-') {
        k.to_string()
    } else {
        quote(k)
    }
}

fn quote(s: &str) -> String {
    let mut o = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            '\r' => o.push_str("\\r"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => o.push_str(&format!("\\u{:04X}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn inline(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (Some(i), _, _) => i.to_string(),
            (None, Some(u), _) => u.to_string(),
            (_, _, Some(f)) => {
                let s = format!("{f:?}");
                if s.contains(['.', 'e', 'E']) { s } else { format!("{s}.0") }
            }
            _ => n.to_string(),
        },
        Value::String(s) => quote(s),
        Value::Array(a) => format!("[{}]", a.iter().filter(|x| !x.is_null()).map(inline).collect::<Vec<_>>().join(", ")),
        Value::Object(m) => {
            let parts: Vec<String> = m.iter().filter(|(_, x)| !x.is_null()).map(|(k, x)| format!("{} = {}", key_str(k), inline(x))).collect();
            if parts.is_empty() { "{}".into() } else { format!("{{ {} }}", parts.join(", ")) }
        }
    }
}

fn write_table(out: &mut String, path: &[String], m: &Map<String, Value>) {
    // scalars and inline values first, then sub-tables
    for (k, v) in m {
        if !v.is_null() && !v.is_object() {
            out.push_str(&format!("{} = {}\n", key_str(k), inline(v)));
        }
    }
    for (k, v) in m {
        if let Value::Object(sub) = v {
            let mut p = path.to_vec();
            p.push(k.clone());
            let hdr: Vec<String> = p.iter().map(|x| key_str(x)).collect();
            out.push_str(&format!("\n[{}]\n", hdr.join(".")));
            write_table(out, &p, sub);
        }
    }
}

/// Writes a JSON object as TOML (nulls are left out: an absent field reads back as its default).
/// Arrays (also of tables) are written inline. A non-object root gives None.
pub fn to_string(v: &Value) -> Option<String> {
    let m = v.as_object()?;
    let mut out = String::new();
    write_table(&mut out, &[], m);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_the_subset() {
        let src = r#"
# comment
title = "body" # trailing
n = 1_000
neg = -3
f = 2.5e-1
hex = 0xff
yes = true
lit = 'C:\path'
esc = "a\"b\u00e9"
arr = [1, 2,
  3, # c
]
inl = { a = 1, b.c = "x" }
"quoted key" = 1
dotted.x = 2

[t.u]
v = [ { k = 1 }, { k = 2 } ]

[[list]]
a = 1
[[list]]
a = 2
"#;
        let v = parse(src).unwrap();
        assert_eq!(
            v,
            json!({
                "title": "body", "n": 1000, "neg": -3, "f": 0.25, "hex": 255, "yes": true,
                "lit": "C:\\path", "esc": "a\"b\u{e9}", "arr": [1, 2, 3],
                "inl": {"a": 1, "b": {"c": "x"}}, "quoted key": 1, "dotted": {"x": 2},
                "t": {"u": {"v": [{"k": 1}, {"k": 2}]}},
                "list": [{"a": 1}, {"a": 2}]
            })
        );
    }

    #[test]
    fn refuses_bad_input() {
        for bad in ["a = ", "a = 1\na = 2", "a = inf", "a = nan", "a = 1979-05-27", "a = \"x", "[t\nb=1", "a = 1 b", "a = \"\"\"x\"\"\""] {
            assert!(parse(bad).is_err(), "{bad:?} must be refused");
        }
        let e = parse("a = 1\n\nb = ?").unwrap_err();
        assert_eq!(e.line, 3);
    }

    #[test]
    fn roundtrip() {
        let v = json!({"a": 1, "b": 1.0, "c": [1.5, -2.0, 1e-7], "s": "q\"\n\u{1}", "t": {"x": {"y": true}, "z": []}, "n": null, "o": [{"k": 1}], "weird key": {"1": 2}});
        let s = to_string(&v).unwrap();
        let back = parse(&s).unwrap();
        let mut want = v.clone();
        want.as_object_mut().unwrap().remove("n");
        assert_eq!(back, want, "{s}");
        assert_eq!(to_string(&back).unwrap(), s, "writing is deterministic");
    }
}
