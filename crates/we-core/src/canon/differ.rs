//! \[NEW\] Where two JSON documents differ, for whoever has to say why two worlds or two rows are not the same.
use core::fmt;
use serde_json::Value;
use std::collections::BTreeSet;

/// A place at which two documents differ; None = the document has nothing there.
#[derive(Clone, Debug, PartialEq)]
pub struct Differs {
    /// A JSON pointer, as the paths of `patch`.
    pub path: String,
    pub a: Option<Value>,
    pub b: Option<Value>,
}

/// So many characters of a value are shown.
const SHOWN: usize = 160;

impl fmt::Display for Differs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let show = |v: &Option<Value>| {
            v.as_ref().map_or("nothing".to_string(), |v| {
                v.to_string().chars().take(SHOWN).collect()
            })
        };
        write!(f, "{}: {} | {}", self.path, show(&self.a), show(&self.b))
    }
}

/// The places at which two documents differ, in the order of their paths, at most so many. Keys that only one of them
/// has count, and so does what one list has over the other.
pub fn differ(a: &Value, b: &Value, most: usize) -> Vec<Differs> {
    let mut out = Vec::new();
    walk(Some(a), Some(b), &mut String::new(), most, &mut out);
    out
}

fn walk(
    a: Option<&Value>,
    b: Option<&Value>,
    path: &mut String,
    most: usize,
    out: &mut Vec<Differs>,
) {
    if out.len() >= most {
        return;
    }
    let mut below = |key: &str, x: Option<&Value>, y: Option<&Value>| {
        let here = path.len();
        path.push('/');
        path.push_str(&key.replace('~', "~0").replace('/', "~1"));
        walk(x, y, path, most, out);
        path.truncate(here);
    };
    match (a, b) {
        (Some(Value::Object(x)), Some(Value::Object(y))) => {
            let keys: BTreeSet<&String> = x.keys().chain(y.keys()).collect();
            for k in keys {
                below(k, x.get(k), y.get(k));
            }
        }
        (Some(Value::Array(x)), Some(Value::Array(y))) => {
            for i in 0..x.len().max(y.len()) {
                below(&i.to_string(), x.get(i), y.get(i));
            }
        }
        _ if a == b => {}
        _ => out.push(Differs {
            path: path.clone(),
            a: a.cloned(),
            b: b.cloned(),
        }),
    }
}
