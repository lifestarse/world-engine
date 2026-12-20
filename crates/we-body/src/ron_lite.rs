//! \[NEW\] s06 8.11: a small, dependency-free RON reader and writer for the body data files, mapped onto
//! serde_json::Value (the workspace has no ron dependency, requests/we-body.md item 9).
//!
//! Accepted subset: `//` and `/* */` comments; structs `(a: 1, b: 2)` with an optional name
//! (`Name(a: 1)`); maps `{"k": v, 3: w}` (keys become strings); lists `[..]`; tuples `(a, b)` (as
//! arrays); `()` and `None` (null); `Some(x)` (x); `true`/`false`; bare identifiers (unit enum variants,
//! as strings); `Variant(x)` and `Variant(x, y)` (externally tagged `{"Variant": x}` / `{"Variant": [x, y]}`);
//! strings `"..."` with escapes and raw strings `r"..."` / `r#"..."#`; integers (with _, 0x/0o/0b) and
//! floats. inf and NaN are refused (JSON cannot hold them). Trailing commas are allowed.
//!
//! The writer is deterministic (BTreeMap order of serde_json::Map): an object whose keys are all
//! identifiers is written as an anonymous struct, any other object as a map; null is `None`.

use serde_json::{Map, Number, Value};

/// A RON syntax error: 1-based line and a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RonError {
    pub line: usize,
    pub msg: String,
}

impl std::fmt::Display for RonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ron line {}: {}", self.line, self.msg)
    }
}

impl std::error::Error for RonError {}

type R<T> = Result<T, RonError>;

struct P<'a> {
    s: &'a [u8],
    i: usize,
    line: usize,
}

fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}
fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

