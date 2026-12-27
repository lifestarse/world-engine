use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub enum PatchOp {
    Add { path: String, value: Value },
    Remove { path: String },
    Replace { path: String, value: Value },
    Test { path: String, value: Value },
}

impl PatchOp {
    pub fn path(&self) -> &str {
        match self {
            PatchOp::Add { path, .. }
            | PatchOp::Remove { path }
            | PatchOp::Replace { path, .. }
            | PatchOp::Test { path, .. } => path,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum PatchError {
    #[error("bad path {0:?}")]
    BadPath(String),
    #[error("missing target {0:?}")]
    Missing(String),
    #[error("test failed at {0:?}")]
    TestFailed(String),
    #[error("not a container at {0:?}")]
    NotContainer(String),
    #[error("the root document cannot be replaced")]
    RootReplace,
}

fn tokens(path: &str) -> Result<Vec<String>, PatchError> {
    if path.is_empty() {
        return Err(PatchError::RootReplace);
    }
    let rest = path
        .strip_prefix('/')
        .ok_or_else(|| PatchError::BadPath(path.to_string()))?;
    rest.split('/')
        .map(|t| {
            let mut out = String::with_capacity(t.len());
            let mut chars = t.chars();
            while let Some(c) = chars.next() {
                if c == '~' {
                    match chars.next() {
                        Some('0') => out.push('~'),
                        Some('1') => out.push('/'),
                        _ => return Err(PatchError::BadPath(path.to_string())),
                    }
                } else {
                    out.push(c);
                }
            }
            Ok(out)
        })
        .collect()
}

fn index(tok: &str, len: usize, allow_end: bool, path: &str) -> Result<usize, PatchError> {
    if tok == "-" && allow_end {
        return Ok(len);
    }
    if tok.is_empty()
        || (tok.len() > 1 && tok.starts_with('0'))
        || !tok.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(PatchError::BadPath(path.to_string()));
    }
    let i: usize = tok
        .parse()
        .map_err(|_| PatchError::BadPath(path.to_string()))?;
    let max = if allow_end {
        len
    } else {
        len.saturating_sub(1)
    };
    if i > max || (!allow_end && len == 0) {
        return Err(PatchError::Missing(path.to_string()));
    }
    Ok(i)
}

fn parent<'a>(
    doc: &'a mut Value,
    toks: &[String],
    path: &str,
) -> Result<&'a mut Value, PatchError> {
    let mut cur = doc;
    for t in toks {
        cur = match cur {
            Value::Object(m) => m
                .get_mut(t)
                .ok_or_else(|| PatchError::Missing(path.to_string()))?,
            Value::Array(a) => {
                let i = index(t, a.len(), false, path)?;
                &mut a[i]
            }
            _ => return Err(PatchError::NotContainer(path.to_string())),
        };
    }
    Ok(cur)
}

/// JSON equality with numbers compared by value (RFC 6902 4.6: 1 == 1.0).
pub fn json_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            match (x.as_i64(), y.as_i64(), x.as_u64(), y.as_u64()) {
                (Some(p), Some(q), _, _) => p == q,
                (_, _, Some(p), Some(q)) => p == q,
                _ => x.as_f64() == y.as_f64(),
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| json_eq(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| json_eq(v, w)))
        }
        _ => a == b,
    }
}

fn apply_one(doc: &mut Value, op: &PatchOp) -> Result<(), PatchError> {
    let path = op.path();
    let toks = tokens(path)?;
    let (last, init) = match toks.split_last() {
        Some(x) => x,
        None => return Err(PatchError::RootReplace),
    };
    let p = parent(doc, init, path)?;
    match op {
        PatchOp::Add { value, .. } => match p {
            Value::Object(m) => {
                m.insert(last.clone(), value.clone());
            }
            Value::Array(a) => {
                let i = index(last, a.len(), true, path)?;
                a.insert(i, value.clone());
            }
            _ => return Err(PatchError::NotContainer(path.to_string())),
        },
        PatchOp::Remove { .. } => match p {
            Value::Object(m) => {
                m.remove(last)
                    .ok_or_else(|| PatchError::Missing(path.to_string()))?;
            }
            Value::Array(a) => {
                let i = index(last, a.len(), false, path)?;
                a.remove(i);
            }
            _ => return Err(PatchError::NotContainer(path.to_string())),
        },
        PatchOp::Replace { value, .. } => {
            let slot = match p {
                Value::Object(m) => m
                    .get_mut(last)
                    .ok_or_else(|| PatchError::Missing(path.to_string()))?,
                Value::Array(a) => {
                    let i = index(last, a.len(), false, path)?;
                    &mut a[i]
                }
                _ => return Err(PatchError::NotContainer(path.to_string())),
            };
            *slot = value.clone();
        }
        PatchOp::Test { value, .. } => {
            let cur = match p {
                Value::Object(m) => m
                    .get(last)
                    .ok_or_else(|| PatchError::Missing(path.to_string()))?,
                Value::Array(a) => {
                    let i = index(last, a.len(), false, path)?;
                    &a[i]
                }
                _ => return Err(PatchError::NotContainer(path.to_string())),
            };
            if !json_eq(cur, value) {
                return Err(PatchError::TestFailed(path.to_string()));
            }
        }
    }
    Ok(())
}

/// Returns Ok(true) if the document changed. On error the document is untouched. An empty
/// patch is refused (`BadPath("")`); so is any operation on the root path `""`.
pub fn apply(doc: &mut Value, ops: &[PatchOp]) -> Result<bool, PatchError> {
    if ops.is_empty() {
        return Err(PatchError::BadPath(String::new()));
    }
    let mut work = doc.clone();
    for op in ops {
        apply_one(&mut work, op)?;
    }
    let changed = work != *doc;
    if changed {
        *doc = work;
    }
    Ok(changed)
}