impl P<'_> {
    fn err<T>(&self, m: impl Into<String>) -> R<T> {
        Err(RonError { line: self.line, msg: m.into() })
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
    fn ws(&mut self) -> R<()> {
        loop {
            match self.peek() {
                Some(c) if c.is_ascii_whitespace() => {
                    self.bump();
                }
                Some(b'/') if self.s.get(self.i + 1) == Some(&b'/') => {
                    while let Some(c) = self.peek() {
                        if c == b'\n' {
                            break;
                        }
                        self.bump();
                    }
                }
                Some(b'/') if self.s.get(self.i + 1) == Some(&b'*') => {
                    self.i += 2;
                    let mut depth = 1;
                    while depth > 0 {
                        match self.bump() {
                            None => return self.err("unclosed block comment"),
                            Some(b'*') if self.peek() == Some(b'/') => {
                                self.i += 1;
                                depth -= 1;
                            }
                            Some(b'/') if self.peek() == Some(b'*') => {
                                self.i += 1;
                                depth += 1;
                            }
                            _ => {}
                        }
                    }
                }
                _ => return Ok(()),
            }
        }
    }
    fn eat(&mut self, c: u8) -> R<bool> {
        self.ws()?;
        if self.peek() == Some(c) {
            self.bump();
            Ok(true)
        } else {
            Ok(false)
        }
    }
    fn expect(&mut self, c: u8) -> R<()> {
        if self.eat(c)? {
            Ok(())
        } else {
            self.err(format!("expected '{}'", c as char))
        }
    }
    fn ident(&mut self) -> String {
        let st = self.i;
        while self.peek().is_some_and(is_ident) {
            self.i += 1;
        }
        String::from_utf8_lossy(&self.s[st..self.i]).into_owned()
    }
    /// After the opening '(' or '[': true when the next thing is `ident :` (a named field).
    fn named_field_next(&mut self) -> R<bool> {
        self.ws()?;
        if !self.peek().is_some_and(is_ident_start) {
            return Ok(false);
        }
        let (i, l) = (self.i, self.line);
        self.ident();
        self.ws()?;
        let named = self.peek() == Some(b':');
        self.i = i;
        self.line = l;
        Ok(named)
    }
    fn string(&mut self) -> R<String> {
        // at the opening quote
        self.bump();
        let mut out = Vec::new();
        loop {
            match self.bump() {
                None => return self.err("unclosed string"),
                Some(b'"') => break,
                Some(b'\\') => match self.bump() {
                    Some(b'n') => out.push(b'\n'),
                    Some(b't') => out.push(b'\t'),
                    Some(b'r') => out.push(b'\r'),
                    Some(b'0') => out.push(0),
                    Some(b'\\') => out.push(b'\\'),
                    Some(b'"') => out.push(b'"'),
                    Some(b'\'') => out.push(b'\''),
                    Some(b'u') => {
                        let braced = self.peek() == Some(b'{');
                        let hex: String = if braced {
                            self.bump();
                            let st = self.i;
                            while self.peek().is_some_and(|c| c != b'}') {
                                self.i += 1;
                            }
                            let h = String::from_utf8_lossy(&self.s[st..self.i]).into_owned();
                            self.bump();
                            h
                        } else {
                            let end = (self.i + 4).min(self.s.len());
                            let h = String::from_utf8_lossy(&self.s[self.i..end]).into_owned();
                            self.i = end;
                            h
                        };
                        let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) else {
                            return self.err("bad unicode escape");
                        };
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
    fn raw_string(&mut self) -> R<String> {
        // at 'r'
        self.bump();
        let mut hashes = 0;
        while self.peek() == Some(b'#') {
            self.bump();
            hashes += 1;
        }
        if self.bump() != Some(b'"') {
            return self.err("bad raw string");
        }
        let st = self.i;
        loop {
            match self.bump() {
                None => return self.err("unclosed raw string"),
                Some(b'"') => {
                    let end = self.i - 1;
                    if self.s[self.i..].iter().take(hashes).filter(|&&c| c == b'#').count() == hashes && self.s.len() >= self.i + hashes {
                        self.i += hashes;
                        return String::from_utf8(self.s[st..end].to_vec()).or_else(|_| self.err("string is not UTF-8"));
                    }
                }
                _ => {}
            }
        }
    }
    fn number(&mut self) -> R<Value> {
        let st = self.i;
        if matches!(self.peek(), Some(b'+') | Some(b'-')) {
            self.i += 1;
        }
        while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'+' | b'-')) {
            // a sign is only part of the number right after an exponent
            if matches!(self.peek(), Some(b'+') | Some(b'-')) && !matches!(self.s[self.i - 1], b'e' | b'E') {
                break;
            }
            self.i += 1;
        }
        let raw: String = String::from_utf8_lossy(&self.s[st..self.i]).replace('_', "");
        let (neg, body) = match raw.strip_prefix('-') {
            Some(b) => (true, b.to_string()),
            None => (false, raw.trim_start_matches('+').to_string()),
        };
        let radix = if body.starts_with("0x") { 16 } else if body.starts_with("0o") { 8 } else if body.starts_with("0b") { 2 } else { 10 };
        if radix != 10 {
            let Ok(n) = i64::from_str_radix(&body[2..], radix) else { return self.err(format!("bad integer {raw}")) };
            return Ok(Value::from(if neg { -n } else { n }));
        }
        if !body.contains(['.', 'e', 'E']) {
            if let Ok(n) = body.parse::<u64>() {
                if !neg {
                    return Ok(Value::from(n));
                }
                if let Ok(x) = i64::try_from(n) {
                    return Ok(Value::from(-x));
                }
            }
        }
        match raw.trim_start_matches('+').parse::<f64>() {
            Ok(f) if f.is_finite() && !body.starts_with(['i', 'I', 'n', 'N']) => Number::from_f64(f).map(Value::Number).map_or_else(|| self.err("bad float"), Ok),
            _ => self.err(format!("bad number {raw}")),
        }
    }
    /// Items until 'close'; returns either named fields or positional values.
    fn seq_or_fields(&mut self, close: u8) -> R<Result<Map<String, Value>, Vec<Value>>> {
        if self.named_field_next()? {
            let mut m = Map::new();
            loop {
                if self.eat(close)? {
                    return Ok(Ok(m));
                }
                self.ws()?;
                if !self.peek().is_some_and(is_ident_start) {
                    return self.err("expected a field name");
                }
                let k = self.ident();
                self.expect(b':')?;
                let v = self.value()?;
                if m.insert(k.clone(), v).is_some() {
                    return self.err(format!("duplicate field {k}"));
                }
                if !self.eat(b',')? {
                    self.expect(close)?;
                    return Ok(Ok(m));
                }
            }
        }
        let mut v = Vec::new();
        loop {
            if self.eat(close)? {
                return Ok(Err(v));
            }
            v.push(self.value()?);
            if !self.eat(b',')? {
                self.expect(close)?;
                return Ok(Err(v));
            }
        }
    }
    fn value(&mut self) -> R<Value> {
        self.ws()?;
        match self.peek() {
            None => self.err("unexpected end"),
            Some(b'"') => Ok(Value::String(self.string()?)),
            Some(b'r') if matches!(self.s.get(self.i + 1), Some(b'"') | Some(b'#')) => Ok(Value::String(self.raw_string()?)),
            Some(b'[') => {
                self.bump();
                match self.seq_or_fields(b']')? {
                    Err(v) => Ok(Value::Array(v)),
                    Ok(_) => self.err("named fields inside a list"),
                }
            }
            Some(b'{') => {
                self.bump();
                let mut m = Map::new();
                loop {
                    if self.eat(b'}')? {
                        return Ok(Value::Object(m));
                    }
                    let k = match self.value()? {
                        Value::String(s) => s,
                        Value::Number(n) => n.to_string(),
                        Value::Bool(b) => b.to_string(),
                        _ => return self.err("map key must be a string, number or identifier"),
                    };
                    self.expect(b':')?;
                    let v = self.value()?;
                    if m.insert(k.clone(), v).is_some() {
                        return self.err(format!("duplicate key {k}"));
                    }
                    if !self.eat(b',')? {
                        self.expect(b'}')?;
                        return Ok(Value::Object(m));
                    }
                }
            }
            Some(b'(') => {
                self.bump();
                Ok(match self.seq_or_fields(b')')? {
                    Ok(m) => Value::Object(m),
                    Err(v) if v.is_empty() => Value::Null,
                    Err(v) => Value::Array(v),
                })
            }
            Some(c) if is_ident_start(c) => {
                let id = self.ident();
                self.ws()?;
                if self.peek() == Some(b'(') {
                    self.bump();
                    let inner = self.seq_or_fields(b')')?;
                    return Ok(match (id.as_str(), inner) {
                        (_, Ok(m)) => Value::Object(m),
                        ("Some", Err(mut v)) if v.len() == 1 => v.remove(0),
                        ("Some", Err(_)) => return self.err("Some takes one value"),
                        (_, Err(v)) if v.is_empty() => Value::String(id),
                        (_, Err(mut v)) if v.len() == 1 => {
                            let mut m = Map::new();
                            m.insert(id, v.remove(0));
                            Value::Object(m)
                        }
                        (_, Err(v)) => {
                            let mut m = Map::new();
                            m.insert(id, Value::Array(v));
                            Value::Object(m)
                        }
                    });
                }
                Ok(match id.as_str() {
                    "true" => Value::Bool(true),
                    "false" => Value::Bool(false),
                    "None" => Value::Null,
                    "inf" | "NaN" => return self.err("inf and NaN are refused"),
                    _ => Value::String(id),
                })
            }
            Some(c) if c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.') => self.number(),
            Some(c) => self.err(format!("unexpected '{}'", c as char)),
        }
    }
}

/// Parse a RON document (one value) into a JSON value.
pub fn parse(s: &str) -> Result<Value, RonError> {
    let mut p = P { s: s.as_bytes(), i: 0, line: 1 };
    // optional #![enable(...)] attribute lines
    loop {
        p.ws()?;
        if p.s[p.i..].starts_with(b"#!") {
            while let Some(c) = p.bump() {
                if c == b']' {
                    break;
                }
            }
        } else {
            break;
        }
    }
    let v = p.value()?;
    p.ws()?;
    if p.i < p.s.len() {
        return p.err("trailing input");
    }
    Ok(v)
}

fn ident_key(k: &str) -> bool {
    let b = k.as_bytes();
    !b.is_empty() && is_ident_start(b[0]) && b.iter().all(|&c| is_ident(c)) && !matches!(k, "true" | "false" | "None" | "Some" | "inf" | "NaN")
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
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn write_value(v: &Value, ind: usize, o: &mut String) {
    let pad = |n: usize| "    ".repeat(n);
    match v {
        Value::Null => o.push_str("None"),
        Value::Bool(b) => o.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            let s = n.to_string();
            o.push_str(&s);
            // keep floats recognisable as floats
            if n.is_f64() && !s.contains(['.', 'e', 'E']) {
                o.push_str(".0");
            }
        }
        Value::String(s) => o.push_str(&quote(s)),
        Value::Array(a) => {
            if a.is_empty() {
                o.push_str("[]");
                return;
            }
            o.push_str("[\n");
            for x in a {
                o.push_str(&pad(ind + 1));
                write_value(x, ind + 1, o);
                o.push_str(",\n");
            }
            o.push_str(&pad(ind));
            o.push(']');
        }
        Value::Object(m) => {
            let as_struct = !m.is_empty() && m.keys().all(|k| ident_key(k));
            let (open, close) = if as_struct { ('(', ')') } else { ('{', '}') };
            if m.is_empty() {
                o.push_str("{}");
                return;
            }
            o.push(open);
            o.push('\n');
            for (k, x) in m {
                o.push_str(&pad(ind + 1));
                if as_struct {
                    o.push_str(k);
                } else {
                    o.push_str(&quote(k));
                }
                o.push_str(": ");
                write_value(x, ind + 1, o);
                o.push_str(",\n");
            }
            o.push_str(&pad(ind));
            o.push(close);
        }
    }
}

/// Write a JSON value as RON (deterministic).
pub fn to_string(v: &Value) -> String {
    let mut o = String::new();
    write_value(v, 0, &mut o);
    o.push('\n');
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accepted_syntax() {
        let src = r##"
            #![enable(implicit_some)]
            // a comment
            BodyParams( /* inline */
                a: 1, b: -2.5e1, c: 0x1F, d: 1_000,
                e: "x\ny\u{41}", f: r#"raw "q""#,
                g: [1, 2, 3,], h: { "k": 1, 7: 2 },
                i: None, j: Some(4.0), k: Cornered, l: Pair(1, 2), m: Wrap(5),
                n: (x: true, y: false), o: (1, "a"), p: (),
            )
        "##;
        let v = parse(src).unwrap();
        assert_eq!(
            v,
            json!({"a":1,"b":-25.0,"c":31,"d":1000,"e":"x\nyA","f":"raw \"q\"","g":[1,2,3],"h":{"k":1,"7":2},
                   "i":null,"j":4.0,"k":"Cornered","l":{"Pair":[1,2]},"m":{"Wrap":5},
                   "n":{"x":true,"y":false},"o":[1,"a"],"p":null})
        );
    }

    #[test]
    fn refused_input() {
        assert!(parse("(a: inf)").is_err());
        assert!(parse("(a: NaN)").is_err());
        assert!(parse("(a: 1, a: 2)").is_err());
        let e = parse("(\n a: 1,\n b: ?\n)").unwrap_err();
        assert_eq!(e.line, 3);
        assert!(parse("(a: 1) junk").is_err());
        assert!(parse("\"open").is_err());
        assert!(parse("/* open").is_err());
    }

    #[test]
    fn round_trip_and_fixed_output() {
        let v = json!({"z": [1, 2.5, "s"], "a": {"None": null, "with space": 1}, "m": {"x": {"y": [true]}}, "e": [], "o": {}});
        let s = to_string(&v);
        assert_eq!(parse(&s).unwrap(), v, "{s}");
        assert_eq!(to_string(&v), s);
        // floats that print without a point stay floats
        let f = json!({"f": 3.0});
        assert_eq!(parse(&to_string(&f)).unwrap(), f);
    }
}
